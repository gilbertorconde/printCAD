//! `WasmWorkbench`: a package seen through the `Workbench` trait, so the
//! rest of the app cannot tell it from a built-in bench.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard};

use bench_api::{Frame, Widget};
use core_document::rebuild::{BuildError, BuildPlan, PlanProbe, RebuildJob};
use core_document::{
    ActionDescriptor, BenchBuild, BenchCommands, BenchFeatures, BenchOutput, BenchPanels,
    BenchParameters, BenchTools, BodyId, Chord, CommandArgs, CommandError, CommandResult,
    CommandSpec, Document, FeatureId, FeatureInfo, FeatureNode, InputResult, MarkKind, MenuItem,
    MenuScope, OverlayMesh, Parameter, PropertyHints, ScreenSpaceLabel, ScreenSpaceMark,
    ScreenSpaceOverlay, StatusItems, TaskInfo, ToolBehavior, ToolDescriptor, ToolHint, ViewportHud,
    Workbench, WorkbenchContext, WorkbenchDescriptor, WorkbenchInputEvent, WorkbenchRuntimeContext,
};
use serde::de::DeserializeOwned;

use crate::convert::{self, intern};
use crate::exports::{Aftermath, Answer, Budget, Exports};
use crate::guest::Guest;
use crate::host::{Access, PackageInfo};
use crate::jobs::Session;
use crate::package::Package;

/// A loaded workbench package.
pub struct WasmWorkbench {
    descriptor: WorkbenchDescriptor,
    registration: bench_api::Registration,
    package: Arc<PackageInfo>,
    /// The package's icons, by the name it uses, as registered.
    icons: HashMap<String, &'static str>,
    /// This load of the package: what a tab keeps of it is for this load
    /// alone.
    load: u64,
    inner: Mutex<Inner>,
}

/// Loads so far, numbering each.
static LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Inner {
    guest: Guest,
    /// The bench's drawing as it last answered.
    frame: Frame,
    /// The frame's meshes as the host draws them, each with a revision
    /// of its own; made once per frame answered.
    frame_meshes: Option<Vec<(Arc<kernel_api::TriMesh>, u64)>>,
    /// What the frame was drawn for; asked again when it changes.
    frame_key: Option<u64>,
    /// Something reached the bench since the frame was drawn.
    stale: bool,
    active: bool,
    info: HashMap<u64, (FeatureInfo, Option<bench_api::FeatureStatus>)>,
    params: HashMap<u64, Vec<Parameter>>,
    settings_panel: Option<Vec<Widget>>,
    threads: HashMap<BodyId, Threads>,
    /// Each region drawn, by what it is: its fill as the kernel meshed it
    /// (none without a kernel at hand) and its hatch lines.
    regions: HashMap<u64, Drawn>,
    /// The tab on screen, as the bench knows it: what its jobs belong to.
    session: Arc<Session>,
    /// The buttons pressed in the view and not yet released, as the
    /// package was told.
    held: Vec<bench_api::Button>,
}

/// What a tab kept off screen holds of the bench: its session and the
/// package's own state.
struct Suspended {
    load: u64,
    session: Arc<Session>,
    state: Option<Vec<u8>>,
}

/// A region as drawn.
struct Drawn {
    fill: Option<Arc<kernel_api::TriMesh>>,
    hatch: Vec<([f32; 3], [f32; 3])>,
}

/// The cosmetic threads a body's plan declared, and what they were
/// planned from.
struct Threads {
    /// The document's edit count when last checked.
    seq: u64,
    /// The history the plan was made from.
    history: u64,
    declared: Vec<bench_api::CosmeticThread>,
    /// Each feature's helices, drawn on the body's geometry of this
    /// revision.
    drawn: Option<(u64, HashMap<String, kernel_api::TriMesh>)>,
}

/// What a plan's cosmetic threads ask of the solid its `ops` ops build:
/// each its round face, under the feature it belongs to.
fn thread_probes(threads: &[bench_api::CosmeticThread], ops: usize) -> Vec<PlanProbe> {
    threads
        .iter()
        .filter_map(|thread| {
            Some(PlanProbe {
                feature: crate::host::feature_id(&thread.feature).ok()?,
                probe: kernel_api::ChainProbe {
                    after_op: ops,
                    probe: crate::geometry::thread_probe(thread),
                },
            })
        })
        .collect()
}

/// What the last build of `thread`'s body found of its round face.
fn thread_answer(
    document: &Document,
    thread: &bench_api::CosmeticThread,
) -> Option<kernel_api::ProbeAnswer> {
    let feature = crate::host::feature_id(&thread.feature).ok()?;
    match document
        .derived()
        .probed_references(feature)?
        .answer(&crate::geometry::thread_probe(thread))?
    {
        Ok(answer) => Some(*answer),
        Err(_) => None,
    }
}

/// Load `package`, allowing it `granted` of what it asks for.
pub fn load(package: &Package, granted: &bench_api::Capabilities) -> Result<WasmWorkbench, String> {
    let manifest = &package.manifest;
    let (component, _) =
        crate::compiled::CACHE.component(&crate::engine::ENGINE, &package.component()?)?;
    let info = Arc::new(package_info(package, granted));
    let loaded = Arc::new(crate::guest::Loaded::new(
        component,
        info.clone(),
        package.data_dir(),
        manifest.memory_mb as usize * 1024 * 1024,
    )?);
    assemble(package, info, Guest::new(loaded)?)
}

/// What `package` is to its instances, allowed `granted` of what it asks.
pub(crate) fn package_info(package: &Package, granted: &bench_api::Capabilities) -> PackageInfo {
    let manifest = &package.manifest;
    PackageInfo {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        kinds: manifest.feature_kinds.clone(),
        granted: manifest.capabilities.and(granted),
        helpers: crate::package::helpers_dir(&package.dir),
        source: crate::remote::source_of(package).map(|s| s.repo),
    }
}

/// The workbench of a package whose instance runs: it describes itself,
/// and its icons are registered.
pub(crate) fn assemble(
    package: &Package,
    info: Arc<PackageInfo>,
    mut guest: Guest,
) -> Result<WasmWorkbench, String> {
    let manifest = &package.manifest;
    let session = Arc::new(Session);
    guest.jobs.set_session(&session);
    let registration: bench_api::Registration = guest
        .call(Budget::Long, Access::None, |b| b.describe())
        .map(|(json, _)| json)
        .ok_or_else(|| format!("{} did not describe itself", manifest.id))
        .and_then(|json| {
            serde_json::from_str(&json).map_err(|e| format!("{}'s description: {e}", manifest.id))
        })?;

    let mut icons = HashMap::new();
    for (name, svg) in package.icons() {
        let full = format!("{}/{name}", manifest.id);
        ui_kit::icon::register(&full, svg);
        icons.insert(name, intern(&full));
    }
    let icon_of = |name: &str| -> &'static str {
        match icons.get(name) {
            Some(full) => full,
            None if name.is_empty() => "workbench-print",
            None => intern(name),
        }
    };
    let mut descriptor = WorkbenchDescriptor::new(
        manifest.id.clone(),
        if registration.label.is_empty() {
            manifest.name.clone()
        } else {
            registration.label.clone()
        },
        if registration.description.is_empty() {
            manifest.description.clone()
        } else {
            registration.description.clone()
        },
    )
    .icon(icon_of(&registration.icon))
    .feature_kinds(manifest.feature_kinds.clone())
    .bought_kinds(
        registration
            .bought_kinds
            .iter()
            .filter(|kind| manifest.feature_kinds.contains(kind))
            .cloned(),
    )
    .radial(registration.radial.iter().cloned());
    if registration.modal {
        descriptor = descriptor.modal();
    }
    Ok(WasmWorkbench {
        descriptor,
        registration,
        package: info,
        icons,
        load: LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        inner: Mutex::new(Inner {
            guest,
            frame: Frame::default(),
            frame_meshes: None,
            frame_key: None,
            stale: true,
            active: false,
            info: HashMap::new(),
            params: HashMap::new(),
            settings_panel: None,
            threads: HashMap::new(),
            regions: HashMap::new(),
            session,
            held: Vec::new(),
        }),
    })
}

/// Answers kept per feature revision; past this many the cache starts
/// over, so a long session of edits does not grow it without end.
const CACHE_LIMIT: usize = 4096;

fn parse<T: DeserializeOwned>(id: &str, what: &str, json: &str) -> Option<T> {
    match serde_json::from_str(json) {
        Ok(value) => Some(value),
        Err(e) => {
            tracing::warn!(target: "printcad.bench", package = %id, "{what} does not read: {e}");
            None
        }
    }
}

fn hash_of(parts: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// Mark `body` for rebuilding after its history changed: its first
/// feature of the package, or, with no features left at all, its derived
/// solid goes.
pub(crate) fn invalidate_owned(document: &mut Document, package: &PackageInfo, body: BodyId) {
    let first = owned_in_body(document, package, body).into_iter().next();
    match first {
        Some(first) => document.mark_feature_dirty(first),
        None => {
            let any = document
                .feature_tree()
                .all_nodes()
                .any(|(_, n)| n.body == Some(body));
            if !any && !document.body_solid_is_imported(body) {
                document.derived_mut().remove_imported_geometry(body);
            }
        }
    }
}

/// What a plan for `body` is made from: the package's features in it up
/// to its tip, suppressed ones left out.
fn body_history(
    document: &Document,
    package: &PackageInfo,
    body: BodyId,
) -> bench_api::BodyHistory {
    let tip_seq = document
        .bodies()
        .iter()
        .find(|b| b.id == body)
        .and_then(|b| b.tip)
        .and_then(|tip| document.get_feature_meta(tip))
        .map(|n| n.seq);
    let features = owned_in_body(document, package, body)
        .into_iter()
        .filter_map(|id| document.get_feature_meta(id))
        .filter(|n| !n.suppressed && tip_seq.is_none_or(|seq| n.seq <= seq))
        .map(|n| convert::node(document, n))
        .collect();
    bench_api::BodyHistory {
        body: body.0.to_string(),
        features,
    }
}

fn history_key(history: &bench_api::BodyHistory) -> u64 {
    hash_of(serde_json::to_string(history).unwrap_or_default())
}

/// The package's features in `body`, in history order.
fn owned_in_body(document: &Document, package: &PackageInfo, body: BodyId) -> Vec<FeatureId> {
    let mut nodes: Vec<(u64, FeatureId)> = document
        .feature_tree()
        .all_nodes()
        .filter(|(_, n)| n.body == Some(body) && package.owns(n.workbench_id.as_str()))
        .map(|(id, n)| (n.seq, *id))
        .collect();
    nodes.sort();
    nodes.into_iter().map(|(_, id)| id).collect()
}

impl WasmWorkbench {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Everything the package shows, as it answers for `ctx` now.
    pub fn frame(&self, ctx: &WorkbenchRuntimeContext) -> Frame {
        let mut inner = self.inner();
        self.refresh(&mut inner, ctx).clone()
    }

    /// A job of the tab on screen is running or waits to be told.
    pub(crate) fn jobs_pending(&self) -> bool {
        let inner = self.inner();
        inner.guest.jobs.running() || inner.guest.jobs.has_finished(&inner.session)
    }

    /// The package's settings page, asked of it once.
    fn settings_panel(&self) -> Vec<Widget> {
        let mut inner = self.inner();
        if inner.settings_panel.is_none() {
            let panel = inner
                .guest
                .call(Budget::Long, Access::None, |b| b.settings_panel())
                .and_then(|(json, _)| parse::<Vec<Widget>>(self.id(), "the settings page", &json))
                .unwrap_or_default();
            inner.settings_panel = Some(panel);
        }
        inner.settings_panel.clone().unwrap_or_default()
    }

    /// A feature's info and status as the package answers them, kept
    /// per feature revision until the package redraws.
    fn info_and_status(
        &self,
        node: &FeatureNode,
    ) -> (FeatureInfo, Option<bench_api::FeatureStatus>) {
        let key = hash_of((
            node.id,
            node.workbench_id.as_str(),
            core_document::feature::node_revision(node),
            &node.made_by,
        ));
        let mut inner = self.inner();
        if let Some(known) = inner.info.get(&key) {
            return known.clone();
        }
        let json = serde_json::to_string(&convert::bare_node(node, &node.data)).unwrap_or_default();
        let answer = inner
            .guest
            .call(Budget::Frame, Access::None, |b| b.feature_info(&json))
            .and_then(|(json, _)| {
                parse::<bench_api::FeatureInfo>(self.id(), "feature info", &json)
            });
        let status = answer.as_ref().and_then(|info| info.status.clone());
        let info = match answer {
            Some(info) => FeatureInfo {
                icon: self.icon(&info.icon),
                kind_label: info.kind_label,
                family_label: if info.family_label.is_empty() {
                    self.descriptor.label.clone()
                } else {
                    info.family_label
                },
                builds_solid: info.builds_solid,
            },
            None => FeatureInfo::fallback(node),
        };
        if inner.info.len() > CACHE_LIMIT {
            inner.info.clear();
        }
        inner.info.insert(key, (info.clone(), status.clone()));
        (info, status)
    }

    fn id(&self) -> &str {
        &self.package.id
    }

    fn icon(&self, name: &str) -> &'static str {
        match self.icons.get(name) {
            Some(full) => full,
            None if name.is_empty() => "tree-feature",
            None => intern(name),
        }
    }

    /// A package's menu entry as the host draws it, its icon the package's.
    fn menu_item(&self, item: bench_api::MenuItem) -> MenuItem {
        let mut out = MenuItem::new(item.id, item.label)
            .enabled(item.enabled)
            .checked(item.checked);
        if let Some(icon) = item.icon {
            out = out.icon(self.icon(&icon));
        }
        if let Some(hint) = item.hint {
            out = out.hint(hint);
        }
        if item.separator_before {
            out = out.separator_before();
        }
        out
    }

    /// Hand what a call asked for to the host through `ctx`.
    fn settle_aftermath(
        &self,
        inner: &mut Inner,
        aftermath: Aftermath,
        ctx: &mut WorkbenchRuntimeContext,
    ) {
        inner.stale = true;
        if aftermath.redraw {
            inner.settings_panel = None;
            inner.info.clear();
        }
        for request in aftermath.requests {
            let item = |item| self.menu_item(item);
            match convert::request(request, self.id(), &self.package.granted, &item) {
                Ok(request) => ctx.request(request),
                Err(e) => ctx.log_warn(format!("{}: {e}", self.descriptor.label)),
            }
        }
    }

    /// A call that may change the document through `ctx`.
    fn write_call<R>(
        &self,
        inner: &mut Inner,
        ctx: &mut WorkbenchRuntimeContext,
        budget: Budget,
        f: impl FnOnce(&mut dyn Exports) -> Answer<R>,
    ) -> Option<R> {
        let access = Access::Write(
            (ctx as *mut WorkbenchRuntimeContext<'_>).cast::<WorkbenchRuntimeContext<'static>>(),
        );
        let (value, aftermath) = inner.guest.call(budget, access, f)?;
        self.settle_aftermath(inner, aftermath, ctx);
        Some(value)
    }

    /// A call that reads `document`. Requests made during it are dropped:
    /// drawing and planning ask nothing of the host.
    fn read_call<R>(
        &self,
        inner: &mut Inner,
        document: &Document,
        budget: Budget,
        f: impl FnOnce(&mut dyn Exports) -> Answer<R>,
    ) -> Option<R> {
        let (value, aftermath) =
            inner
                .guest
                .call(budget, Access::Read(document as *const Document), f)?;
        if !aftermath.requests.is_empty() {
            tracing::warn!(target: "printcad.bench", package = %self.id(), "requests made while drawing or planning are dropped");
        }
        if aftermath.redraw {
            inner.stale = true;
            inner.settings_panel = None;
            inner.info.clear();
        }
        Some(value)
    }

    /// `body`'s threads as its plan declares them, planned again only when
    /// the history the last plan was made from changed: a document opened
    /// keeps the solids it was saved with and plans nothing until asked
    /// here.
    fn plan_threads<'a>(
        &self,
        inner: &'a mut Inner,
        document: &Document,
        body: BodyId,
    ) -> &'a mut Threads {
        let seq = document.mutation_seq();
        let current = inner.threads.get(&body).is_some_and(|t| t.seq == seq);
        if !current {
            let history = body_history(document, &self.package, body);
            let key = history_key(&history);
            match inner.threads.get_mut(&body) {
                Some(threads) if threads.history == key => threads.seq = seq,
                _ => {
                    let name = history.body.clone();
                    let declared = serde_json::to_string(&bench_api::RebuildRequest {
                        bodies: vec![history],
                    })
                    .ok()
                    .and_then(|json| {
                        self.read_call(inner, document, Budget::Long, |b| b.rebuild(&json))
                    })
                    .and_then(|json| {
                        parse::<Vec<bench_api::Rebuild>>(self.id(), "the rebuild plans", &json)
                    })
                    .and_then(|plans| plans.into_iter().find(|r| r.body == name))
                    .map(|r| r.threads)
                    .unwrap_or_default();
                    inner.threads.insert(
                        body,
                        Threads {
                            seq,
                            history: key,
                            declared,
                            drawn: None,
                        },
                    );
                }
            }
        }
        inner.threads.get_mut(&body).expect("planned above")
    }

    /// The frame, asked again when the document, the selection or the
    /// bench's own state moved since it was drawn.
    fn refresh<'a>(&self, inner: &'a mut Inner, ctx: &WorkbenchRuntimeContext) -> &'a Frame {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let face_key = |f: &core_document::FaceRef| {
            (
                f.name,
                f.point.map(f32::to_bits),
                f.normal.map(f32::to_bits),
            )
        };
        (
            ctx.document.mutation_seq(),
            ctx.selected_body_id,
            ctx.selected_face.as_ref().map(face_key),
            ctx.selected_faces.len(),
            ctx.selected_edges.len(),
            ctx.active_document_object,
            inner.guest.restarts,
        )
            .hash(&mut hash);
        for face in &ctx.selected_faces {
            face_key(face).hash(&mut hash);
        }
        for edge in &ctx.selected_edges {
            (
                edge.body,
                edge.faces,
                edge.point.map(f32::to_bits),
                edge.direction.map(f32::to_bits),
                edge.length_mm.to_bits(),
            )
                .hash(&mut hash);
        }
        let key = hash.finish();
        if inner.stale || inner.frame_key != Some(key) {
            inner.frame_key = Some(key);
            let id = self.id().to_string();
            let pointer = serde_json::to_string(&convert::pointer(ctx, None)).unwrap_or_default();
            let restarts = inner.guest.restarts;
            let drawn = self
                .read_call(inner, ctx.document, Budget::Frame, |b| b.frame(&pointer))
                .and_then(|json| parse::<Frame>(&id, "the frame", &json));
            // A redraw asked for during the frame itself waits for the next
            // event rather than asking every frame; a frame that animates
            // is asked for again each frame, and so is one that did not
            // read, the last one kept meanwhile.
            inner.stale = match drawn {
                Some(frame) => {
                    inner.frame = frame;
                    inner.frame_meshes = None;
                    inner.frame.animating
                }
                None => {
                    // What an instance the call replaced drew is not the
                    // fresh one's.
                    if inner.guest.restarts != restarts {
                        inner.frame = Frame::default();
                        inner.frame_meshes = None;
                    }
                    true
                }
            };
        }
        &inner.frame
    }

    fn deliver(
        &self,
        inner: &mut Inner,
        ctx: &mut WorkbenchRuntimeContext,
        input: bench_api::Input,
    ) -> bool {
        self.deliver_within(inner, ctx, input, Budget::Frame)
    }

    fn deliver_within(
        &self,
        inner: &mut Inner,
        ctx: &mut WorkbenchRuntimeContext,
        input: bench_api::Input,
        budget: Budget,
    ) -> bool {
        let Ok(json) = serde_json::to_string(&input) else {
            return false;
        };
        self.write_call(inner, ctx, budget, |b| b.input(&json))
            .unwrap_or(false)
    }

    fn deliver_finished_jobs(&self, inner: &mut Inner, ctx: &mut WorkbenchRuntimeContext) {
        let session = inner.session.clone();
        let finished = inner.guest.jobs.take_finished(&session, ctx.document.id());
        for (job, result) in finished {
            let pointer = convert::pointer(ctx, None);
            let input = bench_api::Input {
                event: bench_api::Event::JobFinished { job, result },
                tool: None,
                pointer,
            };
            let Ok(json) = serde_json::to_string(&input) else {
                continue;
            };
            let _ = self.write_call(inner, ctx, Budget::Long, |b| b.input(&json));
        }
    }

    /// `panel` with every job's progress filled in.
    fn with_progress(inner: &Inner, panel: &[Widget]) -> Vec<Widget> {
        let mut panel = panel.to_vec();
        fill_progress(&mut panel, |job| inner.guest.jobs.progress(job));
        panel
    }

    /// The frame's regions as drawn, kept by what each is and dropped once
    /// a frame leaves them out.
    fn regions(inner: &mut Inner, ctx: &WorkbenchRuntimeContext) -> Vec<(u64, bench_api::Region)> {
        let regions: Vec<(u64, bench_api::Region)> = inner
            .frame
            .regions
            .iter()
            .map(|r| {
                (
                    hash_of(serde_json::to_string(r).unwrap_or_default()),
                    r.clone(),
                )
            })
            .collect();
        inner
            .regions
            .retain(|key, _| regions.iter().any(|(k, _)| k == key));
        for (key, region) in &regions {
            inner.regions.entry(*key).or_insert_with(|| Drawn {
                fill: ctx
                    .kernel
                    .zip(crate::region::profile(region))
                    .and_then(|(kernel, profile)| kernel.profile_mesh(&profile).ok())
                    .filter(|mesh| !mesh.indices.is_empty())
                    .map(Arc::new),
                hatch: crate::region::hatch(region),
            });
        }
        regions
    }

    fn project(ctx: &WorkbenchRuntimeContext, p: [f32; 3]) -> Option<[f32; 2]> {
        ctx.world_to_viewport(p).map(|(x, y)| [x, y])
    }
}

impl Workbench for WasmWorkbench {
    fn descriptor(&self) -> WorkbenchDescriptor {
        self.descriptor.clone()
    }

    fn configure(&self, context: &mut WorkbenchContext) {
        let prefix = format!("{}.", self.id());
        let own = |id: &str, what: &str| {
            let ok = id.starts_with(&prefix);
            if !ok {
                tracing::warn!(target: "printcad.bench", package = %self.id(), "{what} `{id}` is left out: its id must start with `{prefix}`");
            }
            ok
        };
        let chords = |keys: &[String]| -> Vec<Chord> {
            keys.iter()
                .filter_map(|k| {
                    let chord = Chord::parse(k);
                    if chord.is_none() {
                        tracing::warn!(target: "printcad.bench", package = %self.id(), "`{k}` is not a key");
                    }
                    chord
                })
                .collect()
        };
        for tool in &self.registration.tools {
            if !own(&tool.id, "tool") {
                continue;
            }
            let mut descriptor = match tool.behavior {
                bench_api::ToolBehavior::Radio => match &tool.group {
                    Some(group) => ToolDescriptor::new_radio_group(
                        &tool.id,
                        &tool.label,
                        tool.category.clone(),
                        group,
                    ),
                    None => ToolDescriptor::new(&tool.id, &tool.label, tool.category.clone()),
                },
                bench_api::ToolBehavior::Check => {
                    ToolDescriptor::new_check(&tool.id, &tool.label, tool.category.clone())
                }
                bench_api::ToolBehavior::Action => {
                    ToolDescriptor::new_action(&tool.id, &tool.label, tool.category.clone())
                }
            };
            debug_assert!(matches!(
                descriptor.behavior,
                ToolBehavior::Radio | ToolBehavior::Check | ToolBehavior::Action
            ));
            descriptor = descriptor
                .icon(self.icon(&tool.icon))
                .row(tool.row.clamp(1, 2));
            descriptor.shortcuts = chords(&tool.shortcuts);
            descriptor.search_terms.clone_from(&tool.search_terms);
            context.register_tool(descriptor);
        }
        for action in &self.registration.actions {
            if !own(&action.id, "action") {
                continue;
            }
            let mut descriptor = ActionDescriptor::new(&action.id, &action.label);
            descriptor.shortcuts = chords(&action.shortcuts);
            context.register_action(descriptor);
        }
        for command in &self.registration.commands {
            if !own(&command.id, "command") {
                continue;
            }
            let mut spec = CommandSpec::new(&command.id, &command.summary);
            if !command.returns.is_empty() {
                spec.returns = command.returns.clone();
            }
            spec.read_only = command.read_only;
            spec.notes = command.notes.clone();
            spec.examples = command
                .examples
                .iter()
                .map(|e| core_document::Example {
                    title: e.title.clone(),
                    script: e.script.clone(),
                })
                .collect();
            spec.see_also = command.see_also.clone();
            spec.params = command
                .params
                .iter()
                .map(|p| core_document::command::ParamSpec {
                    name: p.name.clone(),
                    kind: match p.kind {
                        bench_api::ParamKind::Number => core_document::command::ParamKind::Number,
                        bench_api::ParamKind::Integer => core_document::command::ParamKind::Integer,
                        bench_api::ParamKind::Bool => core_document::command::ParamKind::Bool,
                        bench_api::ParamKind::String => core_document::command::ParamKind::String,
                        bench_api::ParamKind::Id => core_document::command::ParamKind::Id,
                        bench_api::ParamKind::List => core_document::command::ParamKind::List,
                        bench_api::ParamKind::Any => core_document::command::ParamKind::Any,
                    },
                    required: p.required,
                    doc: p.doc.clone(),
                })
                .collect();
            context.register_command(spec);
        }
    }

    fn busy(&self) -> bool {
        let inner = self.inner();
        inner.guest.jobs.running()
            || inner.guest.jobs.has_finished(&inner.session)
            || (inner.active && inner.frame.animating)
    }

    fn on_activate(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        let mut inner = self.inner();
        inner.active = true;
        let input = bench_api::Input {
            event: bench_api::Event::Activated,
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        self.deliver(&mut inner, ctx, input);
    }

    fn on_deactivate(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        let mut inner = self.inner();
        inner.active = false;
        let input = bench_api::Input {
            event: bench_api::Event::Deactivated,
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        self.deliver(&mut inner, ctx, input);
    }

    fn on_frame(&mut self, _dt: f32, ctx: &mut WorkbenchRuntimeContext) {
        let mut inner = self.inner();
        self.deliver_finished_jobs(&mut inner, ctx);
    }

    fn on_background_frame(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        let mut inner = self.inner();
        self.deliver_finished_jobs(&mut inner, ctx);
    }

    fn files_opened(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        id: &str,
        files: Vec<(String, Vec<u8>)>,
    ) {
        let input = bench_api::Input {
            event: bench_api::Event::FileOpened {
                id: id.to_string(),
                files: files
                    .into_iter()
                    .map(|(name, contents)| bench_api::OpenedFile { name, contents })
                    .collect(),
            },
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        let mut inner = self.inner();
        self.deliver_within(&mut inner, ctx, input, Budget::Long);
    }

    fn suspend_session(&mut self) -> Option<Box<dyn std::any::Any + Send>> {
        let mut inner = self.inner();
        inner.stale = true;
        inner.held.clear();
        let state = inner
            .guest
            .call(Budget::Long, Access::None, |b| b.suspend())
            .and_then(|(state, _)| state);
        // Until a tab comes on screen, a job started belongs to none.
        let session = std::mem::replace(&mut inner.session, Arc::new(Session));
        inner.guest.jobs.set_session(&inner.session);
        Some(Box::new(Suspended {
            load: self.load,
            session,
            state,
        }))
    }

    fn resume_session(&mut self, state: Option<Box<dyn std::any::Any + Send>>) {
        // A tab's state from an earlier load of the package is not this
        // load's: its jobs went with that load.
        let kept = state
            .and_then(|s| s.downcast::<Suspended>().ok())
            .filter(|kept| kept.load == self.load);
        let (session, bytes) = match kept {
            Some(kept) => (kept.session, kept.state),
            None => (Arc::new(Session), None),
        };
        let mut inner = self.inner();
        inner.stale = true;
        inner.guest.jobs.set_session(&session);
        inner.session = session;
        let _ = inner
            .guest
            .call(Budget::Long, Access::None, |b| b.resume(bytes.as_deref()));
    }
}

impl BenchFeatures for WasmWorkbench {
    fn feature_info(&self, node: &FeatureNode) -> FeatureInfo {
        self.info_and_status(node).0
    }

    fn feature_status(&self, node: &FeatureNode) -> Option<core_document::FeatureStatus> {
        let status = self.info_and_status(node).1?;
        use bench_api::FeatureState as S;
        use core_document::FeatureState as T;
        let fraction = match status.job {
            Some(job) => match self.inner().guest.jobs.progress(job) {
                Some((done, total)) if total > 0 => Some(done as f32 / total as f32),
                _ => status.fraction,
            },
            None => status.fraction,
        };
        Some(core_document::FeatureStatus {
            state: match status.state {
                S::NotRun => T::NotRun,
                S::Running => T::Running,
                S::Done => T::Done,
                S::Warnings => T::Warnings,
                S::Failed => T::Failed,
                S::OutOfDate => T::OutOfDate,
            },
            fraction: fraction.map(|f| f.clamp(0.0, 1.0)),
            note: status.note,
        })
    }

    fn feature_dropped(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        feature: FeatureId,
        target: FeatureId,
        before: bool,
    ) -> bool {
        let input = bench_api::Input {
            event: bench_api::Event::FeatureMoved {
                feature: feature.0.to_string(),
                target: target.0.to_string(),
                before,
            },
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        let mut inner = self.inner();
        self.deliver_within(&mut inner, ctx, input, Budget::Long)
    }

    /// The cosmetic threads the body's plan declares for the feature, each
    /// a helix over its round face.
    fn passive_geometry(
        &self,
        document: &Document,
        id: FeatureId,
        node: &FeatureNode,
    ) -> Option<core_document::PassiveGeometry> {
        let body = node.body?;
        let revision = document.derived().imported_geometry(body)?.revision;
        let mut inner = self.inner();
        let threads = self.plan_threads(&mut inner, document, body);
        let feature = id.0.to_string();
        if !threads.declared.iter().any(|t| t.feature == feature) {
            return None;
        }
        if threads.drawn.as_ref().is_none_or(|(r, _)| *r != revision) {
            let mut drawn: HashMap<String, kernel_api::TriMesh> = HashMap::new();
            for thread in &threads.declared {
                let Some(answer) = thread_answer(document, thread) else {
                    continue;
                };
                let helix = crate::geometry::thread_helix(&answer, thread);
                if helix.len() < 2 {
                    continue;
                }
                let lines = drawn.entry(thread.feature.clone()).or_default();
                let base = lines.positions.len() as u32;
                for (i, p) in helix.iter().enumerate() {
                    lines.positions.push(*p);
                    lines.normals.push([0.0, 0.0, 1.0]);
                    if i > 0 {
                        lines.edges.extend([base + i as u32 - 1, base + i as u32]);
                    }
                }
            }
            threads.drawn = Some((revision, drawn));
        }
        let mesh = threads.drawn.as_ref()?.1.get(&feature)?.clone();
        Some(core_document::PassiveGeometry {
            mesh,
            revision: hash_of((threads.history, revision)),
            tint: core_document::PassiveTint::External,
            regions: Vec::new(),
        })
    }

    fn edit_feature(&mut self, ctx: &mut WorkbenchRuntimeContext, id: FeatureId) {
        let input = bench_api::Input {
            event: bench_api::Event::EditFeature {
                feature: id.0.to_string(),
            },
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        let mut inner = self.inner();
        // A double click is one deliberate action, not the stream of
        // pointer events a frame waits on: it has a command's time.
        self.deliver_within(&mut inner, ctx, input, Budget::Long);
    }

    fn editing_feature(&self) -> Option<FeatureId> {
        let inner = self.inner();
        inner
            .frame
            .editing
            .as_deref()
            .and_then(|id| crate::host::feature_id(id).ok())
    }

    fn finish_editing(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        let input = bench_api::Input {
            event: bench_api::Event::Action {
                id: "finish-editing".into(),
            },
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        let mut inner = self.inner();
        self.deliver(&mut inner, ctx, input);
    }

    fn delete_feature(&mut self, ctx: &mut WorkbenchRuntimeContext, id: FeatureId) -> bool {
        let text = id.0.to_string();
        let body = ctx.document.get_feature_meta(id).and_then(|n| n.body);
        let mut inner = self.inner();
        let handled = self
            .write_call(&mut inner, ctx, Budget::Long, |b| b.delete_feature(&text))
            .unwrap_or(false);
        if handled {
            return ctx.document.get_feature_meta(id).is_none();
        }
        let removed = ctx.document.remove_feature(id).is_ok();
        if removed && let Some(body) = body {
            invalidate_owned(ctx.document, &self.package, body);
        }
        removed
    }
}

impl BenchTools for WasmWorkbench {
    fn has_viewport_strip(&self) -> bool {
        !self.inner().frame.transport.is_empty()
    }

    fn locks_view_to_plane(&self) -> bool {
        self.inner().frame.locks_view
    }

    fn takes_numeric_input(&self) -> bool {
        self.inner().frame.numeric_input
    }

    fn on_input(
        &mut self,
        event: &WorkbenchInputEvent,
        active_tool: Option<&str>,
        ctx: &mut WorkbenchRuntimeContext,
    ) -> InputResult {
        let Some((event, position)) = convert::event(event) else {
            return InputResult::ignored();
        };
        let input = bench_api::Input {
            event,
            tool: active_tool.map(str::to_string),
            pointer: convert::pointer(ctx, position),
        };
        let mut inner = self.inner();
        match input.event {
            bench_api::Event::Press { button } if !inner.held.contains(&button) => {
                inner.held.push(button)
            }
            bench_api::Event::Release { button } => inner.held.retain(|b| *b != button),
            _ => {}
        }
        if self.deliver(&mut inner, ctx, input) {
            InputResult::consumed()
        } else {
            InputResult::redraw_only()
        }
    }

    /// What the frame shows, from one look at the package: refreshed
    /// once, its regions worked out once.
    fn viewport(&self, ctx: &WorkbenchRuntimeContext) -> core_document::ViewportOutput {
        let mut inner = self.inner();
        self.refresh(&mut inner, ctx);
        let regions = Self::regions(&mut inner, ctx);
        core_document::ViewportOutput {
            meshes: Self::overlay_meshes(&mut inner, &regions),
            overlays: Self::screen_overlays(&inner, &regions, ctx),
            marks: self.screen_marks(&inner, ctx),
            labels: Self::screen_labels(&inner, ctx),
            hud: self.viewport_hud(&inner),
            status: Self::status_items(&inner),
            ..Default::default()
        }
    }

    fn tool_toggled(&self, tool_id: &str) -> bool {
        self.inner().frame.toggled.iter().any(|t| t == tool_id)
    }

    fn tool_state(
        &self,
        tool_id: &str,
        ctx: &WorkbenchRuntimeContext,
    ) -> core_document::workbench::ToolState<'_> {
        use core_document::workbench::ToolState;
        let mut inner = self.inner();
        let frame = self.refresh(&mut inner, ctx);
        if frame.disabled.iter().any(|id| id == tool_id) {
            let hint = self
                .registration
                .tools
                .iter()
                .find(|tool| tool.id == tool_id)
                .map(|tool| tool.disabled_hint.trim())
                .filter(|hint| !hint.is_empty());
            return ToolState::blocked(
                hint.unwrap_or("Disabled by the workbench package. Check its tool requirements."),
            );
        }
        let rank = frame
            .suggested
            .iter()
            .take(100)
            .position(|id| id == tool_id)
            .map_or(0, |index| 100 - index as u8);
        ToolState::ready(rank)
    }

    fn cancel_pointer_gesture(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        // The release the window will not see: the package hears it as
        // one, where the pointer last was.
        let mut inner = self.inner();
        for button in std::mem::take(&mut inner.held) {
            let input = bench_api::Input {
                event: bench_api::Event::Release { button },
                tool: None,
                pointer: convert::pointer(ctx, None),
            };
            self.deliver(&mut inner, ctx, input);
        }
    }
}

impl BenchPanels for WasmWorkbench {
    fn floating_card(&mut self, ctx: &WorkbenchRuntimeContext) -> Option<bench_api::FloatingCard> {
        let mut inner = self.inner();
        let mut card = self.refresh(&mut inner, ctx).card.clone()?;
        card.widgets = Self::with_progress(&inner, &card.widgets);
        Some(card)
    }

    /// Only for the card the package shows: an event while it shows none,
    /// or a `CardClose` naming another card, a stale one, never reaches it.
    fn card_event(&mut self, ctx: &mut WorkbenchRuntimeContext, event: &bench_api::PanelEvent) {
        let Ok(json) = serde_json::to_string(event) else {
            return;
        };
        let mut inner = self.inner();
        let shown = self.refresh(&mut inner, ctx).card.as_ref().map(|c| &c.id);
        let current = match (shown, event) {
            (None, _) => false,
            (Some(shown), bench_api::PanelEvent::CardClose { id, .. }) => shown == id,
            (Some(_), _) => true,
        };
        if !current {
            return;
        }
        let _ = self.write_call(&mut inner, ctx, Budget::Long, |b| {
            b.panel_event("card", &json)
        });
    }

    fn menu_items(&self, scope: &MenuScope, document: &Document) -> Vec<MenuItem> {
        let Some(Ok(json)) = convert::menu_scope(scope).map(|s| serde_json::to_string(&s)) else {
            return Vec::new();
        };
        let mut inner = self.inner();
        let answer = self.read_call(&mut inner, document, Budget::Frame, |b| b.menu_items(&json));
        answer
            .and_then(|json| parse::<Vec<bench_api::MenuItem>>(self.id(), "menu items", &json))
            .unwrap_or_default()
            .into_iter()
            .map(|item| self.menu_item(item))
            .collect()
    }

    fn on_command(
        &mut self,
        id: &str,
        scope: &MenuScope,
        ctx: &mut WorkbenchRuntimeContext,
    ) -> bool {
        let Some(Ok(scope)) = convert::menu_scope(scope).map(|s| serde_json::to_string(&s)) else {
            return false;
        };
        let mut inner = self.inner();
        self.write_call(&mut inner, ctx, Budget::Long, |b| {
            b.menu_command(id, &scope)
        })
        .unwrap_or(false)
    }

    fn task(&self, ctx: &WorkbenchRuntimeContext) -> Option<TaskInfo> {
        let mut inner = self.inner();
        let task = self.refresh(&mut inner, ctx).task.clone()?;
        let header = task_header(&self.refresh(&mut inner, ctx).panel);
        let status = header.status.map(|status| core_document::TaskStatus {
            text: status.text,
            detail: status.detail,
            tone: match status.tone {
                bench_api::Tone::Good => core_document::StatusTone::Good,
                bench_api::Tone::Warning => core_document::StatusTone::Warning,
                bench_api::Tone::Bad => core_document::StatusTone::Bad,
                _ => core_document::StatusTone::Info,
            },
        });
        Some(TaskInfo {
            title: task.title,
            subtitle: header.subtitle,
            status,
            icon: self.icon(&task.icon),
            confirmable: task.confirmable,
            stepwise: false,
        })
    }

    fn has_settings(&self) -> bool {
        !self.settings_panel().is_empty()
    }

    fn settings_json(&self) -> Option<serde_json::Value> {
        let mut inner = self.inner();
        let (json, _) = inner
            .guest
            .call(Budget::Long, Access::None, |b| b.settings())?;
        let json = json?;
        inner.guest.settings = Some(json.clone());
        serde_json::from_str(&json).ok()
    }

    fn apply_settings_json(&mut self, value: &serde_json::Value) {
        let json = value.to_string();
        let mut inner = self.inner();
        inner.guest.settings = Some(json.clone());
        inner.settings_panel = None;
        let _ = inner
            .guest
            .call(Budget::Long, Access::None, |b| b.apply_settings(&json));
    }
}

impl BenchBuild for WasmWorkbench {
    fn settle(&self, node: &FeatureNode, values: &mut serde_json::Value) {
        let Ok(json) = serde_json::to_string(&convert::bare_node(node, values)) else {
            return;
        };
        let mut inner = self.inner();
        if let Some((json, _)) = inner
            .guest
            .call(Budget::Long, Access::None, |b| b.settle(&json))
            && let Some(settled) = parse::<serde_json::Value>(self.id(), "settled data", &json)
        {
            *values = settled;
        }
    }

    fn rebuild_jobs(&self, document: &mut Document) -> Vec<RebuildJob> {
        let dirty: Vec<(FeatureId, Option<BodyId>)> = document
            .feature_tree()
            .all_nodes()
            .filter(|(_, n)| n.dirty && self.package.owns(n.workbench_id.as_str()))
            .map(|(id, n)| (*id, n.body))
            .collect();
        if dirty.is_empty() {
            return Vec::new();
        }
        let mut bodies: Vec<BodyId> = Vec::new();
        for (id, body) in &dirty {
            match body {
                Some(body) if !bodies.contains(body) => bodies.push(*body),
                Some(_) => {}
                None => document.clear_feature_dirty(*id),
            }
        }
        let request = bench_api::RebuildRequest {
            bodies: bodies
                .iter()
                .map(|body| body_history(document, &self.package, *body))
                .collect(),
        };
        // Settled before planning, or a plan that fails comes back every
        // frame: the features planned and the dirty features they read.
        for body in &bodies {
            for id in owned_in_body(document, &self.package, *body) {
                for dep in document.feature_tree().dependencies(id) {
                    if document.get_feature_meta(dep).is_some_and(|n| n.dirty) {
                        document.clear_feature_dirty(dep);
                    }
                }
                document.clear_feature_dirty(id);
            }
        }
        let Ok(json) = serde_json::to_string(&request) else {
            return Vec::new();
        };
        let mut inner = self.inner();
        let answer = self.read_call(&mut inner, document, Budget::Long, |b| b.rebuild(&json));
        let Some(rebuilds) = answer.and_then(|json| {
            parse::<Vec<bench_api::Rebuild>>(self.id(), "the rebuild plans", &json)
        }) else {
            return bodies
                .into_iter()
                .map(|body| RebuildJob {
                    body,
                    plan: Err(BuildError {
                        feature: owned_in_body(document, &self.package, body).last().copied(),
                        message: format!("the workbench {} could not plan the rebuild", self.id()),
                    }),
                })
                .collect();
        };
        let seq = document.mutation_seq();
        for history in &request.bodies {
            let Ok(body) = crate::host::body_id(&history.body) else {
                continue;
            };
            let declared = rebuilds
                .iter()
                .find(|r| r.body == history.body)
                .map(|r| r.threads.clone())
                .unwrap_or_default();
            inner.threads.insert(
                body,
                Threads {
                    seq,
                    history: history_key(history),
                    declared,
                    drawn: None,
                },
            );
        }
        rebuilds
            .into_iter()
            .filter_map(|rebuild| {
                let body = crate::host::body_id(&rebuild.body).ok()?;
                if !bodies.contains(&body) {
                    return None;
                }
                let plan = match rebuild.plan {
                    bench_api::Plan::Ops { ops, op_features } => {
                        let features: Result<Vec<FeatureId>, String> = op_features
                            .iter()
                            .map(|f| crate::host::feature_id(f))
                            .collect();
                        match features {
                            Ok(op_features) if op_features.len() == ops.len() => Ok(BuildPlan {
                                probes: thread_probes(&rebuild.threads, ops.len()),
                                ops,
                                op_features,
                                ..BuildPlan::default()
                            }),
                            Ok(_) => Err(BuildError {
                                feature: None,
                                message: "the plan names a feature for each op, and it does not"
                                    .into(),
                            }),
                            Err(e) => Err(BuildError {
                                feature: None,
                                message: e,
                            }),
                        }
                    }
                    bench_api::Plan::Empty => Ok(BuildPlan::default()),
                    bench_api::Plan::Error { feature, message } => Err(BuildError {
                        feature: feature.and_then(|f| crate::host::feature_id(&f).ok()),
                        message,
                    }),
                };
                Some(RebuildJob { body, plan })
            })
            .collect()
    }

    fn invalidate_body(&self, document: &mut Document, body: BodyId) {
        invalidate_owned(document, &self.package, body);
    }

    fn invalidate_all(&self, document: &mut Document) {
        let ids: Vec<FeatureId> = document
            .feature_tree()
            .all_nodes()
            .filter(|(_, n)| self.package.owns(n.workbench_id.as_str()))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            document.mark_feature_dirty(id);
        }
    }
}

impl BenchParameters for WasmWorkbench {
    fn parameters(&self, node: &FeatureNode) -> Vec<Parameter> {
        let key = hash_of((
            node.workbench_id.as_str(),
            core_document::feature::node_revision(node),
        ));
        let mut inner = self.inner();
        if let Some(params) = inner.params.get(&key) {
            return params.clone();
        }
        let json = serde_json::to_string(&convert::bare_node(node, &node.data)).unwrap_or_default();
        let params: Vec<Parameter> = inner
            .guest
            .call(Budget::Frame, Access::None, |b| b.parameters(&json))
            .and_then(|(json, _)| {
                parse::<Vec<bench_api::Parameter>>(self.id(), "parameters", &json)
            })
            .unwrap_or_default()
            .into_iter()
            .map(convert::parameter)
            .collect();
        if inner.params.len() > CACHE_LIMIT {
            inner.params.clear();
        }
        inner.params.insert(key, params.clone());
        params
    }

    fn values_moved(&mut self, ctx: &mut WorkbenchRuntimeContext, moved: &[FeatureId]) {
        let owned: Vec<String> = moved
            .iter()
            .filter(|id| {
                ctx.document
                    .get_feature_meta(**id)
                    .is_some_and(|n| self.package.owns(n.workbench_id.as_str()))
            })
            .map(|id| id.0.to_string())
            .collect();
        if owned.is_empty() {
            return;
        }
        let input = bench_api::Input {
            event: bench_api::Event::ValuesMoved { features: owned },
            tool: None,
            pointer: convert::pointer(ctx, None),
        };
        let mut inner = self.inner();
        self.deliver(&mut inner, ctx, input);
    }

    fn property_hints(&self) -> PropertyHints {
        PropertyHints {
            length_keys: self
                .registration
                .length_keys
                .iter()
                .map(|k| intern(k))
                .collect(),
            reference_keys: Vec::new(),
        }
    }
}

impl BenchOutput for WasmWorkbench {
    /// The threads the body's plan declares for the feature with a
    /// designation, each where its round face starts and down its axis.
    fn cosmetic_threads(
        &self,
        document: &Document,
        id: FeatureId,
        node: &FeatureNode,
    ) -> Vec<core_document::ThreadCallout> {
        let Some(body) = node.body else {
            return Vec::new();
        };
        let mut inner = self.inner();
        let threads = self.plan_threads(&mut inner, document, body);
        let feature = id.0.to_string();
        threads
            .declared
            .iter()
            .filter(|t| t.feature == feature)
            .filter_map(|thread| {
                let designation = thread.designation.clone()?;
                let face = crate::geometry::thread_face(&thread_answer(document, thread)?, thread)?;
                Some(core_document::ThreadCallout {
                    feature: id,
                    body,
                    designation,
                    mouth: face.start.as_dvec3().to_array(),
                    axis: face.into.as_dvec3().to_array(),
                    radius: f64::from(face.radius),
                })
            })
            .collect()
    }
}

impl BenchCommands for WasmWorkbench {
    fn run_command(
        &mut self,
        id: &str,
        args: &CommandArgs,
        ctx: &mut WorkbenchRuntimeContext,
    ) -> CommandResult {
        let args = serde_json::to_string(args).map_err(|e| CommandError::failed(e.to_string()))?;
        let mut inner = self.inner();
        let answer = self
            .write_call(&mut inner, ctx, Budget::Long, |b| b.run_command(id, &args))
            .ok_or_else(|| CommandError::failed(format!("the workbench {} failed", self.id())))?;
        match answer {
            Ok(json) if json.trim().is_empty() => Ok(serde_json::Value::Null),
            Ok(json) => serde_json::from_str(&json)
                .map_err(|e| CommandError::failed(format!("the answer is not JSON: {e}"))),
            Err(message) => Err(CommandError::failed(message)),
        }
    }
}

#[cfg(feature = "egui")]
impl bench_panel::BenchUi for WasmWorkbench {
    fn ui_viewport_strip(&mut self, ui: &mut egui::Ui, ctx: &mut WorkbenchRuntimeContext) {
        let mut inner = self.inner();
        let strip = {
            let frame = self.refresh(&mut inner, ctx);
            vec![Widget::Row {
                children: frame.transport.clone(),
            }]
        };
        let strip = Self::with_progress(&inner, &strip);
        let out = bench_panel::show(
            ui,
            egui::Id::new(("bench_strip", self.id())),
            &strip,
            Some(&*ctx.document),
        );
        out.write_formulas(ctx);
        for event in out.events {
            let Ok(json) = serde_json::to_string(&event) else {
                continue;
            };
            let _ = self.write_call(&mut inner, ctx, Budget::Long, |b| {
                b.panel_event("transport", &json)
            });
        }
    }

    fn ui_task_panel(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut WorkbenchRuntimeContext,
        request: core_document::TaskRequest,
    ) -> core_document::TaskOutcome {
        use core_document::TaskOutcome;
        let mut inner = self.inner();
        let panel = {
            let frame = self.refresh(&mut inner, ctx);
            // The task's header is the host's, drawn above the panel.
            without_task_header(&frame.panel)
        };
        let panel = Self::with_progress(&inner, &panel);
        let out = bench_panel::show(
            ui,
            egui::Id::new(("bench_panel", self.id())),
            &panel,
            Some(&*ctx.document),
        );
        out.write_formulas(ctx);
        for event in out.events {
            let Ok(json) = serde_json::to_string(&event) else {
                continue;
            };
            let _ = self.write_call(&mut inner, ctx, Budget::Long, |b| {
                b.panel_event("task", &json)
            });
        }
        if request.accept || request.cancel {
            let title = inner
                .frame
                .task
                .as_ref()
                .map(|t| t.title.clone())
                .unwrap_or_default();
            let label = self.write_call(&mut inner, ctx, Budget::Long, |b| {
                b.task_close(request.accept)
            });
            return if request.accept {
                TaskOutcome::Accepted {
                    label: label.flatten().unwrap_or(title),
                }
            } else {
                TaskOutcome::Cancelled
            };
        }
        TaskOutcome::Open
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui, filter: &str) {
        let panel = self.settings_panel();
        let mut inner = self.inner();
        let out = bench_panel::show_filtered(
            ui,
            egui::Id::new(("bench_settings", self.id())),
            &panel,
            None,
            filter,
        );
        let changed = !out.events.is_empty();
        for event in out.events {
            let Ok(json) = serde_json::to_string(&event) else {
                continue;
            };
            if let Some((_, aftermath)) = inner.guest.call(Budget::Long, Access::None, |b| {
                b.panel_event("settings", &json)
            }) && aftermath.redraw
            {
                inner.stale = true;
            }
        }
        if changed {
            inner.settings_panel = None;
        }
    }
}

impl WasmWorkbench {
    fn overlay_meshes(inner: &mut Inner, regions: &[(u64, bench_api::Region)]) -> Vec<OverlayMesh> {
        let kept = inner.frame.kept.iter().filter_map(|k| {
            let (revision, mesh) = inner.guest.loaded.meshes.mesh(k.handle)?;
            Some(OverlayMesh {
                mesh,
                revision,
                color: k.color,
                wireframe: k.wireframe,
                opacity: k.opacity.clamp(0.0, 1.0),
                on_top: k.on_top,
            })
        });
        let fills = regions.iter().filter_map(|(key, region)| {
            let fill = inner.regions.get(key)?.fill.clone()?;
            (region.opacity > 0.0).then(|| OverlayMesh {
                mesh: fill,
                revision: *key,
                color: region.color,
                wireframe: false,
                opacity: region.opacity.clamp(0.0, 1.0),
                on_top: region.on_top,
            })
        });
        let mut out: Vec<OverlayMesh> = kept.chain(fills).collect();
        let frame = &inner.frame;
        let meshes = inner.frame_meshes.get_or_insert_with(|| {
            frame
                .meshes
                .iter()
                .map(|m| {
                    let mut mesh = convert::tri_mesh(m.positions.clone(), m.indices.clone());
                    if m.colors.len() == mesh.positions.len() {
                        mesh.colors = m.colors.clone();
                    }
                    (Arc::new(mesh), core_document::fresh_revision())
                })
                .collect()
        });
        out.extend(
            frame
                .meshes
                .iter()
                .zip(meshes.iter())
                .map(|(m, (mesh, revision))| OverlayMesh {
                    mesh: Arc::clone(mesh),
                    revision: *revision,
                    color: m.color,
                    wireframe: m.wireframe,
                    opacity: m.opacity.clamp(0.0, 1.0),
                    on_top: m.on_top,
                }),
        );
        out
    }

    fn screen_overlays(
        inner: &Inner,
        regions: &[(u64, bench_api::Region)],
        ctx: &WorkbenchRuntimeContext,
    ) -> Vec<ScreenSpaceOverlay> {
        let mut out = Vec::new();
        for (key, region) in regions {
            let Some(drawn) = inner.regions.get(key) else {
                continue;
            };
            for (a, b) in &drawn.hatch {
                if let (Some(a), Some(b)) = (Self::project(ctx, *a), Self::project(ctx, *b)) {
                    out.push(ScreenSpaceOverlay::new(a, b, region.color, 1.0));
                }
            }
        }
        let frame = &inner.frame;
        for line in &frame.lines {
            let mut points = line.points.clone();
            if line.closed
                && let Some(first) = points.first().copied()
            {
                points.push(first);
            }
            out.extend(ScreenSpaceOverlay::polyline(
                points.into_iter().map(|p| Self::project(ctx, p)),
                line.color,
                line.width,
                line.dashed.then_some((6.0, 4.0)),
            ));
        }
        out
    }

    fn screen_marks(&self, inner: &Inner, ctx: &WorkbenchRuntimeContext) -> Vec<ScreenSpaceMark> {
        let marks = inner.frame.marks.clone();
        marks
            .into_iter()
            .filter_map(|mark| {
                let pos = Self::project(ctx, mark.at)?;
                Some(match mark.kind {
                    bench_api::MarkKind::Dot { radius } => {
                        ScreenSpaceMark::dot(pos, radius, mark.color)
                    }
                    bench_api::MarkKind::Cross { size } => {
                        ScreenSpaceMark::crosshair(pos, size, mark.color)
                    }
                    bench_api::MarkKind::Icon { name, size } => ScreenSpaceMark {
                        pos,
                        color: mark.color,
                        alpha: 1.0,
                        kind: MarkKind::Icon {
                            name: self.icon(&name),
                            size,
                        },
                    },
                })
            })
            .collect()
    }

    fn screen_labels(inner: &Inner, ctx: &WorkbenchRuntimeContext) -> Vec<ScreenSpaceLabel> {
        let labels = inner.frame.labels.clone();
        labels
            .into_iter()
            .filter_map(|label| {
                let pos = Self::project(ctx, label.at)?;
                let mut out = ScreenSpaceLabel::new(pos, label.text, label.color, label.size);
                if label.pill {
                    out = out.pill();
                }
                if label.mono {
                    out = out.mono();
                }
                Some(out)
            })
            .collect()
    }

    fn viewport_hud(&self, inner: &Inner) -> Option<ViewportHud> {
        let hud = inner.frame.hud.clone();
        let empty = hud.tool.is_none()
            && hud.badge.is_none()
            && hud.legend.is_empty()
            && hud.footer.is_empty();
        if empty {
            return None;
        }
        Some(ViewportHud {
            tool: hud.tool.map(|t| ToolHint {
                icon: self.icon(&t.icon),
                name: t.name,
                prompt: t.prompt,
                keys: t.keys.into_iter().map(|(k, m)| (k, intern(&m))).collect(),
            }),
            badge: hud.badge,
            legend: hud
                .legend
                .into_iter()
                .map(|(c, l)| (c, intern(&l)))
                .collect(),
            footer: hud.footer,
            card: None,
        })
    }

    fn status_items(inner: &Inner) -> Option<StatusItems> {
        let status = inner.frame.status.clone();
        if status == bench_api::Status::default() {
            return None;
        }
        Some(StatusItems {
            state: status.state,
            selection: status.selection,
            coords: None,
            mode: status.mode,
        })
    }
}

impl Drop for WasmWorkbench {
    fn drop(&mut self) {
        self.inner().guest.jobs.cancel_all();
    }
}

/// Every job's progress filled into `panel`, at any depth, from what
/// `progress` says of the job (done of total); a job it knows nothing of
/// keeps the fraction the package gave.
fn fill_progress(panel: &mut [Widget], progress: impl Fn(u64) -> Option<(u64, u64)>) {
    for widget in panel {
        widget.walk_mut(&mut |w| {
            if let Widget::Progress {
                job: Some(job),
                fraction,
                ..
            } = w
            {
                match progress(*job) {
                    Some((done, total)) if total > 0 => {
                        *fraction = Some(done as f32 / total as f32)
                    }
                    Some(_) => *fraction = None,
                    None => {}
                }
            }
        });
    }
}

/// The task header the panel holds, wherever it sits.
fn task_header(panel: &[Widget]) -> bench_api::TaskHeader {
    bench_api::walk_widgets(panel)
        .into_iter()
        .find_map(|w| match w {
            Widget::TaskHeader(header) => Some(header.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// `panel` without its task header, which the host draws above it.
fn without_task_header(panel: &[Widget]) -> Vec<Widget> {
    let mut panel = panel.to_vec();
    bench_api::retain_widgets(&mut panel, &mut |w| !matches!(w, Widget::TaskHeader(_)));
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    use bench_api::{PanelSection, Stack, TaskHeader};

    #[test]
    fn progress_and_the_task_header_are_found_inside_any_block() {
        let header = TaskHeader {
            subtitle: "Cutting".into(),
            ..Default::default()
        };
        let mut panel = vec![Widget::Section(PanelSection {
            children: vec![Widget::Stack(Stack {
                children: vec![
                    Widget::TaskHeader(header.clone()),
                    Widget::Progress {
                        label: "Cutting".into(),
                        fraction: None,
                        job: Some(7),
                    },
                ],
                ..Default::default()
            })],
            ..Default::default()
        })];
        assert_eq!(task_header(&panel), header);
        fill_progress(&mut panel, |job| (job == 7).then_some((1, 4)));
        let drawn = without_task_header(&panel);
        let all = bench_api::walk_widgets(&drawn);
        assert!(!all.iter().any(|w| matches!(w, Widget::TaskHeader(_))));
        assert!(all.iter().any(|w| matches!(
            w,
            Widget::Progress {
                fraction: Some(f),
                ..
            } if *f == 0.25
        )));
    }
}
