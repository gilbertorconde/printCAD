pub mod json_file;
pub mod recent;
mod workspace;
pub use workspace::{PanelLayout, PropertyTab, Workspace};

use axes::{AxisPreset, AxisSystem};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

const QUALIFIER: &str = "com";
const ORGANIZATION: &str = "printcad";
const APPLICATION: &str = "printcad";
const SETTINGS_FILE: &str = "settings.json";
const RECENT_FILE_INFO: &str = "recent.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionTip {
    TangentEdges,
    SimilarFaces,
}

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("unable to resolve platform config directory")]
    MissingProjectDirs,
    #[error(transparent)]
    Unreadable(#[from] json_file::Unreadable),
    #[error("settings saving is disabled because the file could not be read")]
    SavingDisabled,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid settings file: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiDensity {
    Compact,
    #[default]
    Comfortable,
    Touch,
}

fn default_interface_scale() -> f32 {
    100.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserSettings {
    pub camera: CameraSettings,
    pub lighting: LightingSettings,
    pub rendering: RenderingSettings,
    /// Defaults for file import; the STEP dialog opens with these.
    #[serde(default)]
    pub import: ImportSettings,
    /// Preferred GPU name substring for Vulkan device selection (None = automatic)
    pub preferred_gpu: Option<String>,
    /// Optional FPS cap. 0.0 = uncapped (driven by vsync / driver).
    pub fps_cap: f32,
    #[serde(default)]
    pub ui_density: UiDensity,
    /// Percentage of the density's base size, before fitting the window.
    #[serde(default = "default_interface_scale")]
    pub interface_scale: f32,
    #[serde(default)]
    pub collapse_toolbar_labels: bool,
    /// How a 6-DoF mouse drives the view.
    #[serde(default)]
    pub sixdof: SixDofSettings,
    /// What the app writes down for someone else to read.
    #[serde(default)]
    pub diagnostics: DiagnosticsSettings,
    /// The printer the models are for.
    #[serde(default)]
    pub printing: PrintingSettings,
    /// Each workbench's own settings, by bench id, as the bench serialized
    /// them; the app stores and returns them without reading them.
    #[serde(default)]
    pub workbenches: std::collections::HashMap<String, serde_json::Value>,
    /// Keyboard shortcuts the user changed.
    #[serde(default)]
    pub keyboard: KeyboardSettings,
    /// The AI agents chats can talk to.
    #[serde(default)]
    pub ai: AiSettings,
    /// Workbench packages: which are turned off and what each may reach.
    #[serde(default)]
    pub packages: PackageSettings,
    /// Where the toolbar groups sit, as the user dragged them.
    #[serde(default)]
    pub toolbars: ToolbarLayout,
    #[serde(default)]
    pub hide_toolbars: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, Workspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_workspace: Option<Workspace>,
    /// The left panel folded to a bar of the history's icons.
    #[serde(default)]
    pub left_panel_folded: bool,
    /// Choose a workbench from tabs instead of a dropdown.
    #[serde(default = "default_workbench_tabs")]
    pub workbench_tabs: bool,
    /// The workbenches' order in the tabs and the switcher, by id, as the
    /// user dragged them; benches it does not name follow in the order
    /// they registered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workbench_order: Vec<String>,
    /// Show tool panels with pinned buttons and category menus; off by
    /// default, leaving the draggable toolbar groups.
    #[serde(default)]
    pub tabbed_tool_ribbon: bool,
    /// Ordered pinned tool ids per workbench. An absent bench uses its
    /// descriptor defaults; an empty list keeps only panel captions.
    #[serde(default)]
    pub tool_panel_pins: BTreeMap<String, Vec<String>>,
    /// What the command palette ran lately, the latest first, by the
    /// palette's own keys: it lists them first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_commands: Vec<String>,
    /// Move the history marker with the selected feature instead of inspecting it in place.
    #[serde(default)]
    pub history_follows_selection: bool,
    /// The radial menu's slices the user chose, by workbench id: tool and
    /// command ids clockwise from the top. A workbench not listed offers
    /// its own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub radial: BTreeMap<String, Vec<String>>,
    /// Reserve space beside the tabs for tools relevant to the selection.
    #[serde(default = "default_true")]
    pub show_selection_actions: bool,
    /// Show illustrated help after a deliberate pause on a tool.
    #[serde(default = "default_true")]
    pub expanded_tooltips: bool,
    #[serde(default = "default_true")]
    pub contextual_tips: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed_tips: Vec<SelectionTip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_actions: Vec<String>,
    /// How often each tool was started, by its id: a workbench that
    /// names no radial slices offers its most used.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_uses: BTreeMap<String, u32>,
    /// Minutes between autosaved copies of edited documents; 0 turns
    /// autosave off.
    #[serde(default = "default_autosave_minutes")]
    pub autosave_minutes: u32,
    /// Looking for newer printCAD releases.
    #[serde(default)]
    pub updates: UpdateSettings,
    /// Which of the status bar's readouts show.
    #[serde(default)]
    pub status_bar: StatusBarSettings,
    /// What the next start brings back of this run.
    #[serde(default)]
    pub session: SessionSettings,
    /// What the app asks before it writes a document's file.
    #[serde(default)]
    pub files: FileSettings,
    /// The card over the view naming the active tool and its keys.
    #[serde(default)]
    pub tool_hint: ToolHintSettings,
}

/// The tool card over the view: whether it shows, and where the user
/// dragged it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolHintSettings {
    pub show: bool,
    /// Its top left corner from the view's, in points; `None` keeps it in
    /// the view's top left corner.
    pub offset: Option<[f32; 2]>,
}

impl Default for ToolHintSettings {
    fn default() -> Self {
        Self {
            show: true,
            offset: None,
        }
    }
}

/// The status bar's readouts, each shown or left out from the bar's own
/// menu. A busy job's progress and its Cancel, a recording and a running
/// script always show. All show but the quick measure, which asks the
/// kernel for each new selection's least distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusBarSettings {
    /// The bench's state dot and title while nothing is busy.
    pub state: bool,
    /// What is selected, or under the cursor.
    pub selection: bool,
    /// The switches of the log, the console and the assistant.
    pub panel_switches: bool,
    /// The connected 6-DoF mouse.
    pub device: bool,
    /// Frames per second and scene redraws.
    pub performance: bool,
    /// The document server's dot.
    pub server: bool,
    /// The mode the bench says it is in.
    pub mode: bool,
    /// The selection's bounding box.
    pub size: bool,
    /// The point under the cursor.
    pub coordinates: bool,
    /// What the selection measures: an edge's length, a face's area, the
    /// least distance and angle between two picks.
    pub quick_measure: bool,
    /// The selected bodies' volume and mass, with the material it is
    /// reckoned in.
    pub mass: bool,
}

impl Default for StatusBarSettings {
    fn default() -> Self {
        Self {
            state: true,
            selection: true,
            panel_switches: true,
            device: true,
            performance: true,
            server: true,
            mode: true,
            size: true,
            coordinates: true,
            quick_measure: false,
            mass: true,
        }
    }
}

/// What a start brings back of the run before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSettings {
    /// Open again the documents that were open when the app last closed.
    pub reopen_documents: bool,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            reopen_documents: true,
        }
    }
}

/// What the app asks before it writes a document's file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileSettings {
    /// Ask before saving over a file an older printCAD wrote, which that
    /// version may then no longer open.
    pub ask_before_saving_older: bool,
    /// Ask what units an STL file is in when one is imported: the format
    /// does not say.
    pub ask_mesh_units: bool,
    /// The units an STL is read in when nothing asks, and the answer
    /// offered first when something does: the last one given.
    pub mesh_units: kernel_api::LengthUnit,
}

impl Default for FileSettings {
    fn default() -> Self {
        Self {
            ask_before_saving_older: true,
            ask_mesh_units: true,
            mesh_units: kernel_api::LengthUnit::Millimetre,
        }
    }
}

/// Looking for newer printCAD releases; nothing is ever downloaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Look once when the app starts.
    pub check_at_start: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check_at_start: true,
        }
    }
}

/// The toolbar rows, top to bottom, each the ids of its groups left to
/// right. Groups of every bench share it; a group not listed goes where
/// its bench puts it. Empty: every group where its bench puts it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolbarLayout {
    /// How its group ids were formed: a layout of another version is put
    /// back to the defaults when settings load.
    #[serde(default = "first_layout_version")]
    pub version: u32,
    pub rows: Vec<Vec<String>>,
}

/// How toolbar group ids are formed now (`std.<name>`, and
/// `<bench>/<category>`, `#n` after a category's second run on a row). A
/// change that gives groups other ids raises it, so saved layouts naming
/// the old ones are let go rather than misplace groups.
pub const TOOLBAR_LAYOUT_VERSION: u32 = 1;

/// A layout saved before layouts carried a version.
fn first_layout_version() -> u32 {
    1
}

impl Default for ToolbarLayout {
    fn default() -> Self {
        Self {
            version: TOOLBAR_LAYOUT_VERSION,
            rows: Vec::new(),
        }
    }
}

/// What the user allowed each installed workbench package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackageSettings {
    /// Look for newer releases of packages installed from GitHub when
    /// the app starts.
    pub check_updates: bool,
    /// Package ids not to load.
    pub disabled: Vec<String>,
    /// What each package may reach, by id; a package missing here may ask
    /// where to save a file and nothing more.
    pub grants: std::collections::BTreeMap<String, PackageGrant>,
    /// The workbench stores whose lists Browse shows: each the address of
    /// a registry's index. A new install starts with printCAD's own.
    pub stores: Vec<String>,
}

/// Where printCAD's own workbench registry publishes its index.
pub const STORE_INDEX: &str = "https://gilbertorconde.github.io/PrintCAD-wb-repo/index.json";

/// What one package may reach beyond its own folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackageGrant {
    /// Ask the user where to save a file it made.
    pub save_dialog: bool,
    /// Ask the user for a file to read.
    pub open_dialog: bool,
    /// Run the native programs it ships.
    pub helper: bool,
    /// Open network connections.
    pub network: bool,
}

impl Default for PackageGrant {
    fn default() -> Self {
        Self {
            save_dialog: true,
            open_dialog: true,
            helper: false,
            network: false,
        }
    }
}

impl Default for PackageSettings {
    fn default() -> Self {
        Self {
            check_updates: true,
            disabled: Vec::new(),
            grants: Default::default(),
            stores: vec![STORE_INDEX.to_string()],
        }
    }
}

impl PackageSettings {
    pub fn grant(&self, id: &str) -> PackageGrant {
        self.grants.get(id).copied().unwrap_or_default()
    }

    pub fn enabled(&self, id: &str) -> bool {
        !self.disabled.iter().any(|d| d == id)
    }
}

/// The AI agents a chat can talk to, and how their changes are allowed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub agents: Vec<AgentSettings>,
    /// A new chat holds each change an agent makes for the user's OK.
    pub ask_before_changes: bool,
    /// A desktop notification says when an agent finished its turn or
    /// needs the user, while the window is in the background.
    pub notify: bool,
    /// What every agent is told to follow, in every document.
    #[serde(default)]
    pub rules: String,
    /// Folders an agent's commands may read and write besides an open
    /// document's own folder and the system's temporary folder.
    #[serde(default)]
    pub folders: Vec<String>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            ask_before_changes: true,
            notify: true,
            rules: String::new(),
            folders: Vec::new(),
        }
    }
}

/// An agent that speaks the Agent Client Protocol: the program to start,
/// its arguments and its environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// `NAME=value` pairs added to its environment.
    pub env: Vec<(String, String)>,
    /// The session options last chosen in its chats (mode, model, effort
    /// ...), by the agent's option id, applied to each new chat.
    pub choices: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The user's keyboard shortcuts, as changes to the defaults: an action
/// listed here takes these keys instead of its own, and an empty list
/// leaves it without a key. Keys are chords as text (`Ctrl+Shift+S`), by
/// action id (`file.save`, `sketch.line`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardSettings {
    pub bindings: std::collections::BTreeMap<String, Vec<String>>,
}

/// The printer's build volume, drawn around the model on request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintingSettings {
    /// Bed width, depth and build height in millimetres.
    pub bed_mm: [f32; 3],
    /// The bed's origin sits at its centre rather than a corner.
    pub origin_center: bool,
    /// The build volume is drawn in the scene.
    pub show_bed: bool,
    /// The command that opens a model in the slicer. `{file}` stands for
    /// the model's path; without it the path goes last. Empty hands the
    /// file to the system's application for its type.
    pub slicer_command: String,
    /// The format a model goes to the slicer in.
    pub slicer_format: SlicerFormat,
    /// Send to slicer sends the print layout: each part flat on the bed,
    /// as many as the parts list prints, rather than the bodies where
    /// they sit.
    pub slicer_layout: bool,
    /// The gap the print layout leaves between parts, mm.
    pub layout_gap_mm: f32,
    /// What the printer's prints come out at, made up for: the factors a
    /// mesh export scales each body by per axis (from a scanned print,
    /// Inspection's compensation), and where they came from.
    pub compensation: Option<PrintCompensation>,
    /// Mesh exports and Send to slicer apply `compensation`.
    pub apply_compensation: bool,
}

/// Scale factors that make up for a printer's shrinkage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintCompensation {
    pub scale: [f64; 3],
    /// How much larger round holes are drawn in radius, mm, before the
    /// scale: negative where they print small.
    #[serde(default)]
    pub holes: f64,
    /// The same of round bosses and pins.
    #[serde(default)]
    pub bosses: f64,
    /// What they were measured from, in the user's words.
    #[serde(default)]
    pub from: String,
}

/// A mesh format a slicer reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SlicerFormat {
    /// Named, closed meshes, one object per body.
    #[default]
    ThreeMf,
    /// Triangles only, read by every slicer.
    Stl,
}

impl Default for PrintingSettings {
    fn default() -> Self {
        Self {
            bed_mm: [220.0, 220.0, 250.0],
            origin_center: false,
            show_bed: false,
            slicer_command: String::new(),
            slicer_format: SlicerFormat::default(),
            slicer_layout: false,
            layout_gap_mm: 5.0,
            compensation: None,
            apply_compensation: false,
        }
    }
}

/// How ids that were renamed are called now; see [`UserSettings::rename_ids`].
pub struct Renames<'a> {
    /// A workbench id.
    pub workbench: &'a dyn Fn(&str) -> String,
    /// A command, tool or action id.
    pub command: &'a dyn Fn(&str) -> String,
    /// A toolbar group's id.
    pub group: &'a dyn Fn(&str) -> String,
}

impl UserSettings {
    /// Settings kept under ids that were renamed move to the new ones:
    /// a workbench's own settings, keys bound to commands, toolbar groups.
    /// Where both an old and a new entry exist, the new one stays. A
    /// toolbar layout of another version goes back to the defaults.
    pub fn rename_ids(&mut self, renames: &Renames<'_>) {
        let workbenches = std::mem::take(&mut self.workbenches);
        let (renamed, kept): (Vec<_>, Vec<_>) = workbenches
            .into_iter()
            .partition(|(id, _)| (renames.workbench)(id) != *id);
        self.workbenches.extend(kept);
        for (id, value) in renamed {
            self.workbenches
                .entry((renames.workbench)(&id))
                .or_insert(value);
        }
        let bindings = std::mem::take(&mut self.keyboard.bindings);
        let (renamed, kept): (Vec<_>, Vec<_>) = bindings
            .into_iter()
            .partition(|(id, _)| (renames.command)(id) != *id);
        self.keyboard.bindings.extend(kept);
        for (id, keys) in renamed {
            self.keyboard
                .bindings
                .entry((renames.command)(&id))
                .or_insert(keys);
        }
        for layout in std::iter::once(&mut self.toolbars).chain(
            self.workspaces
                .values_mut()
                .chain(self.previous_workspace.iter_mut())
                .map(|w| &mut w.toolbars),
        ) {
            if layout.version != TOOLBAR_LAYOUT_VERSION {
                *layout = ToolbarLayout::default();
                continue;
            }
            for group in layout.rows.iter_mut().flatten() {
                *group = (renames.group)(group);
            }
        }
    }
}

fn default_workbench_tabs() -> bool {
    true
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            camera: CameraSettings::default(),
            lighting: LightingSettings::default(),
            rendering: RenderingSettings::default(),
            import: ImportSettings::default(),
            preferred_gpu: None,
            fps_cap: 0.0,
            ui_density: UiDensity::default(),
            interface_scale: default_interface_scale(),
            collapse_toolbar_labels: false,
            sixdof: SixDofSettings::default(),
            diagnostics: DiagnosticsSettings::default(),
            printing: PrintingSettings::default(),
            workbenches: std::collections::HashMap::new(),
            keyboard: KeyboardSettings::default(),
            ai: AiSettings::default(),
            packages: PackageSettings::default(),
            toolbars: ToolbarLayout::default(),
            hide_toolbars: false,
            workspaces: BTreeMap::new(),
            previous_workspace: None,
            left_panel_folded: false,
            workbench_tabs: true,
            workbench_order: Vec::new(),
            tabbed_tool_ribbon: false,
            tool_panel_pins: BTreeMap::new(),
            recent_commands: Vec::new(),
            history_follows_selection: false,
            radial: BTreeMap::new(),
            show_selection_actions: true,
            expanded_tooltips: true,
            contextual_tips: true,
            dismissed_tips: Vec::new(),
            hidden_actions: Vec::new(),
            tool_uses: BTreeMap::new(),
            autosave_minutes: default_autosave_minutes(),
            updates: UpdateSettings::default(),
            status_bar: StatusBarSettings::default(),
            session: SessionSettings::default(),
            files: FileSettings::default(),
            tool_hint: ToolHintSettings::default(),
        }
    }
}

/// Files the app writes for a developer rather than for the user: off by
/// default, since they are only worth having when there is someone to send
/// them to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticsSettings {
    /// A STEP or IGES import writes what the reader had to say (the warnings
    /// by kind and in full, the faces that will draw with gaps, what was
    /// skipped) to a file in the temp dir, for the kernel's or printCAD's
    /// developers.
    pub import_report: bool,
}

/// How a 6-DoF mouse (a six-axis navigation puck) drives the view.
///
/// Readings arrive in the device's own units and are divided by
/// [`SixDofSettings::full_scale`] before anything else, so the speeds below
/// are "how far the view moves per second at full deflection" and stay
/// meaningful across devices. The daemon has its own sensitivity, dead zone
/// and inversion settings that act first; these sit on top, for tuning the
/// feel inside the app without changing what every other application sees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SixDofSettings {
    /// Whether a 6-DoF mouse steers the view at all.
    pub enabled: bool,
    /// The reading a fully deflected axis produces.
    pub full_scale: f32,
    /// Deflection below this fraction of full scale is treated as rest.
    pub dead_zone: f32,
    /// How fast each movement drives the view at full deflection, in the
    /// units of whatever it is assigned to.
    pub speed: [f32; 6],
    /// Pass only the axis that moved most, so a gesture stays square.
    pub dominant_axis: bool,
    /// What each of the puck's six movements does to the view, in the order
    /// the device reports them: three pushes, then three turns.
    pub assign: [SixDofMotion; 6],
    /// Which of those six read backwards.
    pub invert: [bool; 6],
    /// What each of the device's buttons does, by button number. Buttons
    /// past the end of the list do nothing.
    pub buttons: Vec<SixDofButtonAction>,
}

impl Default for SixDofSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            full_scale: 350.0,
            dead_zone: 0.02,
            dominant_axis: false,
            // Measured against a SpaceMouse Pro Wireless: axis 0 is the
            // sideways push, 1 the lift, 2 the forward push, 3 the tilt, 4
            // the twist and 5 the rocking.
            assign: [
                SixDofMotion::PanSideways,
                SixDofMotion::Zoom,
                SixDofMotion::PanUpDown,
                SixDofMotion::Tilt,
                SixDofMotion::Roll,
                SixDofMotion::Turn,
            ],
            invert: [false; 6],
            speed: [900.0, 6.0, 900.0, 90.0, 45.0, 90.0],
            buttons: vec![
                SixDofButtonAction::FitView,
                SixDofButtonAction::ToggleProjection,
            ],
        }
    }
}

/// What pressing a button on a 6-DoF mouse does.
///
/// These are the app's own actions. The daemon has button actions of its own
/// (hold rotation or translation at zero, pass only the dominant axis) that
/// act before anything reaches the app, and belong to it rather than here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SixDofButtonAction {
    #[default]
    None,
    /// Frame the whole model.
    FitView,
    ViewFront,
    ViewRear,
    ViewLeft,
    ViewRight,
    ViewTop,
    ViewBottom,
    /// The three-quarter view from the front, top and right.
    ViewIsometric,
    /// Switch between perspective and orthographic.
    ToggleProjection,
}

impl SixDofButtonAction {
    /// Every action, in the order a chooser should list them.
    pub const ALL: [SixDofButtonAction; 10] = [
        SixDofButtonAction::None,
        SixDofButtonAction::FitView,
        SixDofButtonAction::ViewIsometric,
        SixDofButtonAction::ViewFront,
        SixDofButtonAction::ViewRear,
        SixDofButtonAction::ViewLeft,
        SixDofButtonAction::ViewRight,
        SixDofButtonAction::ViewTop,
        SixDofButtonAction::ViewBottom,
        SixDofButtonAction::ToggleProjection,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SixDofButtonAction::None => "Nothing",
            SixDofButtonAction::FitView => "Fit the model",
            SixDofButtonAction::ViewIsometric => "Isometric view",
            SixDofButtonAction::ViewFront => "Front view",
            SixDofButtonAction::ViewRear => "Rear view",
            SixDofButtonAction::ViewLeft => "Left view",
            SixDofButtonAction::ViewRight => "Right view",
            SixDofButtonAction::ViewTop => "Top view",
            SixDofButtonAction::ViewBottom => "Bottom view",
            SixDofButtonAction::ToggleProjection => "Switch projection",
        }
    }
}

/// What one movement of the puck does to the view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SixDofMotion {
    /// The movement is ignored.
    #[default]
    None,
    /// Slide the view left and right.
    PanSideways,
    /// Slide the view up and down.
    PanUpDown,
    /// Move closer and further away.
    Zoom,
    /// Turn about the screen's horizontal.
    Tilt,
    /// Turn about the screen's vertical.
    Turn,
    /// Spin about the direction the view points.
    Roll,
}

impl SixDofMotion {
    /// Every motion, in the order a chooser should list them.
    pub const ALL: [SixDofMotion; 7] = [
        SixDofMotion::None,
        SixDofMotion::PanSideways,
        SixDofMotion::PanUpDown,
        SixDofMotion::Zoom,
        SixDofMotion::Tilt,
        SixDofMotion::Turn,
        SixDofMotion::Roll,
    ];

    /// What one unit of speed means for this motion.
    pub fn speed_unit(self) -> &'static str {
        match self {
            SixDofMotion::None => "",
            SixDofMotion::PanSideways | SixDofMotion::PanUpDown => "px/s",
            SixDofMotion::Zoom => "steps/s",
            SixDofMotion::Tilt | SixDofMotion::Turn | SixDofMotion::Roll => "deg/s",
        }
    }

    /// A speed worth starting from, since the units differ per motion.
    pub fn default_speed(self) -> f32 {
        match self {
            SixDofMotion::None => 0.0,
            SixDofMotion::PanSideways | SixDofMotion::PanUpDown => 900.0,
            SixDofMotion::Zoom => 6.0,
            SixDofMotion::Tilt | SixDofMotion::Turn => 90.0,
            SixDofMotion::Roll => 45.0,
        }
    }

    /// The range a speed field should offer for this motion.
    pub fn speed_range(self) -> std::ops::RangeInclusive<f64> {
        match self {
            SixDofMotion::None => 0.0..=0.0,
            SixDofMotion::PanSideways | SixDofMotion::PanUpDown => 50.0..=4000.0,
            SixDofMotion::Zoom => 0.5..=40.0,
            SixDofMotion::Tilt | SixDofMotion::Turn | SixDofMotion::Roll => 5.0..=360.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SixDofMotion::None => "Nothing",
            SixDofMotion::PanSideways => "Pan sideways",
            SixDofMotion::PanUpDown => "Pan up and down",
            SixDofMotion::Zoom => "Zoom",
            SixDofMotion::Tilt => "Tilt",
            SixDofMotion::Turn => "Turn",
            SixDofMotion::Roll => "Roll",
        }
    }
}

/// Import defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSettings {
    pub tessellation: kernel_api::TessellationSettings,
}

/// Alternate viewport palettes keep the user's individual colour choices intact.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VisualMode {
    #[default]
    Standard,
    HighContrast,
    ColorVision,
}

#[derive(Clone, Copy)]
pub struct StateColors {
    pub selected: [f32; 3],
    pub candidate: [f32; 3],
    pub valid: [f32; 3],
    pub failed: [f32; 3],
    pub external: [f32; 3],
}

impl VisualMode {
    pub fn colors(self) -> StateColors {
        match self {
            Self::Standard => StateColors {
                selected: default_selection_color(),
                candidate: [1., 0.75, 0.2],
                valid: [0.07, 0.69, 0.32],
                failed: [0.94, 0.16, 0.12],
                external: [0.78, 0.49, 1.],
            },
            Self::HighContrast => StateColors {
                selected: [0., 1., 1.],
                candidate: [1., 1., 0.],
                valid: [0.4, 1., 0.22],
                failed: [1., 0.28, 0.58],
                external: [0.83, 0.64, 1.],
            },
            Self::ColorVision => StateColors {
                selected: [0.28, 0.72, 1.],
                candidate: [1., 0.86, 0.23],
                valid: [0., 0.78, 0.64],
                failed: [1., 0.46, 0.12],
                external: [0.87, 0.62, 0.86],
            },
        }
    }
}

/// Rendering quality settings
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderingSettings {
    #[serde(default)]
    pub visual_mode: VisualMode,
    /// MSAA sample count (1 = disabled, 2, 4, or 8)
    pub msaa_samples: u8,
    /// Whether to show the in-app log panel at the bottom of the viewport
    pub show_log_panel: bool,
    /// The colour a selected face is painted.
    #[serde(default = "default_selection_color")]
    pub selection_color: [f32; 3],
    /// How much of that paint, up to [`MAX_SELECTION_OPACITY`]: the face
    /// always shows through.
    #[serde(default = "default_selection_opacity")]
    pub selection_opacity: f32,
    /// The colour a feature being edited shows what it adds or takes in:
    /// its faces in it at `preview_opacity`, its edges in it whole.
    #[serde(default = "default_preview_color")]
    pub preview_color: [f32; 3],
    /// How much of that colour a preview's faces take, up to
    /// [`MAX_SELECTION_OPACITY`]: what is behind them shows through.
    #[serde(default = "default_preview_opacity")]
    pub preview_opacity: f32,
    /// How every body in the scene is drawn.
    #[serde(default)]
    pub draw_style: DrawStyle,
    /// Width of silhouette emphasis in display pixels; zero disables it.
    #[serde(default)]
    pub silhouette_px: f32,
    #[serde(default)]
    pub ambient_occlusion: bool,
    /// Whether the annotations imported files carry (dimensions,
    /// tolerances, datums, notes) are drawn over the scene.
    #[serde(default = "default_show_annotations")]
    pub show_annotations: bool,
    /// Whether a grid lies on the selected plane through the origin.
    #[serde(default)]
    pub show_grid: bool,
    /// Which origin plane carries the grid.
    #[serde(default)]
    pub grid_plane: GridPlane,
    /// The grid's colour.
    #[serde(default = "default_grid_color")]
    pub grid_color: [f32; 3],
    /// How strongly the grid shows, 0..=1, on top of its fading by
    /// spacing and distance.
    #[serde(default = "default_grid_opacity")]
    pub grid_opacity: f32,
    /// How the grid's lines are drawn.
    #[serde(default)]
    pub grid_style: GridStyle,
    /// Whether the origin's three planes (XY, XZ, YZ) draw as see-through
    /// squares around it.
    #[serde(default)]
    pub show_origin_planes: bool,
    /// Whether the two world axes on the grid's plane draw through the
    /// origin in their own colours, with the grid or without it.
    #[serde(default)]
    pub show_origin_lines: bool,
    /// Whether a solid cut by the clipping plane shows a hatched cap of
    /// material on the plane; off, its inside shows through the cut.
    #[serde(default = "default_solid_section_caps")]
    pub solid_section_caps: bool,
    /// Colours the user keeps to pick again, in the order added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_colors: Vec<[f32; 3]>,
    /// The largest turn, in degrees, a curved face of a built solid takes
    /// between two drawn facets: smaller draws rounder circles with more
    /// triangles. The solid itself is exact whatever this is.
    #[serde(default = "default_curve_step_deg")]
    pub curve_step_deg: f32,
    /// Optional refinement floor and triangle edge ceiling for built solids, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_edge: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_edge: Option<f32>,
}

fn default_solid_section_caps() -> bool {
    true
}

fn default_show_annotations() -> bool {
    true
}

fn default_autosave_minutes() -> u32 {
    5
}

fn default_curve_step_deg() -> f32 {
    10.0
}

/// How the scene draws its bodies.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DrawStyle {
    /// Lit surfaces with their face-boundary edges drawn over them.
    #[default]
    ShadedEdges,
    /// Lit surfaces alone.
    Shaded,
    /// Face-boundary edges alone, nothing filled; a mesh with no such
    /// edges (a scan) shows its triangles.
    Wireframe,
    Technical,
    Xray,
    Presentation,
}

impl DrawStyle {
    pub const ALL: [DrawStyle; 6] = [
        DrawStyle::ShadedEdges,
        DrawStyle::Shaded,
        DrawStyle::Wireframe,
        DrawStyle::Technical,
        DrawStyle::Xray,
        DrawStyle::Presentation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DrawStyle::ShadedEdges => "Shaded with edges",
            DrawStyle::Shaded => "Shaded",
            DrawStyle::Wireframe => "Wireframe",
            DrawStyle::Technical => "Technical illustration",
            DrawStyle::Xray => "X-ray",
            DrawStyle::Presentation => "Presentation",
        }
    }
}

/// The most opaque the selection paint gets. Short of fully opaque, so the
/// paint always draws as an overlay over the surface it selects rather than
/// competing with it for the same depth.
pub const MAX_SELECTION_OPACITY: f32 = 0.9;

/// The selection paint: the interface's accent blue, apart from the
/// sketches' white and green and from the hover's amber.
fn default_selection_color() -> [f32; 3] {
    [0.24, 0.56, 1.0]
}

fn default_selection_opacity() -> f32 {
    0.42
}

/// Selection colours earlier versions set as the default. A settings file
/// holding one of them never chose it, so it takes today's default.
const FORMER_SELECTION_COLORS: [[f32; 3]; 1] = [[0.35, 0.95, 0.45]];

fn default_preview_color() -> [f32; 3] {
    [0.10, 0.90, 0.60]
}

fn default_preview_opacity() -> f32 {
    0.35
}

impl RenderingSettings {
    pub fn selection_paint(&self) -> [f32; 3] {
        if self.visual_mode == VisualMode::Standard {
            self.selection_color
        } else {
            self.visual_mode.colors().selected
        }
    }
    pub fn preview_paint(&self) -> [f32; 3] {
        if self.visual_mode == VisualMode::Standard {
            self.preview_color
        } else {
            self.visual_mode.colors().valid
        }
    }
    /// A colour that was only ever the default of an earlier version takes
    /// today's default.
    pub fn retire_former_defaults(&mut self) {
        if FORMER_SELECTION_COLORS.contains(&self.selection_color) {
            self.selection_color = default_selection_color();
            self.selection_opacity = default_selection_opacity();
        }
    }
}

/// How a grid's lines are drawn: whole, in dashes or in dots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GridStyle {
    Solid,
    Dashed,
    #[default]
    Dotted,
}

impl GridStyle {
    /// The pattern along a line, in pixels: a period and how much of it is
    /// drawn; a period of zero is solid.
    pub fn dash(self) -> [f32; 2] {
        match self {
            GridStyle::Solid => [0.0, 0.0],
            GridStyle::Dashed => [9.0, 5.0],
            GridStyle::Dotted => [5.0, 1.5],
        }
    }
}

fn default_grid_color() -> [f32; 3] {
    [0.42, 0.45, 0.5]
}

fn default_grid_opacity() -> f32 {
    0.6
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GridPlane {
    #[default]
    FollowView,
    Ground,
}

impl Default for RenderingSettings {
    fn default() -> Self {
        Self {
            visual_mode: VisualMode::default(),
            msaa_samples: 4,
            show_log_panel: false,
            selection_color: default_selection_color(),
            selection_opacity: default_selection_opacity(),
            preview_color: default_preview_color(),
            preview_opacity: default_preview_opacity(),
            draw_style: DrawStyle::default(),
            silhouette_px: 0.,
            ambient_occlusion: false,
            show_annotations: default_show_annotations(),
            show_grid: false,
            grid_plane: GridPlane::default(),
            grid_color: default_grid_color(),
            grid_opacity: default_grid_opacity(),
            grid_style: GridStyle::default(),
            show_origin_planes: false,
            show_origin_lines: false,
            solid_section_caps: default_solid_section_caps(),
            custom_colors: Vec::new(),
            curve_step_deg: default_curve_step_deg(),
            min_edge: None,
            max_edge: None,
        }
    }
}

fn default_edge_line_color() -> [f32; 3] {
    [0.08, 0.08, 0.08]
}

fn default_edge_line_width() -> f32 {
    3.0
}

fn default_specular_shininess() -> f32 {
    64.0
}

fn default_specular_intensity() -> f32 {
    0.38
}

/// Settings for the 3D viewport lighting system
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightingSettings {
    pub main_light: LightSource,
    pub backlight: LightSource,
    pub fill_light: LightSource,
    pub ambient_intensity: f32,
    pub ambient_color: [f32; 3],
    /// Blinn-Phong specular exponent (larger = tighter highlight). Typical CAD-style
    /// shaded modes land visually in roughly the 40-96 range for machined metal.
    #[serde(default = "default_specular_shininess")]
    pub specular_shininess: f32,
    /// Specular strength (0 = matte Lambert; ~0.3-0.5 matches the default
    /// shape specular channel in many CAD viewers).
    #[serde(default = "default_specular_intensity")]
    pub specular_intensity: f32,
    /// RGB color (0–1) for face-boundary edge lines drawn over solid bodies.
    #[serde(default = "default_edge_line_color")]
    pub edge_line_color: [f32; 3],
    /// Raster line width in pixels for those edges (clamped to the GPU at draw time).
    #[serde(default = "default_edge_line_width")]
    pub edge_line_width: f32,
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self {
            main_light: LightSource {
                enabled: true,
                horizontal_angle: 100.0,
                vertical_angle: -46.0,
                color: [0.9, 0.9, 0.9],
                intensity: 0.9,
            },
            backlight: LightSource {
                enabled: true,
                horizontal_angle: -130.0,
                vertical_angle: -10.0,
                color: [0.8, 0.8, 0.85],
                intensity: 0.6,
            },
            fill_light: LightSource {
                enabled: true,
                horizontal_angle: -40.0,
                vertical_angle: 5.0,
                color: [0.7, 0.8, 1.0],
                intensity: 0.4,
            },
            ambient_intensity: 0.2,
            ambient_color: [1.0, 1.0, 1.0],
            specular_shininess: default_specular_shininess(),
            specular_intensity: default_specular_intensity(),
            edge_line_color: default_edge_line_color(),
            edge_line_width: default_edge_line_width(),
        }
    }
}

/// A single light source with direction defined by angles
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightSource {
    pub enabled: bool,
    /// Horizontal angle in degrees (0 = front, 90 = right, -90 = left, 180 = back)
    pub horizontal_angle: f32,
    /// Vertical angle in degrees (0 = horizon, 90 = top, -90 = bottom)
    pub vertical_angle: f32,
    /// RGB color (0.0 - 1.0)
    pub color: [f32; 3],
    /// Intensity multiplier (0.0 - 1.0)
    pub intensity: f32,
}

impl LightSource {
    /// Direction in **CAD navigation canonical** space (Y-up: +X right, +Y up, +Z forward).
    /// For rendering, use [`Self::direction_world`] so Z-up imports match the axis preset.
    pub fn direction(&self) -> [f32; 3] {
        let h = self.horizontal_angle.to_radians();
        let v = self.vertical_angle.to_radians();
        let cos_v = v.cos();
        [
            h.sin() * cos_v, // X
            -v.sin(),        // Y (up)
            h.cos() * cos_v, // Z (forward)
        ]
    }

    /// World-space direction for the active axis preset (`CameraSettings::axis_preset`).
    pub fn direction_world(&self, axis_preset: AxisPreset) -> [f32; 3] {
        AxisSystem::from_preset(axis_preset).canonical_light_direction_world_array(self.direction())
    }
}

/// Camera / navigation preferences (focal-distance viewport model).
///
/// Distances are **millimetres** (printCAD world unit; matches STEP import).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraSettings {
    /// Zoom toward cursor (focal-plane correction after dolly / ortho scale).
    #[serde(default = "default_true")]
    pub zoom_to_cursor: bool,
    #[serde(default)]
    pub invert_zoom: bool,
    /// Per scroll-line multiplicative factor (`factor^steps`). Slightly below 1.0 zooms in.
    #[serde(default = "default_wheel_zoom_factor")]
    pub wheel_zoom_factor: f32,
    #[serde(default)]
    pub orbit_sensitivity: f32,
    /// Orbit rotates about the GPU-picked point under the cursor when a middle-button orbit drag
    /// begins, without reframing (no jump to frame center).
    #[serde(default)]
    pub orbit_pivot_pick: bool,
    #[serde(default = "default_pan_sensitivity")]
    pub pan_sensitivity: f32,
    #[serde(default)]
    pub orbit_yaw_axis: OrbitYawAxis,
    /// Minimum focal distance (mm); prevents dollying through the pivot.
    #[serde(default = "default_min_focal_distance")]
    pub min_focal_distance: f32,
    #[serde(default = "default_max_focal_distance")]
    pub max_focal_distance: f32,
    pub projection: ProjectionMode,
    pub fov_degrees: f32,
    /// World-space height of the ortho frustum (mm), independent of perspective FOV.
    #[serde(default = "default_ortho_height_mm")]
    pub ortho_height_mm: f32,
    #[serde(default = "default_true")]
    pub auto_near_far: bool,
    #[serde(default = "default_near_far_near_ratio")]
    pub near_far_near_ratio: f32,
    #[serde(default = "default_near_far_depth_ratio_cap")]
    pub near_far_depth_ratio_cap: f32,
    #[serde(default = "default_near_far_margin")]
    pub near_far_margin: f32,
    #[serde(default = "default_view_transition_ms")]
    pub view_transition_ms: f32,
    #[serde(default = "default_click_drag_threshold_px")]
    pub click_drag_threshold_px: f32,
    pub axis_preset: AxisPreset,
    /// What scrolling does: zoom always, or on a touchpad orbit and pan.
    #[serde(default)]
    pub navigation: NavigationStyle,
}

fn default_true() -> bool {
    true
}

fn default_wheel_zoom_factor() -> f32 {
    0.95
}

fn default_pan_sensitivity() -> f32 {
    1.0
}

fn default_min_focal_distance() -> f32 {
    1.0
}

fn default_max_focal_distance() -> f32 {
    5_000.0
}

fn default_ortho_height_mm() -> f32 {
    150.0
}

fn default_near_far_near_ratio() -> f32 {
    0.001
}

fn default_near_far_depth_ratio_cap() -> f32 {
    100_000.0
}

fn default_near_far_margin() -> f32 {
    100.0
}

fn default_view_transition_ms() -> f32 {
    400.0
}

fn default_click_drag_threshold_px() -> f32 {
    4.0
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            zoom_to_cursor: default_true(),
            invert_zoom: false,
            wheel_zoom_factor: default_wheel_zoom_factor(),
            orbit_sensitivity: 0.4,
            orbit_pivot_pick: false,
            pan_sensitivity: default_pan_sensitivity(),
            orbit_yaw_axis: OrbitYawAxis::default(),
            min_focal_distance: default_min_focal_distance(),
            max_focal_distance: default_max_focal_distance(),
            projection: ProjectionMode::Perspective,
            fov_degrees: 50.0,
            ortho_height_mm: default_ortho_height_mm(),
            auto_near_far: default_true(),
            near_far_near_ratio: default_near_far_near_ratio(),
            near_far_depth_ratio_cap: default_near_far_depth_ratio_cap(),
            near_far_margin: default_near_far_margin(),
            view_transition_ms: default_view_transition_ms(),
            click_drag_threshold_px: default_click_drag_threshold_px(),
            axis_preset: AxisPreset::default(),
            navigation: NavigationStyle::default(),
        }
    }
}

impl CameraSettings {
    /// The preferences the view's camera maths reads.
    pub fn view_settings(&self) -> viewport_camera::focal_view::ViewSettings {
        viewport_camera::focal_view::ViewSettings {
            min_focal_distance: self.min_focal_distance,
            max_focal_distance: self.max_focal_distance,
            projection: self.projection,
            fov_degrees: self.fov_degrees,
            ortho_height: self.ortho_height_mm,
            keep_horizon: self.orbit_yaw_axis == OrbitYawAxis::WorldUp,
            orbit_sensitivity: self.orbit_sensitivity,
            pan_sensitivity: self.pan_sensitivity,
            wheel_zoom_factor: self.wheel_zoom_factor,
            invert_zoom: self.invert_zoom,
            zoom_to_cursor: self.zoom_to_cursor,
            auto_near_far: self.auto_near_far,
            near_far_near_ratio: self.near_far_near_ratio,
            near_far_depth_ratio_cap: self.near_far_depth_ratio_cap,
            near_far_margin: self.near_far_margin,
            view_transition_ms: self.view_transition_ms,
        }
    }
}

/// How the pointer moves the view.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum NavigationStyle {
    /// Middle drag orbits, right drag pans, the wheel zooms.
    #[default]
    Mouse,
    /// As with a mouse, and a two-finger scroll orbits, with Shift pans,
    /// with Ctrl zooms, as a pinch does.
    Touchpad,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum OrbitYawAxis {
    #[default]
    WorldUp,
    CameraUp,
}

pub use viewport_camera::focal_view::ProjectionMode;

pub struct SettingsStore {
    path: PathBuf,
    saving_disabled: Arc<AtomicBool>,
}

fn dirs() -> Option<ProjectDirs> {
    ProjectDirs::from(QUALIFIER, ORGANIZATION, APPLICATION)
}

/// A file of the application's configuration folder, by name. `None` when
/// the system names no configuration folder.
pub fn config_path(name: &str) -> Option<PathBuf> {
    dirs().map(|dirs| dirs.config_dir().join(name))
}

/// Where workbench packages are installed, one folder each.
pub fn workbenches_dir() -> Option<PathBuf> {
    dirs().map(|dirs| dirs.data_dir().join("workbenches"))
}

/// Where workbench packages' compiled components are kept between runs.
pub fn compiled_packages_dir() -> Option<PathBuf> {
    dirs().map(|dirs| dirs.cache_dir().join("compiled-packages"))
}

/// The index of the workbench store at `url` as last fetched, for
/// browsing offline: one file per store, named after its address.
pub fn store_cache(url: &str) -> Option<PathBuf> {
    let hash = local_ipc::stable_key(url);
    dirs().map(|dirs| {
        dirs.data_dir()
            .join("stores")
            .join(format!("{hash:016x}.json"))
    })
}

/// Where autosaved copies of edited documents wait, until saved, closed
/// or recovered.
pub fn recovery_dir() -> Option<PathBuf> {
    dirs().map(|dirs| dirs.data_dir().join("recovery"))
}

/// Where the document servers keep each document's op log, keyed by the
/// document's path.
pub fn oplog_dir() -> Option<PathBuf> {
    dirs().map(|dirs| dirs.data_dir().join("oplogs"))
}

/// Where a crash leaves its reports, a folder each.
pub fn crash_reports_dir() -> Option<PathBuf> {
    dirs().map(|dirs| dirs.data_dir().join("crash-reports"))
}

/// The folder the user's scripts live in: every `.lua` file there is a
/// command of the application. `None` when the system names no
/// configuration folder.
pub fn scripts_dir() -> Option<PathBuf> {
    dirs().map(|dirs| dirs.config_dir().join("scripts"))
}

impl SettingsStore {
    pub fn new() -> Result<Self, SettingsError> {
        let dirs = dirs().ok_or(SettingsError::MissingProjectDirs)?;
        let config_dir = dirs.config_dir();
        fs::create_dir_all(config_dir)?;
        let path = config_dir.join(SETTINGS_FILE);
        Ok(Self {
            path,
            saving_disabled: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn load(&self) -> Result<UserSettings, SettingsError> {
        let mut settings: UserSettings =
            json_file::load(&self.path).inspect_err(|_| self.disable_saving())?;
        settings.rendering.retire_former_defaults();
        Ok(settings)
    }

    pub fn save(&self, settings: &UserSettings) -> Result<(), SettingsError> {
        if self.saving_disabled.load(Ordering::Relaxed) {
            return Err(SettingsError::SavingDisabled);
        }
        json_file::keep(&self.path, settings)
    }

    /// Keep defaults in memory without replacing a file that failed to read.
    pub fn disable_saving(&self) {
        self.saving_disabled.store(true, Ordering::Relaxed);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where the chats kept with each document are written.
    pub fn chats_file_path() -> Result<PathBuf, SettingsError> {
        let dirs = dirs().ok_or(SettingsError::MissingProjectDirs)?;
        let config_dir = dirs.config_dir();
        fs::create_dir_all(config_dir)?;
        Ok(config_dir.join("chats.json"))
    }

    pub fn recent_file_path() -> Result<PathBuf, SettingsError> {
        let dirs = dirs().ok_or(SettingsError::MissingProjectDirs)?;
        let config_dir = dirs.config_dir();
        fs::create_dir_all(config_dir)?;
        Ok(config_dir.join(RECENT_FILE_INFO))
    }
}

impl Clone for SettingsStore {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            saving_disabled: self.saving_disabled.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_settings_disable_saves_in_every_clone() {
        let root = std::env::temp_dir().join(format!("settings-store-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = SettingsStore {
            path: root.join("settings.json"),
            saving_disabled: Arc::new(AtomicBool::new(false)),
        };
        let copy = store.clone();
        std::fs::write(store.path(), "{ broken").unwrap();
        assert!(store.load().is_err());
        assert!(copy.save(&UserSettings::default()).is_err());
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "{ broken");
        std::fs::remove_file(store.path()).unwrap();
        assert!(copy.save(&UserSettings::default()).is_err());
        assert!(!store.path().exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_selection_colour_only_ever_the_default_takes_today_s() {
        let mut old = RenderingSettings {
            selection_color: [0.35, 0.95, 0.45],
            selection_opacity: 0.45,
            ..RenderingSettings::default()
        };
        old.retire_former_defaults();
        assert_eq!(
            old.selection_color,
            RenderingSettings::default().selection_color
        );
        // A colour the user chose stays.
        let mut chosen = RenderingSettings {
            selection_color: [1.0, 0.2, 0.6],
            ..RenderingSettings::default()
        };
        chosen.retire_former_defaults();
        assert_eq!(chosen.selection_color, [1.0, 0.2, 0.6]);
    }

    #[test]
    fn diagnostics_are_off_until_asked_for() {
        assert!(!UserSettings::default().diagnostics.import_report);
        // A settings file written before the field existed still loads, and
        // lands on the default rather than failing.
        let older = serde_json::to_value(UserSettings::default()).unwrap();
        let mut older = older.as_object().unwrap().clone();
        older.remove("diagnostics");
        older.remove("tool_panel_pins");
        let loaded: UserSettings =
            serde_json::from_value(serde_json::Value::Object(older)).unwrap();
        assert!(!loaded.diagnostics.import_report);
        assert!(loaded.tool_panel_pins.is_empty());
        assert!(!loaded.tabbed_tool_ribbon);
    }
    #[test]
    fn every_status_bar_readout_shows_until_turned_off() {
        let all = StatusBarSettings::default();
        assert!(all.state && all.selection && all.panel_switches && all.device);
        assert!(all.performance && all.server && all.mode && all.size && all.coordinates);
        assert!(
            !all.quick_measure,
            "it asks the kernel, so it waits to be turned on"
        );
        // A file from before the bar's menu loads with all of them shown,
        // and one naming only some keeps the rest shown.
        let mut older = serde_json::to_value(UserSettings::default()).unwrap();
        older.as_object_mut().unwrap().remove("status_bar");
        let loaded: UserSettings = serde_json::from_value(older).unwrap();
        assert_eq!(loaded.status_bar, all);
        let some: StatusBarSettings =
            serde_json::from_value(serde_json::json!({"performance": false})).unwrap();
        assert_eq!(
            some,
            StatusBarSettings {
                performance: false,
                ..all
            }
        );
    }

    #[test]
    fn curves_draw_finer_than_the_kernel_s_default_and_old_files_take_it() {
        let mut older = serde_json::to_value(RenderingSettings::default()).unwrap();
        older.as_object_mut().unwrap().remove("curve_step_deg");
        let loaded: RenderingSettings = serde_json::from_value(older).unwrap();
        assert_eq!(loaded.curve_step_deg, 10.0);
        assert_eq!((loaded.min_edge, loaded.max_edge), (None, None));
        let mut chosen = loaded;
        chosen.min_edge = Some(0.05);
        chosen.max_edge = Some(3.0);
        let saved = serde_json::to_string(&chosen).unwrap();
        assert_eq!(
            serde_json::from_str::<RenderingSettings>(&saved).unwrap(),
            chosen
        );
    }
}

#[cfg(test)]
mod rename_tests {
    use super::*;

    #[test]
    fn settings_under_old_ids_move_to_the_new_ones() {
        let mut s = UserSettings::default();
        s.workbenches
            .insert("wb.old".into(), serde_json::json!({"a": 1}));
        s.keyboard
            .bindings
            .insert("old.pad".into(), vec!["P".into()]);
        s.keyboard
            .bindings
            .insert("new.pocket".into(), vec!["Q".into()]);
        s.keyboard
            .bindings
            .insert("old.pocket".into(), vec!["W".into()]);
        s.toolbars.rows = vec![vec!["wb.old/Make".into(), "std.file".into()]];
        s.workspaces.insert(
            "Tools".into(),
            Workspace::capture(PanelLayout::default(), &s),
        );
        s.rename_ids(&Renames {
            workbench: &|id| id.replace("wb.old", "wb.new"),
            command: &|id| id.replace("old.", "new."),
            group: &|id| id.replace("wb.old/", "wb.new/"),
        });
        assert_eq!(
            s.workbenches.get("wb.new"),
            Some(&serde_json::json!({"a": 1}))
        );
        assert!(!s.workbenches.contains_key("wb.old"));
        assert_eq!(
            s.keyboard.bindings.get("new.pad"),
            Some(&vec!["P".to_string()])
        );
        assert_eq!(
            s.keyboard.bindings.get("new.pocket"),
            Some(&vec!["Q".to_string()]),
            "a key set under the new id wins"
        );
        assert!(!s.keyboard.bindings.contains_key("old.pad"));
        assert_eq!(s.toolbars.rows, [vec!["wb.new/Make", "std.file"]]);
        assert_eq!(s.workspaces["Tools"].toolbars, s.toolbars);
        // A layout saved before versions reads as the first; one of
        // another version is let go.
        let saved: ToolbarLayout = serde_json::from_str(r#"{"rows": [["std.file"]]}"#).unwrap();
        assert_eq!(saved.version, 1);
        s.toolbars.version = TOOLBAR_LAYOUT_VERSION + 1;
        s.rename_ids(&Renames {
            workbench: &|id| id.into(),
            command: &|id| id.into(),
            group: &|id| id.into(),
        });
        assert_eq!(s.toolbars, ToolbarLayout::default());
    }
}
