//! Shared plumbing for handing a [`WorkbenchRuntimeContext`] to workbench
//! hooks. Context construction and outcome extraction have one shape,
//! and this module is the single place it lives; hook call sites never
//! build a context by hand, and no hook's requests are dropped.

use core_document::{
    FeatureId, HookOutcome, HostRequest, LogEntry, LogLevel, ToolHistoryReply, Workbench,
    WorkbenchId, WorkbenchRuntimeContext,
};
use uuid::Uuid;

use crate::PrintCadApp;
use crate::app::doc_io::{FileDialogKind, FileToSave};
use crate::contract::TreeItemId;

/// Snapshot of host state a hook's context is built from. Constructed via
/// [`PrintCadApp::interaction_ctx_params`] / [`PrintCadApp::overlay_ctx_params`]
/// (`&self`-only: a `&mut self` builder could not coexist with the split
/// field borrows inside [`PrintCadApp::with_workbench_ctx`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct WbCtxParams {
    pub cam_pos: [f32; 3],
    pub cam_target: [f32; 3],
    pub viewport: (u32, u32, u32, u32),
    pub pixels_per_point: f32,
    pub sketch_palette: core_document::SketchPalette,
    pub view_proj: Option<[[f32; 4]; 4]>,
    pub min_wall_mm: Option<f64>,
    pub hovered_world_pos: Option<[f32; 3]>,
    pub hovered_body_id: Option<Uuid>,
    pub hovered_base_plane: Option<core_document::BasePlane>,
    pub selected_body_id: Option<Uuid>,
    pub cursor_viewport_pos: Option<(f32, f32)>,
    pub active_document_object: Option<FeatureId>,
    pub selected_features: Vec<FeatureId>,
    pub attach_request: Option<core_document::SketchAttachRequest>,
    pub selected_face: Option<core_document::FaceRef>,
    pub selected_faces: Vec<core_document::FaceRef>,
    pub selected_edges: Vec<core_document::EdgeRef>,
    pub selected_parts: Vec<core_document::FeaturePart>,
    pub hovered_face: Option<core_document::FaceRef>,
    pub hovered_edge: Option<core_document::EdgeRef>,
    pub hovered_vertex: Option<core_document::VertexRef>,
    pub marking: Option<core_document::MarkedSurface>,
    pub ctrl_down: bool,
    pub shift_down: bool,
    pub alt_down: bool,
    pub side_pane: Option<core_document::SidePaneView>,
}

impl WbCtxParams {
    /// What a hook run without a window sees: no view, no picks.
    pub(crate) fn windowless() -> Self {
        Self {
            viewport: (0, 0, 1, 1),
            pixels_per_point: 1.0,
            ..Self::default()
        }
    }

    /// The runtime context these parameters describe, over `document`.
    pub(crate) fn context<'a>(
        self,
        document: &'a mut core_document::Document,
        registry: &core_document::DocumentService,
    ) -> WorkbenchRuntimeContext<'a> {
        let bought_kinds = registry.bought_kinds();
        let active_object_plane = self
            .active_document_object
            .and_then(|id| registry.feature_plane(document, id));
        let mut ctx =
            WorkbenchRuntimeContext::new(document, self.cam_pos, self.cam_target, self.viewport);
        ctx.view_proj = self.view_proj;
        ctx.pixels_per_point = self.pixels_per_point;
        ctx.sketch_palette = self.sketch_palette;
        ctx.hovered_world_pos = self.hovered_world_pos;
        ctx.min_wall_mm = self.min_wall_mm;
        ctx.hovered_body_id = self.hovered_body_id;
        ctx.hovered_base_plane = self.hovered_base_plane;
        ctx.selected_body_id = self.selected_body_id;
        ctx.cursor_viewport_pos = self.cursor_viewport_pos;
        ctx.side_pane = self.side_pane;
        ctx.active_document_object = self.active_document_object;
        ctx.active_object_plane = active_object_plane;
        ctx.selected_features = self.selected_features;
        ctx.attach_request = self.attach_request;
        ctx.selected_face = self.selected_face;
        ctx.selected_faces = self.selected_faces;
        ctx.selected_edges = self.selected_edges;
        ctx.selected_parts = self.selected_parts;
        ctx.hovered_face = self.hovered_face;
        ctx.hovered_edge = self.hovered_edge;
        ctx.hovered_vertex = self.hovered_vertex;
        ctx.marking = self.marking;
        ctx.kernel = Some(&kernel_ogeom::QUERIES);
        ctx.ctrl_down = self.ctrl_down;
        ctx.shift_down = self.shift_down;
        ctx.alt_down = self.alt_down;
        ctx.bought_kinds = bought_kinds;
        ctx
    }
}

/// Where a hook ran from, which decides what its requests may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HookSite {
    /// Input, per-frame and edit-session hooks: every request applies.
    Interaction,
    /// Activate, deactivate and the per-frame overlay getters: a bench
    /// switch from inside a switch, or mid-scene, would re-enter, so
    /// switch and start requests are dropped here.
    Lifecycle,
}

impl PrintCadApp {
    pub(crate) fn sketch_palette(&self) -> core_document::SketchPalette {
        let mode = self.user_settings.rendering.visual_mode;
        let mut palette = core_document::SketchPalette::default();
        if mode != settings::VisualMode::Standard {
            let ink = mode.colors();
            palette.selected = ink.selected;
            palette.preselect = ink.candidate;
            palette.external = ink.external;
            palette.preview = ink.valid;
            palette.fully_constrained = ink.valid;
            palette.conflict = ink.failed;
            palette.trim = ink.failed;
            palette.wall = ink.valid;
            palette.wall_thin = ink.failed;
            palette.analysis_low = ink.selected;
            palette.analysis_mid = ink.candidate;
            palette.analysis_high = ink.failed;
            if mode == settings::VisualMode::HighContrast {
                palette.geometry = [1.; 3];
                palette.pill_fill = [0.; 3];
            }
        }
        palette
    }

    /// Physical pixels per logical UI pixel, with the UI's zoom applied.
    pub(crate) fn pixels_per_point(&self) -> f32 {
        self.gfx
            .as_ref()
            .map_or(1.0, |gfx| gfx.ui_layer.pixels_per_point())
    }

    /// Close the current undo step, after working out the formulas and
    /// letting every bench follow values they moved, so an edit and what
    /// it moves are one step. Answers the step it closed, if any.
    pub(crate) fn close_gesture(&mut self) -> Option<core_document::JournalEntryId> {
        self.settle_formulas();
        self.session.journal.note(&mut self.session.document)
    }

    /// Work out the document's formulas and hand the features whose values
    /// moved to every bench (`BenchParameters::values_moved`).
    pub(crate) fn settle_formulas(&mut self) {
        self.registry.evaluate(&mut self.session.document);
        let moved = self.session.document.take_moved_values();
        if moved.is_empty() {
            return;
        }
        for id in self.registry.ids().to_vec() {
            let params = self.interaction_ctx_params();
            if let Some(((), outcome)) =
                self.with_workbench_ctx(&id, params, |wb, ctx| wb.values_moved(ctx, &moved))
            {
                self.apply_hook_outcome(outcome, HookSite::Interaction);
            }
        }
    }

    /// Context params for activate/deactivate/input hooks: camera-derived
    /// viewport plus the live hover/selection state.
    pub(crate) fn interaction_ctx_params(&self) -> WbCtxParams {
        let vp = self.session.view.camera.viewport_info();
        WbCtxParams {
            cam_pos: self.session.view.camera.position(),
            cam_target: self.session.view.camera.target(),
            viewport: (vp.0 as u32, vp.1 as u32, vp.2, vp.3),
            pixels_per_point: self.pixels_per_point(),
            sketch_palette: self.sketch_palette(),
            view_proj: Some(self.session.view.camera.view_projection()),
            min_wall_mm: Some(self.user_settings.printing.active.min_wall_mm),
            hovered_world_pos: self.session.hover.world_pos,
            hovered_body_id: self.session.hover.body,
            hovered_base_plane: self.session.hover.base_plane,
            selected_body_id: self.session.selection.body,
            cursor_viewport_pos: self.input.cursor_in_viewport,
            active_document_object: self.session.active_document_object,
            selected_features: self.session.selection.features(),
            attach_request: self.session.pending_sketch_creation,
            selected_face: self.session.selection.face(),
            selected_faces: self.session.selection.face_refs(),
            selected_edges: self.session.selection.edge_refs(),
            selected_parts: self.session.selected_parts(),
            hovered_face: self.session.hover.face_ref,
            hovered_edge: self.session.hover.edge.map(|e| e.as_ref()),
            hovered_vertex: self.session.hover.vertex,
            marking: self.marked_surface(),
            ctrl_down: self.input.modifiers.control_key(),
            shift_down: self.input.modifiers.shift_key(),
            alt_down: self.input.modifiers.alt_key(),
            side_pane: None,
        }
    }

    /// Context params for the per-frame overlay hooks. Uses the UI-derived
    /// viewport rect (falling back to a nominal size before the first UI
    /// frame) and the *active body* as selection, matching the tree-driven
    /// editing state rather than the click-driven `selected_body`.
    pub(crate) fn overlay_ctx_params(&self) -> WbCtxParams {
        let viewport = if let Some(rect) = self.frame_submission.viewport_rect {
            (rect.x, rect.y, rect.width, rect.height)
        } else {
            (0, 0, 1920, 1080)
        };
        WbCtxParams {
            cam_pos: self.session.view.camera.position(),
            cam_target: self.session.view.camera.target(),
            viewport,
            pixels_per_point: self.pixels_per_point(),
            sketch_palette: self.sketch_palette(),
            view_proj: Some(self.session.view.camera.view_projection()),
            min_wall_mm: Some(self.user_settings.printing.active.min_wall_mm),
            hovered_world_pos: self.session.hover.world_pos,
            hovered_body_id: self.session.hover.body,
            hovered_base_plane: None,
            selected_body_id: self
                .session
                .selection
                .body
                .or_else(|| self.session.active_body_id.map(|id| id.0)),
            cursor_viewport_pos: None,
            active_document_object: self.session.active_document_object,
            selected_features: self.session.selection.features(),
            attach_request: None,
            selected_face: None,
            selected_faces: Vec::new(),
            selected_edges: self.session.selection.edge_refs(),
            selected_parts: self.session.selected_parts(),
            hovered_face: self.session.hover.face_ref,
            hovered_edge: self.session.hover.edge.map(|edge| edge.as_ref()),
            hovered_vertex: None,
            marking: self.marked_surface(),
            // Held keys change where a click lands (Shift's angle step,
            // Alt's edge snap off), which the preview and readouts show.
            ctrl_down: self.input.modifiers.control_key(),
            shift_down: self.input.modifiers.shift_key(),
            alt_down: self.input.modifiers.alt_key(),
            side_pane: self.side_pane_view(viewport),
        }
    }

    /// The split view's side pane as the overlay hooks draw on it, beside
    /// `viewport`: the bodies it showed last frame, with its camera now.
    pub(crate) fn side_pane_view(
        &self,
        viewport: (u32, u32, u32, u32),
    ) -> Option<core_document::SidePaneView> {
        let (x, y, _, _) = self.session.view.side_rect?;
        let bodies = self.frame_submission.side_pane.as_ref()?.bodies.clone();
        let camera = self
            .session
            .view
            .side_camera
            .as_ref()
            .unwrap_or(&self.session.view.camera);
        Some(core_document::SidePaneView {
            bodies,
            view_proj: camera.view_projection(),
            offset: (x as f32 - viewport.0 as f32, y as f32 - viewport.1 as f32),
        })
    }

    /// Run `f` with the workbench and a fully populated runtime context.
    ///
    /// Logs are flushed unconditionally; everything else the hook left is
    /// returned as a [`HookOutcome`] for [`Self::apply_hook_outcome`].
    /// Returns `None` when the workbench id is not registered.
    pub(crate) fn with_workbench_ctx<R>(
        &mut self,
        wb_id: &WorkbenchId,
        params: WbCtxParams,
        f: impl FnOnce(&mut dyn Workbench, &mut WorkbenchRuntimeContext<'_>) -> R,
    ) -> Option<(R, HookOutcome)> {
        let mut params = params;
        if self.display_placements_active() {
            // Body ids remain useful to inspection panels; assembled-space
            // anchors must not reach modelling tools while the view is apart.
            params.hovered_world_pos = None;
            params.hovered_base_plane = None;
            params.selected_face = None;
            params.selected_faces.clear();
            params.selected_edges.clear();
            params.selected_parts.clear();
            params.hovered_face = None;
            params.hovered_edge = None;
            params.hovered_vertex = None;
            params.marking = None;
        }
        let mut ctx = params.context(&mut self.session.document, &self.registry);
        ctx.undo_entry = self.session.journal.undo_entry_id();
        let Ok(wb) = self.registry.workbench_mut(wb_id) else {
            return None;
        };

        let result = f(wb.as_mut(), &mut ctx);

        let outcome = HookOutcome::take(&mut ctx);
        Self::flush_logs(ctx.drain_logs());
        Some((result, outcome))
    }

    /// Import `path` through the workbench that registered its extension
    /// (`WorkbenchContext::register_import`): its command runs with the
    /// file as `path`, is recorded as that command, and what it answers,
    /// when a feature, is selected in the tree. `false` when no workbench
    /// imports such a file.
    pub(crate) fn import_with_bench(&mut self, path: &std::path::Path) -> bool {
        let Some((bench, import)) = self.registry.file_import_for(path) else {
            return false;
        };
        let command = import.command.clone();
        let label = import.label.clone();
        let args: core_document::CommandArgs = [(
            "path".to_string(),
            serde_json::json!(path.display().to_string()),
        )]
        .into_iter()
        .collect();
        self.session.journal.label_next(format!("Import {label}"));
        let params = self.interaction_ctx_params();
        let Some((result, outcome)) = self.with_workbench_ctx(&bench, params, |wb, ctx| {
            let result = wb.run_command(&command, &args, ctx);
            if let Ok(answer) = &result {
                ctx.record(command.clone(), args.clone(), answer.clone());
            }
            result
        }) else {
            return false;
        };
        self.apply_hook_outcome(outcome, HookSite::Interaction);
        match result {
            Ok(answer) => {
                self.session.screen = crate::contract::Screen::Workspace;
                if let Some(id) = answer.as_str().and_then(|s| Uuid::parse_str(s).ok())
                    && self
                        .session
                        .document
                        .get_feature_meta(FeatureId(id))
                        .is_some()
                {
                    self.session.selection.tree = Some(TreeItemId::Feature(FeatureId(id)));
                }
            }
            Err(err) => app_log::error(format!("Could not import {}: {err}", path.display())),
        }
        true
    }

    /// The active workbench's per-frame hook. Tool enablement, overlays
    /// and the HUD all read state it refreshes, so it runs before the
    /// scene and the UI are built.
    pub(crate) fn call_workbench_on_frame(&mut self, dt: f32) {
        let wb_id = self.active_workbench_id();
        let params = self.interaction_ctx_params();
        if let Some((_, outcome)) =
            self.with_workbench_ctx(&wb_id, params, |wb, ctx| wb.on_frame(dt, ctx))
        {
            self.apply_hook_outcome(outcome, HookSite::Interaction);
        }
        // Benches off screen with work running hear of its end too.
        let busy: Vec<WorkbenchId> = self
            .registry
            .ids()
            .iter()
            .filter(|id| **id != wb_id)
            .filter(|id| self.registry.workbench(id).is_ok_and(|wb| wb.busy()))
            .cloned()
            .collect();
        for id in busy {
            let params = self.interaction_ctx_params();
            if let Some((_, outcome)) =
                self.with_workbench_ctx(&id, params, |wb, ctx| wb.on_background_frame(ctx))
            {
                self.apply_hook_outcome(outcome, HookSite::Interaction);
            }
        }
    }

    /// Apply what a hook left: the active document object it may have
    /// changed, the attach inbox as it left it, then its requests in the
    /// host's order.
    pub(crate) fn apply_hook_outcome(&mut self, outcome: HookOutcome, site: HookSite) {
        self.record_calls(outcome.recorded);
        if outcome.active_document_object != self.session.active_document_object {
            self.session.active_document_object = outcome.active_document_object;
        }
        // The context was seeded with the pending request; the bench it
        // was for takes it (None comes back), any other leaves it.
        if site == HookSite::Interaction {
            self.session.pending_sketch_creation = outcome.attach_request;
        }
        for request in outcome.requests {
            self.apply_host_request(request, site);
        }
    }

    /// One request, as the host answers it.
    pub(crate) fn apply_host_request(&mut self, request: HostRequest, site: HookSite) {
        match request {
            HostRequest::OpenMenu { bench, tag, items } => {
                if let Some(at) = self.pointer_in_points() {
                    self.session.viewport_menu = None;
                    self.session.bench_menu = Some(crate::contract::BenchMenu {
                        bench,
                        tag,
                        items,
                        at,
                    });
                    self.session.bench_menus_opened += 1;
                    self.redraw_needed = true;
                }
            }
            HostRequest::ActivateTool(tool) => {
                self.session.active_tool.active_ids.clear();
                self.session.active_tool.active_ids.insert(tool);
            }
            HostRequest::SelectBody(body) => {
                self.apply_tree_selection(TreeItemId::Body(body));
            }
            HostRequest::SelectFeatures(features) => match features.split_first() {
                Some((first, rest)) => {
                    let row = TreeItemId::Feature(*first);
                    self.apply_tree_selection(row);
                    self.session.selection.tree_also = Some((row, rest.to_vec()));
                }
                None => self.apply_tree_selection(TreeItemId::DocumentRoot),
            },
            HostRequest::JournalLabel(label) => self.session.journal.label_next(label),
            HostRequest::KeepTaskEdits(label) => self.keep_task_edits(label),
            HostRequest::CloseToolGesture { bench } => {
                let entry = self.close_gesture();
                self.reply_tool_history(&bench, ToolHistoryReply::Closed(entry), site);
            }
            HostRequest::UndoToolGesture { bench, entry } => {
                let undone = self.tool_undo(entry);
                let reply = ToolHistoryReply::Undone { entry, undone };
                self.reply_tool_history(&bench, reply, site);
            }
            HostRequest::RunCommand { id, args } => {
                let Some((bench, spec)) = self.registry.command(&id) else {
                    app_log::warn(format!("{id}: no such command"));
                    return;
                };
                if let Err(err) = spec.check(&args) {
                    app_log::warn(format!("{id}: {err}"));
                    return;
                }
                self.registry.evaluate(&mut self.session.document);
                let params = self.interaction_ctx_params();
                let kept = args.clone();
                let Some((result, outcome)) = self
                    .with_workbench_ctx(&bench, params, |wb, ctx| wb.run_command(&id, &args, ctx))
                else {
                    return;
                };
                self.apply_hook_outcome(outcome, site);
                match result {
                    Ok(result) => self.record_calls(vec![core_document::Recorded {
                        id,
                        args: kept,
                        result,
                    }]),
                    Err(err) => app_log::warn(format!("{id}: {err}")),
                }
            }
            HostRequest::StartOn { workbench, attach } => {
                if site == HookSite::Interaction {
                    self.session.pending_sketch_creation = Some(attach);
                    self.switch_workbench_for_flow(workbench);
                }
            }
            HostRequest::SwitchWorkbench(workbench) => {
                if site == HookSite::Interaction {
                    self.switch_workbench_for_flow(workbench);
                }
            }
            HostRequest::FrameBounds { min, max } => {
                let (center, radius) =
                    crate::app::view_fit::aabb_fit_center_radius(min.into(), max.into());
                self.session
                    .view
                    .camera
                    .reset_to_fit(center, radius, &self.user_settings.camera);
            }
            HostRequest::OrientCamera(orient) => {
                self.session.view.camera.orient_to_plane(
                    glam::Vec3::from_array(orient.plane_origin),
                    glam::Vec3::from_array(orient.plane_normal),
                    glam::Vec3::from_array(orient.plane_up),
                    orient.centre.map(glam::Vec3::from_array),
                    &self.user_settings.camera,
                );
            }
            HostRequest::FinishEditing => self.finish_active_workbench_editing(),
            HostRequest::SaveFile {
                name,
                kind,
                extension,
                contents,
            } => self.start_file_dialog(FileDialogKind::SaveFile(Box::new(FileToSave {
                name,
                kind,
                extension,
                contents,
            }))),
            HostRequest::SaveFiles(files) => {
                self.start_file_dialog(FileDialogKind::SaveFiles(files));
            }
            HostRequest::OpenFile {
                bench,
                id,
                kinds,
                multiple,
            } => {
                // One dialog at a time: the bench hears at once that this
                // one did not open, rather than waiting on it.
                if self.files.dialog_rx.is_some() {
                    app_log::warn("Another file dialog is open");
                    self.hand_files_to_bench(&bench, &id, Vec::new());
                } else {
                    self.start_file_dialog(FileDialogKind::BenchOpen(Box::new(
                        crate::app::doc_io::BenchOpen {
                            bench,
                            id,
                            kinds,
                            multiple,
                        },
                    )));
                }
            }
            HostRequest::RecordAnimation {
                name,
                frames,
                frame_ms,
            } => {
                let animation = self.animation(name, &frames, frame_ms);
                self.start_file_dialog(FileDialogKind::SaveAnimation(Box::new(animation)));
            }
            HostRequest::CopyText(text) => {
                if let Some(gfx) = &self.gfx {
                    gfx.ui_layer.copy_text(text);
                }
            }
        }
    }

    /// Hand `bench` the answer to its tool gesture request.
    fn reply_tool_history(&mut self, bench: &WorkbenchId, reply: ToolHistoryReply, site: HookSite) {
        let params = self.interaction_ctx_params();
        if let Some(((), outcome)) =
            self.with_workbench_ctx(bench, params, |wb, ctx| wb.tool_history(ctx, reply))
        {
            self.apply_hook_outcome(outcome, site);
        }
    }

    /// Flush log entries to the app log panel.
    pub(crate) fn flush_logs(logs: Vec<LogEntry>) {
        for entry in logs {
            match entry.level {
                LogLevel::Info => app_log::info(entry.message),
                LogLevel::Warn => app_log::warn(entry.message),
                LogLevel::Error => app_log::error(entry.message),
            }
        }
    }
}
