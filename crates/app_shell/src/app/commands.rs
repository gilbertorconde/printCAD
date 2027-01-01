//! Application of per-frame [`UiCommand`]s. THE place a new UI action lands:
//! add a variant in `contract/commands.rs` and its arm in
//! [`PrintCadApp::fold_command`], which either acts at once or folds it
//! into [`FrameIntents`], applied in their fixed order by
//! `intents.rs`. A change to settings alone needs no variant of its own:
//! the UI sends an [`UiCommand::EditSettings`].

mod arms;
mod intents;

use arms::ShapeWork;

use winit::event_loop::ActiveEventLoop;

use crate::app::doc_io::FileDialogKind;
use orientation_cube::{CameraSnapView, CubeDrag, RotateDelta};

use crate::PrintCadApp;
use crate::contract::{
    ActiveWorkbench, FileCommand, StartKind, TreeFeatureCommand, TreeItemId, UiCommand,
};

/// Phase 1 of the two-phase dispatch: commands folded into per-frame
/// intents. Phase 2 applies the intents in one fixed order, whatever order
/// their commands came in.
#[derive(Default)]
struct FrameIntents {
    camera_snap: Option<CameraSnapView>,
    /// Turn to a view and frame everything: a standard view, or the
    /// default corner view when `None`.
    camera_fit: Option<Option<CameraSnapView>>,
    cube_drag: Option<CubeDrag>,
    camera_rotate: Option<RotateDelta>,
    persist_settings: bool,
    apply_camera_settings: bool,
    commit_settings: Option<(Box<settings::UserSettings>, core_document::Unit)>,
    confirm_step_import: bool,
    cancel_step_import: bool,
    fit_view: bool,
    fit_selection: bool,
    set_draw_style: Option<settings::DrawStyle>,
    toggle_print_bed: bool,
    toggle_annotations: bool,
    toggle_grid: bool,
    toggle_origin_planes: bool,
    toggle_measure: bool,
    edit: Vec<crate::contract::EditCommand>,
    body_display: Vec<(core_document::BodyId, Option<core_document::BodyDisplay>)>,
    set_visibility: Vec<(uuid::Uuid, bool)>,
    select_tree_item: Option<TreeItemId>,
    activate_tree_item: Option<TreeItemId>,
    tree_feature: Option<(core_document::FeatureId, TreeFeatureCommand)>,
    new_document: bool,
    file_dialog: Option<FileDialogKind>,
    workbench_switch: Option<(ActiveWorkbench, ActiveWorkbench)>,
    orient_to_plane: Option<core_document::CameraOrientRequest>,
    finish_sketch: bool,
    quit: bool,
    close_others: Option<uuid::Uuid>,
    save_all: bool,
    revert_tab: Option<uuid::Uuid>,
    checkpoint: Option<crate::contract::CheckpointAction>,
    /// The answer to the unsaved-edits question.
    unsaved_answer: Option<file_session::Unsaved>,
    /// A close or quit to go on with, the save it waited on written (over
    /// a file from another version, or under a name just picked).
    after_save_over: Option<(uuid::Uuid, file_session::Then)>,
    request_workbench: Option<ActiveWorkbench>,
    undo: bool,
    redo: bool,
    history_jump: Option<core_document::history::HistoryJump>,
    toggle_log_panel: bool,
    set_projection: Option<settings::ProjectionMode>,
    recompute_all: bool,
    task_closed: Option<(core_document::TaskOutcome, bool)>,
    rename: Option<(TreeItemId, String)>,
    delete_item: Option<TreeItemId>,
    show_start_page: bool,
    release_active_object: bool,
    start_new: Option<StartKind>,
    inspect_example: Option<crate::contract::Example>,
    open_recent: Option<std::path::PathBuf>,
    remove_recent: Vec<std::path::PathBuf>,
    /// Bench requests from panel hooks that are not one of the intents
    /// above, applied in the order they arrived.
    host_requests: Vec<core_document::HostRequest>,
    /// Bench menu entries picked this frame, in order.
    bench_commands: Vec<(core_document::WorkbenchId, String, core_document::MenuScope)>,
    bench_actions: Vec<(core_document::WorkbenchId, String)>,
    new_tab: bool,
    close_tab: Option<uuid::Uuid>,
    select_tab: Option<uuid::Uuid>,
    cycle_tab: Option<i32>,
    show_workspace: bool,
}

impl FrameIntents {
    /// One dialog a frame, by priority: import > open > save-as > save;
    /// a script to run takes the slot whatever it held.
    fn ask_dialog(&mut self, kind: FileDialogKind) {
        let take = match kind {
            FileDialogKind::Open => !matches!(self.file_dialog, Some(FileDialogKind::ImportStep)),
            FileDialogKind::SaveAs => {
                matches!(self.file_dialog, None | Some(FileDialogKind::Save))
            }
            FileDialogKind::Save => self.file_dialog.is_none(),
            _ => true,
        };
        if take {
            self.file_dialog = Some(kind);
        }
    }
}

impl PrintCadApp {
    /// The window fills the monitor it is on, borderless, or leaves it.
    fn toggle_fullscreen(&mut self) {
        let Some(gfx) = self.gfx.as_ref() else {
            return;
        };
        let full = gfx.window.fullscreen().is_some();
        gfx.window
            .set_fullscreen((!full).then_some(winit::window::Fullscreen::Borderless(None)));
        self.redraw_needed = true;
    }

    /// The frame's commands, in the order the UI pushed them: each is
    /// recorded, then acted on at once or folded into an intent, and the
    /// intents are applied after the last in their fixed order.
    pub(crate) fn apply_ui_commands(
        &mut self,
        commands: Vec<UiCommand>,
        event_loop: &ActiveEventLoop,
    ) {
        let mut intents = FrameIntents::default();
        for command in commands {
            if let Some(label) = self.barrier_command(&command) {
                self.before_barrier(label, move |app, event_loop, allowed| {
                    if allowed {
                        app.apply_ui_commands(vec![command], event_loop);
                    }
                });
                continue;
            }
            if let Some(call) = crate::app::scripts::recorded_of(&command) {
                self.record_calls(vec![call]);
            }
            if self.scripting.recording.is_some()
                && matches!(
                    command,
                    UiCommand::Undo | UiCommand::Redo | UiCommand::HistoryJump(_)
                )
            {
                app_log::warn(
                    "Undo and Redo are not in the recording: what they took back stays in it",
                );
            }
            self.fold_command(command, &mut intents);
        }
        self.apply_intents(intents, event_loop);
    }

    /// Phase 1 for one command: what acts at once acts here, the rest
    /// becomes an intent.
    fn fold_command(&mut self, command: UiCommand, intents: &mut FrameIntents) {
        match command {
            UiCommand::Compare(action) => self.compare_action(action),
            UiCommand::PrintCheck(action) => self.print_action(action),
            UiCommand::EditSettings(edit) => {
                if let Some(note) = edit.apply(&mut self.user_settings) {
                    app_log::info(note);
                }
                intents.persist_settings = true;
            }
            UiCommand::File(FileCommand::New) => intents.new_document = true,
            UiCommand::File(FileCommand::Export) => self.open_export_dialog(),
            UiCommand::File(FileCommand::SendToSlicer) => self.send_to_slicer(false, false),
            UiCommand::File(FileCommand::SendSelectionToSlicer) => self.send_to_slicer(false, true),
            UiCommand::File(FileCommand::SendLaidOutToSlicer) => self.send_to_slicer(true, false),
            UiCommand::File(FileCommand::ExportLaidOut) => self.open_export_laid_out(),
            UiCommand::File(FileCommand::SavePicture) => self.save_picture(),
            UiCommand::ConfirmExport => self.confirm_export(),
            UiCommand::AcceptExport => self.accept_review(),
            UiCommand::CancelExport => {
                self.session.file.export_pending = None;
                self.session.file.export_review = None;
            }
            UiCommand::File(FileCommand::ImportStep) => {
                intents.ask_dialog(FileDialogKind::ImportStep);
            }
            UiCommand::File(FileCommand::Open) => intents.ask_dialog(FileDialogKind::Open),
            UiCommand::File(FileCommand::SaveAs) => intents.ask_dialog(FileDialogKind::SaveAs),
            UiCommand::File(FileCommand::Save) => intents.ask_dialog(FileDialogKind::Save),
            UiCommand::File(FileCommand::RunScript) => {
                intents.ask_dialog(FileDialogKind::RunScript);
            }
            UiCommand::Quit => intents.quit = true,
            UiCommand::CancelKernelJob(token) => self.cancel_kernel_job(token),
            UiCommand::FitView => intents.fit_view = true,
            UiCommand::FitSelection => intents.fit_selection = true,
            UiCommand::Fit(action) => self.fit_action(action),
            UiCommand::SetDrawStyle(style) => intents.set_draw_style = Some(style),
            UiCommand::TogglePrintBed => intents.toggle_print_bed = true,
            UiCommand::ToggleAnnotations => intents.toggle_annotations = true,
            UiCommand::ToggleGrid => intents.toggle_grid = true,
            UiCommand::ToggleOriginPlanes => intents.toggle_origin_planes = true,
            UiCommand::ToggleFullscreen => self.toggle_fullscreen(),
            UiCommand::ToggleSplitView => self.session.view.split = !self.session.view.split,
            UiCommand::ToggleSplitLink => self.toggle_split_link(),
            UiCommand::ToggleMeasure => intents.toggle_measure = true,
            UiCommand::ToggleNoteTool => self.toggle_note_tool(),
            UiCommand::SaveNoteCard(text) => self.save_note_card(text),
            UiCommand::CloseNoteCard => self.session.tools.note_card = None,
            UiCommand::OpenNoteCard(id) => self.open_note_card(id),
            UiCommand::ResolveNote { note, resolved } => self.resolve_note(note, resolved),
            UiCommand::Edit(command) => intents.edit.push(command),
            UiCommand::SetBodyDisplay { body, display } => {
                intents.body_display.push((body, display));
            }
            UiCommand::SetPickFilter(filter) => self.set_pick_filter(filter),
            UiCommand::RepeatLastTool => {
                self.session.viewport_menu = None;
                self.repeat_last_tool();
            }
            UiCommand::ViewportFaceAction { target, action } => {
                self.viewport_face_action(target, action);
            }
            UiCommand::LookAtFace { body, face } => {
                self.session.viewport_menu = None;
                self.look_at_face(body, face);
            }
            UiCommand::RevealInTree(body) => {
                self.session.viewport_menu = None;
                self.session.selection.reveal_body = Some(body);
            }
            UiCommand::SelectBody(body) => self.select_whole_body(body),
            UiCommand::SelectLevel(level) => {
                self.session.select_level(level);
                self.redraw_needed = true;
            }
            UiCommand::Repair(action) => self.repair_action(action),
            UiCommand::Similar(action) => self.similar_action(action),
            UiCommand::CloseViewportMenu => {
                self.session.viewport_menu = None;
                self.session.bench_menu = None;
            }
            UiCommand::PreviewOther(index) => self.preview_other(index),
            UiCommand::SelectOther { index, ctrl } => self.select_other(index, ctrl),
            UiCommand::CameraSnap(view) => intents.camera_snap = Some(view),
            UiCommand::CameraSnapFit(view) => intents.camera_fit = Some(Some(view)),
            UiCommand::CameraHome => intents.camera_fit = Some(None),
            UiCommand::CubeDrag(drag) => intents.cube_drag = Some(drag),
            UiCommand::CameraRotate(delta) => intents.camera_rotate = Some(delta),
            UiCommand::CommitSettings {
                settings,
                display_unit,
            } => intents.commit_settings = Some((settings, display_unit)),
            UiCommand::SelectTreeItem(item) => intents.select_tree_item = Some(item),
            UiCommand::ActivateTreeItem(item) => intents.activate_tree_item = Some(item),
            UiCommand::ToggleTreeFeature(feature) => self.toggle_tree_feature(feature),
            UiCommand::MoveTipTo(feature) => self.move_in_time_to(feature),
            UiCommand::MoveTipToEnd(body) => self.move_tip_to_end(body),
            UiCommand::OrganizeFeatures(changes) => {
                for (id, marks) in changes {
                    self.session.document.set_tree_marks(id, marks);
                }
                self.session.journal.label_next("Organize features");
                self.close_gesture();
            }
            UiCommand::RenameFeatures(rows) => {
                if let Some(why) = self.session.document.rename_conflict(&rows) {
                    app_log::warn(why);
                } else {
                    let mut calls = Vec::new();
                    for (id, name) in rows {
                        if let Err(err) = self.session.document.rename_feature(id, &name) {
                            app_log::warn(err.to_string());
                            break;
                        }
                        if let Some(call) =
                            crate::app::scripts::recorded_of(&UiCommand::RenameTreeItem {
                                item: TreeItemId::Feature(id),
                                name,
                            })
                        {
                            calls.push(call);
                        }
                    }
                    self.record_calls(calls);
                    self.session.journal.label_next("Rename features");
                    self.close_gesture();
                }
            }
            UiCommand::SuppressFeatures {
                features,
                suppressed,
            } => self.suppress_features(&features, suppressed),
            UiCommand::TreeFeature { feature, command } => {
                intents.tree_feature = Some((feature, command));
            }
            UiCommand::SetImportedVisibility { node, visible } => {
                intents.set_visibility.push((node, visible));
            }
            UiCommand::SetFieldOfView { degrees, settled } => {
                self.set_field_of_view(degrees);
                // The file waits for the edit to end.
                if settled {
                    intents.persist_settings = true;
                }
            }
            UiCommand::BodyEdit { body, edit } => self.apply_body_edit(body, edit),
            UiCommand::Orientations(action) => self.orientation_action(action),
            UiCommand::CheckForUpdates => self.check_app_release(false),
            UiCommand::PickTexturePicture { body, index } => {
                self.start_file_dialog(FileDialogKind::TexturePicture(body, index));
            }
            UiCommand::ReplaceShape(body) => {
                self.start_file_dialog(FileDialogKind::ReplaceShape(body));
            }
            UiCommand::PasteFormulas { feature, formulas } => {
                self.paste_formulas(feature, formulas);
            }
            UiCommand::ReloadLink(body) => self.reload_link(body),
            UiCommand::OpenLinkSource(body) => self.open_link_source(body),
            UiCommand::Relink(body) => self.start_file_dialog(FileDialogKind::Relink(body)),
            UiCommand::FocusConnected => self.focus_parts(false),
            UiCommand::FocusTouching => self.focus_parts(true),
            UiCommand::Isolate(body) => self.isolate(body),
            UiCommand::LeaveIsolation => {
                if !self.leave_temporary_view() {
                    self.session.document.set_isolation(None);
                }
            }
            UiCommand::HideOthers(body) => self.hide_others(body),
            UiCommand::ShowAllBodies => self.show_all_bodies(),
            UiCommand::SetBodyVisible { body, visible } => {
                self.session.viewport_menu = None;
                Self::log_refusal(self.set_tree_item_visible(TreeItemId::Body(body), visible));
            }
            UiCommand::SetNoteVisible { note, visible } => {
                Self::log_refusal(self.set_tree_item_visible(TreeItemId::Note(note), visible));
            }
            UiCommand::ConfirmStepImport => intents.confirm_step_import = true,
            UiCommand::CancelStepImport => intents.cancel_step_import = true,
            // A panel's requests take the same paths the UI's own
            // commands take, so a frame carrying both stays in order.
            UiCommand::HostRequest(core_document::HostRequest::FinishEditing) => {
                intents.finish_sketch = true;
            }
            UiCommand::HostRequest(core_document::HostRequest::OrientCamera(req)) => {
                intents.orient_to_plane = Some(req);
            }
            UiCommand::HostRequest(core_document::HostRequest::SwitchWorkbench(wb)) => {
                intents.request_workbench = Some(ActiveWorkbench(wb));
            }
            UiCommand::HostRequest(request) => intents.host_requests.push(request),
            UiCommand::BenchCommand {
                workbench,
                id,
                scope,
            } => intents.bench_commands.push((workbench, id, scope)),
            UiCommand::SwitchWorkbench { from, to } => {
                intents.workbench_switch = Some((from, to));
            }
            UiCommand::Undo => intents.undo = true,
            UiCommand::HistoryJump(choice) => intents.history_jump = Some(choice),
            UiCommand::RunConsole(line) => self.run_console_line(&line),
            UiCommand::RunCommand { id, args } => self.run_palette_command(id, args),
            UiCommand::RunScriptFile(path) => self.run_script_file(&path),
            UiCommand::InstallPackage => self.start_file_dialog(FileDialogKind::InstallPackage),
            UiCommand::RemovePackage(id) => self.remove_package(&id),
            UiCommand::InstallPackageFromGithub(text) => self.install_package_from_github(text),
            UiCommand::CheckPackageUpdates => self.check_package_updates(),
            UiCommand::LookAtStores => self.look_at_stores(false),
            UiCommand::InstallListed { store, id } => self.install_listed(store, id),
            UiCommand::UpdatePackage(id) => self.update_package(id),
            UiCommand::StopScript => self.stop_script(),
            UiCommand::ToggleRecording => self.toggle_recording(),
            UiCommand::Recorded(calls) => self.record_calls(calls),
            UiCommand::NewChat(agent) => self.new_chat(agent),
            UiCommand::SendChat { chat, text } => self.send_to_chat(&chat, text),
            UiCommand::CancelChat(chat) => self.cancel_chat(&chat),
            UiCommand::UnqueueChat { chat, queued } => self.unqueue_chat(&chat, queued),
            UiCommand::MoveQueued { chat, queued, to } => self.move_queued(&chat, queued, to),
            UiCommand::EditQueued {
                chat,
                queued,
                editing,
            } => self.editing_queued(&chat, queued, editing),
            UiCommand::SaveQueued {
                chat,
                queued,
                text,
                removed,
            } => self.save_queued(&chat, queued, text, &removed),
            UiCommand::SteerChat { chat, queued } => self.steer_chat(&chat, queued),
            UiCommand::ResumeChatQueue(chat) => self.resume_chat_queue(&chat),
            UiCommand::WakeChat(chat) => self.wake_chat(&chat),
            UiCommand::CloseChat(chat) => self.close_chat(&chat),
            UiCommand::MoveChat { chat, to } => self.move_chat(&chat, to),
            UiCommand::ShowChatHistory => self.refresh_chat_history(),
            UiCommand::ReopenChat { file, session } => self.reopen_chat(file, &session),
            UiCommand::ForgetChat { file, session } => self.forget_chat(file, &session),
            UiCommand::AnswerPermission {
                chat,
                entry,
                option,
            } => self.answer_permission(&chat, entry, option),
            UiCommand::SetChatAsk { chat, ask } => self.set_chat_asks(&chat, ask),
            UiCommand::SetDocumentAgentRules(rules) => self.set_document_agent_rules(rules),
            UiCommand::SetParameter {
                feature,
                parameter,
                edit,
            } => self.set_parameter(feature, &parameter, edit),
            UiCommand::SetFeatureReference { feature, key, to } => {
                self.set_feature_reference(feature, &key, to);
            }
            UiCommand::NewVariableSet => self.new_variable_set(),
            UiCommand::Config(edit) => self.apply_config_edit(edit),
            UiCommand::SetVariable {
                set,
                name,
                formula,
                comment,
            } => self.set_variable(set, name, &formula, comment.as_deref()),
            UiCommand::RemoveVariable { set, name } => self.remove_variable(set, name),
            UiCommand::RenameVariable { set, name, to } => self.rename_variable(set, name, &to),
            UiCommand::AttachFiles(chat) => self.start_file_dialog(FileDialogKind::Attach(chat)),
            UiCommand::AttachPaths { chat, paths } => self.attach_files(&chat, paths),
            UiCommand::AttachView(chat) => self.attach_view(&chat),
            UiCommand::AddMention { chat, option } => self.add_mention(&chat, &option),
            UiCommand::ShowReferences {
                chat,
                mentions,
                focus,
            } => self.show_references(chat, mentions, focus),
            UiCommand::ClearReferences => self.session.tools.references = None,
            UiCommand::AttachClipboard(chat) => self.attach_clipboard(&chat),
            UiCommand::RenameChat { chat, title } => self.rename_chat(&chat, &title),
            UiCommand::RetitleChat(chat) => self.retitle_chat(&chat),
            UiCommand::Detach { chat, index } => self.detach(&chat, index),
            UiCommand::SetChatOption { chat, id, value } => self.set_chat_option(&chat, id, value),
            UiCommand::InspectProposal(id) => self.inspect_proposal(id),
            UiCommand::SettleApproval { id, allow } => self.decide_proposal(id, allow),
            UiCommand::AgentCheckpoint { id, compare } => self.use_agent_checkpoint(id, compare),
            UiCommand::NewScript => self.new_script(None),
            UiCommand::SaveRunsAsScript(runs) => self.new_script(Some(runs)),
            UiCommand::EditScript(path) => self.edit_script(path),
            UiCommand::PivotAtCursor => self.pivot_at_cursor(),
            UiCommand::BenchAction { workbench, id } => {
                intents.bench_actions.push((workbench, id));
            }
            UiCommand::Redo => intents.redo = true,
            UiCommand::ToggleLogPanel => intents.toggle_log_panel = true,
            UiCommand::SetProjection(mode) => intents.set_projection = Some(mode),
            UiCommand::SetSection(toggle) => self.set_section(toggle),
            UiCommand::SavedSection(action) => self.saved_section_action(action),
            UiCommand::SetMeasureUnit(unit) => self.set_measure_unit(unit),
            UiCommand::Measure(action) => self.measure_action(action),
            UiCommand::ClearMeasure => self.clear_measure(),
            UiCommand::CompareMeasure(pair) => {
                if let Some(chain) = &mut self.session.tools.measure
                    && chain.compare(pair)
                {
                    self.measure_changed();
                }
            }
            UiCommand::RemoveLastMeasure => {
                if let Some(chain) = &mut self.session.tools.measure {
                    chain.remove_last();
                    self.measure_changed();
                }
            }
            UiCommand::RecomputeAll => intents.recompute_all = true,
            UiCommand::TaskClosed { outcome, take_back } => {
                intents.task_closed = Some((outcome, take_back));
            }
            UiCommand::CloseCard { accept } => {
                self.close_card(accept);
            }
            UiCommand::DeleteTreeItem(item) => intents.delete_item = Some(item),
            UiCommand::ConvertToSolid(bodies) => self.ask_shape_work(bodies, ShapeWork::Convert),
            UiCommand::RefineShapes(bodies) => self.ask_shape_work(bodies, ShapeWork::Refine),
            UiCommand::RepairShapes(bodies) => self.ask_shape_work(bodies, ShapeWork::Repair),
            UiCommand::RenameTreeItem { item, name } => intents.rename = Some((item, name)),
            UiCommand::ReleaseActiveObject => intents.release_active_object = true,
            UiCommand::ShowStartPage => intents.show_start_page = true,
            UiCommand::ShowWorkspace => intents.show_workspace = true,
            UiCommand::NewTab => intents.new_tab = true,
            UiCommand::ReopenTab => self.reopen_closed_tab(),
            UiCommand::OpenDropped(paths) => self.open_dropped(paths),
            UiCommand::RecoverDocument(copy) => self.recover_document(copy),
            UiCommand::DiscardRecovery(copy) => self.discard_recovery(copy),
            UiCommand::Checkpoint(action) => intents.checkpoint = Some(action),
            UiCommand::CloseTab(tab) => intents.close_tab = Some(tab),
            UiCommand::CloseOtherTabs(tab) => intents.close_others = Some(tab),
            UiCommand::SaveAll => intents.save_all = true,
            UiCommand::RevertTab(tab) => intents.revert_tab = Some(tab),
            UiCommand::SelectTab(tab) => intents.select_tab = Some(tab),
            UiCommand::MoveTab { tab, to } => self.move_tab(tab, to),
            UiCommand::CycleTab(delta) => intents.cycle_tab = Some(delta),
            UiCommand::StartNew(kind) => intents.start_new = Some(kind),
            UiCommand::InspectExample(example) => intents.inspect_example = Some(example),
            UiCommand::OpenRecent(path) => intents.open_recent = Some(path),
            UiCommand::RemoveRecent(path) => intents.remove_recent.push(path),
            UiCommand::AnswerUnsaved(answer) => intents.unsaved_answer = Some(answer),
            UiCommand::MarkEdit(edit) => self.mark_edit(edit),
            UiCommand::AnswerMeshUnits(answer) => {
                if self.answer_mesh_units(answer) {
                    intents.persist_settings = true;
                }
            }
            UiCommand::AnswerSaveOver(answer) => {
                let outcome = self.answer_save_over(answer);
                if outcome.settings_changed {
                    intents.persist_settings = true;
                }
                if outcome.go_on.is_some() {
                    intents.after_save_over = outcome.go_on;
                }
            }
            UiCommand::DismissFileNotice => self.session.file.safety.newer_notice = false,
            UiCommand::RestoreUnsaved => self.answer_unsaved_in_log(true),
            UiCommand::DiscardUnsaved => self.answer_unsaved_in_log(false),
        }
    }

    pub(crate) fn create_new_body(&mut self) {
        let body_id = self.session.document.create_body(None);
        if let Some(body) = self.session.document.body(body_id) {
            app_log::info(format!("Created {}", body.name));
        } else {
            app_log::info(format!("Created body {:?}", body_id));
        }
        self.session.active_body_id = Some(body_id);
        self.session.active_document_object = None;
        self.session.selection.tree = Some(TreeItemId::Body(body_id));
        self.session.selection.body = Some(body_id.0);
        self.session.journal.label_next("Create body");
        self.close_gesture();
    }

    /// End the active workbench's editing session (e.g. Exit Sketch Mode)
    /// and drop the edited feature from the active-object slot so the
    /// workbench doesn't immediately re-enter editing on the next event.
    /// When the editing flow was started from another workbench (a new
    /// sketch made from a solid bench), jump back to it.
    pub(crate) fn finish_active_workbench_editing(&mut self) {
        self.settle_card();
        let wb_id = self.session.active_workbench.0.clone();
        let edited = self
            .registry
            .workbench(&wb_id)
            .ok()
            .and_then(|wb| wb.editing_feature());
        let params = self.interaction_ctx_params();
        if let Some(((), outcome)) =
            self.with_workbench_ctx(&wb_id, params, |wb, ctx| wb.finish_editing(ctx))
        {
            self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
        }
        self.session.active_document_object = None;
        self.session.selection.tree = Some(TreeItemId::DocumentRoot);

        if let Some(previous) = self.session.return_workbench.take()
            && previous != self.session.active_workbench
        {
            self.switch_workbench_for_flow(previous.0);
            // Back from an edit session, what was edited stays selected, so
            // the next tool takes it without a click in the tree. The body's
            // tip stays where it is.
            if let Some(id) = edited
                && self.session.document.get_feature_meta(id).is_some()
            {
                self.session.selection.tree = Some(TreeItemId::Feature(id));
                self.session.active_document_object = Some(id);
                self.session.selection.last_select_click = None;
            }
        }
    }

    /// Repeat and explicit app.tool calls can outlive the selection that
    /// made the original button available.
    pub(crate) fn tool_blocker(&mut self, bench: &crate::WorkbenchId, id: &str) -> Option<&str> {
        let params = self.overlay_ctx_params();
        let mut ctx = params.context(&mut self.session.document, &self.registry);
        ctx.selected_face = self.session.selection.face();
        ctx.selected_faces = self.session.selection.face_refs();
        let Ok(owner) = self.registry.workbench(bench) else {
            return Some("Workbench unavailable.");
        };
        owner.tool_state(id, &ctx).reason
    }

    /// Start the last tool started again, as its button would, when its
    /// bench is the one in use.
    fn repeat_last_tool(&mut self) {
        let Some((bench, id)) = self.session.last_tool.clone() else {
            app_log::info("No tool to repeat yet");
            return;
        };
        if bench != self.session.active_workbench.0 {
            app_log::info("The last tool belongs to another workbench");
            return;
        }
        if let Some(reason) = self.tool_blocker(&bench, &id) {
            app_log::info(reason.to_owned());
            return;
        }
        let Ok(tools) = self.registry.tools_for(&bench) else {
            return;
        };
        let base = core_document::base_tool_id(&id);
        let Some(tool) = tools.iter().find(|t| t.id == base) else {
            return;
        };
        if tool.planned.is_some()
            || core_document::tool_variant(&id).is_some_and(|variant| {
                !tool
                    .variants
                    .iter()
                    .any(|v| v.id == variant && v.planned.is_none())
            })
        {
            return;
        }
        self.session.active_tool.activate(tools, tool, &id);
        self.redraw_needed = true;
    }

    /// The name the last tool goes by, for Repeat's menu entry.
    pub(crate) fn last_tool_label(&self) -> Option<String> {
        let (bench, id) = self.session.last_tool.as_ref()?;
        if *bench != self.session.active_workbench.0 {
            return None;
        }
        let tool = self
            .registry
            .tools_for(bench)
            .ok()?
            .iter()
            .find(|t| t.id == core_document::base_tool_id(id))?;
        let variant = id
            .split_once(':')
            .and_then(|(_, v)| tool.variants.iter().find(|x| x.id == v));
        Some(match variant {
            Some(v) => format!("{} · {}", tool.label, v.label),
            None => tool.label.clone(),
        })
    }

    /// Host-driven workbench switch (create-sketch flow, return-on-finish).
    /// Remembers the outgoing workbench as the return target when jumping
    /// into an edit-session bench so finishing can jump back.
    pub(crate) fn switch_workbench_for_flow(&mut self, target: crate::WorkbenchId) {
        if self.session.active_workbench.0 == target {
            return;
        }
        if self.registry.is_modal(&target) {
            self.session.return_workbench = Some(self.session.active_workbench.clone());
            // The face or body picked to start the session has done its
            // work: left painted, it would cover what is edited on it.
            self.session.selection.clear_view();
        }
        let old = self.session.active_workbench.0.clone();
        self.keep_or_return_view(&old, &target);
        self.call_workbench_deactivate(&old);
        self.session.active_workbench = ActiveWorkbench(target.clone());
        self.session.active_tool = Default::default();
        self.call_workbench_activate(&target);
    }

    /// An edit session's view: kept as the view stands when a bench of edit
    /// sessions takes over from one that is not (before the session turns
    /// the view onto what it edits), and gone back to when one that is not
    /// takes over again.
    pub(crate) fn keep_or_return_view(
        &mut self,
        from: &crate::WorkbenchId,
        to: &crate::WorkbenchId,
    ) {
        match (self.registry.is_modal(from), self.registry.is_modal(to)) {
            (false, true) => {
                self.session.view.before_edit = Some(self.session.view.camera.kept_view());
            }
            (true, false) => {
                if let Some(view) = self.session.view.before_edit.take() {
                    self.session
                        .view
                        .camera
                        .return_to_view(&view, &self.user_settings.camera);
                }
            }
            _ => {}
        }
    }

    /// View › Link split cameras: unlinked, the side pane starts where the
    /// viewport's camera stands and moves on its own from there.
    pub(crate) fn toggle_split_link(&mut self) {
        self.session.view.side_camera = match self.session.view.side_camera.take() {
            Some(_) => None,
            None => Some(
                self.session
                    .view
                    .camera
                    .detached(&self.user_settings.camera),
            ),
        };
        self.redraw_needed = true;
    }

    /// A Ctrl-click on a feature's row: the feature joins the tree's
    /// selection, or leaves it. The selected row stays where it is, so its
    /// body's tip does not move; taking the selected row itself out hands
    /// the selection to the feature added last.
    fn toggle_tree_feature(&mut self, feature: core_document::FeatureId) {
        let Some(TreeItemId::Feature(primary)) = self.session.selection.tree else {
            self.apply_tree_selection(TreeItemId::Feature(feature));
            return;
        };
        let mut also = self.session.selection.tree_also().to_vec();
        if feature == primary {
            if let Some(next) = also.pop() {
                self.apply_tree_selection(TreeItemId::Feature(next));
                self.session.selection.tree_also = Some((TreeItemId::Feature(next), also));
            }
            return;
        }
        match also.iter().position(|f| *f == feature) {
            Some(at) => {
                also.remove(at);
            }
            None => also.push(feature),
        }
        self.session.selection.tree_also = Some((TreeItemId::Feature(primary), also));
    }

    /// Suppress or unsuppress every feature of the tree's selection, as one
    /// undo step, recorded as a `doc.suppress` per feature.
    fn suppress_features(&mut self, features: &[core_document::FeatureId], suppressed: bool) {
        crate::app::scripts::suppress_all(&mut self.session.document, features, suppressed);
        self.record_calls(
            features
                .iter()
                .map(|f| crate::app::scripts::suppress_call(*f, suppressed))
                .collect(),
        );
        self.session.journal.label_next(if suppressed {
            "Suppress features"
        } else {
            "Unsuppress features"
        });
        self.close_gesture();
    }

    pub(crate) fn apply_tree_selection(&mut self, selection: TreeItemId) {
        self.session.tools.similar = None;
        if self.session.tools.repair.is_some() {
            self.session.selection.clear_view();
        }
        self.session.select_row(selection);
        if self.session.tools.repair.is_some() {
            return;
        }
        if self.user_settings.history_follows_selection
            && let TreeItemId::Feature(id) = selection
        {
            self.move_in_time_to(id);
        }
    }

    /// Show `feature`'s body as it stands at `feature`: the body's tip
    /// moves there (off it for the last feature). Later features draw
    /// muted and a new feature goes in right there. Moving through history
    /// this way is not an undo step. A mesh body has no
    /// history to move through: what sits on it (a scan's measurements)
    /// stays whole whichever row is selected.
    pub(crate) fn move_in_time_to(&mut self, feature: core_document::FeatureId) {
        let document = &self.session.document;
        let Some(body) = document.get_feature_meta(feature).and_then(|n| n.body) else {
            return;
        };
        let last = document
            .feature_tree()
            .all_nodes()
            .filter(|(_, n)| n.body == Some(body))
            .max_by_key(|(id, n)| (n.seq, **id))
            .map(|(id, _)| *id);
        self.set_body_tip(body, (last != Some(feature)).then_some(feature));
    }

    /// Show `body` with its whole history built: the tip goes off every
    /// feature, as selecting its last would leave it.
    pub(crate) fn move_tip_to_end(&mut self, body: core_document::BodyId) {
        self.set_body_tip(body, None);
    }

    /// Stop `body`'s build at `tip` (the whole history when `None`), with
    /// no undo step of its own.
    fn set_body_tip(&mut self, body: core_document::BodyId, tip: Option<core_document::FeatureId>) {
        let document = &mut self.session.document;
        let now = document.body(body).map(|b| b.tip);
        if document.is_mesh_body(body) || now.is_none_or(|now| now == tip) {
            return;
        }
        crate::app::scripts::set_body_tip(document, &self.registry, body, tip);
        self.close_gesture();
    }

    /// A double click on a row: a feature opens for editing in the bench
    /// that claims its kind (a sketch in the sketcher, a solid feature or
    /// datum in its bench's task panel), through `BenchFeatures::edit_feature`.
    /// A single click only selects.
    pub(crate) fn apply_tree_activation(&mut self, item: TreeItemId) {
        let TreeItemId::Feature(id) = item else {
            // A body or an imported part: the whole body is the selection,
            // the same answer the row's menu gives.
            if matches!(item, TreeItemId::Body(_) | TreeItemId::ImportedObject(_)) {
                self.apply_tree_selection(item);
            }
            return;
        };
        let Some(node) = self.session.document.get_feature_meta(id) else {
            return;
        };
        let kind = node.workbench_id.clone();
        self.apply_tree_selection(item);
        // The bench that claimed the feature's kind edits it: it becomes
        // active, finds the feature as the active document object and is
        // asked to edit it. A kind no bench claims is only selected.
        let Some(owner) = self.registry.owner_id_of(&kind).cloned() else {
            return;
        };
        if self.session.active_workbench.0 != owner {
            self.switch_workbench_for_flow(owner.clone());
        }
        self.session.active_document_object = Some(id);
        let params = self.interaction_ctx_params();
        if let Some(((), outcome)) =
            self.with_workbench_ctx(&owner, params, |wb, ctx| wb.edit_feature(ctx, id))
        {
            self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
        }
    }

    /// Point input `key` of `feature` at `to` through the bench that claims
    /// the feature's kind: one undo step, what went wrong in the log.
    fn set_feature_reference(
        &mut self,
        feature: core_document::FeatureId,
        key: &str,
        to: core_document::ReferenceChoice,
    ) {
        let Some(kind) = self
            .session
            .document
            .get_feature_meta(feature)
            .map(|n| n.workbench_id.clone())
        else {
            return;
        };
        let Some(owner) = self.registry.owner_id_of(&kind).cloned() else {
            return;
        };
        let params = self.interaction_ctx_params();
        let Some((done, outcome)) = self.with_workbench_ctx(&owner, params, |wb, ctx| {
            wb.set_reference(ctx, feature, key, to)
        }) else {
            return;
        };
        self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
        match done {
            Ok(()) => {
                self.session.journal.label_next(format!("Change {key}"));
                self.close_gesture();
            }
            Err(why) => app_log::warn(format!("Could not change the {key}: {why}")),
        }
    }

    /// Log why a change the UI asked for was refused.
    fn log_refusal(done: Result<(), core_document::CommandError>) {
        if let Err(why) = done {
            app_log::warn(why.to_string());
        }
    }

    /// Show or hide what a tree row stands for (`scripts::set_item_visible`,
    /// as a script without a window does); a hidden body is not what the
    /// next click acts on.
    pub(crate) fn set_tree_item_visible(
        &mut self,
        item: TreeItemId,
        visible: bool,
    ) -> Result<(), core_document::CommandError> {
        let bodies =
            crate::app::scripts::set_item_visible(&mut self.session.document, item, visible)?;
        if !visible {
            for body in bodies {
                self.session.deselect_body(body);
            }
        }
        let what = match item {
            TreeItemId::Note(_) => "note",
            TreeItemId::Feature(_) => "feature",
            _ => "body",
        };
        let verb = if visible { "Show" } else { "Hide" };
        self.session.journal.label_next(format!("{verb} {what}"));
        self.close_gesture();
        Ok(())
    }

    /// Delete what a tree row stands for (`scripts::delete_item`, the same
    /// deletion a script makes without a window), then let go of what the
    /// view held on whatever went.
    pub(crate) fn delete_tree_item(
        &mut self,
        item: TreeItemId,
    ) -> Result<(), core_document::CommandError> {
        let name = match item {
            TreeItemId::Body(body) => self.session.document.body(body).map(|b| b.name.clone()),
            _ => None,
        };
        let params = self.interaction_ctx_params();
        let deleted = crate::app::scripts::delete_item(
            &mut self.session.document,
            &mut self.registry,
            item,
            params,
        )?;
        if let Some(outcome) = deleted.outcome {
            self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
        }
        for body in &deleted.bodies {
            self.session.forget_body(*body);
        }
        // Anything pointing at a feature that went now points at nothing.
        if self
            .session
            .active_document_object
            .is_some_and(|id| self.session.document.get_feature_meta(id).is_none())
        {
            self.session.active_document_object = None;
        }
        if !matches!(item, TreeItemId::Feature(_)) {
            self.session.selection.tree = Some(TreeItemId::DocumentRoot);
        }
        self.session.journal.label_next(deleted.label);
        self.close_gesture();
        match item {
            TreeItemId::Feature(_) => app_log::info("Deleted feature"),
            TreeItemId::Body(_) => app_log::info(format!(
                "Deleted `{}` and everything on it",
                name.as_deref().unwrap_or("body")
            )),
            _ => {}
        }
        Ok(())
    }

    /// A change a body menu asked for, one undo step, run as the command
    /// a script would call.
    pub(super) fn apply_body_edit(
        &mut self,
        body: core_document::BodyId,
        edit: crate::contract::BodyEdit,
    ) {
        use crate::contract::BodyEdit;
        let (id, args) = crate::app::scripts::body_edit_call(body, &edit);
        let args = match args {
            serde_json::Value::Object(map) => map,
            _ => return,
        };
        let answer = crate::app::scripts::document_command(
            id,
            &args,
            &mut self.session.document,
            &self.registry,
            self.session.file.path.as_deref(),
        );
        let result = match answer {
            Some(Ok(result)) => result,
            Some(Err(why)) => {
                app_log::warn(format!("{why}"));
                return;
            }
            None => return,
        };
        let label = match edit {
            BodyEdit::Frozen(true) => "Freeze body",
            BodyEdit::Frozen(false) => "Thaw body",
            BodyEdit::Scan(true) => "Use as scan",
            BodyEdit::Scan(false) => "Not a scan",
            BodyEdit::Selectable(selectable) => {
                if !selectable {
                    self.session.deselect_body(body);
                }
                "Body selectability"
            }
            BodyEdit::LinkedCopy => {
                if let Some(copy) = result.as_str().and_then(|s| uuid::Uuid::parse_str(s).ok()) {
                    self.session.selection.tree =
                        Some(TreeItemId::Body(core_document::BodyId(copy)));
                }
                "Linked copy"
            }
            BodyEdit::Recompute => {
                app_log::info("Rebuilding the body");
                return;
            }
            BodyEdit::PrintOn(crate::contract::PrintOn::Face(_)) => "Print on this face",
            BodyEdit::PrintOn(crate::contract::PrintOn::Direction(_)) => "Print orientation",
            BodyEdit::PrintOn(crate::contract::PrintOn::AsModelled) => "Print as modelled",
            BodyEdit::PrintOn(crate::contract::PrintOn::Auto) => "Print on its best face",
        };
        self.session.journal.label_next(label);
        self.close_gesture();
    }

    /// Make the picture at `path` texture `index` of `body`'s pattern: the
    /// file kept in the document, its grey levels the heights.
    pub(crate) fn use_texture_picture(
        &mut self,
        body: core_document::BodyId,
        index: usize,
        path: &std::path::Path,
    ) {
        let bytes = match app_platform::read(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                app_log::error(format!("Could not read {}: {err}", path.display()));
                return;
            }
        };
        if let Err(err) = surface_texture::HeightMap::from_image(&bytes, 16) {
            app_log::error(format!(
                "{} is not a picture printCAD reads: {err}",
                path.display()
            ));
            return;
        }
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| "png".to_string());
        let document = &mut self.session.document;
        let mut textures = document
            .body(body)
            .map(|b| b.textures.clone())
            .unwrap_or_default();
        let Some(texture) = textures.get_mut(index) else {
            return;
        };
        let asset = document.add_asset_with_data(
            core_document::AssetReference::new(
                format!("assets/texture-{}.{extension}", uuid::Uuid::new_v4()),
                core_document::AssetType::Other,
                serde_json::json!({
                    "kind": "texture picture",
                    "file": path.file_name().map(|n| n.to_string_lossy()),
                }),
            ),
            bytes,
        );
        texture.texture.pattern = surface_texture::Pattern::Image { asset };
        document.set_body_textures(body, textures);
        app_log::info(format!("Texture picture: {}", path.display()));
    }

    /// Read `body`'s shape from `path`, as `doc.replace_shape` does: one
    /// step of history, recorded as that command.
    pub(crate) fn replace_shape_from(
        &mut self,
        body: core_document::BodyId,
        path: &std::path::Path,
    ) {
        let args =
            serde_json::json!({"body": body.0.to_string(), "path": path.display().to_string()});
        let serde_json::Value::Object(args) = args else {
            return;
        };
        let answer = crate::app::scripts::document_command(
            "doc.replace_shape",
            &args,
            &mut self.session.document,
            &self.registry,
            self.session.file.path.as_deref(),
        );
        match answer {
            Some(Ok(result)) => {
                self.record_calls(vec![core_document::Recorded {
                    id: "doc.replace_shape".into(),
                    args,
                    result,
                }]);
                self.session.journal.label_next("Replace shape");
                self.close_gesture();
            }
            Some(Err(why)) => app_log::warn(format!("{why}")),
            None => {}
        }
    }

    /// Give `feature` the formulas of another, where it has the same
    /// parameters.
    fn paste_formulas(
        &mut self,
        feature: core_document::FeatureId,
        formulas: std::collections::BTreeMap<String, String>,
    ) {
        let keys: Vec<String> = self
            .session
            .document
            .get_feature_meta(feature)
            .map(|n| self.registry.parameters(n))
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.key)
            .collect();
        let mut pasted = 0;
        for (key, formula) in formulas {
            if keys.contains(&key)
                && self
                    .session
                    .document
                    .set_feature_formula(feature, key, Some(formula))
                    .is_ok()
            {
                pasted += 1;
            }
        }
        if pasted == 0 {
            app_log::warn("No formula fits that feature");
            return;
        }
        app_log::info(format!(
            "Pasted {pasted} formula{}",
            if pasted == 1 { "" } else { "s" }
        ));
        self.session.journal.label_next("Paste formulas");
        self.close_gesture();
    }

    /// Apply a history context-menu action from the feature tree.
    fn apply_tree_feature_command(
        &mut self,
        feature: core_document::FeatureId,
        command: TreeFeatureCommand,
    ) {
        let body = self
            .session
            .document
            .get_feature_meta(feature)
            .and_then(|n| n.body);
        match command {
            TreeFeatureCommand::Suppress(suppressed) => {
                crate::app::scripts::suppress(&mut self.session.document, feature, suppressed);
                self.session.journal.label_next("Suppress feature");
                self.close_gesture();
            }
            TreeFeatureCommand::SetVisible(visible) => {
                Self::log_refusal(
                    self.set_tree_item_visible(TreeItemId::Feature(feature), visible),
                );
            }
            TreeFeatureCommand::MoveNextTo { target, before } => {
                // The bench that claimed the kind may place it its own way,
                // or refuse; passed over, it moves in its body's history.
                let owner = self
                    .session
                    .document
                    .get_feature_meta(feature)
                    .and_then(|n| self.registry.owner_id_of(&n.workbench_id).cloned());
                if let Some(owner) = owner {
                    let params = self.interaction_ctx_params();
                    if let Some((true, outcome)) =
                        self.with_workbench_ctx(&owner, params, |wb, ctx| {
                            wb.feature_dropped(ctx, feature, target, before)
                        })
                    {
                        self.apply_hook_outcome(
                            outcome,
                            crate::app::workbench_host::HookSite::Interaction,
                        );
                        self.session.journal.label_next("Move feature");
                        self.close_gesture();
                        return;
                    }
                }
                let Some(after) =
                    crate::app::scripts::drop_place(&self.session.document, target, before)
                else {
                    app_log::warn("Cannot move: the two features are not in one body");
                    return;
                };
                match crate::app::scripts::move_after(&mut self.session.document, feature, after) {
                    Ok(()) => {
                        let mut args = serde_json::json!({"id": feature.0.to_string()});
                        if let Some(after) = after {
                            args["after"] = serde_json::json!(after.0.to_string());
                        }
                        self.record_calls(vec![core_document::Recorded {
                            id: "doc.move_after".into(),
                            args: match args {
                                serde_json::Value::Object(map) => map,
                                _ => Default::default(),
                            },
                            result: serde_json::Value::Null,
                        }]);
                        self.session.journal.label_next("Reorder history");
                        self.close_gesture();
                        app_log::info("Reordered build history");
                    }
                    Err(why) => app_log::warn(format!("Cannot move: {why}")),
                }
            }
            TreeFeatureCommand::MoveUp | TreeFeatureCommand::MoveDown => {
                let up = command == TreeFeatureCommand::MoveUp;
                match crate::app::scripts::move_in_history(&mut self.session.document, feature, up)
                {
                    Ok(()) => {
                        self.session.journal.label_next("Reorder history");
                        self.close_gesture();
                        app_log::info("Reordered build history");
                    }
                    Err(why) => app_log::warn(format!("Cannot move: {why}")),
                }
            }
            TreeFeatureCommand::SetTip | TreeFeatureCommand::ClearTip => {
                if body.is_none() {
                    return;
                }
                let tip = (command == TreeFeatureCommand::SetTip).then_some(feature);
                if crate::app::scripts::set_tip(
                    &mut self.session.document,
                    &self.registry,
                    feature,
                    tip,
                )
                .is_err()
                {
                    return;
                }
                if tip.is_some() {
                    self.session
                        .select_level(crate::contract::SelectionLevel::Row(TreeItemId::Feature(
                            feature,
                        )));
                }
                self.session.journal.label_next("Move tip");
                self.close_gesture();
            }
        }
    }
}

impl PrintCadApp {
    /// A fresh document from a start-page card: one body in the landing
    /// bench, plus an XY sketch open for editing when asked, or one of the
    /// shipped examples.
    fn start_new_document(&mut self, kind: StartKind) {
        let walkthrough = kind == StartKind::ExportWalkthrough;
        let kind = if walkthrough {
            StartKind::Example(crate::contract::Example::DesignWorkflow)
        } else {
            kind
        };
        // The blank document first: it may be a new tab, and the bench
        // switch below belongs to that tab.
        self.reset_to_new_document();
        self.session.file.export_when_ready = walkthrough;
        let part = self.landing_workbench();
        if self.session.active_workbench != part {
            let old = self.session.active_workbench.0.clone();
            self.call_workbench_deactivate(&old);
            self.session.active_workbench = part.clone();
            self.call_workbench_activate(&part.0);
        }
        self.session.return_workbench = None;
        self.session.view.before_edit = None;
        if kind == StartKind::Coupon {
            match workbenches::coupon(
                &mut self.session.document,
                &workbenches::CouponSizes::default(),
            ) {
                Ok(c) => {
                    self.session.active_body_id = Some(c.body);
                    self.apply_tree_selection(TreeItemId::Body(c.body));
                }
                Err(err) => app_log::error(format!("Coupon: {err}")),
            }
            crate::app::crash::forget(self.session.tab);
            return;
        }
        if let StartKind::Example(example) = kind {
            self.open_example(example, false);
            crate::app::crash::forget(self.session.tab);
            return;
        }
        self.create_new_body();
        match kind {
            StartKind::Bench { workbench, command } => {
                self.switch_workbench_for_flow(workbench.clone());
                self.run_bench_command(workbench, &command, core_document::MenuScope::StartPage);
            }
            StartKind::Landing
            | StartKind::ExportWalkthrough
            | StartKind::Coupon
            | StartKind::Example(_) => {}
        }
        // What the card made is no call: a crash replays from it as made.
        crate::app::crash::forget(self.session.tab);
    }

    /// Validate before changing selection or entering an editor: an open
    /// menu cannot act on a replacement mesh or an unrelated selection.
    fn viewport_face_action(
        &mut self,
        target: crate::contract::ViewportFaceTarget,
        action: crate::contract::ViewportFaceAction,
    ) {
        use crate::contract::ViewportFaceAction;

        if self
            .session
            .viewport_menu
            .as_ref()
            .and_then(|menu| menu.face_target)
            != Some(target)
            || self.session.task_open
            || self.registry.is_modal(&self.session.active_workbench.0)
            || self.current_file_read_only()
            || self.session.jobs.links.read_only.contains(&target.body)
            || !target.is_current(&self.session.document)
        {
            return;
        }
        match &action {
            ViewportFaceAction::EditOwner(owner) => {
                if target.editable_owner(&self.session.document, &self.registry) != Some(*owner) {
                    return;
                }
            }
            ViewportFaceAction::NewDirectEdit { workbench, id } => {
                if !self
                    .registry
                    .menu_items(&target.scope(), &self.session.document)
                    .iter()
                    .any(|(bench, entry)| bench == workbench && entry.id == *id && entry.enabled)
                {
                    return;
                }
            }
        }
        if !self.select_viewport_menu_face(target) {
            return;
        }
        self.session.viewport_menu = None;
        match action {
            ViewportFaceAction::EditOwner(owner) => {
                self.apply_tree_activation(TreeItemId::Feature(owner));
            }
            ViewportFaceAction::NewDirectEdit { workbench, id } => {
                self.run_bench_command(workbench, &id, target.scope());
            }
        }
        self.redraw_needed = true;
    }

    /// Run one of a bench's menu entries. A feature the bench made the
    /// active object becomes the tree selection, as a tree click would.
    pub(crate) fn run_bench_command(
        &mut self,
        workbench: core_document::WorkbenchId,
        id: &str,
        scope: core_document::MenuScope,
    ) {
        let before = self.session.active_document_object;
        let params = self.interaction_ctx_params();
        let Some((known, outcome)) =
            self.with_workbench_ctx(&workbench, params, |wb, ctx| wb.on_command(id, &scope, ctx))
        else {
            return;
        };
        self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
        if !known {
            app_log::warn(match scope {
                core_document::MenuScope::EditMenu => {
                    "Nothing here to cut, copy or paste".to_string()
                }
                _ => format!("{} offers no command `{id}`", workbench.as_str()),
            });
        }
        if self.session.active_document_object != before
            && let Some(feature) = self.session.active_document_object
        {
            self.session.selection.tree = Some(TreeItemId::Feature(feature));
        }
    }
}

impl PrintCadApp {
    /// The bodies Isolate shows: those selected in the view, else those
    /// of the tree's selection (every body of a component, the bodies of
    /// the features Ctrl-clicked beside it).
    pub(super) fn bodies_to_isolate(&self) -> Vec<core_document::BodyId> {
        use crate::contract::TreeItemId;
        if self.session.selection.body.is_some() {
            let mut bodies: Vec<core_document::BodyId> = self
                .session
                .selection
                .earlier_bodies
                .iter()
                .copied()
                .chain(self.session.selection.body)
                .map(core_document::BodyId)
                .collect();
            bodies.dedup();
            return bodies;
        }
        let document = &self.session.document;
        let mut bodies = match self.session.selection.tree {
            Some(TreeItemId::Component(id)) => document.component_bodies(id),
            _ => self.selected_body_for_isolate().into_iter().collect(),
        };
        for feature in self.session.selection.tree_also.iter().flat_map(|(_, f)| f) {
            if let Some(body) = document.get_feature_meta(*feature).and_then(|n| n.body)
                && !bodies.contains(&body)
            {
                bodies.push(body);
            }
        }
        bodies
    }

    /// The body Hide others keeps: the one selected in the view, else the
    /// body of the tree's selection.
    fn selected_body_for_isolate(&self) -> Option<core_document::BodyId> {
        use crate::contract::TreeItemId;
        if let Some(body) = self.session.selection.body {
            return Some(core_document::BodyId(body));
        }
        match self.session.selection.tree? {
            TreeItemId::Body(body) => Some(body),
            TreeItemId::Feature(f) => self.session.document.get_feature_meta(f)?.body,
            TreeItemId::ImportedObject(id) => self.session.document.body_of_imported_object(id),
            TreeItemId::Component(id) => {
                self.session.document.component_bodies(id).first().copied()
            }
            TreeItemId::Notes(body) => Some(body),
            TreeItemId::Note(id) => self.session.document.note(id).map(|(b, _)| b),
            TreeItemId::Array(id) => self.session.document.copy_array(id).map(|a| a.source),
            TreeItemId::DocumentRoot => None,
        }
    }

    /// Set one of a feature's numbers: a formula is kept as typed; a value
    /// takes any formula away and goes into the feature's data, settled
    /// by its bench (a sketch solves), with what depends on it marked.
    pub(crate) fn set_parameter(
        &mut self,
        feature: core_document::FeatureId,
        parameter: &core_document::Parameter,
        edit: ui_kit::widgets::FormulaEdit,
    ) {
        use ui_kit::widgets::FormulaEdit;
        let doc = &mut self.session.document;
        match edit {
            FormulaEdit::Formula(text) => {
                if let Err(why) =
                    doc.set_feature_formula(feature, parameter.key.clone(), Some(text))
                {
                    app_log::warn(why.to_string());
                }
            }
            FormulaEdit::Value(v) => {
                if let Err(why) = self
                    .registry
                    .set_parameter_value(doc, feature, parameter, v)
                {
                    app_log::warn(why);
                }
            }
        }
        self.session
            .journal
            .label_next(format!("Set {}", parameter.label.to_lowercase()));
        self.close_gesture();
    }
}

impl PrintCadApp {
    /// A variable set with the first free name of Variables, Variables 2 …
    fn new_variable_set(&mut self) {
        let doc = &mut self.session.document;
        let name = (1..)
            .map(|n| match n {
                1 => "Variables".to_string(),
                n => format!("Variables {n}"),
            })
            .find(|name| !doc.has_object_named(name))
            .expect("a free name");
        match doc.add_variable_set(&name) {
            Ok(id) => {
                self.apply_tree_selection(crate::contract::TreeItemId::Feature(id));
                self.record_calls(vec![core_document::Recorded {
                    id: "var.new".to_string(),
                    args: serde_json::json!({"name": name})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                    result: serde_json::json!(id.0.to_string()),
                }]);
                self.session.journal.label_next("New variable set");
                self.close_gesture();
            }
            Err(why) => app_log::warn(why),
        }
    }

    fn finish_variable_edit(&mut self, done: Result<(), String>, label: String) {
        match done {
            Ok(()) => {
                self.session.journal.label_next(label);
                self.close_gesture();
            }
            Err(why) => app_log::warn(why),
        }
    }
}

impl PrintCadApp {
    /// Apply an edit of the configurations table as one undo step.
    fn apply_config_edit(&mut self, edit: crate::contract::ConfigEdit) {
        use crate::contract::ConfigEdit;
        let doc = &mut self.session.document;
        let (done, label) = match &edit {
            ConfigEdit::NewTable => {
                match doc.add_configurations_table() {
                    Ok(id) => {
                        self.session.journal.label_next("New configurations table");
                        self.close_gesture();
                        self.apply_tree_selection(crate::contract::TreeItemId::Feature(id));
                    }
                    Err(why) => app_log::warn(why),
                }
                return;
            }
            ConfigEdit::New { name, like } => (
                doc.add_configuration(name, like.as_deref()),
                format!("Add {name}"),
            ),
            ConfigEdit::Remove(name) => (doc.remove_configuration(name), format!("Remove {name}")),
            ConfigEdit::Rename { name, to } => {
                (doc.rename_configuration(name, to), format!("Rename {name}"))
            }
            ConfigEdit::AddVariable(v) => (
                doc.add_configuration_column(v),
                "Configure a variable".to_string(),
            ),
            ConfigEdit::RemoveVariable(v) => (
                doc.remove_configuration_column(v),
                "Stop configuring a variable".to_string(),
            ),
            ConfigEdit::Set {
                name,
                variable,
                value,
            } => (
                doc.set_configuration_value(name, variable, value),
                format!("Set {variable} in {name}"),
            ),
            ConfigEdit::LeaveOut { name, bodies } => (
                doc.set_configuration_left_out(name, bodies.clone()),
                format!("Leave bodies out of {name}"),
            ),
            ConfigEdit::Activate(name) => (
                doc.activate_configuration(name.as_deref()),
                match name {
                    Some(name) => format!("Switch to {name}"),
                    None => "No configuration".to_string(),
                },
            ),
        };
        self.finish_variable_edit(done, label);
    }
}
