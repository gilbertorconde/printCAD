//! Document file I/O: open/save/dialog plumbing and shared helpers.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};

use crate::app::view_fit::{aabb_fit_center_radius, document_imported_aabb};
use crate::contract::TreeItemId;
use crate::{Document, PrintCadApp};
pub(crate) use file_session::document_name_from_file_name;

/// A document read from a file, made ready to build: its features' saved
/// dirty flags are the saving run's, so every bench marks its own features
/// due and they build again here, a feature that failed then failing again
/// with its error, the solid saved standing in until the builds land. It
/// is unedited.
pub(crate) fn opened(
    registry: &core_document::DocumentService,
    mut document: Document,
) -> Document {
    registry.invalidate_all(&mut document);
    document.mark_clean();
    document
}

/// A document read from `path`, made ready as [`opened`] does and named
/// after the file.
pub(crate) fn opened_from(
    registry: &core_document::DocumentService,
    document: Document,
    path: &Path,
) -> Document {
    let mut document = opened(registry, document);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    document.name_after_file(document_name_from_file_name(file_name));
    document
}

/// The on-disk recent list; missing or unreadable means empty.
pub(crate) fn load_recent() -> settings::recent::RecentStore {
    settings::SettingsStore::recent_file_path()
        .map(|p| settings::recent::RecentStore::load(&p))
        .unwrap_or_default()
}

/// A parsed document on its way back from the open worker.
pub(crate) struct OpenJob {
    token: u64,
    path: PathBuf,
    result: Result<Document, String>,
}

/// A packed archive on its way back from the save worker.
pub(crate) struct SaveJob {
    path: std::path::PathBuf,
    at_seq: u64,
    /// Which ops the snapshot holds, in the server's terms: the others'
    /// batches up to this sequence number and this many of its own.
    seen_seq: u64,
    sent_batches: u64,
    result: Result<Vec<u8>, String>,
}

/// How far the worker has got, shared with the UI thread.
#[derive(Default)]
pub(crate) struct SaveProgress {
    done: AtomicU64,
    total: AtomicU64,
}

impl SaveProgress {
    fn set(&self, done: u64, total: u64) {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }

    pub(crate) fn read(&self) -> Option<(u64, u64)> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.done.load(Ordering::Relaxed), total))
    }
}

pub(crate) enum FileDialogKind {
    Open,
    Save,
    SaveAs,
    /// A name for the tab's document, asked by a close, quit or Save all
    /// that goes on once the document is saved under it.
    SaveThen(file_session::Then),
    ImportStep,
    Export(kernel_ogeom::export::ExportFormat),
    /// The folder an export of a file per body writes into.
    ExportFolder,
    RunScript,
    /// Files to go with a chat's next prompt, by chat id.
    Attach(String),
    /// A file a bench made, written where the user says.
    SaveFile(Box<FileToSave>),
    /// Files a bench made, written into the folder the user picks.
    SaveFiles(Vec<(String, Vec<u8>)>),
    /// A file, or several, the user picks for a bench to read.
    BenchOpen(Box<BenchOpen>),
    /// A bench's animation, rendered and written where the user says.
    SaveAnimation(Box<crate::app::animation::Animation>),
    /// A workbench package to install.
    InstallPackage,
    /// A file whose first solid becomes the body's shape.
    ReplaceShape(core_document::BodyId),
    /// The printCAD file a linked part comes from.
    Relink(core_document::BodyId),
    /// A picture for a texture's pattern: the body and which texture.
    TexturePicture(core_document::BodyId, usize),
}

/// A file a bench asked to save: its suggested name, the dialog's filter
/// and its bytes.
pub(crate) struct FileToSave {
    pub name: String,
    pub kind: String,
    pub extension: String,
    pub contents: Vec<u8>,
}

/// What a bench asked to be handed: the request's id, the kinds of file
/// offered, and whether several may be picked.
pub(crate) struct BenchOpen {
    pub bench: core_document::WorkbenchId,
    pub id: String,
    pub kinds: Vec<(String, Vec<String>)>,
    pub multiple: bool,
}

/// The most a bench is handed of the files it asked to open, in all.
const BENCH_OPEN_LIMIT: u64 = 64 * 1024 * 1024;

/// Whether `name` is a plain file name, with no folder in it.
fn plain_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0'])
}

pub(crate) struct FileDialogResult {
    kind: FileDialogKind,
    /// What was picked: one path, or several for an attachment.
    paths: Vec<PathBuf>,
    /// The tab on screen when the dialog was asked for.
    tab: uuid::Uuid,
}

impl FileDialogKind {
    /// Whether the answer is for the document the dialog was asked from:
    /// saving, exporting or importing it, or changing one of its bodies.
    /// The rest stand apart from any tab (a document opened in a tab of
    /// its own, a script, a package, a bench's bytes already made).
    fn belongs_to_tab(&self) -> bool {
        match self {
            FileDialogKind::Save
            | FileDialogKind::SaveAs
            | FileDialogKind::SaveThen(_)
            | FileDialogKind::ImportStep
            | FileDialogKind::Export(_)
            | FileDialogKind::ExportFolder
            | FileDialogKind::BenchOpen(_)
            | FileDialogKind::ReplaceShape(_)
            | FileDialogKind::Relink(_)
            | FileDialogKind::TexturePicture(..) => true,
            FileDialogKind::Open
            | FileDialogKind::RunScript
            | FileDialogKind::Attach(_)
            | FileDialogKind::SaveFile(_)
            | FileDialogKind::SaveFiles(_)
            | FileDialogKind::SaveAnimation(_)
            | FileDialogKind::InstallPackage => false,
        }
    }
}

impl PrintCadApp {
    fn document_has_asset_files(&self) -> bool {
        self.session.document.assets().next().is_some()
    }

    /// The tab's file when the document saves to it without a name being
    /// asked: it has one, and it can be written in place.
    pub(crate) fn file_to_save_in_place(&self) -> Option<PathBuf> {
        if self.current_file_read_only() {
            return None;
        }
        self.session.file.path.clone()
    }

    /// A blank document on screen: the active tab when nothing has
    /// happened in it, a new tab beside it otherwise.
    pub(crate) fn reset_to_new_document(&mut self) {
        self.ensure_fresh_tab();
        self.session.screen = crate::contract::Screen::Workspace;
        app_log::info("New document");
    }

    /// Front the recent list with `path` and write it out.
    pub(crate) fn touch_recent(&mut self, path: &Path) {
        self.files.recent.touch(path);
        self.save_recent();
    }

    /// Remember only the directory of `path`, for files that are not
    /// documents (STEP imports).
    pub(crate) fn remember_recent_dir(&mut self, path: &Path) {
        self.files.recent.remember_dir(path);
        self.save_recent();
    }

    pub(crate) fn remove_recent(&mut self, path: &Path) {
        self.files.recent.remove(path);
        self.save_recent();
    }

    fn save_recent(&self) {
        if let Ok(recent_path) = settings::SettingsStore::recent_file_path()
            && let Err(err) = self.files.recent.save(&recent_path)
        {
            app_log::error(format!("Failed to write the recent list: {err}"));
        }
    }

    /// The server hands over opaque bytes; the client owns the parsing.
    pub(crate) fn parse_document_bytes(path: &Path, bytes: Vec<u8>) -> Result<Document> {
        let document = match path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
        {
            Some(ext) if ext == "json" => {
                serde_json::from_slice(&bytes).with_context(|| "Failed to parse document JSON")?
            }
            _ => Document::load_from_bytes(bytes)
                .with_context(|| format!("Failed to parse .prtcad document {}", path.display()))?,
        };
        Ok(document)
    }

    /// Replace the in-memory document after a successful load (UI thread).
    fn apply_opened_document(&mut self, path: PathBuf, document: Document) {
        // The connection already serves the opened file, which the
        // outgoing document's unsent ops do not describe: they leave with
        // it.
        self.session.document = opened_from(&self.registry, document, &path);
        self.session.file.links_from = path.parent().map(Path::to_path_buf);
        self.session.file.path = Some(path.clone());
        // The chats kept with the file come back, resting until shown.
        self.restore_chats();
        self.session.active_document_object = None;
        self.session.active_body_id = None;
        self.session.selection.tree = Some(TreeItemId::DocumentRoot);
        self.session.selection.body = None;

        self.session.document.mark_clean();
        self.touch_recent(&path);
        self.session.screen = crate::contract::Screen::Workspace;
        // Reframe on the imported meshes' bounds, as a STEP import does, so the
        // scene bounds and the automatic near/far planes agree with the view;
        // keeping the old eye and target would clip the model at the margins.
        // Framed now, and again once the workspace's viewport is laid out
        // and the bodies have their geometry. A file opened before comes
        // back in the view it was left in instead.
        let restored = self.restore_kept_view(&path);
        self.session.view.fit_on_layout = !restored && !self.session.document.bodies().is_empty();
        if !restored {
            if document_imported_aabb(&self.session.document).is_some() {
                self.frame_scene();
            } else {
                self.session.view.camera.clear_scene_zoom_constraint();
                self.session
                    .view
                    .camera
                    .clamp_focal_to_settings(&self.user_settings.camera);
            }
        }
        // No rebase: the file and the tail the server sent after it are the
        // document as every other client on it holds it, unsaved edits and
        // all.
        self.session.journal.reset(&mut self.session.document);
        app_log::info(format!("Opened document from {}", path.display()));
        self.note_opened_file(&path);
        self.report_missing_packages();
    }

    /// Move the server connection to `socket`: the document's own daemon
    /// (one socket per file) or the session's untitled one.
    /// The old connection is flushed first so no queued write is abandoned;
    /// on failure the old connection stays and the move is only logged: a
    /// working degraded connection beats a broken fresh one.
    pub(crate) fn switch_server_to(&mut self, socket: std::path::PathBuf) {
        self.move_server(socket, false);
    }

    /// [`Self::switch_server_to`]; `saving` when the tab moves to its
    /// file's server to be saved there (`DocumentSession::move_to_server`).
    fn move_server(&mut self, socket: std::path::PathBuf, saving: bool) {
        if self.session.connection.socket == socket
            && self.session.connection.server.status().connected
        {
            return;
        }
        match crate::app::server::connect(&socket) {
            Ok(server) => {
                self.session.send_outbox();
                // A save still packing names the old file: it goes to the
                // server that owns that file, not the new one.
                self.send_every_save_packing();
                self.session.move_to_server(server, socket, saving);
                app_log::info(format!(
                    "Document server: {}",
                    self.session.connection.server.name()
                ));
            }
            Err(err) => {
                app_log::warn(format!(
                    "Could not reach document daemon at {}: {err}; keeping {}",
                    socket.display(),
                    self.session.connection.server.name()
                ));
            }
        }
    }

    /// Gentle self-healing: when the connection is degraded, retry the
    /// expected socket every few seconds, starting a daemon there when
    /// none listens, and rejoin it (`DocumentSession::rejoin`): what the
    /// old connection never answered goes again, and the tab reads its
    /// file and tail back, so it holds what the server holds.
    pub(crate) fn maybe_reconnect_server(&mut self) {
        if self.session.connection.server.status().connected {
            return;
        }
        // Nobody is on the other end; stale tints would lie.
        self.session.connection.peer_presence.clear();
        let due = self
            .session
            .connection
            .last_reconnect
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(5));
        if !due {
            return;
        }
        self.session.connection.last_reconnect = Some(std::time::Instant::now());
        match crate::app::server::connect(&self.session.connection.socket.clone()) {
            Ok(server) => {
                if self.session.rejoin(server) {
                    app_log::info("Document server reconnected");
                } else {
                    app_log::warn(
                        "Document server reconnected, but the file being opened was lost with \
                         the old connection: open it again",
                    );
                }
            }
            Err(err) => {
                tracing::debug!("server reconnect attempt failed: {err}");
            }
        }
    }

    /// Import a file picked or dropped: an STL after asking its units
    /// (unless Preferences says not to ask), another mesh or a file a
    /// workbench reads at once, a STEP or IGES file through the import
    /// settings, which its meshing needs. While either question is open
    /// for another file, this one waits its turn.
    pub(crate) fn import_picked(&mut self, path: PathBuf) {
        let Some(path) = self.session.file.import_in_turn(path) else {
            return;
        };
        if crate::scans::has_no_units(&path) {
            if self.user_settings.files.ask_mesh_units {
                self.session.file.mesh_units_pending = Some(path);
            } else {
                self.imports
                    .units
                    .insert(path.clone(), self.user_settings.files.mesh_units);
                self.import_step_at(&path, self.imports.last_detail.clone());
            }
        } else if kernel_ogeom::is_mesh_file(&path)
            || self.registry.file_import_for(&path).is_some()
        {
            self.import_step_at(&path, self.imports.last_detail.clone());
        } else {
            // The import dialog is drawn on the workspace only.
            self.session.screen = crate::contract::Screen::Workspace;
            self.session.file.step_import_pending = Some((path, self.imports.last_detail.clone()));
        }
    }

    /// The answer to what units a waiting STL is in: it imports in them,
    /// and they become the answer offered next (or every STL's, when the
    /// question is turned off). Whether the settings changed.
    pub(crate) fn answer_mesh_units(
        &mut self,
        answer: Option<(kernel_api::LengthUnit, bool)>,
    ) -> bool {
        let Some(path) = self.session.file.mesh_units_pending.take() else {
            return false;
        };
        let mut changed = false;
        if let Some((unit, quiet)) = answer {
            let files = &mut self.user_settings.files;
            changed = files.mesh_units != unit || (quiet && files.ask_mesh_units);
            files.mesh_units = unit;
            files.ask_mesh_units &= !quiet;
            self.imports.units.insert(path.clone(), unit);
            self.import_step_at(&path, self.imports.last_detail.clone());
        }
        self.import_next_waiting();
        changed
    }

    /// With the tab's question answered, the files waiting behind it
    /// import in order until one asks again. When none is left here, a
    /// tab whose question is still open comes on screen.
    pub(crate) fn import_next_waiting(&mut self) {
        while let Some(path) = self.session.file.next_waiting_import() {
            self.import_picked(path);
        }
        if self.session.file.asking() {
            return;
        }
        let count = self.tabs.len();
        let asking = (1..count)
            .map(|step| (self.active_tab + step) % count)
            .find(|&index| self.session_at(index).is_some_and(|s| s.file.asking()));
        if let Some(index) = asking {
            self.switch_tab(index);
        }
    }

    /// Files named on the command line: a printCAD document opens in a
    /// tab of its own, any other file imports into a tab of its own, and
    /// the first of them ends on screen, so the questions they ask come
    /// in the order given.
    pub(crate) fn open_launch_files(&mut self, paths: Vec<PathBuf>) {
        let mut first = None;
        for path in paths {
            if crate::app::step_import::is_document(&path) {
                self.open_document_at(path);
            } else if self.imports_or_warns(&path) {
                self.ensure_fresh_tab();
                self.import_picked(path);
            } else {
                continue;
            }
            first.get_or_insert(self.active_tab);
        }
        if let Some(index) = first {
            self.switch_tab(index);
        }
    }

    /// Whether `path` is a file printCAD imports; a warning in the log
    /// when it is not.
    fn imports_or_warns(&self, path: &std::path::Path) -> bool {
        const MODELS: &[&str] = &[
            "step", "stp", "iges", "igs", "stl", "obj", "3mf", "ply", "glb", "gltf", "wrl", "vrml",
        ];
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let imports =
            MODELS.contains(&extension.as_str()) || self.registry.file_import_for(path).is_some();
        if !imports {
            app_log::warn(format!(
                "printCAD neither opens nor imports `{}`",
                path.display()
            ));
        }
        imports
    }

    /// Files dropped on the window: a printCAD document opens in a tab of
    /// its own, every model file imports into the tab dropped on, as
    /// File › Import would take it, one after another in the order given,
    /// and that tab ends on screen with the first question it asks.
    pub(crate) fn open_dropped(&mut self, paths: Vec<PathBuf>) {
        let tab = self.session.tab;
        let mut imported = false;
        for path in paths {
            if crate::app::step_import::is_document(&path) {
                self.open_document_at(path);
            } else if self.imports_or_warns(&path) {
                self.switch_to_tab(tab);
                self.import_picked(path);
                imported = true;
            }
        }
        if imported {
            self.switch_to_tab(tab);
        }
    }

    fn switch_to_tab(&mut self, tab: uuid::Uuid) {
        if let Some(index) = self.tab_index_of(tab) {
            self.switch_tab(index);
        }
    }

    pub(crate) fn open_document_at(&mut self, path: PathBuf) {
        // A file already open is that tab; otherwise it gets a blank one.
        if let Some(index) = self.tab_index_of_file(&path) {
            self.switch_tab(index);
            self.session.screen = crate::contract::Screen::Workspace;
            return;
        }
        self.ensure_fresh_tab();
        self.request_document_open(path);
    }

    /// Ask the server for a document's bytes. The load epoch rides as the
    /// request token so a response landing after File > New is ignored.
    fn request_document_open(&mut self, path: PathBuf) {
        app_log::info(format!("Opening `{}`...", path.display()));
        // The document's own daemon owns its file. Ask it, not the session
        // daemon.
        self.switch_server_to(crate::app::server::socket_for(&path));
        self.session
            .connection
            .server
            .send(core_document::server::ClientMessage::OpenDocument {
                path,
                token: self.session.connection.load_epoch,
            });
        self.session.connection.awaiting_open = true;
        self.session.connection.held_remote_ops.clear();
    }

    /// Apply everything the server answered since last frame: opened
    /// documents (parsed here: the server serves bytes, never meaning) and
    /// save completions, whose `at_seq` decides whether the document is
    /// truly clean or was edited mid-save.
    pub(crate) fn drain_server_messages(&mut self) {
        use core_document::server::ServerMessage;
        self.maybe_reconnect_server();
        for message in self.session.connection.server.poll() {
            match message {
                ServerMessage::HelloOk { .. } => {}
                ServerMessage::Peers { peers } => {
                    app_log::info(if peers == 0 {
                        "Editing alone".to_string()
                    } else {
                        format!(
                            "{peers} other editor{} on this document",
                            if peers == 1 { "" } else { "s" }
                        )
                    });
                }
                ServerMessage::Ops { seq, ops, .. } => {
                    if self.session.connection.awaiting_open
                        || self
                            .session
                            .connection
                            .skip_through
                            .is_some_and(|through| seq <= through)
                    {
                        // The Opened reply's file and the tail after it
                        // already hold every batch heard before it.
                    } else if self.session.file.open_rx.is_some() {
                        // The opened document is still being parsed; these
                        // follow its file. Applied right after it lands.
                        self.session
                            .connection
                            .held_remote_ops
                            .push(crate::app::session::Heard::Ops { seq, ops });
                    } else {
                        self.apply_remote_ops(seq, ops);
                    }
                }
                ServerMessage::Acked { seq } => {
                    if self.session.file.open_rx.is_some() {
                        // An answer to an edit sent after the open: it
                        // goes to the document being read, with the edit.
                        self.session
                            .connection
                            .held_remote_ops
                            .push(crate::app::session::Heard::Acked { seq });
                    } else {
                        self.confirm_sent(seq);
                    }
                }
                ServerMessage::PresencePeer { actor, state } => {
                    self.session.connection.peer_presence.insert(actor, state);
                }
                ServerMessage::PresenceGone { actor } => {
                    self.session.connection.peer_presence.remove(&actor);
                }
                ServerMessage::Opened {
                    token,
                    path,
                    bytes,
                    seq,
                    unsaved_lost,
                    recoverable,
                } => {
                    if token != self.session.connection.load_epoch {
                        continue;
                    }
                    if recoverable > 0 && !self.session.connection.rejoining {
                        self.offer_unsaved_in_log(recoverable);
                    }
                    let connection = &mut self.session.connection;
                    connection.awaiting_open = false;
                    if connection.rejoining && unsaved_lost {
                        // Its file and tail lack the unsaved edits this
                        // tab holds: the tab keeps its own copy.
                        connection.rejoining = false;
                        connection.skip_through = Some(seq);
                        connection.server_seq = connection.server_seq.max(seq);
                        app_log::warn(
                            "The document server restarted without the unsaved edits it held; \
                             this tab keeps its own copy, so save it to keep them",
                        );
                        continue;
                    }
                    self.start_document_parse(token, path, bytes);
                }
                ServerMessage::OpenFailed { token, path, error } => {
                    self.session.connection.held_remote_ops.clear();
                    if token != self.session.connection.load_epoch {
                        continue;
                    }
                    self.session.connection.awaiting_open = false;
                    if std::mem::take(&mut self.session.connection.rejoining) {
                        app_log::warn(format!(
                            "Could not read {} back from the document server ({error}); this \
                             tab keeps its own copy",
                            path.display()
                        ));
                        continue;
                    }
                    app_log::error(format!(
                        "Failed to open document {}: {error}",
                        path.display()
                    ));
                }
                ServerMessage::SaveCompleted { path, at_seq } => {
                    // Only call the document clean if nothing was edited
                    // while the write was in flight; otherwise those edits
                    // would be silently marked as saved.
                    if at_seq == self.session.document.mutation_seq() {
                        self.session.document.mark_clean();
                        // Saved, the tab needs no copy to come back from.
                        self.autosave.saved.remove(&self.session.tab);
                        file_session::recovery::forget(self.session.tab);
                    }
                    // The server took up the untitled log with the write.
                    self.session.connection.untitled_log = None;
                    self.session.file.path = Some(path.clone());
                    self.note_saved_file();
                    // Its chats are kept with the file it is saved as.
                    self.persist_chats();
                    self.touch_recent(&path);
                    app_log::info(format!("Saved document to {}", path.display()));
                }
                ServerMessage::SaveFailed { path, error } => {
                    app_log::error(format!("Failed to save {}: {error}", path.display()));
                }
            }
        }
    }

    pub(crate) fn save_document_at(&mut self, path: &Path) -> Result<()> {
        if app_platform::read_only(path) {
            return Err(anyhow::anyhow!(
                "{} is read-only: save the document under another name",
                path.display()
            ));
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let lowered = file_name.to_ascii_lowercase();
        self.session
            .document
            .name_after_file(document_name_from_file_name(file_name));

        let ext_lower = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        if matches!(ext_lower.as_deref(), Some("json")) && self.document_has_asset_files() {
            return Err(anyhow::anyhow!(
                "this document has embedded assets (an imported STEP or IGES file, say), which \
                 JSON cannot hold; save it as .prtcad"
            ));
        }

        // For legacy .json files, keep writing plain JSON.
        // For everything else, use the .prtcad tar-based container with optional compression.
        match path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
        {
            Some(ext) if ext == "json" => {
                let bytes = serde_json::to_vec_pretty(&self.session.document)
                    .with_context(|| "Failed to serialize document")?;
                app_platform::write(path, &bytes)
                    .with_context(|| format!("Failed to write document file {}", path.display()))?;
            }
            _ => {
                let compression = if lowered.ends_with(".prtcad.gz") || lowered.ends_with(".gz") {
                    core_document::Compression::Gzip
                } else if lowered.ends_with(".prtcad.zst") || lowered.ends_with(".zst") {
                    core_document::Compression::Zstd
                } else {
                    core_document::Compression::None
                };

                // A `.prtcad` carries every snapshot blob and the source
                // file, so packing one takes seconds on a large import,
                // long enough that it cannot happen on the UI thread. The
                // clone is cheap (payloads sit behind Arcs), a worker packs
                // the archive, and the bytes go to the server when it
                // finishes; the server owns the write itself.
                if self.session.file.path.as_deref() != Some(path) {
                    // Save As gives the document a new identity, and a new
                    // daemon to own it; an untitled tab's first save takes
                    // the log its own daemon kept there.
                    self.move_server(crate::app::server::socket_for(path), true);
                }
                self.start_document_save(path, compression);
                return Ok(());
            }
        }

        self.session.file.path = Some(path.to_path_buf());
        self.note_saved_file();
        // Its chats are kept with the file it is saved as.
        self.persist_chats();
        self.touch_recent(path);
        self.session.document.mark_clean();
        app_log::info(format!("Saved document to {}", path.display()));
        Ok(())
    }

    /// Apply a peer's batch of edits, number `seq` in the server's order.
    /// The ops are resolved effects, replayed through the same `apply_op`
    /// path the determinism tests pin, beneath this client's own edits the
    /// server has not yet confirmed (`Document::apply_server_ops`): the
    /// server ordered those later, so they stay on top. The daemon answers
    /// this client's own batches with acks, so everything here is foreign.
    /// Marking dirty is apply-side policy: it is what makes this replica
    /// re-derive the geometry the peer's edit invalidated.
    fn apply_remote_ops(&mut self, seq: u64, ops: Vec<core_document::op::DocumentOp>) {
        let connection = &mut self.session.connection;
        connection.server_seq = connection.server_seq.max(seq);
        if ops.is_empty() {
            return;
        }
        self.session.tools.agent_points.foreign_edit();
        if !self.session.document.apply_server_ops(&ops) {
            app_log::warn(
                "A peer's edit landed over one of yours not yet confirmed that cannot be \
                 rolled back; if both touched the same thing, this copy may differ",
            );
        }
        self.derive_imports(&ops);
        // Per-user undo survives foreign edits: the journal holds only this
        // user's gestures, and their inverses touch only what those touched.
        app_log::info(format!("{} remote edit(s) applied", ops.len()));
    }

    /// The document's log holds `batches` of edits a session left unsaved:
    /// offered back in a card, or brought back at once when the start
    /// page's Recover opened the file.
    fn offer_unsaved_in_log(&mut self, batches: u32) {
        let file = &mut self.session.file;
        if std::mem::take(&mut file.restore_unsaved_on_open) {
            self.answer_unsaved_in_log(true);
            return;
        }
        file.unsaved_in_log = Some(batches);
        app_log::info(format!(
            "This document's log holds {batches} unsaved edit(s) from a session that ended \
             without saving them"
        ));
    }

    /// The user's answer to the unsaved edits the document's log offered:
    /// back into the document through the server, which sends them to
    /// every copy, or let go.
    pub(crate) fn answer_unsaved_in_log(&mut self, restore: bool) {
        use core_document::server::ClientMessage;
        self.session.file.unsaved_in_log = None;
        self.session.connection.server.send(if restore {
            ClientMessage::RestoreUnsaved
        } else {
            ClientMessage::DiscardUnsaved
        });
    }

    /// Tell every tab's server the tab is done with its document, on the
    /// way out once every tab's edits were saved or let go.
    pub(crate) fn leave_servers(&mut self) {
        self.for_each_tab(|app| app.session.leave_server());
    }

    /// The server placed this client's oldest unanswered batch at `seq`.
    fn confirm_sent(&mut self, seq: u64) {
        self.session.document.confirm_sent_ops();
        let connection = &mut self.session.connection;
        connection.server_seq = connection.server_seq.max(seq);
    }

    /// The tab's file read back on a new connection
    /// (`DocumentSession::rejoin`) takes the document's place: the edits
    /// this copy sent after the open, and those not yet sent, are applied
    /// on top and stay unconfirmed, and the undo history, the view and
    /// the selection stay as they were.
    fn apply_rejoined_document(&mut self, document: Document) {
        self.session.tools.agent_points.foreign_edit();
        let mut next = opened(&self.registry, document);
        let dirty = self.session.document.metadata().dirty();
        let carried = self.session.document.carry_unconfirmed_to(&mut next);
        if dirty {
            next.mark_dirty();
        }
        self.session.document = next;
        self.derive_imports(&carried);
        app_log::info(format!(
            "Read the document back from its server; {} edit(s) of yours still on their way",
            carried.len()
        ));
    }

    /// Imports among ops applied here that this copy did not run: the op
    /// made the bodies, and their geometry is derived again from the bytes
    /// it carries.
    fn derive_imports(&mut self, ops: &[core_document::op::DocumentOp]) {
        use core_document::op::DocumentOp as Op;
        for op in ops {
            if let Op::ImportModel {
                asset,
                bytes,
                detail,
                bodies,
                ..
            } = op
            {
                // The op created the bodies; their geometry is derived state,
                // computed again from the carried bytes. The kernel import
                // is deterministic, so meshes land on the peer's
                // pre-allocated body ids by import order.
                // The kernel picks its reader by extension: stage the bytes
                // under the one the asset was imported with.
                let extension = std::path::Path::new(&asset.path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("step")
                    .to_ascii_lowercase();
                let temp = std::env::temp_dir()
                    .join(format!("printcad_remote_{}.{extension}", asset.id.simple()));
                match std::fs::write(&temp, bytes.as_slice()) {
                    Ok(()) => {
                        self.session.connection.remote_import_routes.insert(
                            temp.clone(),
                            crate::RemoteImportRoute {
                                body_ids: bodies.iter().map(|b| b.id).collect(),
                                asset_id: asset.id,
                            },
                        );
                        self.imports.owner.insert(temp.clone(), self.session.tab);
                        self.kernel_worker.request_step_import(temp, detail.clone());
                    }
                    Err(err) => {
                        app_log::error(format!("Remote import: could not stage bytes: {err}"));
                    }
                }
            }
        }
    }

    /// Tell the server what this user has selected, only when it changed.
    /// The display name is the login name.
    pub(crate) fn publish_presence(&mut self) {
        // Centimetre quantization: enough to follow a hand, coarse enough
        // that breathing on the mouse does not broadcast.
        let cursor_world = self.session.hover.world_pos.map(|p| {
            [
                (p[0] * 0.1).round() * 10.0,
                (p[1] * 0.1).round() * 10.0,
                (p[2] * 0.1).round() * 10.0,
            ]
        });
        let state = core_document::server::PresenceState {
            display_name: std::env::var("USER").unwrap_or_else(|_| "editor".to_string()),
            selected_body: self.session.selection.body,
            cursor_world,
        };
        if self.session.connection.last_sent_presence.as_ref() == Some(&state) {
            return;
        }
        self.session
            .connection
            .server
            .send(core_document::server::ClientMessage::Presence(
                state.clone(),
            ));
        self.session.connection.last_sent_presence = Some(state);
    }

    /// Parse opened bytes on a worker. Unpacking an archive costs what
    /// packing one does, so it does not belong on the UI thread either.
    fn start_document_parse(&mut self, token: u64, path: PathBuf, bytes: Vec<u8>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = app_platform::spawn("printcad-document-open", move || {
            let parsed = Self::parse_document_bytes(&path, bytes);
            let _ = tx.send(OpenJob {
                token,
                path,
                result: parsed.map_err(|err| format!("{err:#}")),
            });
        });
        match spawned {
            Ok(_) => self.session.file.open_rx = Some(rx),
            Err(err) => app_log::error(format!("Failed to start the open: {err}")),
        }
    }

    /// Take the parsed document once the worker has it.
    pub(crate) fn drain_document_opens(&mut self) {
        let Some(rx) = self.session.file.open_rx.as_ref() else {
            return;
        };
        let job = match rx.try_recv() {
            Ok(job) => job,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.session.file.open_rx = None;
                app_log::error("The open worker stopped without parsing the document");
                return;
            }
        };
        self.session.file.open_rx = None;

        // Another open may have started while this one was parsing; the
        // token says whether this document is still the one being waited on.
        if job.token != self.session.connection.load_epoch {
            return;
        }
        match job.result {
            Ok(document) => {
                if std::mem::take(&mut self.session.connection.rejoining) {
                    self.apply_rejoined_document(document);
                } else {
                    self.apply_opened_document(job.path, document);
                }
                for heard in std::mem::take(&mut self.session.connection.held_remote_ops) {
                    match heard {
                        crate::app::session::Heard::Ops { seq, ops } => {
                            self.apply_remote_ops(seq, ops);
                        }
                        crate::app::session::Heard::Acked { seq } => self.confirm_sent(seq),
                    }
                }
            }
            Err(err) => app_log::error(format!(
                "Failed to open document {}: {err}",
                job.path.display()
            )),
        }
    }

    /// Pack the archive on a worker and hand the bytes to the server when it
    /// is done.
    fn start_document_save(&mut self, path: &Path, compression: core_document::Compression) {
        // The snapshot embodies every op so far; the server clears its
        // unsaved tail when the save lands, so they go to it first.
        self.session.send_outbox();
        let mut document = self.whole_solids().into_owned();
        if let Some(folder) = path.parent() {
            document.place_links_for_file(self.session.file.links_from.as_deref(), folder);
        }
        let at_seq = self.session.document.mutation_seq();
        let seen_seq = self.session.connection.server_seq;
        let sent_batches = self.session.connection.batches_sent;
        let path = path.to_path_buf();
        let preview = self.thumbnail_shapes();
        let (forward, up) = self.session.view.camera.view_basis();
        let progress = Arc::new(SaveProgress::default());
        let worker_progress = Arc::clone(&progress);
        let (tx, rx) = std::sync::mpsc::channel();

        let spawned = app_platform::spawn("printcad-document-save", move || {
            document.set_thumbnail(doc_render::thumbnail::render(&preview, forward, up));
            let packed = document.save_to_bytes_watched(compression, &move |done, total| {
                worker_progress.set(done, total);
            });
            let _ = tx.send(SaveJob {
                path,
                at_seq,
                seen_seq,
                sent_batches,
                result: packed.map_err(|err| err.to_string()),
            });
        });
        match spawned {
            Ok(_) => {
                app_log::info(format!("Saving `{}`…", self.session.document.name()));
                self.session.file.saves.push(rx, progress);
            }
            Err(err) => app_log::error(format!("Failed to start the save: {err}")),
        }
    }

    /// The visible bodies in the colours they show in, for the preview a
    /// save carries.
    pub(crate) fn thumbnail_shapes(&self) -> Vec<doc_render::thumbnail::Shape> {
        let document = &self.session.document;
        document
            .derived()
            .imported_geometries()
            .filter(|(id, _)| document.imported_body_saved_visible(**id))
            .map(|(id, geometry)| {
                doc_render::thumbnail::preview_shape(document, *id, Arc::clone(&geometry.mesh))
            })
            .collect()
    }

    /// Send the packed archives on, in the order their saves started, as
    /// the workers have them.
    pub(crate) fn drain_document_saves(&mut self) {
        for packed in self.session.file.saves.take_packed() {
            self.send_packed_document(packed);
        }
    }

    /// Every save still packing, waited for and sent on in the order
    /// started.
    fn send_every_save_packing(&mut self) {
        for packed in self.session.file.saves.wait_all() {
            self.send_packed_document(packed);
        }
    }

    fn send_packed_document(&mut self, packed: Result<SaveJob, std::sync::mpsc::RecvError>) {
        let Ok(job) = packed else {
            app_log::error("The save worker stopped without packing the document");
            return;
        };
        match job.result {
            Ok(bytes) => {
                self.session.adopt_untitled_log();
                self.session.connection.server.send(
                    core_document::server::ClientMessage::SaveDocument {
                        path: job.path,
                        bytes,
                        at_seq: job.at_seq,
                        seen_seq: Some(job.seen_seq),
                        sent_batches: Some(job.sent_batches),
                    },
                );
            }
            Err(err) => app_log::error(format!("Failed to serialize document: {err}")),
        }
    }

    /// Every tab's saves, before the process ends (CLAUDE.md invariant),
    /// their answers taken in, so a tab whose save failed still shows its
    /// edits; and the recovery copies being written.
    pub(crate) fn wait_for_all_document_saves(&mut self) {
        self.for_each_tab(|app| {
            app.wait_for_document_saves("exit");
            app.drain_server_messages();
            app.settle_waiting_export("printCAD closed");
        });
        for job in self.autosave.jobs.drain(..) {
            job.join();
        }
        self.drain_recovery_writes();
        self.finish_export();
    }

    /// Take away the recovery copies of the tabs `forget` names, on the way
    /// out once their edits are saved or let go.
    pub(crate) fn forget_recovery_copies(&mut self, forget: impl Fn(uuid::Uuid) -> bool) {
        for slot in &self.tabs {
            if forget(slot.tab) {
                self.autosave.saved.remove(&slot.tab);
                file_session::recovery::forget(slot.tab);
            }
        }
    }

    /// How long between autosaves; `None` when off. `PRINTCAD_AUTOSAVE_SECS`
    /// shortens it, for trying it out.
    fn autosave_every(&self) -> Option<std::time::Duration> {
        let secs = std::env::var("PRINTCAD_AUTOSAVE_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(u64::from(self.user_settings.autosave_minutes) * 60);
        (secs > 0).then(|| std::time::Duration::from_secs(secs))
    }

    /// When the next autosave is due: while a tab has edits its copy lacks,
    /// or a saved tab's copy is still to be taken away. The loop wakes for
    /// it though nothing else moves.
    pub(crate) fn next_autosave(&self) -> Option<std::time::Instant> {
        let every = self.autosave_every()?;
        let stale = self.sessions().any(|session| {
            let kept = self.autosave.saved.get(&session.tab);
            if session.document.metadata().dirty() {
                kept != Some(&session.document.mutation_seq())
            } else {
                kept.is_some()
            }
        });
        stale.then(|| self.autosave.at + every)
    }

    fn drain_recovery_writes(&mut self) {
        let mut i = 0;
        while i < self.autosave.recovery.writes.len() {
            let result = match self.autosave.recovery.writes[i].2.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Err(_) => Err("Autosave worker stopped".into()),
            };
            let (tab, seq, _) = self.autosave.recovery.writes.swap_remove(i);
            if self
                .tab_session(tab)
                .is_none_or(|s| !s.document.metadata().dirty())
            {
                file_session::recovery::forget(tab);
                continue;
            }
            match result {
                Ok(()) => {
                    self.autosave.saved.insert(tab, seq);
                }
                Err(why) => self.autosave.recovery.fail(why),
            }
        }
    }

    /// Autosave: every few minutes, a copy of each tab's document edited
    /// since its last copy, packed and written on a thread of its own. A
    /// tab that is saved has its copy taken away.
    pub(crate) fn drive_autosave(&mut self) {
        self.autosave.jobs.retain(|job| !job.is_finished());
        self.drain_recovery_writes();
        if !self
            .next_autosave()
            .is_some_and(|at| at <= std::time::Instant::now())
        {
            return;
        }
        self.autosave.at = std::time::Instant::now();
        self.keep_recovery_copies();
    }

    /// A copy of each tab's document edited since its last copy, packed
    /// and written on a thread of its own (`autosave.jobs`). A tab that is
    /// saved has its copy taken away.
    pub(crate) fn keep_recovery_copies(&mut self) {
        // The fields apart, as `self.autosave.saved` changes on the way.
        let sessions = std::iter::once(&self.session)
            .chain(self.tabs.iter().filter_map(|slot| slot.parked.as_ref()));
        let mut wanted = Vec::new();
        for session in sessions {
            let tab = session.tab;
            if self
                .autosave
                .recovery
                .writes
                .iter()
                .any(|(id, _, _)| *id == tab)
            {
                continue;
            }
            if !session.document.metadata().dirty() {
                if self.autosave.saved.remove(&tab).is_some() {
                    file_session::recovery::forget(tab);
                }
                continue;
            }
            let seq = session.document.mutation_seq();
            if self.autosave.saved.get(&tab) == Some(&seq) {
                continue;
            }
            wanted.push((
                tab,
                seq,
                session.document.clone(),
                session.file.path.clone(),
            ));
        }
        for (tab, seq, mut document, file) in wanted {
            let (tx, rx) = std::sync::mpsc::channel();
            let name = document.name().to_string();
            let spawned = app_platform::spawn("printcad-autosave", move || {
                let kept = document
                    .save_to_bytes(core_document::Compression::Zstd)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| {
                        file_session::recovery::keep(tab, &name, file.as_deref(), &bytes)
                            .map_err(|e| e.to_string())
                    });
                let _ = tx.send(kept.map_err(|why| format!("Autosave of `{name}` failed: {why}")));
            });
            match spawned {
                Ok(job) => {
                    self.autosave.recovery.writes.push((tab, seq, rx));
                    self.autosave.jobs.push(job);
                }
                Err(e) => self
                    .autosave
                    .recovery
                    .fail(format!("Cannot start autosave: {e}")),
            }
        }
    }

    /// Bring back a copy a crash left, as an untitled document in a tab
    /// of its own: saving it says where it goes. Edits a document's log
    /// holds come back by opening the document and restoring them.
    pub(crate) fn recover_document(&mut self, copy: PathBuf) {
        let Some(entry) = self
            .autosave
            .recoverable
            .iter()
            .find(|r| r.copy == copy)
            .cloned()
        else {
            return;
        };
        match &entry.source {
            file_session::recovery::Source::DocumentLog => {
                self.autosave.recoverable.retain(|r| r.copy != copy);
                self.open_document_at(copy);
                self.session.file.restore_unsaved_on_open = true;
                return;
            }
            file_session::recovery::Source::UntitledLog { copy_too } => {
                self.restore_untitled_log(&entry, copy_too.clone());
                return;
            }
            file_session::recovery::Source::Copy { .. } => {}
        }
        let document = app_platform::read(&copy)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Self::parse_document_bytes(&copy, bytes));
        let document = match document {
            Ok(document) => document,
            Err(err) => {
                self.autosave
                    .recovery
                    .fail(format!("Could not recover {}: {err:#}", entry.name));
                return;
            }
        };
        self.open_recovery_copy(
            document,
            &format!("{} (recovered)", entry.name),
            entry.file.as_deref(),
        );
        self.discard_recovery(copy);
        app_log::info(format!("Recovered {} in a new tab", entry.name));
    }

    pub(crate) fn open_recovery_copy(
        &mut self,
        document: Document,
        name: &str,
        original: Option<&Path>,
    ) {
        self.open_tab(self.new_session(crate::contract::Screen::Workspace));
        self.session.file.links_from = original.and_then(Path::parent).map(Path::to_path_buf);
        self.session.document = opened(&self.registry, document);
        self.session.document.set_name(name.to_owned());
        self.session.selection.tree = Some(TreeItemId::DocumentRoot);
        if let Some((mn, mx)) = document_imported_aabb(&self.session.document) {
            let (center, radius) = aabb_fit_center_radius(mn, mx);
            self.session
                .view
                .camera
                .reset_to_fit(center, radius, &self.user_settings.camera);
        }
        self.session.journal.reset(&mut self.session.document);
        self.session
            .connection
            .server
            .send(core_document::server::ClientMessage::Rebase);
        self.session.document.mark_dirty();
    }

    /// Bring an untitled session's log back into a new untitled tab: that
    /// tab's server takes the log up and sends its edits to the tab as it
    /// sends any edit. The tab's copy, which the log stands for, goes.
    fn restore_untitled_log(
        &mut self,
        entry: &file_session::recovery::Recoverable,
        copy_too: Option<PathBuf>,
    ) {
        self.reset_to_new_document();
        if self.session.connection.server.standalone() {
            app_log::error(format!(
                "Could not recover `{}`: no document server runs to read its log",
                entry.name
            ));
            return;
        }
        self.autosave.recoverable.retain(|r| r.copy != entry.copy);
        self.session
            .connection
            .server
            .send(core_document::server::ClientMessage::RestoreLog {
                socket: entry.copy.clone(),
            });
        if let Some(copy) = copy_too {
            file_session::recovery::remove(&copy);
        }
        self.session
            .document
            .set_name(format!("{} (recovered)", entry.name));
        self.session.journal.reset(&mut self.session.document);
        self.session.document.mark_dirty();
        app_log::info(format!("Recovered `{}`", entry.name));
    }

    /// Let a copy a crash left go, or the edits a log holds.
    pub(crate) fn discard_recovery(&mut self, copy: PathBuf) {
        use file_session::recovery::Source;
        match self
            .autosave
            .recoverable
            .iter()
            .find(|r| r.copy == copy)
            .map(|r| r.source.clone())
        {
            Some(Source::DocumentLog) => doc_server::daemon::discard_unsaved_log(&copy),
            Some(Source::UntitledLog { copy_too }) => {
                doc_server::daemon::discard_untitled_log(&copy);
                if let Some(copy_too) = copy_too {
                    file_session::recovery::remove(&copy_too);
                }
            }
            Some(Source::Copy { .. }) | None => file_session::recovery::remove(&copy),
        }
        self.autosave.recoverable.retain(|r| r.copy != copy);
    }

    /// Block until the server has durably handled every queued write;
    /// `before` names what waits on it, for the log.
    ///
    /// Worth doing on the way out, where the process exiting would abandon
    /// a write in flight and could leave a truncated document behind (every
    /// exit path must call this, CLAUDE.md invariant), and before what
    /// needs the file written: a tab's close, Save all's next tab, a
    /// revert.
    pub(crate) fn wait_for_document_saves(&mut self, before: &str) {
        // A gesture's held ops leave with the rest.
        self.session.send_outbox();
        // A packing worker has bytes nobody has sent yet; abandoning it would
        // lose the save outright.
        if !self.session.file.saves.is_empty() {
            app_log::info(format!("Finishing document save before {before}…"));
            self.send_every_save_packing();
        } else if self.session.connection.server.status().busy() {
            app_log::info(format!("Finishing document save before {before}…"));
        }
        self.session.connection.server.flush();
    }

    /// Drain a finished file-dialog thread's result, if any. An answer for
    /// a document goes to the tab it was asked from, brought on screen,
    /// whichever tab is on screen now; it is let go when that tab closed.
    /// A name picked for a close, quit or Save all that waits on the save
    /// gives back what goes on once it is written.
    pub(crate) fn poll_file_dialog(&mut self) -> Option<(uuid::Uuid, file_session::Then)> {
        let result = match app_platform::take_answer(&mut self.files.dialog_rx) {
            Some(Ok(result)) => result,
            Some(Err(_)) => {
                app_log::error("The file dialog closed without an answer: nothing done");
                self.questions.stop_waiting();
                return None;
            }
            None => return None,
        };
        let path = result.paths.first().cloned();
        // A bench hears of a cancelled pick too, in its own tab.
        let answered =
            !result.paths.is_empty() || matches!(result.kind, FileDialogKind::BenchOpen(_));
        if result.kind.belongs_to_tab() && answered {
            let Some(index) = self.tab_index_of(result.tab) else {
                app_log::warn("The tab the file was picked for is closed: nothing done with it");
                self.questions.stop_waiting();
                return None;
            };
            self.switch_tab(index);
        }
        match result.kind {
            FileDialogKind::Open => {
                if let Some(path) = path {
                    self.open_document_at(path);
                }
            }
            FileDialogKind::Save | FileDialogKind::SaveAs => {
                if let Some(path) = path {
                    self.save_document_asking(path, None);
                }
            }
            FileDialogKind::SaveThen(then) => match path {
                Some(path) => return self.save_document_asking(path, Some(then)),
                // No name, no save: what waited on it stops.
                None => self.questions.stop_waiting(),
            },
            FileDialogKind::ImportStep => {
                // A mesh file has no shapes to mesh, and a file a workbench
                // imports is the workbench's to read, so the meshing options
                // the import dialog asks for mean nothing to either. A
                // printCAD file's bodies come in linked to it.
                if let Some(path) = path {
                    if crate::app::step_import::is_document(&path) {
                        self.insert_linked(path);
                    } else {
                        self.import_picked(path);
                    }
                }
            }
            FileDialogKind::Export(_) | FileDialogKind::ExportFolder => {
                if let Some(path) = path {
                    self.start_export(path);
                }
            }
            FileDialogKind::RunScript => {
                if let Some(path) = path {
                    self.scripting.to_run.push(path);
                }
            }
            FileDialogKind::Attach(chat) => self.attach_files(&chat, result.paths),
            FileDialogKind::SaveFile(file) => {
                if let Some(path) = path {
                    match app_platform::write(&path, &file.contents) {
                        Ok(()) => app_log::info(format!("Saved {}", path.display())),
                        Err(err) => {
                            app_log::error(format!("Could not save {}: {err}", path.display()))
                        }
                    }
                }
            }
            FileDialogKind::SaveAnimation(animation) => {
                if let Some(path) = path {
                    self.files
                        .animations
                        .extend(crate::app::animation::write_in_background(*animation, path));
                }
            }
            FileDialogKind::SaveFiles(files) => {
                if let Some(folder) = path {
                    write_into(&folder, &files);
                }
            }
            FileDialogKind::BenchOpen(open) => {
                let files = read_for_bench(&result.paths);
                self.hand_files_to_bench(&open.bench, &open.id, files);
            }
            FileDialogKind::InstallPackage => {
                if let Some(path) = path {
                    self.install_package_from(&path);
                }
            }
            FileDialogKind::ReplaceShape(body) => {
                if let Some(path) = path {
                    if self.history_at_risk() {
                        self.before_barrier("Replace shape", move |app, _, allowed| {
                            if allowed {
                                app.replace_shape_from(body, &path)
                            }
                        });
                    } else {
                        self.replace_shape_from(body, &path);
                    }
                }
            }
            FileDialogKind::Relink(body) => {
                if let Some(path) = path {
                    self.relink(body, &path);
                }
            }
            FileDialogKind::TexturePicture(body, index) => {
                if let Some(path) = path {
                    if self.history_at_risk() {
                        self.before_barrier("Add texture picture", move |app, _, allowed| {
                            if allowed {
                                app.use_texture_picture(body, index, &path)
                            }
                        });
                    } else {
                        self.use_texture_picture(body, index, &path);
                    }
                }
            }
        }
        None
    }

    /// Open the file dialog `kind` on a thread; its answer comes through
    /// [`Self::poll_file_dialog`].
    pub(crate) fn start_file_dialog(&mut self, kind: FileDialogKind) {
        use std::sync::mpsc;
        // One dialog at a time: a second request is refused aloud.
        if self.files.dialog_rx.is_some() {
            app_log::warn("A file dialog is already open: finish it, then try again");
            return;
        }
        // A read-only file is not written in place: Save becomes Save As.
        let kind = match kind {
            FileDialogKind::Save if self.current_file_read_only() => {
                app_log::warn(format!(
                    "`{}` is read-only: save it under another name",
                    self.session.document.name()
                ));
                FileDialogKind::SaveAs
            }
            kind => kind,
        };

        let (tx, rx) = mpsc::channel::<FileDialogResult>();
        self.files.dialog_rx = Some(rx);
        let tab = self.session.tab;

        let current_path = self.session.file.path.clone();
        let stem = current_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".to_string());
        let recent_dir = self.files.recent.last_dir.clone();
        // What the workbenches import beside the host's own formats.
        let bench_imports: Vec<(String, Vec<String>)> = self
            .registry
            .file_imports()
            .into_iter()
            .map(|(_, import)| (import.label.clone(), import.extensions.clone()))
            .collect();

        std::thread::spawn(move || {
            let mut dialog = match kind {
                FileDialogKind::ImportStep => {
                    let mut any = vec![
                        "step", "stp", "iges", "igs", "stl", "obj", "3mf", "ply", "glb", "gltf",
                        "wrl", "vrml", "prtcad",
                    ];
                    any.extend(
                        bench_imports
                            .iter()
                            .flat_map(|(_, e)| e.iter().map(String::as_str)),
                    );
                    let mut dialog = rfd::FileDialog::new();
                    dialog = picking(dialog, "Any file printCAD imports", &any);
                    dialog = picking(dialog, "STEP file", &["step", "stp"]);
                    dialog = picking(dialog, "IGES file", &["iges", "igs"]);
                    dialog = picking(
                        dialog,
                        "Mesh (STL, OBJ, 3MF, PLY, glTF, VRML)",
                        &["stl", "obj", "3mf", "ply", "glb", "gltf", "wrl", "vrml"],
                    );
                    for (label, extensions) in &bench_imports {
                        let extensions: Vec<&str> = extensions.iter().map(String::as_str).collect();
                        dialog = picking(dialog, label, &extensions);
                    }
                    dialog
                }
                FileDialogKind::RunScript => {
                    let dialog = picking(rfd::FileDialog::new(), "Lua script", &["lua"]);
                    match settings::scripts_dir().filter(|d| d.is_dir()) {
                        Some(dir) => dialog.set_directory(dir),
                        None => dialog,
                    }
                }
                FileDialogKind::Attach(_) => rfd::FileDialog::new().set_title("Attach files"),
                FileDialogKind::SaveFile(ref file) => rfd::FileDialog::new()
                    .add_filter(file.kind.as_str(), &[file.extension.as_str()])
                    .set_file_name(file.name.as_str()),
                FileDialogKind::SaveFiles(ref files) => {
                    rfd::FileDialog::new().set_title(format!("A folder for {} files", files.len()))
                }
                FileDialogKind::BenchOpen(ref open) => {
                    let mut dialog = rfd::FileDialog::new();
                    for (label, extensions) in &open.kinds {
                        let extensions: Vec<&str> = extensions.iter().map(String::as_str).collect();
                        dialog = picking(dialog, label, &extensions);
                    }
                    dialog
                }
                FileDialogKind::SaveAnimation(ref animation) => {
                    // Videos where ffmpeg can make them; the name's ending
                    // picks the kind, so the default name has none.
                    let (title, label, extensions) = crate::app::animation::save_dialog(
                        crate::app::animation::ffmpeg().is_some(),
                    );
                    rfd::FileDialog::new()
                        .set_title(title)
                        .add_filter(label, &extensions)
                        .set_file_name(animation.name.as_str())
                }
                FileDialogKind::ReplaceShape(_) => picking(
                    rfd::FileDialog::new()
                        .set_title("Replace the shape with the first solid of a file"),
                    "STEP, IGES or mesh file",
                    &[
                        "step", "stp", "iges", "igs", "stl", "obj", "3mf", "ply", "glb", "gltf",
                        "wrl", "vrml",
                    ],
                ),
                FileDialogKind::Relink(_) => picking(
                    rfd::FileDialog::new().set_title("The file the linked part comes from"),
                    "printCAD Document",
                    &["prtcad"],
                ),
                FileDialogKind::TexturePicture(..) => picking(
                    rfd::FileDialog::new()
                        .set_title("A picture for the texture: grey levels, white high"),
                    "PNG or JPEG picture",
                    &["png", "jpg", "jpeg"],
                ),
                FileDialogKind::InstallPackage => picking(
                    rfd::FileDialog::new().set_title("Install a workbench package"),
                    "Workbench package",
                    &[workbenches::ARCHIVE_EXTENSION],
                ),
                FileDialogKind::Open => picking(
                    rfd::FileDialog::new(),
                    "printCAD Document",
                    &["prtcad", "json"],
                ),
                FileDialogKind::Export(format) => rfd::FileDialog::new()
                    .add_filter(format!("{} file", format.label()), &[format.extension()])
                    .set_file_name(format!("{stem}.{}", format.extension())),
                FileDialogKind::ExportFolder => rfd::FileDialog::new()
                    .set_title("A folder for a file per body, each named after its body"),
                _ => rfd::FileDialog::new().add_filter("printCAD Document", &["prtcad", "json"]),
            };

            if let Some(recent_dir) = recent_dir
                && !matches!(
                    kind,
                    FileDialogKind::RunScript | FileDialogKind::InstallPackage
                )
            {
                dialog = dialog.set_directory(recent_dir);
            }

            let paths = match kind {
                FileDialogKind::Attach(_) => dialog.pick_files().unwrap_or_default(),
                FileDialogKind::BenchOpen(ref open) if open.multiple => {
                    dialog.pick_files().unwrap_or_default()
                }
                FileDialogKind::SaveFiles(_) | FileDialogKind::ExportFolder => {
                    Vec::from_iter(dialog.pick_folder())
                }
                _ => Vec::from_iter(match kind {
                    FileDialogKind::Open => dialog.pick_file(),
                    FileDialogKind::ImportStep => dialog.pick_file(),
                    FileDialogKind::Save => {
                        if let Some(existing) = current_path {
                            Some(existing)
                        } else {
                            dialog.set_file_name("untitled.prtcad").save_file()
                        }
                    }
                    FileDialogKind::SaveAs => dialog.set_file_name("untitled.prtcad").save_file(),
                    FileDialogKind::SaveThen(_) => {
                        dialog.set_file_name(format!("{stem}.prtcad")).save_file()
                    }
                    FileDialogKind::Export(_)
                    | FileDialogKind::SaveFile(_)
                    | FileDialogKind::SaveAnimation(_) => dialog.save_file(),
                    FileDialogKind::RunScript
                    | FileDialogKind::InstallPackage
                    | FileDialogKind::ReplaceShape(_)
                    | FileDialogKind::Relink(_)
                    | FileDialogKind::TexturePicture(..)
                    | FileDialogKind::BenchOpen(_) => dialog.pick_file(),
                    FileDialogKind::Attach(_)
                    | FileDialogKind::SaveFiles(_)
                    | FileDialogKind::ExportFolder => None,
                }),
            };

            let _ = tx.send(FileDialogResult { kind, paths, tab });
        });
    }
}

/// Write each file into `folder`, leaving out a name with a folder in it.
fn write_into(folder: &std::path::Path, files: &[(String, Vec<u8>)]) {
    for (name, contents) in files {
        if !plain_file_name(name) {
            app_log::warn(format!("Left out `{name}`: not a plain file name"));
            continue;
        }
        let path = folder.join(name);
        match app_platform::write(&path, contents) {
            Ok(()) => app_log::info(format!("Saved {}", path.display())),
            Err(err) => app_log::error(format!("Could not save {}: {err}", path.display())),
        }
    }
}

/// The files at `paths`, each its name and bytes, up to
/// [`BENCH_OPEN_LIMIT`] in all; one that does not read, or would pass the
/// limit, is left out with a log line.
fn read_for_bench(paths: &[PathBuf]) -> Vec<(String, Vec<u8>)> {
    let mut left = BENCH_OPEN_LIMIT;
    let mut files = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size > left {
            app_log::warn(format!(
                "Left out {}: the files picked pass {} MiB",
                path.display(),
                BENCH_OPEN_LIMIT / (1024 * 1024)
            ));
            continue;
        }
        match std::fs::read(path) {
            Ok(contents) => {
                left -= contents.len() as u64;
                files.push((name, contents));
            }
            Err(err) => app_log::error(format!("Could not read {}: {err}", path.display())),
        }
    }
    files
}

impl PrintCadApp {
    /// Hand `bench` the files picked for its open request `id`: none when
    /// the dialog was cancelled or could not open.
    pub(crate) fn hand_files_to_bench(
        &mut self,
        bench: &core_document::WorkbenchId,
        id: &str,
        files: Vec<(String, Vec<u8>)>,
    ) {
        let params = self.interaction_ctx_params();
        if let Some(((), outcome)) =
            self.with_workbench_ctx(bench, params, |wb, ctx| wb.files_opened(ctx, id, files))
        {
            self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
        }
    }
}

/// `dialog` offering the files whose names end in one of `extensions`,
/// in any case: `part.STEP` as well as `part.step`. A file chooser on Linux
/// matches a pattern case by case, so each letter is given both ways there;
/// elsewhere the system's chooser ignores case already.
fn picking(dialog: rfd::FileDialog, name: &str, extensions: &[&str]) -> rfd::FileDialog {
    let extensions: Vec<String> = extensions.iter().map(|e| any_case(e)).collect();
    dialog.add_filter(name, &extensions)
}

/// `extension` as a pattern that matches it in any case where the file
/// chooser's patterns are case sensitive: `[sS][tT][eE][pP]`.
fn any_case(extension: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        return extension.to_string();
    }
    extension
        .chars()
        .map(|c| {
            if c.is_ascii_alphabetic() {
                format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{opened_from, write_into};

    /// Opening a file whose stored name is not its file name's names the
    /// document after the file without an edit: nothing for the log's
    /// unsaved tail, nothing sent to the other copies.
    #[test]
    fn opening_records_no_name_edit() {
        let registry = core_document::DocumentService::default();
        let stored = core_document::Document::new("Stored name");
        let mut document = opened_from(
            &registry,
            stored,
            std::path::Path::new("/parts/bracket.prtcad"),
        );
        assert_eq!(document.name(), "bracket");
        assert!(document.take_pending_batch().is_none());
        assert!(!document.metadata().dirty());
    }

    /// Files a bench saves into a folder stay in it: a name with a folder
    /// in it is left out.
    #[test]
    fn files_written_into_a_folder_stay_in_it() {
        let root = std::env::temp_dir().join(format!("printcad-into-{}", std::process::id()));
        let folder = root.join("posts");
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str| (name.to_string(), b"G0".to_vec());
        write_into(
            &folder,
            &[
                file("1001.nc"),
                file("../escaped.nc"),
                file(".."),
                file("a/b.nc"),
            ],
        );
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["1001.nc"]);
        assert!(!root.join("escaped.nc").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn an_opened_file_is_offered_whatever_the_case_of_its_extension() {
        assert_eq!(
            crate::app::doc_io::any_case("fcstd"),
            "[fF][cC][sS][tT][dD]"
        );
        assert_eq!(crate::app::doc_io::any_case("3mf"), "3[mM][fF]");
    }
}
