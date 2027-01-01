//! The window's UI, one module per region, drawn each frame from
//! `crate::contract`'s inputs and answering with its commands.
//! [`UiLayer`] is all the host sees of it.

mod actions;
mod assistant;
mod bench_ui;
mod breadcrumb;
mod combo_view;
mod command_palette;
mod console_view;
mod context_menu;
mod density;
mod details_modal;
mod edge_limits;
mod export_modal;
mod export_review;
mod feature_tree;
mod fit;
mod floating_card;
mod frame;
mod host_ctx;
mod hud;
mod variables_view;
mod workspaces;
pub(crate) use hud::VIEW_LAYER;
mod checkpoints;
mod legend;
mod log_view;
mod measure;
mod menu_bar;
mod mesh_units_modal;
mod note_card;
mod orientations;
mod overlays;
mod preferences;
mod print_check;
mod property_panel;
mod radial;
mod reference_library;
mod release_notes;
mod save_over_modal;
mod similar;
mod start_page;
mod status_bar;
mod step_import_modal;
mod tab_bar;
mod task_panel;
mod tool_help;
mod toolbar;
mod unsaved_modal;
mod view_toolbar;
mod widget_map;

mod array_task;
mod body_menu;
mod host_tasks;
mod task_blocks;
mod texture_task;
use step_import_modal::StepImportDialogAction;

use core_document::WorkbenchId;
use egui::Context;
use egui_winit::{State, egui as egui_core};
use winit::{event::WindowEvent, window::Window};

use crate::contract::*;
use crate::keymap;
use orientation_cube::{self, OrientationCubeConfig};

/// The panels whose size is dragged, by name, and whether each is sized
/// along the window's width.
const RESIZABLE_PANELS: [(&str, bool); 5] = [
    ("combo_view", true),
    ("task_panel", true),
    ("assistant_panel", true),
    ("console_panel", false),
    ("log_panel", false),
];

pub struct UiLayer {
    ctx: Context,
    state: State,
    display: density::Display,
    narrow_tree_open: bool,
    preferences: preferences::PreferencesState,
    library: reference_library::Library,
    /// `PRINTCAD_BENCH_PREFS=<page>` (or `<page>/<tab>`) opened Preferences
    /// there once.
    bench_prefs_opened: bool,
    /// `PRINTCAD_BENCH_CHAT`'s chat has had `@` typed into it.
    bench_chat_typed: bool,
    /// What the bench hooks ask of the UI.
    hooks: UiHooks,
    /// `PRINTCAD_BENCH_UI`'s pointer steps, played once the scene settles.
    bench_ui: Option<bench_ui::BenchUi>,
    /// The newer release whose notice was put away.
    dismissed_release: Option<String>,
    palette: command_palette::PaletteState,
    /// The pictures a bench lays over the viewport, uploaded once each.
    image_textures: std::collections::HashMap<u64, egui::TextureHandle>,
    orientation_cube_config: OrientationCubeConfig,
    /// Substring filter over the model tree; UI-local.
    tree_filter: String,
    property_tab: PropertyTab,
    workspace_save: Option<workspaces::Save>,
    rename_buffer: Option<(TreeItemId, String)>,
    /// What the Physical group takes the inertia about, by name; the
    /// centre of mass when unset or no longer offered.
    inertia_about: Option<String>,
    /// The start page's recent-files filter; UI-local.
    recent_search: String,
    /// The material the status bar's mass is reckoned in, an index into
    /// the materials list; UI-local, PLA at start.
    mass_material: usize,
    start_view: start_page::StartView,
    /// A message opened from a tree row's "!": the row and the text.
    details: Option<(String, String)>,
    export_review: export_review::State,
    /// The workbench keys last sent to the workbenches.
    workbench_keys: Option<std::collections::HashMap<String, Vec<core_document::Chord>>>,
    /// The keys in effect as of the last frame.
    keymap: keymap::Keymap,
    event_start: usize,
    task_confirm: bool,
    recent_thumbnails: start_page::ThumbnailCache,
    /// Keys the workbench consumed that egui also queued; egui must not
    /// act on them (Tab would move focus, Enter would accept the task).
    swallowed_keys: Vec<egui::Key>,
    console: console_view::ConsoleState,
    assistant: assistant::AssistantState,
    variables: variables_view::VariablesState,
    /// The tree's share of the left column, as its divider was dragged.
    tree_share: f32,
    /// The application's own task in the right panel, and the tab it was
    /// opened in.
    host_task: Option<(Option<uuid::Uuid>, host_tasks::HostTask)>,
    /// A bench's task was open last frame, which an application task waits
    /// behind.
    bench_task_open: bool,
    /// The tab on screen last frame.
    active_tab: Option<uuid::Uuid>,
    /// What is typed on the note card.
    note_draft: note_card::NoteDraft,
    /// The bench's floating card as last drawn.
    card: floating_card::CardState,
}

impl UiLayer {
    /// Let `PRINTCAD_BENCH_UI`'s steps play: the scene has settled.
    pub fn arm_bench_ui(&mut self) {
        if let Some(steps) = self.bench_ui.as_mut() {
            steps.arm();
        }
    }

    /// `PRINTCAD_BENCH_UI`'s viewport click this frame, as fractions of
    /// the viewport.
    pub fn take_bench_view_click(&mut self) -> Option<egui::Pos2> {
        self.bench_ui.as_mut()?.take_view_click()
    }

    /// `PRINTCAD_BENCH_UI` has steps still to play.
    pub fn bench_ui_pending(&self) -> bool {
        self.bench_ui
            .as_ref()
            .is_some_and(bench_ui::BenchUi::pending)
    }

    /// Open one of the application's tasks in the right panel, for the
    /// tab `tab`. A task already open is left as it stands.
    pub fn open_task(
        &mut self,
        document: &core_document::Document,
        open: OpenTask,
        tab: impl Into<Option<uuid::Uuid>>,
    ) {
        let task = match open {
            OpenTask::Placement(body) => host_tasks::HostTask::placement(document, body),
            OpenTask::Appearance(body, face) => {
                host_tasks::HostTask::appearance(document, body, face)
            }
            OpenTask::History(feature) => host_tasks::HostTask::history(document, feature),
            OpenTask::Texture(body, face) => {
                host_tasks::HostTask::Texture(texture_task::TextureTask::open(document, body, face))
            }
            OpenTask::PrintLayout => host_tasks::HostTask::PrintLayout,
            OpenTask::AddNote(body, at) => host_tasks::HostTask::add_note(document, body, at),
            OpenTask::EditNote(note) => {
                let Some(task) = host_tasks::HostTask::edit_note(document, note) else {
                    return;
                };
                task
            }
            OpenTask::Array(body) => {
                host_tasks::HostTask::Array(Box::new(array_task::ArrayTask::open(document, body)))
            }
            OpenTask::Mark(body) => host_tasks::HostTask::Mark(host_tasks::MarkTask::new(body)),
            OpenTask::ComponentArray(component) => {
                let Some(task) = array_task::ArrayTask::open_component(document, component) else {
                    return;
                };
                host_tasks::HostTask::Array(Box::new(task))
            }
        };
        self.host_task = Some((tab.into(), task));
    }

    /// Act on a menu entry that changes the window: a page of the property
    /// panel, a rename, the console's input, an application task.
    fn apply_local(
        &mut self,
        ctx: &Context,
        local: MenuLocal,
        document: &core_document::Document,
        commands: &mut Vec<UiCommand>,
    ) {
        match local {
            MenuLocal::Properties(item, tab) => {
                commands.push(UiCommand::SelectTreeItem(item));
                self.property_tab = tab;
            }
            MenuLocal::Rename(item) => {
                commands.push(UiCommand::SelectTreeItem(item));
                self.property_tab = PropertyTab::Data;
                self.rename_buffer = None;
                ctx.data_mut(|d| d.insert_temp(egui::Id::new(property_panel::FOCUS_LABEL), true));
            }
            MenuLocal::Console(text) => self.console.insert(&text),
            MenuLocal::Task(open) => {
                if self.bench_task_open {
                    app_log::warn("Finish the task that is open first");
                    return;
                }
                self.open_task(document, open, self.active_tab);
            }
        }
    }

    pub fn new(window: &Window, hooks: UiHooks) -> Self {
        let ctx = Context::default();
        ui_kit::apply_theme(&ctx);
        let state = State::new(
            ctx.clone(),
            egui_core::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );

        orientation_cube::warm_face_textures(&ctx);
        let bench_ui = bench_ui::BenchUi::from_spec(hooks.steps.as_deref());

        Self {
            ctx,
            state,
            display: density::Display::default(),
            narrow_tree_open: false,
            preferences: preferences::PreferencesState::default(),
            library: Default::default(),
            bench_prefs_opened: false,
            hooks,
            bench_chat_typed: false,
            bench_ui,
            mass_material: 0,
            dismissed_release: None,
            palette: command_palette::PaletteState::default(),
            image_textures: std::collections::HashMap::new(),
            orientation_cube_config: OrientationCubeConfig::default(),
            tree_filter: String::new(),
            property_tab: PropertyTab::default(),
            workspace_save: None,
            rename_buffer: None,
            inertia_about: None,
            recent_search: String::new(),
            start_view: Default::default(),
            details: None,
            export_review: Default::default(),
            workbench_keys: None,
            keymap: keymap::Keymap::default(),
            event_start: 0,
            task_confirm: false,
            recent_thumbnails: Default::default(),
            swallowed_keys: Vec::new(),
            console: console_view::ConsoleState::load(),
            assistant: Default::default(),
            variables: Default::default(),
            host_task: None,
            bench_task_open: false,
            active_tab: None,
            note_draft: None,
            card: floating_card::CardState::default(),
            tree_share: combo_view::TREE_SHARE,
        }
    }

    /// The panels as they stand now.
    pub fn panel_layout(&self) -> PanelLayout {
        let sizes = RESIZABLE_PANELS
            .iter()
            .filter_map(|&(name, across)| {
                let state =
                    egui::containers::panel::PanelState::load(&self.ctx, egui::Id::new(name))?;
                let size = state.size();
                Some((name.to_string(), if across { size.x } else { size.y }))
            })
            .collect();
        PanelLayout {
            sizes,
            console_open: self.console.open,
            assistant_open: self.assistant.open,
            property_page: self.property_tab,
            tree_share: Some(self.tree_share),
        }
    }

    /// Lay the panels out as `layout` left them: each panel takes its size
    /// when it is next drawn, within the range it allows.
    pub fn restore_panel_layout(&mut self, layout: &PanelLayout) {
        for &(name, across) in &RESIZABLE_PANELS {
            let Some(&size) = layout.sizes.get(name) else {
                continue;
            };
            if !size.is_finite() || size <= 0.0 {
                continue;
            }
            let extent = if across {
                egui::vec2(size, 1.0)
            } else {
                egui::vec2(1.0, size)
            };
            let state = egui::containers::panel::PanelState {
                outer_rect: egui::Rect::from_min_size(egui::Pos2::ZERO, extent),
            };
            self.ctx
                .data_mut(|d| d.insert_persisted(egui::Id::new(name), state));
        }
        self.console.open = layout.console_open;
        self.assistant.open = layout.assistant_open;
        self.property_tab = layout.property_page;
        if let Some(share) = layout.tree_share.filter(|s| (0.0..=1.0).contains(s)) {
            self.tree_share = share;
        }
    }

    /// The row of copies the open array task lays out, for the view's
    /// spacing handle: the array, its direction and its spacing.
    pub fn array_row(&self) -> Option<(core_document::ArrayId, [f32; 3], f32)> {
        match &self.host_task {
            Some((tab, host_tasks::HostTask::Array(task))) if *tab == self.active_tab => {
                task.row_handle()
            }
            _ => None,
        }
    }

    /// The open array task's row spacing, set by the view's handle.
    pub fn drag_array_spacing(&mut self, document: &mut core_document::Document, spacing: f32) {
        if let Some((_, host_tasks::HostTask::Array(task))) = &mut self.host_task {
            task.drag_spacing(document, spacing);
        }
    }

    /// A text field owns the keyboard.
    pub fn wants_keyboard_input(&self) -> bool {
        self.ctx.egui_wants_keyboard_input()
    }

    pub fn popup_open(&self) -> bool {
        egui::Popup::is_any_open(&self.ctx)
    }

    /// A hold never transfers focus out of a widget or a dialog.
    pub fn radial_available(&self) -> bool {
        !self.preferences.open
            && !self.palette.open
            && !self.wants_keyboard_input()
            && !self.popup_open()
            && !self.pointer_over_floating_ui()
    }

    /// Whether something floating owns the pointer: a modal, a menu, a
    /// tooltip, a combo list.
    ///
    /// The viewport and the panels around it live in egui's background
    /// layer, so anything above that is drawn over the 3D scene and should
    /// be the only thing acting on the wheel or showing what is under the
    /// cursor. egui answers with the modal's own layer whenever one is open,
    /// wherever the pointer is, which is what makes a modal modal. Overlays
    /// the shell paints without interaction (the HUD cards, the axis
    /// triad) are built `interactable(false)` and are skipped here.
    /// Whether Preferences is open, holding its draft of the settings.
    pub fn preferences_open(&self) -> bool {
        self.preferences.open
    }

    pub fn pointer_over_floating_ui(&self) -> bool {
        let Some(pos) = self.ctx.pointer_latest_pos() else {
            return false;
        };
        self.ctx
            .layer_id_at(pos)
            .is_some_and(|layer| layer.order != egui::Order::Background)
    }

    /// A newer printCAD is out: a card at the view's bottom right, kept
    /// until put away, with the release and the Updates page a click away.
    /// Whether the card is up.
    fn release_notice(
        preferences: &mut preferences::PreferencesState,
        dismissed_release: &mut Option<String>,
        ctx: &Context,
        release: &package_store::ReleaseCheck,
        viewport: egui::Rect,
        settings: &settings::UserSettings,
        unit: core_document::Unit,
    ) -> bool {
        let package_store::ReleaseCheck::Found {
            tag,
            page,
            newer: true,
        } = release
        else {
            return false;
        };
        if dismissed_release.as_ref() == Some(tag) {
            return false;
        }
        let (details, dismiss) = hud::draw_release_notice(ctx, viewport, tag, page);
        if details {
            preferences.open_at(settings, unit, preferences::PrefGroup::Updates, 0);
        }
        if dismiss || details {
            *dismissed_release = Some(tag.clone());
        }
        true
    }

    /// A newer printCAD wrote the document's file: a card at the view's
    /// bottom right, above the release card when that is up, offering
    /// Save As.
    fn file_notice(
        ctx: &Context,
        viewport: egui::Rect,
        text: &str,
        release_up: bool,
        commands: &mut Vec<UiCommand>,
    ) {
        let lift = if release_up {
            ctx.memory(|m| m.area_rect(egui::Id::new("release_notice")))
                .map_or(0.0, |card| card.height() + ui_kit::tokens::SPACE_2)
        } else {
            0.0
        };
        let (save_as, dismiss) = hud::draw_file_notice(ctx, viewport, lift, text);
        if save_as {
            commands.push(UiCommand::File(FileCommand::SaveAs));
        }
        if save_as || dismiss {
            commands.push(UiCommand::DismissFileNotice);
        }
    }

    /// The card offering back the unsaved edits the document's log holds,
    /// above the cards already up.
    fn unsaved_log_notice(
        ctx: &Context,
        viewport: egui::Rect,
        batches: u32,
        below: &[&str],
        commands: &mut Vec<UiCommand>,
    ) {
        let lift: f32 = below
            .iter()
            .filter_map(|id| ctx.memory(|m| m.area_rect(egui::Id::new(*id))))
            .map(|card| card.height() + ui_kit::tokens::SPACE_2)
            .sum();
        let (restore, discard) = hud::draw_unsaved_log_notice(ctx, viewport, lift, batches);
        if restore {
            commands.push(UiCommand::RestoreUnsaved);
        } else if discard {
            commands.push(UiCommand::DiscardUnsaved);
        }
    }

    /// Whether `chord` runs a command while `active` is the workbench, as
    /// the keys stood at the last frame.
    pub fn is_shortcut(&self, chord: core_document::Chord, active: &WorkbenchId) -> bool {
        self.keymap.lookup(chord, active).is_some()
    }

    /// What the system clipboard holds as text.
    pub fn clipboard_text(&mut self) -> Option<String> {
        self.state.clipboard_text()
    }

    /// Put `text` on the system clipboard with the next frame's output.
    pub fn copy_text(&self, text: String) {
        self.ctx.copy_text(text);
    }

    pub fn can_send_measure(&self) -> bool {
        ui_kit::widgets::can_send_measure(&self.ctx)
    }

    pub fn send_measure(&self, q: core_document::expr::Quantity) -> Result<(), String> {
        ui_kit::widgets::send_measure(&self.ctx, q.value, q.dim.length, q.dim.angle)
    }

    /// The workbench consumed `key`: keep egui from acting on it too.
    pub fn swallow_key(&mut self, key: egui::Key) {
        self.swallowed_keys.push(key);
    }

    /// Physical pixels per logical UI pixel, including the UI's zoom.
    pub fn pixels_per_point(&self) -> f32 {
        self.ctx.pixels_per_point()
    }

    /// Drop keyboard focus (a click landed on the viewport, not a widget).
    pub fn release_focus(&self) {
        self.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }

    /// Translate the press once, before a bench sees it. A field, menu
    /// or dialog keeps its original key, including Tab and Enter.
    pub fn route_task_key(
        &mut self,
        event: &mut WindowEvent,
        active: &WorkbenchId,
        other_task: bool,
        numeric: bool,
        text: bool,
    ) -> Option<bool> {
        use winit::keyboard::{Key, NamedKey};
        let WindowEvent::KeyboardInput { event: key, .. } = event else {
            return None;
        };
        if !key.state.is_pressed()
            || !(self.bench_task_open || self.host_task.is_some() || other_task)
        {
            return None;
        }
        if self.wants_keyboard_input()
            || self.popup_open()
            || self.preferences.open
            || self.palette.open
            || self.ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return Some(false);
        }
        let Some(egui::Event::Key {
            key: translated,
            modifiers,
            ..
        }) = self.state.egui_input().events[self.event_start..]
            .iter()
            .find(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        else {
            return None;
        };
        let chord = keymap::chord_of(*translated, *modifiers)?;
        let outer = matches!(
            chord.key,
            core_document::KeyCode::Enter | core_document::KeyCode::Escape
        );
        if !outer && ((numeric && keymap::types_number(chord)) || (text && chord.types_text())) {
            return None;
        }
        let Some(action) = self.keymap.task_key(chord, active) else {
            return outer.then_some(false);
        };
        self.state
            .egui_input_mut()
            .events
            .truncate(self.event_start);
        if key.repeat {
            return Some(false);
        }
        key.logical_key = Key::Named(if action == core_document::KeyCode::Enter {
            NamedKey::Enter
        } else {
            NamedKey::Escape
        });
        key.text = None;
        Some(true)
    }

    pub fn confirm_task(&mut self) {
        self.task_confirm = true;
    }

    /// A hold owns both the translated key and any text it typed.
    /// Return its press immediately, paired by the host with the physical release.
    pub fn on_window_event(
        &mut self,
        window: &Window,
        event: &WindowEvent,
        radial: Option<(&WorkbenchId, bool)>,
        peek: Option<(&WorkbenchId, bool)>,
    ) -> (egui_winit::EventResponse, Option<keymap::HostAction>) {
        let start = self.state.egui_input().events.len();
        self.event_start = start;
        let response = self.state.on_window_event(window, event);
        let held = take_hold_input(
            self.state.egui_input_mut(),
            start,
            &self.keymap,
            radial,
            peek,
        );
        (response, held)
    }
}

/// Consume only the current window event's translated input, including text.
fn take_hold_input(
    input: &mut egui::RawInput,
    start: usize,
    keymap: &keymap::Keymap,
    radial: Option<(&WorkbenchId, bool)>,
    peek: Option<(&WorkbenchId, bool)>,
) -> Option<keymap::HostAction> {
    let held = input.events[start..].iter().find_map(|event| {
        [
            (radial, keymap::HostAction::Radial),
            (peek, keymap::HostAction::Peek),
        ]
        .into_iter()
        .find_map(|(focus, action)| {
            let (bench, numeric) = focus?;
            (keymap.hold_press(event, bench, numeric) == Some(action)).then_some(action)
        })
    });
    if held.is_some() {
        input.events.truncate(start);
    }
    held
}

#[cfg(test)]
mod hold_input_tests {
    use super::*;
    use egui::{Event, Key, Modifiers};

    #[test]
    fn peek_takes_only_eligible_current_input_and_its_text() {
        let mut settings = settings::KeyboardSettings::default();
        settings.bindings.insert(
            "view.peek".into(),
            ["Alt+H", "7", "Escape", "Enter", "Ctrl+O"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        );
        let map = keymap::Keymap::build(&core_document::DocumentService::default(), &settings, &[]);
        let bench = WorkbenchId::from("test");
        let available = Some((&bench, false));
        let numeric = Some((&bench, true));
        let cases = [
            (
                "press",
                Key::H,
                Modifiers::ALT,
                true,
                false,
                available,
                true,
            ),
            (
                "repeat",
                Key::H,
                Modifiers::ALT,
                true,
                true,
                available,
                true,
            ),
            (
                "release",
                Key::H,
                Modifiers::ALT,
                false,
                false,
                available,
                false,
            ),
            (
                "widget owns input",
                Key::H,
                Modifiers::ALT,
                true,
                false,
                None,
                false,
            ),
            (
                "wrong modifiers",
                Key::H,
                Modifiers::NONE,
                true,
                false,
                available,
                false,
            ),
            (
                "typed number",
                Key::Num7,
                Modifiers::NONE,
                true,
                false,
                numeric,
                false,
            ),
            (
                "reserved escape",
                Key::Escape,
                Modifiers::NONE,
                true,
                false,
                available,
                false,
            ),
            (
                "widget activation",
                Key::Enter,
                Modifiers::NONE,
                true,
                false,
                available,
                true,
            ),
            (
                "another shortcut wins",
                Key::O,
                Modifiers::CTRL,
                true,
                false,
                available,
                false,
            ),
        ];
        for (name, key, modifiers, pressed, repeat, focus, taken) in cases {
            let mut input = egui::RawInput {
                events: vec![
                    Event::Text("earlier input".into()),
                    Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat,
                        modifiers,
                    },
                    Event::Text("h".into()),
                ],
                ..Default::default()
            };
            let original = input.events.clone();
            assert_eq!(
                take_hold_input(&mut input, 1, &map, None, focus),
                taken.then_some(keymap::HostAction::Peek),
                "{name}"
            );
            let expected = if taken { &original[..1] } else { &original[..] };
            assert_eq!(input.events, expected, "{name}");
        }
    }
}

/// The pointer while work runs: the system's busy-in-the-background
/// arrow over anything showing the plain arrow; a text field's caret, a
/// grip's hand and the like stay.
fn working_cursor(cursor: egui::CursorIcon, working: bool) -> egui::CursorIcon {
    if working && cursor == egui::CursorIcon::Default {
        egui::CursorIcon::Progress
    } else {
        cursor
    }
}

/// A resizable panel's contents, laid out in a child spanning the panel
/// and clipped to it, the panel then taking exactly that room. A panel
/// keeps the size its contents report, so a row a fraction too wide (a
/// scroll bar sliding in takes its room a fraction at a time) or a bottom
/// panel's contents a line too tall would otherwise grow it for good, and
/// by how much would depend on the frames that happened to run.
fn panel_contents<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let rect = ui.max_rect();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("panel_contents")
            .max_rect(rect),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let out = add(&mut child);
    ui.advance_cursor_after_rect(rect);
    out
}

/// Turn a panel hook's write-backs into commands. A feature the hook
/// created becomes the tree selection so the host's active object follows;
/// every request the hook made goes to the host as it is.
fn apply_writeback(
    writeback: &host_ctx::PanelWriteback,
    commands: &mut Vec<UiCommand>,
    tree_selection: &mut Option<TreeItemId>,
) {
    match writeback.active_object_changed {
        Some(Some(id)) => *tree_selection = Some(TreeItemId::Feature(id)),
        Some(None) => commands.push(UiCommand::ReleaseActiveObject),
        None => {}
    }
    for request in &writeback.requests {
        commands.push(UiCommand::HostRequest(request.clone()));
    }
    if !writeback.recorded.is_empty() {
        commands.push(UiCommand::Recorded(writeback.recorded.clone()));
    }
}

#[cfg(test)]
mod working_cursor_tests {
    use egui::CursorIcon;

    /// While work runs the plain arrow becomes the busy arrow; a cursor a
    /// widget chose stays; idle, nothing changes.
    #[test]
    fn the_pointer_shows_work_running() {
        assert_eq!(
            super::working_cursor(CursorIcon::Default, true),
            CursorIcon::Progress
        );
        assert_eq!(
            super::working_cursor(CursorIcon::Text, true),
            CursorIcon::Text
        );
        assert_eq!(
            super::working_cursor(CursorIcon::Default, false),
            CursorIcon::Default
        );
    }
}
