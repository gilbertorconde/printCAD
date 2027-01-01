//! Background worker that owns the geometry kernel.
//!
//! Kernel work is fully CPU-bound (STEP parsing + tessellation). Running it
//! on the UI thread freezes the viewport for tens of seconds on big models;
//! moving it onto a dedicated worker keeps panning/orbiting smooth during
//! imports.
//!
//! The worker also performs the `std::fs::read(path)` that backs the
//! document's asset blob: that I/O belongs off the UI thread, and is
//! naturally cheap to colocate with the kernel call since the worker is
//! already off the hot path.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;
use std::time::Instant;

use std::sync::{Arc, Mutex};

use build_driver::{BuildFailure, Built, Chain, build_until_failure};
use core_document::FeatureId;
use kernel_api::{ImportedModel, SolidBuildResult, SolidOp, TessellationSettings};
use kernel_ogeom::{Canceller, LimitReading, OgeomKernel, Watch};
use tracing::info;
use uuid::Uuid;

/// A least distance and the closest points on each of the two shapes.
pub type LeastDistance = (f64, [f64; 3], [f64; 3]);

/// One coherent snapshot of the oldest active kernel operation.
#[derive(Clone, Debug)]
pub struct Operation {
    pub token: u64,
    pub serial: Option<u64>,
    pub body: Option<Uuid>,
    pub feature: Option<FeatureId>,
    pub elapsed: Duration,
    pub status: Option<String>,
    pub progress: Option<(u64, u64)>,
    pub cancellable: bool,
}

/// Tokens are unique across worker instances, including jobs without a build
/// serial. A stale button can never address a replacement job.
static NEXT_OPERATION: AtomicU64 = AtomicU64::new(1);

struct RunningOperation {
    token: u64,
    serial: Option<u64>,
    body: Option<Uuid>,
    feature: Option<FeatureId>,
    started: Instant,
    op_index: Option<usize>,
    canceller: Canceller,
}

/// Which part of a solid a least distance is measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MeasuredPart {
    Face,
    Edge,
}

/// Geometry selected for a least-distance measure. B-rep picks are local
/// to their body; mesh segments and patches carry world-space points.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum MeasureOperand {
    Brep {
        blob: Arc<Vec<u8>>,
        part: MeasuredPart,
        near: [f64; 3],
    },
    Segment([[f32; 3]; 2]),
    /// Every drawn segment of one selected mesh edge.
    Polyline(Arc<Vec<[[f32; 3]; 2]>>),
    /// Only the selected connected flat patch, including its holes.
    Patch(Arc<kernel_api::TriMesh>),
}

impl MeasureOperand {
    fn geometry(&self) -> kernel_ogeom::MeasureGeometry<'_> {
        match self {
            Self::Brep { blob, part, near } => match part {
                MeasuredPart::Face => kernel_ogeom::MeasureGeometry::Face { blob, near: *near },
                MeasuredPart::Edge => kernel_ogeom::MeasureGeometry::Edge { blob, near: *near },
            },
            Self::Segment(points) => kernel_ogeom::MeasureGeometry::Segment(*points),
            Self::Polyline(segments) => kernel_ogeom::MeasureGeometry::Polyline(segments),
            Self::Patch(mesh) => kernel_ogeom::MeasureGeometry::Patch(mesh),
        }
    }
}

/// Job submitted from the UI thread to the kernel worker.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum KernelRequest {
    /// Read a model file and return its bodies, meshed as they are read,
    /// for the UI to register.
    ImportStep {
        path: PathBuf,
        detail: TessellationSettings,
    },
    /// The least distance between selected geometry, with the second
    /// operand placed in the first operand's frame by `second_in_first`.
    /// A mesh operand's frame is world space; a B-rep's is body-local.
    MinDistance {
        body_id: Uuid,
        token: u64,
        first: MeasureOperand,
        second: MeasureOperand,
        second_in_first: [[f64; 4]; 4],
    },
    /// Measure a body's snapshot: volume, area, centre of mass.
    Measure {
        body_id: Uuid,
        revision: u64,
        brep_blob: Arc<Vec<u8>>,
    },
    /// Build a B-rep solid from a mesh body's triangles.
    MeshToSolid {
        body_id: Uuid,
        mesh: Arc<kernel_api::TriMesh>,
        detail: TessellationSettings,
    },
    /// Mirror a source's snapshot across a plane in its own frame, for a
    /// mirrored copy.
    MirrorShape {
        body_id: Uuid,
        source_blob: Arc<Vec<u8>>,
        plane: core_document::MirrorPlane,
    },
    /// Read the first solid of a file for a body whose shape is replaced
    /// by it; the file is the worker's own temporary copy of the asset.
    ReadSolid {
        body_id: Uuid,
        asset: Uuid,
        path: PathBuf,
        brep_writer: Option<String>,
        detail: TessellationSettings,
    },
    /// Run the kernel's repair on an imported body's snapshot.
    RepairShape {
        body_id: Uuid,
        brep_blob: Arc<Vec<u8>>,
        face_colors: Vec<[f32; 3]>,
        detail: TessellationSettings,
    },
    /// Rebuild a converted solid's facets on the surfaces they approximate.
    RefineShape {
        body_id: Uuid,
        brep_blob: Arc<Vec<u8>>,
        face_colors: Vec<[f32; 3]>,
        detail: TessellationSettings,
    },
}

/// A body's build, for the build threads.
#[derive(serde::Serialize, serde::Deserialize)]
struct BuildRequest {
    body_id: Uuid,
    ops: Vec<SolidOp>,
    /// The feature each op index belongs to, so a failure is pinned on the
    /// culprit in the tree.
    op_features: Vec<FeatureId>,
    detail: TessellationSettings,
    /// The feature being edited, whose preview the result carries.
    preview: Option<Uuid>,
    /// What features standing on the solid ask of it part way through.
    probes: Vec<core_document::PlanProbe>,
    /// What features project of the solid part way through.
    projections: Vec<core_document::PlanProjection>,
    /// Which build this is, for [`KernelWorker::drop_build`].
    serial: u64,
}

/// Result delivered from the worker back to the UI thread.
///
/// Each request emits exactly one response; the UI's `in_flight` counter is
/// decremented when one is drained, so spurious extras would skew the
/// status bar's busy state and job count.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum KernelResponse {
    StepImported {
        path: PathBuf,
        model: ImportedModel,
        raw_bytes: Vec<u8>,
        detail: TessellationSettings,
        elapsed: Duration,
    },
    StepFailed {
        path: PathBuf,
        error: String,
    },
    SolidBuilt {
        body_id: Uuid,
        result: Box<SolidBuildResult>,
        elapsed: Duration,
        /// The probes the build was asked, answered in `result.probes`.
        probes: Vec<core_document::PlanProbe>,
        /// The projections the build was asked, answered in
        /// `result.projections`.
        projections: Vec<core_document::PlanProjection>,
        /// The feature of each op the result was built from, which
        /// `result.warnings` index.
        op_features: Vec<FeatureId>,
        /// Found among the solids kept, not built: `elapsed` says nothing
        /// of how long the body takes to build.
        kept: bool,
        /// The feature the build stopped at: the solid is the history
        /// before it.
        failed: Option<BuildFailure>,
    },
    SolidFailed {
        body_id: Uuid,
        failure: BuildFailure,
        /// The first feature failed: the body has no built solid.
        nothing_built: bool,
    },
    ShapeRepaired {
        body_id: Uuid,
        result: kernel_api::RepairResult,
        elapsed: Duration,
    },
    /// A body's new shape, read from `asset`.
    SolidRead {
        body_id: Uuid,
        asset: Uuid,
        result: Result<kernel_api::MeshSolidResult, String>,
        elapsed: Duration,
    },
    RepairFailed {
        body_id: Uuid,
        error: String,
    },
    Measured {
        body_id: Uuid,
        revision: u64,
        result: Result<kernel_api::PhysicalProperties, String>,
    },
    /// The least distance and closest points in the first operand's frame.
    MinDistance {
        body_id: Uuid,
        token: u64,
        result: Result<LeastDistance, String>,
    },
    MeshSolidBuilt {
        body_id: Uuid,
        result: kernel_api::MeshSolidResult,
        elapsed: Duration,
    },
    MeshSolidFailed {
        body_id: Uuid,
        error: String,
    },
    /// A converted solid refined, or why it could not be.
    ShapeRefined {
        body_id: Uuid,
        result: Result<kernel_api::MeshSolidResult, String>,
        elapsed: Duration,
    },
    /// A mirrored copy's snapshot, made from `from`.
    ShapeMirrored {
        body_id: Uuid,
        from: Arc<Vec<u8>>,
        result: Result<Vec<u8>, String>,
    },
    /// The size limit a preview build of `feature` left to be read after
    /// it (`SolidBuildResult::size_limit_to_come`'s `reading`). It answers
    /// no request: `in_flight` does not count it, and a reading a newer
    /// build made stale, or one cancelled, sends nothing.
    SizeLimitRead {
        body_id: Uuid,
        feature: FeatureId,
        reading: u64,
        limit: kernel_api::SizeLimit,
        elapsed: Duration,
    },
}

/// What the kernel thread is doing right now, shared with the UI thread.
///
/// The kernel announces stages through a thread-local watch (see
/// `kernel_ogeom::progress`); the sink lands them here and the UI reads the
/// composed line each frame. A shared slot rather than a channel on purpose:
/// `std::sync::mpsc::Sender` is `Send` but not `Sync`, so it cannot be
/// captured by the sink, and this keeps `in_flight`'s one-response-per-request
/// accounting untouched.
#[derive(Default)]
struct Activity {
    /// printCAD's own label: which feature or body is being worked on.
    context: Option<String>,
    /// The kernel's stage within that work: changes rapidly, and during a
    /// parallel loop arrives from every worker thread at once.
    detail: Option<String>,
    /// `(done, total)` announced by the kernel's current stage.
    progress: Option<(u64, u64)>,
    /// `(done, total)` announced by OUR counted stage (the per-body import
    /// loop). While set, it owns the display: the kernel's per-body stages
    /// beneath it are twenty threads' worth of noise, not information.
    own_progress: Option<(u64, u64)>,
    /// Identity and cancellation belong to the same job as the stage fields.
    operation: Option<RunningOperation>,
}

/// The builds out on the build threads.
#[derive(Default)]
struct BuildBook {
    /// The builds running, by serial: when each began, and how to stop it.
    running: std::collections::HashMap<u64, (Instant, Canceller)>,
    /// Builds waiting in the queue that nobody needs, by serial: each is
    /// answered as cancelled without running.
    superseded: std::collections::HashSet<u64>,
}

/// What the build threads share: the solids kept, each body's chain
/// states, the builds out and the size limits to read.
#[derive(Default)]
struct BuildShared {
    built: Mutex<BuiltSolids>,
    chains: Mutex<Chains>,
    book: Mutex<BuildBook>,
    limits: Mutex<LimitBook>,
}

/// The size limits preview builds left to be read after them, read one at
/// a time on a thread of their own, so a slow reading holds neither the
/// preview nor the next build.
#[derive(Default)]
struct LimitBook {
    /// The reading each body's last preview build awaits: any other of
    /// the body's is stale.
    wanted: std::collections::HashMap<Uuid, u64>,
    /// The readings queued or running, by body and reading.
    pending: std::collections::HashSet<(Uuid, u64)>,
    /// The reading running, and how to stop it.
    running: Option<(Uuid, u64, Canceller)>,
}

impl LimitBook {
    /// `body`'s last build awaits `wanted` (or no reading): a reading of
    /// the body's running for anything else stops, one queued is skipped.
    fn settle(&mut self, body: Uuid, wanted: Option<u64>) {
        match wanted {
            Some(reading) => self.wanted.insert(body, reading),
            None => self.wanted.remove(&body),
        };
        if let Some((running, reading, canceller)) = &self.running
            && *running == body
            && Some(*reading) != wanted
        {
            canceller.cancel();
        }
    }

    /// Whether `reading` of `body` is queued or running.
    fn awaits(&self, body: Uuid, reading: u64) -> bool {
        self.pending.contains(&(body, reading))
    }
}

/// A size limit to read after its build, for the limit thread.
struct LimitJob {
    body: Uuid,
    feature: FeatureId,
    reading: LimitReading,
}

const MAX_BUILD_THREADS: usize = 4;

/// How many bodies build at once: a few, each build's own work going wide
/// on the kernel's threads besides.
fn build_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| (n.get() / 4).clamp(2, MAX_BUILD_THREADS))
        .unwrap_or(2)
}

/// What a skipped build answers: a cancellation.
const SUPERSEDED: &str = "superseded by a newer plan: cancelled";
const CANCELLED: &str = "operation cancelled";

/// Every counted request retains its response identity when cancelled. Limit
/// readings answer no request and are simply withheld.
fn cancelled_response(
    response: KernelResponse,
    feature: Option<FeatureId>,
    op_index: Option<usize>,
) -> Option<KernelResponse> {
    Some(match response {
        KernelResponse::StepImported { path, .. } | KernelResponse::StepFailed { path, .. } => {
            KernelResponse::StepFailed {
                path,
                error: CANCELLED.to_owned(),
            }
        }
        KernelResponse::SolidBuilt { body_id, .. }
        | KernelResponse::SolidFailed { body_id, .. } => KernelResponse::SolidFailed {
            body_id,
            failure: BuildFailure {
                feature,
                op_index: op_index.unwrap_or(0),
                error: CANCELLED.to_owned(),
                edges: Default::default(),
                unbuilt: Vec::new(),
            },
            nothing_built: false,
        },
        KernelResponse::ShapeRepaired { body_id, .. }
        | KernelResponse::RepairFailed { body_id, .. } => KernelResponse::RepairFailed {
            body_id,
            error: CANCELLED.to_owned(),
        },
        KernelResponse::MeshSolidBuilt { body_id, .. }
        | KernelResponse::MeshSolidFailed { body_id, .. } => KernelResponse::MeshSolidFailed {
            body_id,
            error: CANCELLED.to_owned(),
        },
        KernelResponse::SolidRead {
            body_id,
            asset,
            elapsed,
            ..
        } => KernelResponse::SolidRead {
            body_id,
            asset,
            elapsed,
            result: Err(CANCELLED.to_owned()),
        },
        KernelResponse::Measured {
            body_id, revision, ..
        } => KernelResponse::Measured {
            body_id,
            revision,
            result: Err(CANCELLED.to_owned()),
        },
        KernelResponse::MinDistance { body_id, token, .. } => KernelResponse::MinDistance {
            body_id,
            token,
            result: Err(CANCELLED.to_owned()),
        },
        KernelResponse::ShapeRefined {
            body_id, elapsed, ..
        } => KernelResponse::ShapeRefined {
            body_id,
            elapsed,
            result: Err(CANCELLED.to_owned()),
        },
        KernelResponse::ShapeMirrored { body_id, from, .. } => KernelResponse::ShapeMirrored {
            body_id,
            from,
            result: Err(CANCELLED.to_owned()),
        },
        KernelResponse::SizeLimitRead { .. } => return None,
    })
}

impl Activity {
    fn begin(
        &mut self,
        watch: &Watch,
        serial: Option<u64>,
        body: Option<Uuid>,
        feature: Option<FeatureId>,
    ) {
        *self = Self {
            operation: Some(RunningOperation {
                token: NEXT_OPERATION.fetch_add(1, Ordering::Relaxed),
                serial,
                body,
                feature,
                started: Instant::now(),
                op_index: None,
                canceller: watch.canceller(),
            }),
            ..Self::default()
        };
    }

    fn snapshot(&self) -> Option<Operation> {
        let operation = self.operation.as_ref()?;
        Some(Operation {
            token: operation.token,
            serial: operation.serial,
            body: operation.body,
            feature: operation.feature,
            elapsed: operation.started.elapsed(),
            status: self.status(),
            progress: self.progress(),
            cancellable: !operation.canceller.is_cancelled(),
        })
    }

    /// Cancellation acceptance and retirement use this same slot lock. Once
    /// retired, the token cannot be cancelled; before retirement, even a result
    /// prepared after the final kernel checkpoint is converted to a refusal.
    fn finish(&mut self, response: KernelResponse) -> Option<KernelResponse> {
        let response = match self.operation.as_ref() {
            Some(operation) if operation.canceller.is_cancelled() => {
                cancelled_response(response, operation.feature, operation.op_index)
            }
            _ => Some(response),
        };
        *self = Self::default();
        response
    }

    /// The one line worth showing: our label, refined by the kernel's stage.
    fn status(&self) -> Option<String> {
        // Our counted stage speaks alone; the bar carries its numbers.
        if self.own_progress.is_some() {
            return self.context.clone();
        }
        match (self.context.as_deref(), self.detail.as_deref()) {
            (Some(context), Some(detail)) => Some(format!("{context} · {detail}")),
            (Some(only), None) | (None, Some(only)) => Some(only.to_owned()),
            (None, None) => None,
        }
    }

    /// The counts to draw: ours when we are counting, else the kernel's.
    fn progress(&self) -> Option<(u64, u64)> {
        self.own_progress.or(self.progress)
    }
}

fn lock<T>(slot: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// UI-side handle to the worker thread. `in_flight` is incremented by every
/// `request_*` call and decremented by [`Self::drain`] for each response, so
/// the status panel can show a spinner while work is pending.
pub struct KernelWorker {
    tx: Sender<KernelRequest>,
    build_tx: Sender<BuildRequest>,
    rx: Receiver<KernelResponse>,
    in_flight: u32,
    activity: Arc<Mutex<Activity>>,
    /// Each build thread's own activity, for the status bar.
    build_activities: Vec<Arc<Mutex<Activity>>>,
    /// Deferred size-limit reading has its own identity and cancellation.
    limit_activity: Arc<Mutex<Activity>>,
    builds: Arc<BuildShared>,
    /// The serial the next build gets.
    next_serial: u64,
}

impl KernelWorker {
    /// Spawn the worker thread. The thread owns its own [`OgeomKernel`] for
    /// the lifetime of the app; the channels disconnect when the UI side is
    /// dropped, which lets the worker exit cleanly.
    pub fn spawn() -> Self {
        Self::spawn_waking(Arc::new(|| {}))
    }

    /// [`Self::spawn`], with `wake` called whenever an answer arrives that
    /// answers no request (a size limit read after its build), which
    /// nothing else would bring to the caller's notice.
    pub fn spawn_waking(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (req_tx, req_rx) = channel::<KernelRequest>();
        let (resp_tx, resp_rx) = channel::<KernelResponse>();

        let activity = Arc::new(Mutex::new(Activity::default()));
        let worker_activity = Arc::clone(&activity);

        let (build_tx, build_rx) = channel::<BuildRequest>();
        let build_rx = Arc::new(Mutex::new(build_rx));
        let builds = Arc::new(BuildShared::default());
        let (limit_tx, limit_rx) = channel::<LimitJob>();
        let build_activities: Vec<_> = (0..build_threads())
            .map(|n| {
                let activity = Arc::new(Mutex::new(Activity::default()));
                let (rx, tx, limits, shared, slot) = (
                    Arc::clone(&build_rx),
                    resp_tx.clone(),
                    limit_tx.clone(),
                    Arc::clone(&builds),
                    Arc::clone(&activity),
                );
                thread::Builder::new()
                    .name(format!("printcad-build-{n}"))
                    .spawn(move || build_loop(&rx, &tx, &limits, &shared, &slot))
                    .expect("failed to spawn a build thread");
                activity
            })
            .collect();
        // The build threads hold the only senders of limit jobs: the limit
        // thread ends when they do.
        drop(limit_tx);
        let limit_activity = Arc::new(Mutex::new(Activity::default()));
        {
            let (tx, shared, activity) = (
                resp_tx.clone(),
                Arc::clone(&builds),
                Arc::clone(&limit_activity),
            );
            thread::Builder::new()
                .name("printcad-limits".to_string())
                .spawn(move || limit_loop(&limit_rx, &tx, &shared, &activity, &*wake))
                .expect("failed to spawn the limit thread");
        }

        thread::Builder::new()
            .name("printcad-kernel-worker".to_string())
            .spawn(move || worker_loop(req_rx, resp_tx, worker_activity))
            .expect("failed to spawn kernel worker thread");

        Self {
            tx: req_tx,
            build_tx,
            rx: resp_rx,
            in_flight: 0,
            activity,
            build_activities,
            limit_activity,
            builds,
            next_serial: 0,
        }
    }

    /// Submit a STEP import job. Returns immediately; the result will arrive
    /// via [`Self::drain`] some time later.
    pub fn request_step_import(&mut self, path: PathBuf, detail: TessellationSettings) {
        if self
            .tx
            .send(KernelRequest::ImportStep { path, detail })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit a body's chain. One response arrives per request. With
    /// `preview`, a feature being edited, the result also carries what that
    /// feature does (its tool, and the body without it).
    #[expect(clippy::too_many_arguments)]
    pub fn request_build_solid(
        &mut self,
        body_id: Uuid,
        ops: Vec<SolidOp>,
        op_features: Vec<FeatureId>,
        detail: TessellationSettings,
        preview: Option<Uuid>,
        probes: Vec<core_document::PlanProbe>,
        projections: Vec<core_document::PlanProjection>,
    ) -> u64 {
        self.next_serial += 1;
        let serial = self.next_serial;
        if self
            .build_tx
            .send(BuildRequest {
                body_id,
                ops,
                op_features,
                detail,
                preview,
                probes,
                projections,
                serial,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
        serial
    }

    /// Submit a repair of an imported body's shape. One response arrives
    /// per request.
    pub fn request_repair(
        &mut self,
        body_id: Uuid,
        brep_blob: Arc<Vec<u8>>,
        face_colors: Vec<[f32; 3]>,
        detail: TessellationSettings,
    ) {
        if self
            .tx
            .send(KernelRequest::RepairShape {
                body_id,
                brep_blob,
                face_colors,
                detail,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit the refine of a converted body's solid. One response
    /// arrives per request.
    pub fn request_refine(
        &mut self,
        body_id: Uuid,
        brep_blob: Arc<Vec<u8>>,
        face_colors: Vec<[f32; 3]>,
        detail: TessellationSettings,
    ) {
        if self
            .tx
            .send(KernelRequest::RefineShape {
                body_id,
                brep_blob,
                face_colors,
                detail,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit the reading of a body's new shape from `path`, a temporary
    /// copy of `asset` the worker removes when done. One response arrives
    /// per request.
    pub fn request_read_solid(
        &mut self,
        body_id: Uuid,
        asset: Uuid,
        path: PathBuf,
        brep_writer: Option<&str>,
        detail: TessellationSettings,
    ) {
        if self
            .tx
            .send(KernelRequest::ReadSolid {
                body_id,
                asset,
                path,
                brep_writer: brep_writer.map(str::to_owned),
                detail,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit the conversion of a mesh body to a solid. One response
    /// arrives per request.
    pub fn request_mesh_solid(
        &mut self,
        body_id: Uuid,
        mesh: Arc<kernel_api::TriMesh>,
        detail: TessellationSettings,
    ) {
        if self
            .tx
            .send(KernelRequest::MeshToSolid {
                body_id,
                mesh,
                detail,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit the mirror of a source's snapshot for a mirrored copy. One
    /// response arrives per request.
    pub fn request_mirror(
        &mut self,
        body_id: Uuid,
        source_blob: Arc<Vec<u8>>,
        plane: core_document::MirrorPlane,
    ) {
        if self
            .tx
            .send(KernelRequest::MirrorShape {
                body_id,
                source_blob,
                plane,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit a least-distance measure between two selected parts; one
    /// response arrives, tagged with `token`.
    pub fn request_min_distance(&mut self, request: KernelRequest) {
        if matches!(request, KernelRequest::MinDistance { .. }) && self.tx.send(request).is_ok() {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Submit a measure of a body's snapshot. One response arrives per
    /// request, tagged with the geometry revision it measured.
    pub fn request_measure(&mut self, body_id: Uuid, revision: u64, brep_blob: Arc<Vec<u8>>) {
        if self
            .tx
            .send(KernelRequest::Measure {
                body_id,
                revision,
                brep_blob,
            })
            .is_ok()
        {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Pop every response that has arrived since the last call. The caller
    /// is responsible for any document/UI bookkeeping the responses imply.
    pub fn drain(&mut self) -> Vec<KernelResponse> {
        let mut out = Vec::new();
        while let Ok(resp) = self.rx.try_recv() {
            if !matches!(resp, KernelResponse::SizeLimitRead { .. }) {
                self.in_flight = self.in_flight.saturating_sub(1);
            }
            out.push(resp);
        }
        out
    }

    /// Number of requests the worker threads are processing or have queued.
    /// Drives the bottom-panel spinner.
    pub fn in_flight(&self) -> u32 {
        self.in_flight
    }

    /// The oldest active operation, with all its fields read from one slot.
    /// New imports and parallel builds do not displace an operation already
    /// shown. Queued requests have not started and have no activity yet.
    pub fn activity(&self) -> Option<Operation> {
        // Lock the bounded pool in one order so concurrent starts cannot hide
        // an older operation in a slot already visited by this snapshot.
        let mut activities = self.activities();
        let slots: [_; MAX_BUILD_THREADS + 2] =
            std::array::from_fn(|_| activities.next().map(|activity| lock(activity)));
        slots
            .iter()
            .flatten()
            .filter(|activity| activity.operation.is_some())
            .min_by_key(|activity| {
                activity
                    .operation
                    .as_ref()
                    .map(|operation| (operation.started, operation.token))
            })
            .and_then(|activity| activity.snapshot())
    }

    fn activities(&self) -> impl Iterator<Item = &Arc<Mutex<Activity>>> {
        std::iter::once(&self.activity)
            .chain(&self.build_activities)
            .chain(std::iter::once(&self.limit_activity))
    }

    /// Cancel exactly the operation identified by a previously read snapshot.
    /// A retired or already cancelled token returns false and affects no job.
    pub fn cancel_operation(&self, token: u64) -> bool {
        for activity in self.activities() {
            let activity = lock(activity);
            if let Some(operation) = activity.operation.as_ref()
                && operation.token == token
                && !operation.canceller.is_cancelled()
            {
                operation.canceller.cancel();
                return true;
            }
        }
        false
    }

    /// A newer plan replaced the body's build: the build is dropped. One
    /// still in the queue is answered as cancelled without running; one
    /// running stops at the kernel's next checkpoint, unless it has run
    /// past half of `usual` (the body's last build time), so that a stream
    /// of edits still shows a shape now and then. Whether it was dropped.
    pub fn drop_build(&self, serial: u64, usual: Option<Duration>) -> bool {
        let mut book = lock(&self.builds.book);
        match book.running.get(&serial) {
            Some((since, canceller)) => {
                if usual.is_some_and(|usual| since.elapsed() * 2 > usual) {
                    return false;
                }
                canceller.cancel();
                true
            }
            None => {
                book.superseded.insert(serial);
                true
            }
        }
    }
}

/// A watch whose sink files each announced stage into the shared slot.
///
/// printCAD's own labels arrive prefixed (`kernel_ogeom::CONTEXT_PREFIX`) and
/// become the context, which persists; everything else is one of the kernel's
/// own stages and refines it.
fn watch_for(activity: &Arc<Mutex<Activity>>) -> Watch {
    let sink_activity = Arc::clone(activity);
    Watch::with_stage_sink(move |stage: kernel_ogeom::Stage<'_>| {
        let mut activity = lock(&sink_activity);
        match (
            stage.name.strip_prefix(kernel_ogeom::CONTEXT_PREFIX),
            stage.progress,
        ) {
            // Our context label: a new phase begins, everything else resets.
            (Some(ours), None) => {
                ours.clone_into(activity.context.get_or_insert_default());
                activity.detail = None;
                activity.progress = None;
                activity.own_progress = None;
            }
            // Our counted stage: takes ownership of the display.
            (Some(_), Some(counts)) => {
                activity.own_progress = Some(counts);
            }
            // The kernel's stage: informative in a sequential phase, noise
            // while our counted loop is running (many threads, one slot).
            (None, counts) => {
                if activity.own_progress.is_none() {
                    activity.detail = Some(stage.name.to_owned());
                    activity.progress = counts;
                }
            }
        }
    })
}

/// How many built solids the worker keeps per body, and in all.
const KEPT_PER_BODY: usize = 8;
const KEPT: usize = 48;

/// Solids built lately, each with the body and what it was built from:
/// moving a body's tip back and forth through its history, or undoing and
/// redoing, finds each solid built already.
#[derive(Default)]
struct BuiltSolids {
    kept: std::collections::VecDeque<(Uuid, u64, SolidBuildResult)>,
}

impl BuiltSolids {
    /// What a build is made from, as one number: the ops, the features
    /// they build, the detail, the preview, the probes and the projections.
    fn key(
        ops: &[SolidOp],
        op_features: &[FeatureId],
        detail: &TessellationSettings,
        preview: &Option<std::ops::Range<usize>>,
        asked: &[kernel_api::ChainProbe],
        projections: &[kernel_api::ChainProjection],
    ) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_vec(&(ops, op_features, detail, preview, asked, projections))
            .ok()?
            .hash(&mut hasher);
        Some(hasher.finish())
    }

    fn get(&mut self, body: Uuid, key: u64) -> Option<SolidBuildResult> {
        let at = self
            .kept
            .iter()
            .position(|(b, k, _)| *b == body && *k == key)?;
        // The newest used last goes to the back, the last to be dropped.
        let entry = self.kept.remove(at)?;
        let result = entry.2.clone();
        self.kept.push_back(entry);
        Some(result)
    }

    /// Give the body's solids kept awaiting `reading` the limit it read.
    fn fill_limit(&mut self, body: Uuid, reading: u64, limit: &kernel_api::SizeLimit) {
        for (_, _, result) in self.kept.iter_mut().filter(|(b, ..)| *b == body) {
            if result
                .size_limit_to_come
                .is_some_and(|c| c.reading == reading)
            {
                result.size_limit = Some(limit.clone());
                result.size_limit_to_come = None;
            }
        }
    }

    fn keep(&mut self, body: Uuid, key: u64, result: &SolidBuildResult) {
        self.kept.retain(|(b, k, _)| !(*b == body && *k == key));
        self.kept.push_back((body, key, result.clone()));
        if self.kept.iter().filter(|(b, ..)| *b == body).count() > KEPT_PER_BODY
            && let Some(oldest) = self.kept.iter().position(|(b, ..)| *b == body)
        {
            self.kept.remove(oldest);
        }
        while self.kept.len() > KEPT {
            self.kept.pop_front();
        }
    }
}

/// How many bodies keep their chain's states between builds.
const CHAINS_KEPT: usize = 12;

/// What each body's builds keep between them (`kernel_ogeom::ChainCache`),
/// for the bodies built last.
#[derive(Default)]
struct Chains {
    /// Most recently built last.
    bodies: std::collections::VecDeque<(Uuid, kernel_ogeom::ChainCache)>,
}

impl Chains {
    /// The body's cache, taken out while its build runs; a fresh one when
    /// it has none.
    fn take(&mut self, body: Uuid) -> kernel_ogeom::ChainCache {
        match self.bodies.iter().position(|(b, _)| *b == body) {
            Some(at) => self.bodies.remove(at).map(|(_, c)| c).unwrap_or_default(),
            None => kernel_ogeom::ChainCache::default(),
        }
    }

    /// Put the body's cache back after its build; the body built longest
    /// ago gives its up when too many keep one.
    fn put(&mut self, body: Uuid, cache: kernel_ogeom::ChainCache) {
        self.bodies.push_back((body, cache));
        while self.bodies.len() > CHAINS_KEPT {
            self.bodies.pop_front();
        }
    }
}

/// A build thread: takes the next build from the queue, one at a time.
fn build_loop(
    rx: &Mutex<Receiver<BuildRequest>>,
    tx: &Sender<KernelResponse>,
    limits: &Sender<LimitJob>,
    shared: &BuildShared,
    activity: &Arc<Mutex<Activity>>,
) {
    let mut kernel = OgeomKernel::new();
    loop {
        let Ok(request) = lock(rx).recv() else {
            return;
        };
        let (response, reading) = serve_build(&mut kernel, shared, activity, request);
        if let Some(response) = response
            && tx.send(response).is_err()
        {
            return;
        }
        // Queued once its build has answered, so the preview goes first.
        if let Some(job) = reading
            && lock(&shared.limits)
                .pending
                .insert((job.body, job.reading.id()))
            && limits.send(job).is_err()
        {
            return;
        }
    }
}

/// The limit thread: reads the size limits builds left, one at a time,
/// skipping those a newer build of their body made stale.
fn limit_loop(
    rx: &Receiver<LimitJob>,
    tx: &Sender<KernelResponse>,
    shared: &BuildShared,
    activity: &Arc<Mutex<Activity>>,
    wake: &(dyn Fn() + Send + Sync),
) {
    while let Ok(job) = rx.recv() {
        let id = job.reading.id();
        let watch = watch_for(activity);
        {
            let mut book = lock(&shared.limits);
            if book.wanted.get(&job.body) != Some(&id) {
                book.pending.remove(&(job.body, id));
                continue;
            }
            book.running = Some((job.body, id, watch.canceller()));
            lock(activity).begin(&watch, None, Some(job.body), Some(job.feature));
        }
        let started = Instant::now();
        let canceller = watch.canceller();
        let limit = kernel_ogeom::watched(&watch, || {
            build_driver::read_limit(&job.reading, || canceller.is_cancelled())
        });
        let wanted = {
            let mut book = lock(&shared.limits);
            book.running = None;
            book.pending.remove(&(job.body, id));
            book.wanted.get(&job.body) == Some(&id)
        };
        let Some(limit) = limit else {
            *lock(activity) = Activity::default();
            tracing::debug!(target: "printcad.chain", "size limit reading stopped");
            continue;
        };
        lock(&shared.built).fill_limit(job.body, id, &limit);
        tracing::debug!(
            target: "printcad.chain",
            "size limit read after the build: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        if !wanted {
            *lock(activity) = Activity::default();
            continue;
        }
        let response = KernelResponse::SizeLimitRead {
            body_id: job.body,
            feature: job.feature,
            reading: id,
            limit,
            elapsed: started.elapsed(),
        };
        let Some(response) = lock(activity).finish(response) else {
            continue;
        };
        if tx.send(response).is_err() {
            return;
        }
        wake();
    }
}

/// One build on a build thread, watched as a worker request is, with the
/// size limit it left to read after it.
fn serve_build(
    kernel: &mut OgeomKernel,
    shared: &BuildShared,
    activity: &Arc<Mutex<Activity>>,
    request: BuildRequest,
) -> (Option<KernelResponse>, Option<LimitJob>) {
    let watch = watch_for(activity);
    lock(activity).begin(&watch, Some(request.serial), Some(request.body_id), None);
    let serial = request.serial;
    let (response, reading) =
        kernel_ogeom::watched(&watch, || build(kernel, shared, activity, &watch, request));
    {
        // Keep the build book locked until retirement so drop_build cannot
        // accept a cancellation after the terminal decision.
        let mut book = lock(&shared.book);
        let mut slot = lock(activity);
        let cancelled = slot
            .operation
            .as_ref()
            .is_some_and(|operation| operation.canceller.is_cancelled());
        let response = slot.finish(response);
        book.running.remove(&serial);
        (response, if cancelled { None } else { reading })
    }
}

/// Build one body's solid: from the solids kept when it was built alike
/// before, else through the body's chain states. A whole build says which
/// size limit reading the body awaits now, and gives the one it left.
fn build(
    kernel: &mut OgeomKernel,
    shared: &BuildShared,
    activity: &Arc<Mutex<Activity>>,
    watch: &Watch,
    request: BuildRequest,
) -> (KernelResponse, Option<LimitJob>) {
    let BuildRequest {
        body_id,
        ops,
        op_features,
        detail,
        preview,
        probes,
        projections,
        serial,
    } = request;
    let started = Instant::now();
    {
        let mut book = lock(&shared.book);
        if book.superseded.remove(&serial) {
            let skipped = KernelResponse::SolidFailed {
                body_id,
                failure: BuildFailure {
                    feature: None,
                    op_index: 0,
                    error: SUPERSEDED.to_string(),
                    edges: Default::default(),
                    unbuilt: Vec::new(),
                },
                nothing_built: false,
            };
            return (skipped, None);
        }
        book.running.insert(serial, (started, watch.canceller()));
    }
    let op_features = Arc::new(op_features);
    let chain = Chain {
        ops: &ops,
        op_features: &op_features,
        detail: &detail,
        range: preview.and_then(|feature| Chain::ops_of(&op_features, FeatureId(feature))),
        probes: &probes,
        projections: &projections,
    };
    let sink_activity = Arc::clone(activity);
    let features = Arc::clone(&op_features);
    let built = kernel_ogeom::progress::with_op_sink(
        move |index| {
            let mut activity = lock(&sink_activity);
            if let Some(operation) = activity.operation.as_mut() {
                operation.op_index = index;
                operation.feature = index.and_then(|index| features.get(index).copied());
            }
            activity.context = None;
            activity.detail = None;
            activity.progress = None;
            activity.own_progress = None;
        },
        || build_until_failure(chain, |chain| run_chain(kernel, shared, body_id, chain)),
    );
    let op_features = Arc::unwrap_or_clone(op_features);
    match built {
        Built::Whole((result, kept, reading)) => {
            let to_come = result.size_limit_to_come;
            lock(&shared.limits).settle(body_id, to_come.map(|c| c.reading));
            let job = reading.zip(to_come).and_then(|(reading, to_come)| {
                Some(LimitJob {
                    body: body_id,
                    feature: *op_features.get(to_come.op_index)?,
                    reading,
                })
            });
            let built = KernelResponse::SolidBuilt {
                body_id,
                result: Box::new(result),
                elapsed: started.elapsed(),
                probes,
                projections,
                op_features,
                kept,
                failed: None,
            };
            (built, job)
        }
        // The history before the failing feature is what the body is; a
        // reading the body awaits still holds for the feature refused.
        Built::Before {
            result: (result, kept, _),
            ops: start,
            probes,
            projections,
            failure,
        } => {
            let built = KernelResponse::SolidBuilt {
                body_id,
                result: Box::new(result),
                elapsed: started.elapsed(),
                probes,
                projections,
                op_features: op_features[..start].to_vec(),
                kept,
                failed: Some(failure),
            };
            (built, None)
        }
        Built::Failed {
            failure,
            nothing_built,
        } => {
            let failed = KernelResponse::SolidFailed {
                body_id,
                failure,
                nothing_built,
            };
            (failed, None)
        }
    }
}

/// One chain run, from the solids kept when it was built alike before,
/// else through the body's chain states; whether it was found kept, and
/// the size limit it left to read after it. A kept solid whose limit was
/// to come, and no longer is (its reading stopped), is built again.
fn run_chain(
    kernel: &mut OgeomKernel,
    shared: &BuildShared,
    body_id: Uuid,
    chain: Chain<'_>,
) -> Result<(SolidBuildResult, bool, Option<LimitReading>), kernel_api::ChainError> {
    let asked: Vec<kernel_api::ChainProbe> = chain.probes.iter().map(|p| p.probe).collect();
    let projections: Vec<kernel_api::ChainProjection> =
        chain.projections.iter().map(|p| p.projection).collect();
    let key = BuiltSolids::key(
        chain.ops,
        chain.op_features,
        chain.detail,
        &chain.range,
        &asked,
        &projections,
    );
    if let Some(result) = key.and_then(|key| lock(&shared.built).get(body_id, key))
        && result
            .size_limit_to_come
            .is_none_or(|c| lock(&shared.limits).awaits(body_id, c.reading))
    {
        return Ok((result, true, None));
    }
    let mut states = lock(&shared.chains).take(body_id);
    let outcome = build_driver::execute_limit_after(kernel, &chain, &mut states);
    lock(&shared.chains).put(body_id, states);
    if let (Ok((result, _)), Some(key)) = (&outcome, key) {
        lock(&shared.built).keep(body_id, key, result);
    }
    outcome.map(|(result, reading)| (result, false, reading))
}

fn worker_loop(
    rx: Receiver<KernelRequest>,
    tx: Sender<KernelResponse>,
    activity: Arc<Mutex<Activity>>,
) {
    let mut kernel = OgeomKernel::new();
    while let Ok(request) = rx.recv() {
        let response = serve_request(&mut kernel, &activity, request);
        if let Some(response) = response
            && tx.send(response).is_err()
        {
            return;
        }
    }
}

/// One request on the worker: watched, so the status bar shows its stages
/// and Cancel reaches it.
fn serve_request(
    kernel: &mut OgeomKernel,
    activity: &Arc<Mutex<Activity>>,
    request: KernelRequest,
) -> Option<KernelResponse> {
    {
        let watch = watch_for(activity);
        let body = match &request {
            KernelRequest::ImportStep { .. } => None,
            KernelRequest::MinDistance { body_id, .. }
            | KernelRequest::Measure { body_id, .. }
            | KernelRequest::MeshToSolid { body_id, .. }
            | KernelRequest::MirrorShape { body_id, .. }
            | KernelRequest::ReadSolid { body_id, .. }
            | KernelRequest::RepairShape { body_id, .. }
            | KernelRequest::RefineShape { body_id, .. } => Some(*body_id),
        };
        lock(activity).begin(&watch, None, body, None);

        let response = kernel_ogeom::watched(&watch, || match request {
            KernelRequest::ImportStep { path, detail } => {
                let started = Instant::now();
                let k0 = Instant::now();

                match kernel.import_step(&path, &detail) {
                    Ok(model) => {
                        let kernel_ms = k0.elapsed();
                        let r0 = Instant::now();
                        match app_platform::read(&path) {
                            Ok(raw_bytes) => {
                                let read_ms = r0.elapsed();
                                let worker_total = started.elapsed();
                                info!(
                                    path = %path.display(),
                                    kernel_import_ms = format!("{:.2}", kernel_ms.as_secs_f64() * 1000.0),
                                    read_asset_bytes_ms = format!("{:.2}", read_ms.as_secs_f64() * 1000.0),
                                    worker_total_ms = format!("{:.2}", worker_total.as_secs_f64() * 1000.0),
                                    "STEP BRep import worker timing (kernel thread)"
                                );
                                KernelResponse::StepImported {
                                    path,
                                    model,
                                    raw_bytes,
                                    detail,
                                    elapsed: worker_total,
                                }
                            }
                            Err(err) => KernelResponse::StepFailed {
                                path,
                                error: format!("read source bytes failed: {err}"),
                            },
                        }
                    }
                    Err(err) => KernelResponse::StepFailed {
                        path,
                        error: err.to_string(),
                    },
                }
            }
            KernelRequest::MeshToSolid {
                body_id,
                mesh,
                detail,
            } => {
                let started = Instant::now();
                match kernel.mesh_to_solid(&mesh, &detail) {
                    Ok(result) => KernelResponse::MeshSolidBuilt {
                        body_id,
                        result,
                        elapsed: started.elapsed(),
                    },
                    Err(err) => KernelResponse::MeshSolidFailed {
                        body_id,
                        error: err.to_string(),
                    },
                }
            }
            KernelRequest::MinDistance {
                body_id,
                token,
                first,
                second,
                second_in_first,
            } => {
                let result = kernel_ogeom::minimum_distance(
                    first.geometry(),
                    second.geometry(),
                    &second_in_first,
                )
                .map(|gap| (gap.distance_mm, gap.on_a, gap.on_b))
                .map_err(|e| e.to_string());
                KernelResponse::MinDistance {
                    body_id,
                    token,
                    result,
                }
            }
            KernelRequest::Measure {
                body_id,
                revision,
                brep_blob,
            } => KernelResponse::Measured {
                body_id,
                revision,
                result: kernel
                    .physical_properties(&brep_blob)
                    .map_err(|e| e.to_string()),
            },
            KernelRequest::MirrorShape {
                body_id,
                source_blob,
                plane,
            } => {
                use kernel_api::KernelQueries;
                let result = kernel_ogeom::QUERIES
                    .mirror(
                        &source_blob,
                        plane.point.map(f64::from),
                        plane.normal.map(f64::from),
                    )
                    .map_err(|e| e.to_string());
                KernelResponse::ShapeMirrored {
                    body_id,
                    from: source_blob,
                    result,
                }
            }
            KernelRequest::ReadSolid {
                body_id,
                asset,
                path,
                brep_writer,
                detail,
            } => {
                let started = Instant::now();
                let result = kernel
                    .read_solid(&path, brep_writer.as_deref(), &detail)
                    .map_err(|e| e.to_string());
                // The worker's own copy of the asset.
                let _ = std::fs::remove_file(&path);
                KernelResponse::SolidRead {
                    body_id,
                    asset,
                    result,
                    elapsed: started.elapsed(),
                }
            }
            KernelRequest::RepairShape {
                body_id,
                brep_blob,
                face_colors,
                detail,
            } => {
                let started = Instant::now();
                match kernel.repair_brep(&brep_blob, &face_colors, &detail) {
                    Ok(result) => KernelResponse::ShapeRepaired {
                        body_id,
                        result,
                        elapsed: started.elapsed(),
                    },
                    Err(err) => KernelResponse::RepairFailed {
                        body_id,
                        error: err.to_string(),
                    },
                }
            }
            KernelRequest::RefineShape {
                body_id,
                brep_blob,
                face_colors,
                detail,
            } => {
                let started = Instant::now();
                KernelResponse::ShapeRefined {
                    body_id,
                    result: kernel
                        .refine_brep(&brep_blob, &face_colors, &detail)
                        .map_err(|e| e.to_string()),
                    elapsed: started.elapsed(),
                }
            }
        });

        lock(activity).finish(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod measure;
    mod operation;

    #[test]
    fn a_solid_built_once_is_found_again_by_what_it_was_built_from() {
        let mut built = BuiltSolids::default();
        let body = Uuid::new_v4();
        let detail = TessellationSettings::default();
        let key = |ops: &[SolidOp]| BuiltSolids::key(ops, &[], &detail, &None, &[], &[]).unwrap();
        let refine = [SolidOp::Refine];
        let result = SolidBuildResult {
            brep_blob: b"solid".to_vec(),
            ..Default::default()
        };
        built.keep(body, key(&refine), &result);
        assert_eq!(built.get(body, key(&refine)).unwrap().brep_blob, b"solid");
        assert!(built.get(body, key(&[])).is_none(), "other ops, not built");
        assert!(
            built.get(Uuid::new_v4(), key(&refine)).is_none(),
            "another body"
        );
        // A body keeps its latest few.
        for n in 0..KEPT_PER_BODY as u64 + 2 {
            built.keep(body, 1000 + n, &result);
        }
        assert_eq!(built.kept.len(), KEPT_PER_BODY);
        assert!(built.get(body, key(&refine)).is_none(), "the oldest went");
    }

    fn activity(context: Option<&str>, detail: Option<&str>) -> Activity {
        Activity {
            context: context.map(str::to_owned),
            detail: detail.map(str::to_owned),
            progress: None,
            own_progress: None,
            ..Activity::default()
        }
    }

    /// Emits a stage the way the kernel does: no printCAD prefix.
    fn ogeom_stage_for_test(name: &str, done: u64, total: u64) {
        kernel_ogeom::progress::kernel_stage_at_for_tests(name, done, total);
    }

    #[test]
    fn a_counted_stage_fills_the_bar_and_a_new_context_clears_it() {
        let slot = Arc::new(Mutex::new(Activity::default()));
        let watch = watch_for(&slot);
        kernel_ogeom::watched(&watch, || {
            kernel_ogeom::progress::context("Preparing 3 bodies");
            kernel_ogeom::progress::stage_at("bodies", 2, 3);
        });
        {
            let seen = lock(&slot);
            assert_eq!(seen.context.as_deref(), Some("Preparing 3 bodies"));
            assert_eq!(seen.progress(), Some((2, 3)), "our counts drive the bar");
            assert_eq!(
                seen.status().as_deref(),
                Some("Preparing 3 bodies"),
                "our counted stage speaks alone, no kernel detail appended"
            );
        }
        // Kernel chatter from the parallel loop must not disturb the display.
        kernel_ogeom::watched(&watch, || {
            ogeom_stage_for_test("tessellate: faces", 7, 143);
        });
        {
            let seen = lock(&slot);
            assert_eq!(
                seen.progress(),
                Some((2, 3)),
                "kernel counts do not steal the bar"
            );
            assert_eq!(seen.status().as_deref(), Some("Preparing 3 bodies"));
        }
        kernel_ogeom::watched(&watch, || {
            kernel_ogeom::progress::context("Reading STEP");
        });
        let seen = lock(&slot);
        assert_eq!(seen.context.as_deref(), Some("Reading STEP"));
        assert_eq!(seen.progress(), None, "a new context starts unknown");
    }

    /// Our label and the kernel's stage share the line; either alone still
    /// reads, and an idle worker shows nothing.
    #[test]
    fn a_status_line_pairs_our_label_with_the_kernels_stage() {
        for (context, detail, want) in [
            (
                Some("Fillet 4/7"),
                Some("boolean: intersect"),
                Some("Fillet 4/7 · boolean: intersect"),
            ),
            (Some("Reading STEP"), None, Some("Reading STEP")),
            (None, Some("boolean: split"), Some("boolean: split")),
            (None, None, None),
        ] {
            assert_eq!(
                activity(context, detail).status().as_deref(),
                want,
                "{context:?} and {detail:?}"
            );
        }
    }

    #[test]
    fn a_fresh_context_clears_the_stale_stage() {
        let activity = Arc::new(Mutex::new(Activity::default()));
        let watch = watch_for(&activity);
        kernel_ogeom::watched(&watch, || {
            ogeom_stage("printcad: Pad 1/2");
            ogeom_stage("boolean: intersect");
            // Moving to the next feature must not leave the previous
            // feature's stage hanging beside it.
            ogeom_stage("printcad: Fillet 2/2");
        });
        assert_eq!(
            lock(&activity).status(),
            Some("Fillet 2/2".to_string()),
            "the new feature's line starts clean"
        );
    }

    #[test]
    fn an_idle_worker_offers_nothing_to_show_or_cancel() {
        let worker = KernelWorker::spawn();
        assert!(worker.activity().is_none());
        assert!(!worker.cancel_operation(u64::MAX));
    }

    /// Announce a stage the way the kernel does, to drive the sink under test.
    fn ogeom_stage(name: &str) {
        kernel_ogeom::stage_for_test(name);
    }

    /// A plate with many holes cut one by one: a build that takes a while.
    fn slow_chain() -> Vec<SolidOp> {
        use kernel_api::{BooleanOp, Placement, PrimitiveKind};
        let mut ops = vec![SolidOp::Primitive {
            kind: PrimitiveKind::Box {
                length: 200.0,
                width: 200.0,
                height: 5.0,
            },
            placement: Placement::default(),
            op: BooleanOp::NewSolid,
        }];
        for i in 0..40 {
            ops.push(SolidOp::Primitive {
                kind: PrimitiveKind::Cylinder {
                    radius: 2.0,
                    height: 10.0,
                    angle_deg: 360.0,
                },
                placement: Placement {
                    origin: [
                        5.0 + (i % 15) as f64 * 13.0,
                        5.0 + (i / 15) as f64 * 13.0,
                        -1.0,
                    ],
                    ..Placement::default()
                },
                op: BooleanOp::Cut,
            });
        }
        ops
    }

    /// Every answer the worker gives until `count` have come.
    fn answers(worker: &mut KernelWorker, count: usize) -> Vec<KernelResponse> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(120);
        while out.len() < count && Instant::now() < deadline {
            out.extend(worker.drain());
            std::thread::sleep(Duration::from_millis(5));
        }
        out
    }

    /// Asks for `ops` built as `body`, at the default detail.
    fn build(worker: &mut KernelWorker, body: Uuid, ops: Vec<SolidOp>, features: Vec<Uuid>) -> u64 {
        worker.request_build_solid(
            body,
            ops,
            features.into_iter().map(FeatureId).collect(),
            TessellationSettings::default(),
            None,
            Vec::new(),
            Vec::new(),
        )
    }

    fn cancelled(response: &KernelResponse) -> bool {
        matches!(response, KernelResponse::SolidFailed { failure, .. } if failure.cancelled())
    }

    /// A build dropped while it waits behind others is answered as
    /// cancelled without running; the ones running are not touched.
    #[test]
    fn a_dropped_build_waiting_in_the_queue_never_runs() {
        let mut worker = KernelWorker::spawn();
        let busy = worker.build_activities.len();
        let bodies: Vec<Uuid> = (0..busy).map(|_| Uuid::new_v4()).collect();
        for body in &bodies {
            build(&mut worker, *body, slow_chain(), Vec::new());
        }
        let last = Uuid::new_v4();
        let waiting = build(&mut worker, last, slow_chain(), Vec::new());
        assert!(worker.drop_build(waiting, None));
        let out = answers(&mut worker, busy + 1);
        let built = out
            .iter()
            .filter(|r| matches!(r, KernelResponse::SolidBuilt { body_id, .. } if bodies.contains(body_id)))
            .count();
        assert_eq!(built, busy, "the builds running land");
        assert!(
            out.iter().any(
                |r| matches!(r, KernelResponse::SolidFailed { body_id, failure, .. }
                if *body_id == last && failure.error == SUPERSEDED)
            ),
            "the dropped one is skipped"
        );
    }

    /// A box, a step that cannot build, and a second box: the body is the
    /// first box, the failure is on the second step, and the third is
    /// left out.
    #[test]
    fn a_failing_step_leaves_the_history_before_it() {
        use kernel_api::{BooleanOp, Placement, PrimitiveKind, SurfaceOp};
        let cube = |at: f64| SolidOp::Primitive {
            kind: PrimitiveKind::Box {
                length: 10.0,
                width: 10.0,
                height: 10.0,
            },
            placement: Placement {
                origin: [at, 0.0, 0.0],
                ..Placement::default()
            },
            op: if at == 0.0 {
                BooleanOp::NewSolid
            } else {
                BooleanOp::Fuse
            },
        };
        let broken = SolidOp::Surface(SurfaceOp::PlanarFill { curves: Vec::new() });
        let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let id = FeatureId;
        let mut worker = KernelWorker::spawn();
        build(
            &mut worker,
            Uuid::new_v4(),
            vec![cube(0.0), broken.clone(), cube(20.0)],
            vec![a, b, c],
        );
        let out = answers(&mut worker, 1);
        let KernelResponse::SolidBuilt {
            result,
            failed: Some(failed),
            ..
        } = &out[0]
        else {
            panic!("the history before the failure builds");
        };
        assert_eq!(failed.feature, Some(id(b)));
        assert_eq!(failed.unbuilt, vec![id(c)]);
        let span = result.mesh.bounds().map(|(lo, hi)| hi[0] - lo[0]);
        assert!(span.is_some_and(|x| (x - 10.0).abs() < 1e-3), "{span:?}");

        build(
            &mut worker,
            Uuid::new_v4(),
            vec![broken, cube(20.0)],
            vec![b, c],
        );
        let out = answers(&mut worker, 1);
        assert!(
            matches!(&out[0], KernelResponse::SolidFailed { nothing_built: true, failure, .. }
                if failure.unbuilt == vec![id(c)]),
            "a failing first step leaves nothing built"
        );
    }

    /// Two bodies build at the same time.
    #[test]
    fn two_bodies_build_at_once() {
        let mut worker = KernelWorker::spawn();
        let bodies = [Uuid::new_v4(), Uuid::new_v4()];
        for body in bodies {
            build(&mut worker, body, slow_chain(), Vec::new());
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut together = false;
        while !together && Instant::now() < deadline {
            together = lock(&worker.builds.book).running.len() == 2;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(together, "both ran at once");
        let operation = worker.activity().expect("a running build");
        let cancelled_body = operation.body.expect("build body");
        assert!(worker.cancel_operation(operation.token));
        let out = answers(&mut worker, 2);
        assert_eq!(out.len(), 2);
        assert!(out.iter().any(|response| {
            matches!(response, KernelResponse::SolidFailed { body_id, failure, .. }
                if *body_id == cancelled_body && failure.cancelled())
        }));
        assert!(
            out.iter().any(|response| {
                matches!(response, KernelResponse::SolidBuilt { body_id, .. }
                if *body_id != cancelled_body && bodies.contains(body_id))
            }),
            "cancelling one active build leaves its peer untouched"
        );
    }

    /// A build dropped while it runs stops; one past half its body's usual
    /// time is left to finish.
    #[test]
    fn a_dropped_build_running_stops_unless_nearly_done() {
        let mut worker = KernelWorker::spawn();
        let body = Uuid::new_v4();
        let running = |worker: &KernelWorker| !lock(&worker.builds.book).running.is_empty();
        let serial = build(&mut worker, body, slow_chain(), Vec::new());
        while !running(&worker) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(worker.drop_build(serial, None));
        assert!(cancelled(&answers(&mut worker, 1)[0]), "it stopped");

        // Another body, so nothing the stopped build kept shortens this one;
        // dropped once it has run past half its usual time by its own clock,
        // and long before a cold build of the chain could end.
        let usual = Duration::from_millis(10);
        let serial = build(&mut worker, Uuid::new_v4(), slow_chain(), Vec::new());
        let since = loop {
            if let Some((since, _)) = lock(&worker.builds.book).running.get(&serial) {
                break *since;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        while since.elapsed() * 2 <= usual + Duration::from_millis(1) {
            std::thread::sleep(Duration::from_micros(200));
        }
        assert!(
            !worker.drop_build(serial, Some(usual)),
            "past half of its usual time: it finishes"
        );
        let out = answers(&mut worker, 1);
        assert!(matches!(&out[0], KernelResponse::SolidBuilt { .. }));
    }

    /// A preview of a round answers with its solid and preview, the size
    /// limit to come; the limit arrives after it, uncounted by
    /// `in_flight`, under the reading the build named. A newer build with
    /// another solid before the round awaits another reading, and its
    /// limit is the one the body ends with.
    #[test]
    fn a_previewed_limit_arrives_after_its_build() {
        use kernel_api::{BooleanOp, EdgeSelection, Placement, PrimitiveKind};
        let block = |height: f64| SolidOp::Primitive {
            kind: PrimitiveKind::Box {
                length: 20.0,
                width: 20.0,
                height,
            },
            placement: Placement::default(),
            op: BooleanOp::NewSolid,
        };
        let round = SolidOp::Fillet {
            radius: 1.0,
            edges: EdgeSelection::Near(vec![[10.0, 0.0, 10.0]]),
            follow_tangent: false,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        };
        let [base, fillet] = [Uuid::new_v4(), Uuid::new_v4()];
        let mut worker = KernelWorker::spawn();
        let body = Uuid::new_v4();
        let preview = |worker: &mut KernelWorker, height: f64| {
            worker.request_build_solid(
                body,
                vec![block(height), round.clone()],
                vec![FeatureId(base), FeatureId(fillet)],
                TessellationSettings::default(),
                Some(fillet),
                Vec::new(),
                Vec::new(),
            );
            // A quick reading can land in the same drain as its build:
            // what came after the build is handed on to `read`.
            let mut out = answers(worker, 1);
            let Some(KernelResponse::SolidBuilt { result, .. }) = out.first() else {
                panic!("the preview builds");
            };
            assert!(result.preview.is_some() && result.size_limit.is_none());
            assert_eq!(worker.in_flight(), 0, "the build is answered");
            let reading = result
                .size_limit_to_come
                .expect("its limit to come")
                .reading;
            out.remove(0);
            (reading, out)
        };
        let read = |worker: &mut KernelWorker, (reading, early): (u64, Vec<KernelResponse>)| {
            let deadline = Instant::now() + Duration::from_secs(120);
            let mut arrived = early;
            while Instant::now() < deadline {
                for answer in arrived {
                    if let KernelResponse::SizeLimitRead {
                        reading: arrived,
                        feature,
                        limit,
                        ..
                    } = answer
                        && arrived == reading
                    {
                        assert_eq!(feature, FeatureId(fillet));
                        return limit;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
                arrived = worker.drain();
            }
            panic!("the limit never arrived");
        };
        let first = preview(&mut worker, 10.0);
        let first_reading = first.0;
        let limit = read(&mut worker, first);
        let largest = limit.largest.expect("the wall stops it");
        assert!(largest > 9.99 && largest <= 10.0, "{largest}");
        assert_eq!(worker.in_flight(), 0);

        let taller = preview(&mut worker, 12.0);
        assert_ne!(taller.0, first_reading);
        let largest = read(&mut worker, taller)
            .largest
            .expect("the wall stops it");
        assert!(largest > 11.99 && largest <= 12.0, "{largest}");
    }
}
