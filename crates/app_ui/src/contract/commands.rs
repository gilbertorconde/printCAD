//! Actions the UI requests from the app, emitted once on the frame they
//! were triggered. Adding a new UI action = one enum variant here + one
//! match arm in `PrintCadApp::fold_command`. A change to settings alone
//! needs no variant: it is an [`UiCommand::EditSettings`].

use core_document::TaskOutcome;
use settings::ProjectionMode;

use super::ActiveWorkbench;
use super::{TreeFeatureCommand, TreeItemId};
use orientation_cube::{CameraSnapView, CubeDrag, RotateDelta};

/// The Edit menu's clipboard entries; the active bench answers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditCommand {
    Cut,
    Copy,
    Paste,
}

impl EditCommand {
    /// The command id the bench receives, in `MenuScope::EditMenu`.
    pub fn id(self) -> &'static str {
        match self {
            EditCommand::Cut => "edit.cut",
            EditCommand::Copy => "edit.copy",
            EditCommand::Paste => "edit.paste",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCommand {
    New,
    Open,
    Save,
    SaveAs,
    ImportStep,
    /// The export dialog: the bodies written as STEP, STL or 3MF.
    Export,
    /// Every visible body written for the slicer and opened in it.
    SendToSlicer,
    /// The selected bodies written for the slicer and opened in it.
    SendSelectionToSlicer,
    /// The export dialog, set to write the print layout.
    ExportLaidOut,
    /// The print layout written for the slicer and opened in it.
    SendLaidOutToSlicer,
    /// The view as drawn, saved as a PNG picture where the user picks.
    SavePicture,
    /// Pick a Lua script and run it.
    RunScript,
}

/// What a start-page NEW card creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartKind {
    /// A document with one body, in the bench new documents land in.
    Landing,
    /// The same, then one of a bench's start-page commands run in that
    /// bench (the sketcher's "Empty sketch" opens an XY sketch).
    Bench {
        workbench: core_document::WorkbenchId,
        command: String,
    },
    /// One of the examples shipped with the app, opened as an untitled
    /// document.
    Example(crate::contract::Example),
    /// The exporting walkthrough: the pocketed example, and the export
    /// dialog once its solid is built.
    ExportWalkthrough,
    /// A calibration coupon, in a body of its own.
    Coupon,
}

/// A change to the user's settings, applied where the UI asked for it
/// and saved with the frame's other settings changes.
#[derive(Clone)]
pub struct SettingsEdit {
    edit: std::sync::Arc<dyn Fn(&mut settings::UserSettings) + Send + Sync>,
    /// What the log says once the change is made.
    note: Option<&'static str>,
}

impl SettingsEdit {
    pub fn new(edit: impl Fn(&mut settings::UserSettings) + Send + Sync + 'static) -> Self {
        Self {
            edit: std::sync::Arc::new(edit),
            note: None,
        }
    }

    /// One field set to `value`.
    pub fn set<T: Clone + Send + Sync + 'static>(
        field: fn(&mut settings::UserSettings) -> &mut T,
        value: T,
    ) -> Self {
        Self::new(move |settings| *field(settings) = value.clone())
    }

    /// The same change, with a line for the log once it is made.
    pub fn noting(self, note: &'static str) -> Self {
        Self {
            note: Some(note),
            ..self
        }
    }

    /// Make the change on `settings`, answering the log line it carries.
    pub fn apply(&self, settings: &mut settings::UserSettings) -> Option<&'static str> {
        (self.edit)(settings);
        self.note
    }
}

impl std::fmt::Debug for SettingsEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsEdit")
            .field("note", &self.note)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub enum UiCommand {
    File(FileCommand),
    Compare(super::CompareAction),
    PrintCheck(super::PrintAction),
    /// A change to the user's settings: one field, or a few that go
    /// together, with nothing else to do but save them.
    EditSettings(SettingsEdit),
    Checkpoint(super::CheckpointAction),
    Quit,
    FitView,
    /// Frame the selected body, or the active one.
    FitSelection,
    Fit(super::FitAction),
    SetDrawStyle(settings::DrawStyle),
    /// The print bed drawn around the model, or not.
    TogglePrintBed,
    /// The annotations imported files carry drawn over the scene, or not.
    ToggleAnnotations,
    /// The grid on the ground plane drawn, or not.
    ToggleGrid,
    /// The origin's planes drawn, or not.
    ToggleOriginPlanes,
    /// View › Split view: scans beside the other bodies.
    ToggleSplitView,
    /// View › Link split cameras: the side pane follows the viewport's
    /// camera, or keeps one of its own.
    ToggleSplitLink,
    /// The window fills the screen, or goes back to the size it had.
    ToggleFullscreen,
    /// Arm the measure tool, or put it away.
    ToggleMeasure,
    /// Arm the note tool, or put it away.
    ToggleNoteTool,
    /// The note card's text, saved: a new note put down with it, the open
    /// question answered, or the note reworded.
    SaveNoteCard(String),
    /// Put the note card away, keeping nothing typed on it.
    CloseNoteCard,
    /// Open the note card on a note.
    OpenNoteCard(core_document::NoteId),
    /// Resolve a note, saying what was done, or open it again (`None`).
    ResolveNote {
        note: core_document::NoteId,
        resolved: Option<String>,
    },
    Edit(EditCommand),
    /// A body's own look, or `None` for the one it came with.
    SetBodyDisplay {
        body: core_document::BodyId,
        display: Option<core_document::BodyDisplay>,
    },
    /// A change to one body from a tree or viewport menu.
    BodyEdit {
        body: core_document::BodyId,
        edit: BodyEdit,
    },
    /// Give a feature these formulas, by parameter key, where it has the
    /// parameter.
    PasteFormulas {
        feature: core_document::FeatureId,
        formulas: std::collections::BTreeMap<String, String>,
    },
    /// Look for a newer printCAD release now and say what was found.
    CheckForUpdates,
    /// Pick a file whose first solid becomes the body's shape.
    ReplaceShape(core_document::BodyId),
    /// The tree opens its way to this body and scrolls to it.
    RevealInTree(core_document::BodyId),
    /// What a click in the view picks from now on.
    SetPickFilter(crate::contract::PickFilter),
    /// Pick a picture for texture `index` of `body`'s pattern.
    PickTexturePicture {
        body: core_document::BodyId,
        index: usize,
    },
    /// Start the last tool started again, as its button would.
    RepeatLastTool,
    /// Turn the view square to face `face` of `body` (its index in the
    /// body's mesh), centred on it.
    LookAtFace {
        body: core_document::BodyId,
        face: u32,
    },
    /// The whole body, as a double click would.
    SelectBody(core_document::BodyId),
    /// Inspect this part of the selection without changing the build tip.
    SelectLevel(super::SelectionLevel),
    /// Act on the exact face captured by the viewport menu.
    ViewportFaceAction {
        target: super::ViewportFaceTarget,
        action: super::ViewportFaceAction,
    },
    /// The viewport's context menu was dismissed or used.
    CloseViewportMenu,
    Repair(super::RepairAction),
    Similar(super::SimilarAction),
    /// Highlight one Select other row without changing the selection.
    PreviewOther(Option<usize>),
    SelectOther {
        index: usize,
        ctrl: bool,
    },
    /// A workbench panel hook asked the host for something.
    HostRequest(core_document::HostRequest),
    /// Back to the workspace of the tab on screen, from its start page.
    ShowWorkspace,
    /// A blank tab, on the start page.
    NewTab,
    /// Files dropped on the window, outside the assistant: documents open,
    /// model files import.
    OpenDropped(Vec<std::path::PathBuf>),
    /// Bring back an autosaved copy a crash left, by its path.
    RecoverDocument(std::path::PathBuf),
    /// Let an autosaved copy a crash left go.
    DiscardRecovery(std::path::PathBuf),
    /// Open again the file of the last tab closed.
    ReopenTab,
    /// The user answered the unsaved-edits question.
    AnswerUnsaved(file_session::Unsaved),
    /// The user answered the question about saving over a file another
    /// version wrote.
    AnswerSaveOver(file_session::SaveOverAnswer),
    /// The units an STL waiting for them is in, and whether to stop
    /// asking; `None` cancels its import.
    AnswerMeshUnits(Option<(kernel_api::LengthUnit, bool)>),
    /// Invert or clear the marked surface.
    MarkEdit(crate::contract::MarkEdit),
    /// Put away the card saying a newer printCAD wrote the file.
    DismissFileNotice,
    /// Bring back the unsaved edits the document's log holds from a
    /// session that ended without saving them.
    RestoreUnsaved,
    /// Let those edits go.
    DiscardUnsaved,
    CloseTab(uuid::Uuid),
    /// Close every tab but this one, each with edits asked about in turn.
    CloseOtherTabs(uuid::Uuid),
    /// Save every tab with edits: in place where it can be, the others one
    /// at a time through their questions.
    SaveAll,
    /// Read the tab's file again, its edits let go once the user says so.
    RevertTab(uuid::Uuid),
    SelectTab(uuid::Uuid),
    /// A document's tab dragged to another place in the strip, `to` its
    /// index there.
    MoveTab {
        tab: uuid::Uuid,
        to: usize,
    },
    /// The next (`1`) or previous (`-1`) tab, wrapping.
    CycleTab(i32),
    /// One of a bench's own menu entries was picked.
    BenchCommand {
        workbench: core_document::WorkbenchId,
        id: String,
        scope: core_document::MenuScope,
    },
    CameraSnap(CameraSnapView),
    /// Turn to a standard view and frame everything (a double click on
    /// the orientation cube).
    CameraSnapFit(CameraSnapView),
    /// The default corner view, framed (the cube's home glyph).
    CameraHome,
    /// A left drag on the orientation cube, orbiting the view.
    CubeDrag(CubeDrag),
    CameraRotate(RotateDelta),
    /// Stop only the operation whose Cancel button was pressed.
    CancelKernelJob(u64),
    /// The Preferences dialog applied its draft.
    CommitSettings {
        settings: Box<settings::UserSettings>,
        display_unit: core_document::Unit,
    },
    SelectTreeItem(TreeItemId),
    ActivateTreeItem(TreeItemId),
    /// A Ctrl-click on a feature's row: add it to the tree's selection, or
    /// take it out.
    ToggleTreeFeature(core_document::FeatureId),
    /// The tip bar was dragged to a feature's row: its body's tip moves
    /// there, as selecting the feature would move it, with no undo step.
    MoveTipTo(core_document::FeatureId),
    /// The tip bar was dragged below the last of its body's rows: the
    /// whole history builds, with no undo step.
    MoveTipToEnd(core_document::BodyId),
    OrganizeFeatures(Vec<(core_document::FeatureId, core_document::TreeMarks)>),
    RenameFeatures(Vec<(core_document::FeatureId, String)>),
    /// Suppress or unsuppress several features as one undo step.
    SuppressFeatures {
        features: Vec<core_document::FeatureId>,
        suppressed: bool,
    },
    /// History context-menu action on a tree feature row.
    TreeFeature {
        feature: core_document::FeatureId,
        command: TreeFeatureCommand,
    },
    SetImportedVisibility {
        node: uuid::Uuid,
        visible: bool,
    },
    /// Set the perspective's field of view, keeping the framing; `settled`
    /// when the edit is done and the setting is to be saved.
    SetFieldOfView {
        degrees: f32,
        settled: bool,
    },
    /// Read a part linked from another file again from it.
    ReloadLink(core_document::BodyId),
    /// Open the file a linked part comes from.
    OpenLinkSource(core_document::BodyId),
    /// Pick the file a linked part comes from, where it is now.
    Relink(core_document::BodyId),
    /// Hide every body but this one (the selected one when `None`), as
    /// an undo step.
    HideOthers(Option<core_document::BodyId>),
    /// Show only this body (the selection's bodies when `None`) as a view
    /// mode, or leave the mode when it is on. No undo step, and no body's
    /// visibility changes.
    Isolate(Option<core_document::BodyId>),
    FocusConnected,
    FocusTouching,
    /// Leave the isolated view.
    LeaveIsolation,
    /// Show every hidden body.
    ShowAllBodies,
    /// Show or hide a body, from its tree row, the property panel or the
    /// viewport's menu.
    SetBodyVisible {
        body: core_document::BodyId,
        visible: bool,
    },
    /// Show or hide a note, from its tree row or the property panel.
    SetNoteVisible {
        note: core_document::NoteId,
        visible: bool,
    },
    ConfirmStepImport,
    CancelStepImport,
    ConfirmExport,
    AcceptExport,
    CancelExport,
    SwitchWorkbench {
        from: ActiveWorkbench,
        to: ActiveWorkbench,
    },
    Undo,
    Redo,
    HistoryJump(core_document::history::HistoryJump),
    ToggleLogPanel,
    /// Orbit around the point on the focal plane under the cursor.
    PivotAtCursor,
    /// Run a workbench's keyboard action, bound to a key.
    BenchAction {
        workbench: core_document::WorkbenchId,
        id: String,
    },
    SetProjection(ProjectionMode),
    /// Turn the clipping plane on, move it, or (`None`) put it away.
    SetSection(Option<view_camera::section::SectionToggle>),
    /// Keep the view's plane in the document by name, show a saved one, or
    /// drop one.
    SavedSection(SavedSectionAction),
    /// Read the measure tool in this unit; `None` follows the document's.
    SetMeasureUnit(Option<core_document::Unit>),
    /// Drop the measure tool's picks and start a new chain.
    ClearMeasure,
    RemoveLastMeasure,
    /// Zero-based indices into the current measurement chain.
    CompareMeasure([usize; 2]),
    Measure(super::MeasureAction),
    Orientations(super::OrientationAction),
    /// Mark every part feature dirty so the next frame rebuilds them all.
    RecomputeAll,
    /// Run a line typed in the script console.
    RunConsole(String),
    /// One command by id with its arguments, from the palette: its answer
    /// shows in the console.
    RunCommand {
        id: String,
        args: core_document::CommandArgs,
    },
    /// Run a Lua script file.
    RunScriptFile(std::path::PathBuf),
    /// Ask for a workbench package archive and install it.
    InstallPackage,
    /// Remove the installed workbench package with this id.
    RemovePackage(String),
    /// Install the package a GitHub repository or release address
    /// publishes.
    InstallPackageFromGithub(String),
    /// Look for newer releases of packages installed from GitHub.
    CheckPackageUpdates,
    /// Fetch the workbench stores' lists again.
    LookAtStores,
    /// Install the package a workbench store lists.
    InstallListed {
        /// The store's index address.
        store: String,
        id: String,
    },
    /// Update the package with this id to its latest release.
    UpdatePackage(String),
    /// Stop the running script.
    StopScript,
    /// Start recording what is done through the UI as a script, or stop
    /// and save the recording.
    ToggleRecording,
    /// What a panel hook recorded.
    Recorded(Vec<core_document::Recorded>),
    /// Start a chat with agent number `.0` of the Preferences.
    NewChat(usize),
    SendChat {
        chat: String,
        text: String,
    },
    /// Ask a chat's agent to stop its turn.
    CancelChat(String),
    /// Drop a queued message of `chat`.
    UnqueueChat {
        chat: String,
        queued: u64,
    },
    /// Move a queued message of `chat` to place `to` of its queue.
    MoveQueued {
        chat: String,
        queued: u64,
        to: usize,
    },
    /// Open a queued message in its card's editor, or close it unchanged.
    EditQueued {
        chat: String,
        queued: u64,
        editing: bool,
    },
    /// Keep a queued message's edit: its new text, without the
    /// attachments at `removed`.
    SaveQueued {
        chat: String,
        queued: u64,
        text: String,
        removed: Vec<usize>,
    },
    /// Send a queued message now, stopping the agent's turn for it; the
    /// rest of the queue goes on after it.
    SteerChat {
        chat: String,
        queued: u64,
    },
    /// Let the messages Stop held go on.
    ResumeChatQueue(String),
    /// Start a chat from an earlier visit, its conversation coming back.
    WakeChat(String),
    CloseChat(String),
    /// A chat's tab dragged to index `to` of the strip.
    MoveChat {
        chat: String,
        to: usize,
    },
    /// Read the closed chats again, for the history the assistant opens.
    ShowChatHistory,
    /// Reopen a closed chat on the document on screen: kept with `file`
    /// (the store's key), or with a document not saved when `None`.
    ReopenChat {
        file: Option<String>,
        session: String,
    },
    /// Take a closed chat out of the history for good.
    ForgetChat {
        file: Option<String>,
        session: String,
    },
    ShowReferences {
        chat: String,
        mentions: Vec<assistant::mentions::Mention>,
        focus: usize,
    },
    ClearReferences,
    /// Answer an agent's request for permission, entry `entry` of `chat`.
    AnswerPermission {
        chat: String,
        entry: usize,
        option: Option<String>,
    },
    SetChatAsk {
        chat: String,
        ask: bool,
    },
    /// Set the rules agents keep to in the document on screen.
    SetDocumentAgentRules(String),
    /// Pick files to go with the chat's next prompt.
    AttachFiles(String),
    /// These files go with the chat's next prompt.
    AttachPaths {
        chat: String,
        paths: Vec<std::path::PathBuf>,
    },
    /// A picture of the view goes with the chat's next prompt.
    AttachView(String),
    /// A mention picked in the `@` list goes with the chat's next prompt,
    /// as what it names stands now.
    AddMention {
        chat: String,
        option: assistant::mentions::MentionOption,
    },
    /// Name chat `chat` as the user typed it.
    RenameChat {
        chat: String,
        title: String,
    },
    /// Ask the chat's agent for a new title.
    RetitleChat(String),
    /// The picture on the clipboard goes with the chat's next prompt.
    AttachClipboard(String),
    /// Take attachment `index` off the chat's next prompt.
    Detach {
        chat: String,
        index: usize,
    },
    /// Make a variable set with a fresh name.
    NewVariableSet,
    /// An edit of the configurations table.
    Config(ConfigEdit),
    /// Set a variable's formula (and comment, when given), adding it when
    /// new.
    SetVariable {
        set: core_document::FeatureId,
        name: String,
        formula: String,
        comment: Option<String>,
    },
    RemoveVariable {
        set: core_document::FeatureId,
        name: String,
    },
    RenameVariable {
        set: core_document::FeatureId,
        name: String,
        to: String,
    },
    /// Set one of a feature's numbers to a value or a formula.
    SetParameter {
        feature: core_document::FeatureId,
        parameter: Box<core_document::Parameter>,
        edit: ui_kit::widgets::FormulaEdit,
    },
    /// Point one of a feature's inputs (its profile) at something else,
    /// through the bench that claims the feature.
    SetFeatureReference {
        feature: core_document::FeatureId,
        key: String,
        to: core_document::ReferenceChoice,
    },
    /// Change one of the agent's session options (mode, model ...).
    SetChatOption {
        chat: String,
        id: String,
        value: serde_json::Value,
    },
    InspectProposal(uuid::Uuid),
    SettleApproval {
        id: uuid::Uuid,
        allow: bool,
    },
    AgentCheckpoint {
        id: uuid::Uuid,
        compare: bool,
    },
    /// Make a new script in the scripts folder and open it for editing.
    NewScript,
    /// Write what the console ran as a new script in the scripts folder.
    SaveRunsAsScript(Vec<String>),
    /// Open a script for editing, or the scripts folder when `None`.
    EditScript(Option<std::path::PathBuf>),
    /// The task panel closed with this outcome; by its Cancel when
    /// `take_back`, which takes back what the task did.
    TaskClosed {
        outcome: TaskOutcome,
        take_back: bool,
    },
    /// The bench's floating card closed: by OK when `accept`, else by
    /// Cancel.
    CloseCard {
        accept: bool,
    },
    /// Delete a tree item: a feature, or a body with everything on it.
    DeleteTreeItem(TreeItemId),
    /// Ask the kernel to repair these imported bodies' shapes.
    RepairShapes(Vec<core_document::BodyId>),
    /// Ask the kernel to turn these mesh bodies into solids.
    ConvertToSolid(Vec<core_document::BodyId>),
    /// Ask the kernel to rebuild these converted solids' facets on the
    /// surfaces they approximate.
    RefineShapes(Vec<core_document::BodyId>),
    /// The property panel's Label row renamed a tree item.
    RenameTreeItem {
        item: TreeItemId,
        name: String,
    },
    /// A panel hook released the active document object (task accepted,
    /// sketch closed): the selection falls back to the body.
    ReleaseActiveObject,
    /// Leave the workspace for the start page.
    ShowStartPage,
    /// A start-page NEW card.
    StartNew(StartKind),
    InspectExample(crate::contract::Example),
    /// Open a document from the recent list.
    OpenRecent(std::path::PathBuf),
    /// Forget a document in the recent list.
    RemoveRecent(std::path::PathBuf),
}

/// An edit of the configurations table.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigEdit {
    /// Make the configurations table, empty.
    NewTable,
    New {
        name: String,
        like: Option<String>,
    },
    Remove(String),
    Rename {
        name: String,
        to: String,
    },
    AddVariable(String),
    RemoveVariable(String),
    Set {
        name: String,
        variable: String,
        value: String,
    },
    Activate(Option<String>),
    /// The bodies a configuration leaves out.
    LeaveOut {
        name: String,
        bodies: Vec<core_document::BodyId>,
    },
}

impl ConfigEdit {
    /// The command it is, for recordings and scripts.
    pub fn command(&self) -> (&'static str, serde_json::Value) {
        use serde_json::json;
        match self {
            ConfigEdit::NewTable => ("config.list", json!({})),
            ConfigEdit::New { name, like } => ("config.new", json!({"name": name, "like": like})),
            ConfigEdit::Remove(name) => ("config.remove", json!({"name": name})),
            ConfigEdit::Rename { name, to } => ("config.rename", json!({"name": name, "to": to})),
            ConfigEdit::AddVariable(v) => ("config.add_variable", json!({"variable": v})),
            ConfigEdit::RemoveVariable(v) => ("config.remove_variable", json!({"variable": v})),
            ConfigEdit::Set {
                name,
                variable,
                value,
            } => (
                "config.set",
                json!({"name": name, "variable": variable, "value": value}),
            ),
            ConfigEdit::Activate(name) => ("config.activate", json!({"name": name})),
            ConfigEdit::LeaveOut { name, bodies } => (
                "config.leave_out",
                json!({
                    "name": name,
                    "bodies": bodies.iter().map(|b| b.0.to_string()).collect::<Vec<_>>(),
                }),
            ),
        }
    }
}

/// What a body menu changes.
#[derive(Debug, Clone, PartialEq)]
pub enum BodyEdit {
    /// Keep it as it stands, or let it rebuild.
    Frozen(bool),
    /// Let clicks pick it, or pass through.
    Selectable(bool),
    /// Treat a mesh body as a scan, or as an ordinary mesh again.
    Scan(bool),
    /// A linked copy beside it.
    LinkedCopy,
    /// Build it again from its history.
    Recompute,
    /// How the print layout lies it on the bed.
    PrintOn(PrintOn),
}

/// How the print layout lies a part on the bed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintOn {
    /// On the largest face it stands steady on, as the layout finds.
    Auto,
    /// Unturned, as modelled, its lowest point on the bed.
    AsModelled,
    /// This flat face, by its index in the body's mesh, turned down.
    Face(u32),
    /// An outward local direction turned down, normalized in millionths.
    Direction([i32; 3]),
}

/// What the clip pill's Sections menu does with a saved section, by name.
#[derive(Debug, Clone, PartialEq)]
pub enum SavedSectionAction {
    Save(String),
    Show(String),
    Remove(String),
}
