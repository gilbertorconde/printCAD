//! Runtime context and hooks for workbenches.
//!
//! This module provides the runtime API that workbenches use to interact with
//! the application shell: logging, document access, camera/picking info, and
//! overlay drawing.

use crate::{Document, FeatureId};

/// Log levels for workbench messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// A pending log entry from a workbench.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,
}

/// Runtime context passed to workbench hooks.
///
/// This is the primary interface workbenches use to interact with the host
/// application. It provides:
/// - Logging (routed to the in-app log panel)
/// - Read/write access to the active document
/// - Camera and viewport information (read-only)
/// - Picking/selection state
/// - Overlay drawing registration (for tool visualizations)
pub struct WorkbenchRuntimeContext<'a> {
    /// The active document (mutable access for edits).
    pub document: &'a mut Document,

    /// Pending log entries to be flushed by the host after the hook returns.
    pending_logs: Vec<LogEntry>,

    /// Current camera position in world space.
    pub camera_position: [f32; 3],

    /// Current camera target (orbit center) in world space.
    pub camera_target: [f32; 3],

    /// Viewport dimensions (x, y, width, height) in physical pixels.
    pub viewport: (u32, u32, u32, u32),

    /// Physical pixels per logical UI pixel, including the UI's zoom. Screen
    /// coordinates and overlays use physical pixels; constant-size tools can
    /// divide their input by this scale and multiply their drawing by it.
    pub pixels_per_point: f32,
    /// The active printer's minimum wall in mm, when a printer is configured.
    pub min_wall_mm: Option<f64>,

    /// View-projection matrix for transforming 3D world coordinates to clip space.
    /// Used for projecting 3D points to screen coordinates.
    pub view_proj: Option<[[f32; 4]; 4]>,

    /// World position under the cursor (if any geometry is hovered).
    pub hovered_world_pos: Option<[f32; 3]>,

    /// ID of the body currently under the cursor (if any).
    pub hovered_body_id: Option<uuid::Uuid>,

    /// The origin plane under the cursor, with nothing drawn in front of
    /// it, while the active bench shows them
    /// ([`crate::BenchTools::shows_origin_planes`]).
    pub hovered_base_plane: Option<crate::datum::BasePlane>,

    /// ID of the currently selected body (if any).
    pub selected_body_id: Option<uuid::Uuid>,

    /// Active document object (selected feature in tree - separate from editing mode).
    pub active_document_object: Option<FeatureId>,

    /// Host → workbench: the plane the active document object offers to
    /// sketch on, in the document's frame, as the bench that owns it says
    /// ([`crate::BenchFeatures::feature_plane`]).
    pub active_object_plane: Option<kernel_api::ProfilePlane>,

    /// Host → workbench: every feature of the tree's selection when there
    /// are several (Ctrl-clicked, or [`HostRequest::SelectFeatures`]), the
    /// active document object first; empty while one row or none is.
    pub selected_features: Vec<FeatureId>,

    /// Current cursor position in viewport-local coordinates (if inside viewport).
    pub cursor_viewport_pos: Option<(f32, f32)>,

    /// Host → workbench: the split view's pane beside the viewport while
    /// it shows, so what lies on its bodies is drawn there
    /// ([`Self::world_to_viewport_on`]).
    pub side_pane: Option<SidePaneView>,

    /// What the bench asked of the host during this hook, in the order it
    /// asked. The host takes them when the hook returns.
    requests: Vec<HostRequest>,
    /// What the user did through the UI in this hook, as the commands that
    /// do the same (see [`Self::record`]).
    recorded: Vec<crate::command::Recorded>,

    /// Host → workbench: a "start on this body" request another bench
    /// made ([`HostRequest::StartOn`]), carried by the host until the
    /// bench it was for TAKES it, typically to open its plane picker.
    pub attach_request: Option<SketchAttachRequest>,

    /// Host → workbench: whether Ctrl is held (multi-select modifier).
    pub ctrl_down: bool,
    /// Host → workbench: whether Shift is held (a drawing tool's angle
    /// steps).
    pub shift_down: bool,
    /// Host → workbench: whether Alt is held (the sketcher places a point
    /// raw, without snapping to a picture's edge).
    pub alt_down: bool,

    /// Host → workbench: the face under the last body selection, when the
    /// GPU pick landed on solid geometry (surface point + outward normal in
    /// world space). Lets "New Sketch" attach to the clicked face.
    pub selected_face: Option<FaceRef>,

    /// Host → workbench: every face picked (Ctrl adds to the pick), in the
    /// order picked, all on the selected body; the last is
    /// `selected_face`.
    pub selected_faces: Vec<FaceRef>,

    /// Host → workbench: the colors sketch overlays draw in.
    pub sketch_palette: crate::palette::SketchPalette,

    /// Host → workbench: the edges picked in the viewport, each as a point
    /// on it and its direction there, in world space (millimetres). A
    /// fillet or chamfer takes them by the point.
    pub selected_edges: Vec<EdgeRef>,

    /// Host → workbench: the parts of `active_document_object` picked in
    /// the view on their own (a sketch's regions and curves), in the order
    /// picked. Empty when the whole feature is selected.
    pub selected_parts: Vec<crate::FeaturePart>,

    /// Host → workbench: the kernel's answers to geometry questions asked
    /// while a hook runs, such as an edge projected onto a sketch plane.
    /// `None` where no kernel is at hand (tests, a context built for a
    /// panel only).
    pub kernel: Option<&'static dyn kernel_api::KernelQueries>,

    /// Host → workbench: the feature kinds every bench declares bought
    /// (`DocumentService::bought_kinds`), for the parts list.
    pub bought_kinds: Vec<crate::WorkbenchId>,

    /// Host → workbench: the tab's newest closed undo step, so a tool
    /// holding the step its gesture closed sees whether it is still the
    /// one undo would take back. `None` with no history, and where the
    /// host keeps no journal (headless runs).
    pub undo_entry: Option<crate::history::JournalEntryId>,

    /// Host → workbench: the face under the cursor, what a click there
    /// would pick, whatever is selected (world space).
    pub hovered_face: Option<FaceRef>,

    /// Host → workbench: the edge under the cursor, when one is within
    /// reach.
    pub hovered_edge: Option<EdgeRef>,

    /// Host → workbench: the vertex under the cursor, when one is within a
    /// few pixels: an end of the edge under it.
    pub hovered_vertex: Option<VertexRef>,

    /// Host → workbench: the part of a scan the user marked by hand, for
    /// the tools that work on part of it.
    pub marking: Option<MarkedSurface>,
}

/// The marked part of a scan body: one flag per vertex of its mesh, the
/// same vertices in its placed mesh and its own (`local_geometry`).
#[derive(Debug, Clone, PartialEq)]
pub struct MarkedSurface {
    pub body: crate::BodyId,
    /// The mesh revision the flags belong to.
    pub revision: u64,
    pub vertices: std::sync::Arc<Vec<bool>>,
}

/// A vertex of a solid body, in world space (millimetres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VertexRef {
    pub point: [f32; 3],
    pub body: uuid::Uuid,
}

/// A picked edge on a solid body: a point on the edge, the edge's
/// direction there and its length, all in world space (millimetres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeRef {
    pub point: [f32; 3],
    pub direction: [f32; 3],
    pub length_mm: f32,
    /// The body the edge belongs to.
    pub body: uuid::Uuid,
    /// The circle the edge runs round, when it is a circle or an arc of
    /// one: a hole's rim brings the hole's axis.
    pub circle: Option<EdgeCircle>,
    /// The names of the two faces the edge runs between, when the mesh
    /// records them: what a reference keeps so a rebuild finds the edge
    /// again (`kernel_api::naming`).
    pub faces: [kernel_api::TopoName; 2],
}

/// A circle an edge lies on, in the same frame as the edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeCircle {
    pub center: [f32; 3],
    pub normal: [f32; 3],
    pub radius: f32,
}

impl EdgeCircle {
    /// The circle an exact edge curve runs round, when it is a circle or
    /// an arc of one.
    pub fn of_curve(curve: &kernel_api::EdgeCurve) -> Option<EdgeCircle> {
        match curve.kind {
            kernel_api::EdgeKind::Circle {
                center,
                normal,
                radius,
            } => Some(EdgeCircle {
                center,
                normal,
                radius,
            }),
            _ => None,
        }
    }

    /// The circle through every one of `points`, when they lie on one (to
    /// a thousandth of its radius): an edge's outline, drawn with its
    /// vertices on the curve. A straight edge has none.
    pub fn fit(points: &[[f32; 3]]) -> Option<EdgeCircle> {
        use glam::DVec3;
        let points: Vec<DVec3> = points
            .iter()
            .map(|p| DVec3::from_array(p.map(f64::from)))
            .collect();
        let a = *points.first()?;
        // Three points far apart: the first, the one farthest from it, and
        // the one farthest from the line through those two.
        let b = *points
            .iter()
            .max_by(|p, q| p.distance_squared(a).total_cmp(&q.distance_squared(a)))?;
        let chord = (b - a).normalize_or_zero();
        let off = |p: &DVec3| (*p - a).reject_from_normalized(chord).length_squared();
        let c = *points.iter().max_by(|p, q| off(p).total_cmp(&off(q)))?;
        let (ab, ac) = (b - a, c - a);
        let n = ab.cross(ac);
        if n.length_squared() <= (1e-6 * ab.length_squared()).powi(2) {
            return None;
        }
        let center = a
            + (ac.length_squared() * n.cross(ab) + ab.length_squared() * ac.cross(n))
                / (2.0 * n.length_squared());
        let normal = n.normalize();
        let radius = center.distance(a);
        let tolerance = 1e-3 * radius + 1e-5;
        points
            .iter()
            .all(|p| {
                (p.distance(center) - radius).abs() <= tolerance
                    && (*p - center).dot(normal).abs() <= tolerance
            })
            .then(|| EdgeCircle {
                center: center.as_vec3().to_array(),
                normal: normal.as_vec3().to_array(),
                radius: radius as f32,
            })
    }
}

/// A picked face on a solid body: a point on the surface and its outward
/// normal, both in world space (millimetres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceRef {
    pub point: [f32; 3],
    pub normal: [f32; 3],
    /// The face's exact surface, in world space, when the mesh records
    /// it: a picked bore brings its axis, a flat face its plane.
    pub surface: Option<kernel_api::FaceSurface>,
    /// The face's name, when the mesh records it: what a reference keeps
    /// so a rebuild finds the face again (`kernel_api::naming`).
    pub name: kernel_api::TopoName,
}

impl EdgeRef {
    /// The same edge seen from a frame `placement` moves points into.
    pub fn moved(&self, placement: &crate::BodyPlacement) -> Self {
        Self {
            faces: self.faces,
            point: placement.point(self.point),
            direction: placement.direction(self.direction),
            length_mm: self.length_mm,
            body: self.body,
            circle: self.circle.map(|c| EdgeCircle {
                center: placement.point(c.center),
                normal: placement.direction(c.normal),
                radius: c.radius,
            }),
        }
    }
}

impl FaceRef {
    /// The pick on its face's exact plane, when the face is flat: the
    /// point carried square onto it, and the plane's normal facing as the
    /// pick's does. A clicked point lies on the drawn mesh, which can stand
    /// a hair off the face; a sketch placed on the face should stand on
    /// the face itself.
    pub fn on_its_plane(&self) -> Self {
        let Some(kernel_api::FaceSurface::Plane { origin, normal }) = self.surface else {
            return *self;
        };
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if length <= f32::EPSILON {
            return *self;
        }
        let mut n = normal.map(|v| v / length);
        if n[0] * self.normal[0] + n[1] * self.normal[1] + n[2] * self.normal[2] < 0.0 {
            n = n.map(|v| -v);
        }
        let off: f32 = (0..3).map(|i| (self.point[i] - origin[i]) * n[i]).sum();
        Self {
            point: std::array::from_fn(|i| self.point[i] - n[i] * off),
            normal: n,
            ..*self
        }
    }

    /// The same face seen from a frame `placement` moves points into.
    pub fn moved(&self, placement: &crate::BodyPlacement) -> Self {
        Self {
            name: self.name,
            point: placement.point(self.point),
            normal: placement.direction(self.normal),
            surface: self
                .surface
                .map(|s| s.moved(|p| placement.point(p), |d| placement.direction(d))),
        }
    }
}

/// Request to create a sketch attached to a body, optionally referenced on
/// one of its faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SketchAttachRequest {
    pub body: uuid::Uuid,
    pub face: Option<FaceRef>,
    /// Where `face` comes from, which decides whether a sketch placed on
    /// it follows it.
    pub face_origin: FaceOrigin,
    /// The generator the new sketch is made by, by its kind (`gear`,
    /// `sprocket`, `shaft`); a blank sketch when `None`.
    pub generator: Option<&'static str>,
}

/// Where a face offered for a new sketch comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FaceOrigin {
    /// Another body's solid, or nowhere a rebuild finds it again: a sketch
    /// placed on it stays where it is put.
    #[default]
    Elsewhere,
    /// The solid of the body the sketch is for: the sketch follows it.
    OwnSolid,
    /// The `index`th face the borrow `borrow` of that body lends: the
    /// sketch follows it as the borrow does.
    Lent {
        borrow: crate::FeatureId,
        index: usize,
    },
}

/// Request to orient camera to a specific plane.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraOrientRequest {
    pub plane_origin: [f32; 3],
    pub plane_normal: [f32; 3],
    pub plane_up: [f32; 3],
    /// The point on the plane to look at: a clicked face's point. `None`
    /// keeps what the view is on, carried square onto the plane.
    pub centre: Option<[f32; 3]>,
}

/// The host's answer to a bench's `CloseToolGesture` or `UndoToolGesture`,
/// handed to `BenchTools::tool_history`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolHistoryReply {
    /// The undo step the gesture closed: `None` when nothing closed (no
    /// edit since the last step, or a script holds the journal), which
    /// leaves the bench no step of its own to undo.
    Closed(Option<crate::history::JournalEntryId>),
    /// Whether `entry` was undone: refused when it is no longer the newest
    /// step, a script holds the journal, or, as for the Undo command, while
    /// kernel work or a document open is in flight.
    Undone {
        entry: crate::history::JournalEntryId,
        undone: bool,
    },
}

/// Something a bench asks the host to do once the hook returns. The host
/// applies a hook's requests in this order, whatever order they were made
/// in: tool, selection and journal first, then a bench switch, then the
/// camera, then the end of an edit session. A lifecycle hook (activate,
/// deactivate) cannot switch benches: its switch and start requests are
/// dropped, since it is running inside a switch already.
#[derive(Debug, Clone, PartialEq)]
pub enum HostRequest {
    /// Make this tool the active one (a right click on empty space drops
    /// the sketcher back to Select).
    ActivateTool(String),
    /// Make `body` the tree selection and the active body.
    SelectBody(crate::BodyId),
    /// Select these features in the tree together, as Ctrl-clicks would:
    /// the first is the active document object, as a click on its row
    /// makes it, and every row draws selected. An empty list selects the
    /// document.
    SelectFeatures(Vec<FeatureId>),
    /// Label the undo entry this frame closes.
    JournalLabel(String),
    /// Close the undo step now, as the host closes any (formulas settled,
    /// `values_moved` heard), and tell `bench` which step it was
    /// (`ToolHistoryReply::Closed`): a tool's gesture made one step
    /// before the pointer is let go.
    CloseToolGesture { bench: crate::WorkbenchId },
    /// Keep what the open task has done so far as one undo step named
    /// `label`, the task going on: its Cancel then takes back only what
    /// follows. A task whose edits were recorded mid-way (a joint made,
    /// then turned by a recorded command) starts again from there.
    KeepTaskEdits(String),
    /// Undo `entry` only while it is the newest step, as the Undo command
    /// would, and tell `bench` whether it did (`ToolHistoryReply::Undone`):
    /// a tool taking back the step its own gesture closed.
    UndoToolGesture {
        bench: crate::WorkbenchId,
        entry: crate::history::JournalEntryId,
    },
    /// Run a registered command as a script's call would, in the same
    /// gesture, and record it: how a bench builds with another bench's
    /// features without naming its types. A failure is logged.
    RunCommand {
        id: String,
        args: crate::command::CommandArgs,
    },
    /// Switch to `workbench` and hand it `attach` on its next hook, as its
    /// `attach_request`.
    StartOn {
        workbench: crate::WorkbenchId,
        attach: SketchAttachRequest,
    },
    /// Switch the active workbench (Design's "Edit sketch" jumps to
    /// the sketcher, which picks the active object up as its session).
    SwitchWorkbench(crate::WorkbenchId),
    /// Frame the supplied world-space bounds without changing selection.
    FrameBounds { min: [f32; 3], max: [f32; 3] },
    /// Look square onto this plane.
    OrientCamera(CameraOrientRequest),
    /// End the active bench's edit session; the host also returns to the
    /// bench the session was started from.
    FinishEditing,
    /// Ask where to save `contents` (a file the bench made: a parts list)
    /// and write it there. `name` is the suggested file name, `kind` the
    /// dialog's filter label and `extension` its extension.
    SaveFile {
        name: String,
        kind: String,
        extension: String,
        contents: Vec<u8>,
    },
    /// Ask for a folder and write each file (a plain name and its bytes)
    /// into it.
    SaveFiles(Vec<(String, Vec<u8>)>),
    /// Ask for a file to read, or several with `multiple`, of the kinds
    /// offered (a label and its extensions), and hand what was picked to
    /// `bench` (`Workbench::files_opened`) under `id`: nothing when the
    /// dialog was cancelled.
    OpenFile {
        bench: crate::WorkbenchId,
        id: String,
        kinds: Vec<(String, Vec<String>)>,
        multiple: bool,
    },
    /// Ask where to save an animation and write it there: the scene drawn
    /// as the camera sees it, once per frame with the bodies at that
    /// frame's placements (bodies left out stay where they are),
    /// `frame_ms` apart.
    RecordAnimation {
        name: String,
        frames: Vec<Vec<(crate::BodyId, crate::BodyPlacement)>>,
        frame_ms: u32,
    },
    /// Put this text on the system clipboard.
    CopyText(String),
    /// Open a menu of `items` at the pointer, for something the bench
    /// itself draws (a right click on a node of its own). The pick comes
    /// back to `bench`'s `on_command` with [`MenuScope::Popup`] and `tag`;
    /// Escape or a click elsewhere puts the menu away and says nothing.
    ///
    /// [`MenuScope::Popup`]: crate::MenuScope::Popup
    OpenMenu {
        bench: crate::WorkbenchId,
        tag: String,
        items: Vec<crate::MenuItem>,
    },
}

impl HostRequest {
    /// The position in the host's application order.
    pub fn rank(&self) -> u8 {
        match self {
            HostRequest::ActivateTool(_) => 0,
            HostRequest::RunCommand { .. }
            | HostRequest::SelectBody(_)
            | HostRequest::SelectFeatures(_)
            | HostRequest::JournalLabel(_)
            | HostRequest::KeepTaskEdits(_)
            | HostRequest::CloseToolGesture { .. }
            | HostRequest::UndoToolGesture { .. } => 1,
            HostRequest::StartOn { .. } | HostRequest::SwitchWorkbench(_) => 2,
            HostRequest::OrientCamera(_) | HostRequest::FrameBounds { .. } => 3,
            HostRequest::FinishEditing => 4,
            HostRequest::SaveFile { .. }
            | HostRequest::SaveFiles(_)
            | HostRequest::OpenFile { .. }
            | HostRequest::RecordAnimation { .. }
            | HostRequest::CopyText(_)
            | HostRequest::OpenMenu { .. } => 5,
        }
    }
}

/// Everything a hook may have left for the host, taken from the context
/// before its borrow ends.
#[derive(Debug, Clone, PartialEq)]
pub struct HookOutcome {
    /// The active document object as the hook left it.
    pub active_document_object: Option<FeatureId>,
    /// The attach inbox as the hook left it: `None` once the bench it was
    /// for took it.
    pub attach_request: Option<SketchAttachRequest>,
    /// The hook's requests, in the host's application order.
    pub requests: Vec<HostRequest>,
    /// What the hook recorded, in order.
    pub recorded: Vec<crate::command::Recorded>,
}

impl HookOutcome {
    pub fn take(ctx: &mut WorkbenchRuntimeContext<'_>) -> Self {
        let mut requests = ctx.take_requests();
        requests.sort_by_key(HostRequest::rank);
        Self {
            active_document_object: ctx.active_document_object,
            attach_request: ctx.attach_request,
            requests,
            recorded: std::mem::take(&mut ctx.recorded),
        }
    }
}

impl<'a> WorkbenchRuntimeContext<'a> {
    pub fn new(
        document: &'a mut Document,
        camera_position: [f32; 3],
        camera_target: [f32; 3],
        viewport: (u32, u32, u32, u32),
    ) -> Self {
        Self {
            document,
            pending_logs: Vec::new(),
            camera_position,
            camera_target,
            viewport,
            pixels_per_point: 1.0,
            min_wall_mm: None,
            hovered_world_pos: None,
            hovered_body_id: None,
            hovered_base_plane: None,
            selected_body_id: None,
            cursor_viewport_pos: None,
            side_pane: None,
            active_document_object: None,
            active_object_plane: None,
            selected_features: Vec::new(),
            view_proj: None,
            requests: Vec::new(),
            recorded: Vec::new(),
            attach_request: None,
            selected_face: None,
            selected_faces: Vec::new(),
            selected_edges: Vec::new(),
            selected_parts: Vec::new(),
            kernel: None,
            ctrl_down: false,
            shift_down: false,
            alt_down: false,
            sketch_palette: crate::palette::SketchPalette::default(),
            bought_kinds: Vec::new(),
            undo_entry: None,
            hovered_face: None,
            hovered_edge: None,
            hovered_vertex: None,
            marking: None,
        }
    }

    /// The picked face in `body`'s own frame, where its features keep their
    /// references.
    pub fn selected_face_in(&self, body: crate::BodyId) -> Option<FaceRef> {
        let into_body = self.document.body_placement(body).inverse();
        self.selected_face.map(|face| face.moved(&into_body))
    }

    /// Every picked face, in the order picked: `selected_faces`, or the one
    /// `selected_face` names where only it is set (a command standing in
    /// for a pick).
    pub fn picked_faces(&self) -> Vec<FaceRef> {
        if self.selected_faces.is_empty() {
            self.selected_face.into_iter().collect()
        } else {
            self.selected_faces.clone()
        }
    }

    /// The marking, while the marked scan still has the mesh its flags
    /// number (the revision it was handed with, as many vertices): read
    /// against a mesh an edit, an undo or another client replaced, its
    /// flags would name other points.
    pub fn current_marking(&self) -> Option<&MarkedSurface> {
        let marking = self.marking.as_ref()?;
        let geometry = self.document.derived().imported_geometry(marking.body)?;
        (geometry.revision == marking.revision
            && geometry.mesh.positions.len() == marking.vertices.len())
        .then_some(marking)
    }

    /// Every picked face in `body`'s own frame, in the order picked.
    pub fn selected_faces_in(&self, body: crate::BodyId) -> Vec<FaceRef> {
        let into_body = self.document.body_placement(body).inverse();
        self.picked_faces()
            .iter()
            .map(|face| face.moved(&into_body))
            .collect()
    }

    /// The picked edges in `body`'s own frame.
    pub fn selected_edges_in(&self, body: crate::BodyId) -> Vec<EdgeRef> {
        let into_body = self.document.body_placement(body).inverse();
        self.selected_edges
            .iter()
            .map(|edge| edge.moved(&into_body))
            .collect()
    }

    /// Log an info message to the application log panel.
    pub fn log_info(&mut self, message: impl Into<String>) {
        self.pending_logs.push(LogEntry {
            level: LogLevel::Info,
            message: message.into(),
        });
    }

    /// Log a warning message to the application log panel.
    pub fn log_warn(&mut self, message: impl Into<String>) {
        self.pending_logs.push(LogEntry {
            level: LogLevel::Warn,
            message: message.into(),
        });
    }

    /// Log an error message to the application log panel.
    pub fn log_error(&mut self, message: impl Into<String>) {
        self.pending_logs.push(LogEntry {
            level: LogLevel::Error,
            message: message.into(),
        });
    }

    /// Drain pending log entries (called by host after hook returns).
    pub fn drain_logs(&mut self) -> Vec<LogEntry> {
        std::mem::take(&mut self.pending_logs)
    }

    /// Ask the host for something once this hook returns.
    pub fn request(&mut self, request: HostRequest) {
        self.requests.push(request);
    }

    /// Say that the user just did, through the UI, what command `id` with
    /// `args` does, and that it answered `result`. A bench calls this where
    /// a click, a key or a panel ends in the same code the command runs, so
    /// a recording of the session replays it as a script. Commands run by a
    /// script never record.
    pub fn record(
        &mut self,
        id: impl Into<String>,
        args: crate::CommandArgs,
        result: serde_json::Value,
    ) {
        self.recorded.push(crate::command::Recorded {
            id: id.into(),
            args,
            result,
        });
    }

    /// The requests made so far, in the order they were made (the host
    /// takes them through [`HookOutcome::take`]).
    pub fn take_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.requests)
    }

    /// Convert a world position to viewport-local pixel coordinates (the
    /// same space as [`Self::cursor_viewport_pos`], i.e. without the
    /// viewport's screen offset).
    ///
    /// NDC is Y-down: the host camera bakes the Vulkan Y flip into
    /// `view_proj`, so no flip is applied here (this mirrors the app shell's
    /// `CameraController::world_to_screen`).
    ///
    /// Returns `None` when no `view_proj` was provided, the viewport is
    /// degenerate, or the point is behind the camera.
    pub fn world_to_viewport(&self, world_pos: [f32; 3]) -> Option<(f32, f32)> {
        world_to_viewport(self.view_proj?, self.viewport, world_pos)
    }

    /// [`Self::world_to_viewport`] for a point on `body`: in the split
    /// view's side pane when the body is drawn there, still in the
    /// viewport's coordinates (the pane lies `offset` away), else in the
    /// viewport.
    pub fn world_to_viewport_on(
        &self,
        body: Option<uuid::Uuid>,
        world_pos: [f32; 3],
    ) -> Option<(f32, f32)> {
        match (&self.side_pane, body) {
            (Some(side), Some(body)) if side.bodies.contains(&body) => {
                let (x, y) = world_to_viewport(side.view_proj, self.viewport, world_pos)?;
                Some((x + side.offset.0, y + side.offset.1))
            }
            _ => self.world_to_viewport(world_pos),
        }
    }

    /// Convert viewport-local pixel coordinates to a world-space ray.
    /// Returns `(origin, direction)` with `direction` normalized, or `None`
    /// when no `view_proj` was provided or the unprojection is degenerate.
    ///
    /// Depth follows the Vulkan convention (near plane at NDC z = 0, far at
    /// z = 1); the ray origin sits on the near plane.
    pub fn viewport_to_ray(&self, viewport_pos: (f32, f32)) -> Option<([f32; 3], [f32; 3])> {
        viewport_to_ray(self.view_proj?, self.viewport, viewport_pos)
    }

    /// Convert viewport-local pixel coordinates to the intersection of the
    /// cursor ray with a plane. Returns `None` when the ray is (nearly)
    /// parallel to the plane or the intersection lies behind the near plane.
    pub fn viewport_to_plane(
        &self,
        viewport_pos: (f32, f32),
        plane_origin: [f32; 3],
        plane_normal: [f32; 3],
    ) -> Option<[f32; 3]> {
        viewport_to_plane(
            self.view_proj?,
            self.viewport,
            viewport_pos,
            plane_origin,
            plane_normal,
        )
    }
}

/// The split view's pane beside the viewport, as a bench draws on it: the
/// bodies drawn there, its camera and where it lies from the viewport's
/// corner in physical pixels. It is the viewport's size.
#[derive(Debug, Clone, PartialEq)]
pub struct SidePaneView {
    pub bodies: Vec<uuid::Uuid>,
    pub view_proj: [[f32; 4]; 4],
    pub offset: (f32, f32),
}

/// Free-function variants of the context's transform helpers, for hosts
/// that need the math outside a workbench hook (all take viewport-local
/// pixel coordinates; NDC is Y-down with the Vulkan flip baked into
/// `view_proj`).
pub fn world_to_viewport(
    view_proj: [[f32; 4]; 4],
    viewport: (u32, u32, u32, u32),
    world_pos: [f32; 3],
) -> Option<(f32, f32)> {
    let view_proj = glam::Mat4::from_cols_array_2d(&view_proj);
    let (_, _, w, h) = viewport;
    if w == 0 || h == 0 {
        return None;
    }
    let clip = view_proj * glam::Vec3::from_array(world_pos).extend(1.0);
    if clip.w <= 0.0 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    Some((
        (ndc.x + 1.0) * 0.5 * w as f32,
        (ndc.y + 1.0) * 0.5 * h as f32,
    ))
}

/// See [`WorkbenchRuntimeContext::viewport_to_ray`].
pub fn viewport_to_ray(
    view_proj: [[f32; 4]; 4],
    viewport: (u32, u32, u32, u32),
    viewport_pos: (f32, f32),
) -> Option<([f32; 3], [f32; 3])> {
    let view_proj = glam::Mat4::from_cols_array_2d(&view_proj);
    let (_, _, w, h) = viewport;
    if w == 0 || h == 0 {
        return None;
    }
    let ndc_x = (viewport_pos.0 / w as f32) * 2.0 - 1.0;
    let ndc_y = (viewport_pos.1 / h as f32) * 2.0 - 1.0;
    let inv = view_proj.inverse();
    let near_clip = inv * glam::Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
    let far_clip = inv * glam::Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
    if near_clip.w.abs() < 1e-12 || far_clip.w.abs() < 1e-12 {
        return None;
    }
    let near_world = near_clip.truncate() / near_clip.w;
    let far_world = far_clip.truncate() / far_clip.w;
    let dir = far_world - near_world;
    if dir.length_squared() < 1e-24 {
        return None;
    }
    Some((near_world.to_array(), dir.normalize().to_array()))
}

/// See [`WorkbenchRuntimeContext::viewport_to_plane`].
pub fn viewport_to_plane(
    view_proj: [[f32; 4]; 4],
    viewport: (u32, u32, u32, u32),
    viewport_pos: (f32, f32),
    plane_origin: [f32; 3],
    plane_normal: [f32; 3],
) -> Option<[f32; 3]> {
    let (origin, dir) = viewport_to_ray(view_proj, viewport, viewport_pos)?;
    ray_plane(origin, dir, plane_origin, plane_normal)
}

/// The cosine between a ray and a plane's normal below which the ray counts
/// as running along the plane and misses it.
pub const RAY_PLANE_PARALLEL: f32 = 1e-6;

/// Where the ray from `origin` along unit `dir` meets the plane, or `None`
/// when it runs along it (see [`RAY_PLANE_PARALLEL`]) or the plane lies
/// behind the origin.
pub fn ray_plane(
    origin: [f32; 3],
    dir: [f32; 3],
    plane_origin: [f32; 3],
    plane_normal: [f32; 3],
) -> Option<[f32; 3]> {
    let origin = glam::Vec3::from_array(origin);
    let dir = glam::Vec3::from_array(dir);
    let normal = glam::Vec3::from_array(plane_normal).normalize();
    let denom = dir.dot(normal);
    if denom.abs() < RAY_PLANE_PARALLEL {
        return None;
    }
    let t = (glam::Vec3::from_array(plane_origin) - origin).dot(normal) / denom;
    if t < 0.0 {
        return None;
    }
    Some((origin + dir * t).to_array())
}

#[cfg(test)]
mod transform_tests {
    use super::*;
    use glam::{Mat4, Vec3};

    #[test]
    fn a_circle_is_found_through_an_outline_and_a_line_has_none() {
        let points: Vec<[f32; 3]> = (0..24)
            .map(|i| {
                let t = i as f32 * std::f32::consts::TAU / 24.0;
                [5.0 + 3.0 * t.cos(), -2.0, 1.0 + 3.0 * t.sin()]
            })
            .collect();
        let c = EdgeCircle::fit(&points).expect("a circle");
        assert!((c.radius - 3.0).abs() < 1e-4);
        assert!(Vec3::from_array(c.center).distance(Vec3::new(5.0, -2.0, 1.0)) < 1e-4);
        assert!((c.normal[1].abs() - 1.0).abs() < 1e-5);
        // An arc of it too.
        assert!(EdgeCircle::fit(&points[..5]).is_some());
        let line: Vec<[f32; 3]> = (0..5).map(|i| [i as f32, 0.0, 0.0]).collect();
        assert!(EdgeCircle::fit(&line).is_none());
        let mut bent = points.clone();
        bent[7][1] += 0.5;
        assert!(EdgeCircle::fit(&bent).is_none(), "off the plane");
    }

    /// Build a Vulkan-convention view-projection like the app camera does:
    /// perspective (0..1 depth) with the Y flip baked in, looking at the
    /// origin from +Z.
    fn test_ctx_matrix() -> [[f32; 4]; 4] {
        let proj =
            glam::camera::rh::proj::directx::perspective(60f32.to_radians(), 4.0 / 3.0, 0.1, 100.0);
        let flip_y = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let view =
            glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        (flip_y * proj * view).to_cols_array_2d()
    }

    fn ctx_with_matrix(document: &mut Document) -> WorkbenchRuntimeContext<'_> {
        let mut ctx = WorkbenchRuntimeContext::new(
            document,
            [0.0, 0.0, 10.0],
            [0.0, 0.0, 0.0],
            (0, 0, 800, 600),
        );
        ctx.view_proj = Some(test_ctx_matrix());
        ctx
    }

    /// The camera's target lands in the viewport's centre, world +Y above
    /// it (Y-down pixels, the flip baked into the matrix), and a point
    /// behind the camera nowhere.
    #[test]
    fn world_to_viewport_centres_the_target_with_y_up_the_screen() {
        let mut doc = Document::new("t");
        let ctx = ctx_with_matrix(&mut doc);
        let (x, y) = ctx.world_to_viewport([0.0, 0.0, 0.0]).unwrap();
        assert!((x - 400.0).abs() < 0.5, "x = {x}");
        assert!((y - 300.0).abs() < 0.5, "y = {y}");
        let (_, y_up) = ctx.world_to_viewport([0.0, 2.0, 0.0]).unwrap();
        assert!(y_up < y, "y_up = {y_up}, y_center = {y}");
        assert!(ctx.world_to_viewport([0.0, 0.0, 20.0]).is_none());
    }

    #[test]
    fn no_view_proj_returns_none() {
        let mut doc = Document::new("t");
        let ctx = WorkbenchRuntimeContext::new(
            &mut doc,
            [0.0, 0.0, 10.0],
            [0.0, 0.0, 0.0],
            (0, 0, 800, 600),
        );
        assert!(ctx.world_to_viewport([0.0, 0.0, 0.0]).is_none());
        assert!(ctx.viewport_to_ray((400.0, 300.0)).is_none());
    }

    #[test]
    fn center_ray_passes_through_target() {
        let mut doc = Document::new("t");
        let ctx = ctx_with_matrix(&mut doc);
        let (origin, dir) = ctx.viewport_to_ray((400.0, 300.0)).unwrap();
        let origin = Vec3::from_array(origin);
        let dir = Vec3::from_array(dir);
        // Ray from the camera through the viewport center should pass
        // (very close to) the world origin.
        let t = (Vec3::ZERO - origin).dot(dir);
        let closest = origin + dir * t;
        assert!(closest.length() < 1e-3, "closest = {closest}");
        // And it points away from the camera (-Z).
        assert!(dir.z < 0.0);
    }

    #[test]
    fn plane_hit_roundtrips_through_projection_and_a_parallel_plane_has_none() {
        let mut doc = Document::new("t");
        let ctx = ctx_with_matrix(&mut doc);
        // Pick an arbitrary viewport point, intersect the Z=0 plane, and
        // project the hit back: it must land on the original pixel.
        let px = (513.0, 222.0);
        let hit = ctx
            .viewport_to_plane(px, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0])
            .unwrap();
        assert!(hit[2].abs() < 1e-4);
        let (x, y) = ctx.world_to_viewport(hit).unwrap();
        assert!((x - px.0).abs() < 0.05, "x = {x}");
        assert!((y - px.1).abs() < 0.05, "y = {y}");

        // The center ray travels along -Z; a plane containing that axis
        // (normal +Y at the ray height) is parallel to it.
        assert!(
            ctx.viewport_to_plane((400.0, 300.0), [0.0, 5.0, 0.0], [0.0, 1.0, 0.0])
                .is_none()
        );
    }
}

/// Input event passed to workbench on_input hook.
#[derive(Debug, Clone)]
pub enum WorkbenchInputEvent {
    MousePress {
        button: MouseButton,
        viewport_pos: (f32, f32),
    },
    MouseRelease {
        button: MouseButton,
        viewport_pos: (f32, f32),
    },
    MouseMove {
        viewport_pos: (f32, f32),
    },
    KeyPress {
        key: KeyCode,
    },
    KeyRelease {
        key: KeyCode,
    },
    /// A tool was activated from the toolbar, a menu or the palette. Action
    /// tools run on this, in the frame the click happened.
    ToolActivated,
    /// A keyboard action the workbench registered
    /// (`WorkbenchContext::register_action`) was triggered by its shortcut.
    Action {
        id: String,
    },
    /// Text for a value the workbench is taking (`takes_numeric_input`):
    /// the characters a key typed, right after its `KeyPress`, or what a
    /// paste put in. A key that runs a shortcut types nothing, unless the
    /// workbench is in the middle of a value (`takes_text_input`).
    Text {
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Other(u16),
}

/// The keys a workbench tells apart; any other key arrives as `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Escape,
    Enter,
    Space,
    Delete,
    Backspace,
    Tab,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    // Punctuation used by numeric entry
    Period,
    Comma,
    Minus,
    Key0,
    Key1,
    Key2,
    Key3,
    Key4,
    Key5,
    Key6,
    Key7,
    Key8,
    Key9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Equals,
    Slash,
    // Modifiers as keys; whether one is held is the context's `ctrl_down`,
    // `shift_down` and `alt_down`.
    Shift,
    Control,
    Alt,
    Unknown,
}

/// Result of a workbench input handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputResult {
    /// If true, the event was consumed and should not propagate further.
    pub consumed: bool,
    /// If true, the viewport should be redrawn.
    pub redraw: bool,
}

impl InputResult {
    pub fn consumed() -> Self {
        Self {
            consumed: true,
            redraw: true,
        }
    }

    pub fn ignored() -> Self {
        Self::default()
    }

    pub fn redraw_only() -> Self {
        Self {
            consumed: false,
            redraw: true,
        }
    }
}
