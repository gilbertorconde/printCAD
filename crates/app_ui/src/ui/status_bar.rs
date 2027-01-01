//! The status bar: activity or workbench state on the left, selection
//! summary, and mono readouts on the right (coordinates, dimensions,
//! the 6-DoF device, frame counters, the document server).

use axes::AxisSystem;
use core_document::{StatusItems, Unit};
use egui::{RichText, Vec2};
use glam::Vec3;
use ui_kit::sans;
use ui_kit::tokens::*;
use ui_kit::widgets::{mono_label, vseparator};

use super::overlays::rgb;
use crate::contract::{OperationStatus, ServerBadge};

/// Everything the status bar reads this frame.
pub struct StatusBarInputs<'a> {
    pub workspace: bool,
    pub comparison: Option<crate::contract::CompareView>,
    pub visual_mode: settings::VisualMode,
    pub fps: Option<f32>,
    pub scene_redraws_per_s: u32,
    pub hovered_point: Option<[f32; 3]>,
    pub axis_system: AxisSystem,
    pub display_unit: Unit,
    pub pending_imports: u32,
    pub pending_document_open: u32,
    pub operation: Option<&'a OperationStatus>,
    pub server: &'a ServerBadge,
    pub document_saving: bool,
    /// An export waits for the tab's solids to rebuild.
    pub export_waiting: bool,
    /// Bytes packed into the archive being saved, out of the whole.
    pub save_progress: Option<(u64, u64)>,
    /// The connected 6-DoF mouse, when there is one.
    pub nav_device: Option<&'a str>,
    pub items: Option<&'a StatusItems>,
    pub preselect: Option<&'a str>,
    /// The view's picks, when several: shown when the bench names no
    /// selection of its own.
    pub picks: Option<&'a str>,
    /// "x × y × z" of the selection, already formatted.
    pub dimensions: Option<&'a str>,
    /// What the selection measures, a line each, while the quick measure
    /// is on.
    pub quick_measure: &'a [String],
    /// The script running, by name, while one is.
    pub script_running: Option<&'a str>,
    /// A recording is on.
    pub recording: bool,
    /// Which of the log, the console and the assistant are showing.
    pub panels: Panels,
    /// The readouts the user keeps on the bar.
    pub shown: settings::StatusBarSettings,
    /// The Recompute key, which its button's tooltip names.
    pub recompute_key: Option<String>,
    /// The selected bodies' volumes, for their volume and mass.
    pub mass: Option<&'a super::SelectionMass>,
    /// The material the mass is reckoned in, an index into
    /// [`MATERIALS`](super::host_tasks::MATERIALS).
    pub mass_material: usize,
}

/// The panels the bar's buttons open and close.
#[derive(Debug, Default, Clone, Copy)]
pub struct Panels {
    pub log: bool,
    pub console: bool,
    pub assistant: bool,
}

/// What the status bar's buttons asked for.
#[derive(Debug, Default, Clone, Copy)]
pub struct StatusBarResult {
    pub compare: Option<crate::contract::CompareAction>,
    /// The mass's material was picked: its index in the list.
    pub mass_material: Option<usize>,
    /// Stop the operation identified by this token.
    pub cancel_kernel: Option<u64>,
    /// Stop the running script.
    pub stop_script: bool,
    /// Stop the recording and save it.
    pub stop_recording: bool,
    /// Open or close the log panel, the console, the assistant.
    pub toggle_log: bool,
    pub toggle_console: bool,
    pub toggle_assistant: bool,
    /// Rebuild every body from its history.
    pub recompute: bool,
    /// The bar's menu turned a readout on or off: what shows now.
    pub shown: Option<settings::StatusBarSettings>,
}

/// The rows of the bar's menu: each readout's name and its switch.
fn readouts(shown: &mut settings::StatusBarSettings) -> [(&'static str, &mut bool); 11] {
    [
        ("State", &mut shown.state),
        ("Selection", &mut shown.selection),
        ("Panel switches", &mut shown.panel_switches),
        ("6-DoF mouse", &mut shown.device),
        ("Frame rate", &mut shown.performance),
        ("Document server", &mut shown.server),
        ("Mode", &mut shown.mode),
        ("Size", &mut shown.size),
        ("Coordinates", &mut shown.coordinates),
        ("Quick measure", &mut shown.quick_measure),
        ("Mass", &mut shown.mass),
    ]
}

/// The bar's menu: a switch per readout, the menu kept open between them.
fn readout_menu(
    ui: &mut egui::Ui,
    shown: settings::StatusBarSettings,
) -> Option<settings::StatusBarSettings> {
    let mut edited = shown;
    ui_kit::widgets::fitted_menu(ui, |ui| {
        for (label, on) in readouts(&mut edited) {
            let row = egui::Button::selectable(*on, RichText::new(label).font(sans(FONT_SM)));
            if ui.add(row).clicked() {
                *on = !*on;
            }
        }
    });
    (edited != shown).then_some(edited)
}

/// A thin bar, `done` of `total` filled, the counts on hover.
fn progress_bar(ui: &mut egui::Ui, done: u64, total: u64, hover: String) {
    let width = (ui.available_width() / 4.0).clamp(24.0, 96.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 4.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, BG4);
    let mut fill = rect;
    fill.set_width(rect.width() * (done as f32 / total as f32).clamp(0.0, 1.0));
    ui.painter().rect_filled(fill, 2.0, ACCENT);
    response.on_hover_text(hover);
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn percent(done: u64, total: u64) -> String {
    format!("{:.0}%", 100.0 * done as f64 / total as f64)
}

/// Small text in the bar's type.
fn text(ui: &mut egui::Ui, s: impl Into<String>, color: egui::Color32) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(s).font(sans(FONT_XS)).color(color)).truncate())
}

/// A coloured dot of the bar's size.
fn dot(ui: &mut egui::Ui, color: egui::Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(6.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.0, color);
    response
}

/// A button that reads as text until hovered.
fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).font(sans(FONT_XS)).color(TEXT1))
            .fill(egui::Color32::TRANSPARENT)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .corner_radius(3.0)
            .min_size(Vec2::new(0.0, 16.0)),
    )
}

/// A panel's switch: its icon, lit while the panel shows. Whether it was
/// clicked.
fn panel_button(ui: &mut egui::Ui, icon: &str, name: &str, open: bool) -> bool {
    let tip = if open {
        format!("Hide the {}", name.to_lowercase())
    } else {
        format!("Show the {}", name.to_lowercase())
    };
    bar_button(ui, icon, open, &tip)
}

/// An icon button of the bar's size, lit while `on`. Whether it was
/// clicked.
fn bar_button(ui: &mut egui::Ui, icon: &str, on: bool, tip: &str) -> bool {
    let open = on;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
    let response = ui.interact(
        rect,
        egui::Id::new(("status_panel", icon)),
        egui::Sense::click(),
    );
    if open || response.hovered() {
        ui.painter()
            .rect_filled(rect, RADIUS_SM, if open { ACCENT_DIM } else { BG3 });
    }
    let tint = if open {
        ACCENT
    } else if response.hovered() {
        TEXT1
    } else {
        TEXT3
    };
    // Painted, not added: a widget over the button would take its clicks.
    if let Some(image) = ui_kit::icon::image(ui.ctx(), icon, 14.0, tint) {
        image.paint_at(ui, rect.shrink(2.0));
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
        .clicked()
}

/// Draws the bar; says which of its buttons were pressed.
pub fn draw_status_bar(ui: &mut egui::Ui, inputs: &StatusBarInputs<'_>) -> StatusBarResult {
    let mut result = StatusBarResult::default();
    let mut right = StatusBarResult::default();
    let mut shown = None;
    egui::Panel::bottom("status_bar")
        .exact_size(STATUS_BAR)
        .frame(
            egui::Frame::new()
                .fill(BG0)
                .inner_margin(egui::Margin::symmetric(10, 0))
                .stroke(egui::Stroke::NONE),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            // Under the readouts, so a right click anywhere on the bar's
            // free room opens its menu.
            let background =
                ui.interact(rect, egui::Id::new("status_bar_menu"), egui::Sense::click());
            ui.painter()
                .hline(rect.x_range(), rect.top(), egui::Stroke::new(1.0, BORDER));
            if activity_active(inputs) {
                ui.horizontal_centered(|ui| {
                    ui.set_clip_rect(rect);
                    draw_activity(ui, inputs, &mut result.cancel_kernel);
                });
            } else {
                // Idle readouts keep their room; selection text stops before them.
                egui::containers::Sides::new()
                    .height(rect.height())
                    .spacing(SPACE_4)
                    .shrink_left()
                    .truncate()
                    .show(
                        ui,
                        |ui| {
                            ui.set_clip_rect(ui.max_rect());
                            ui.spacing_mut().item_spacing.x = SPACE_4;
                            draw_left(ui, inputs, &mut result);
                        },
                        |ui| {
                            ui.spacing_mut().item_spacing.x = SPACE_3;
                            right = draw_right(ui, inputs);
                        },
                    );
            }
            background.context_menu(|ui| shown = readout_menu(ui, inputs.shown));
        });
    result.toggle_log = right.toggle_log;
    result.toggle_console = right.toggle_console;
    result.toggle_assistant = right.toggle_assistant;
    result.recompute = right.recompute;
    result.shown = shown;
    result
}

fn compare(
    ui: &mut egui::Ui,
    view: Option<crate::contract::CompareView>,
    mode: settings::VisualMode,
) -> Option<crate::contract::CompareAction> {
    use crate::contract::CompareAction;
    let Some(view) = view else {
        let capture = quiet_button(ui, "Compare")
            .on_hover_text("Keep the visible geometry as the original before making changes");
        super::widget_map::note(ui.ctx(), || "compare-capture".into(), capture.rect);
        return capture.clicked().then_some(CompareAction::Capture);
    };
    let hold = quiet_button(ui, "Hold original")
        .on_hover_text("Hold to see the captured geometry. Release to return.");
    super::widget_map::note(ui.ctx(), || "compare-hold".into(), hold.rect);
    let held = hold.is_pointer_button_down_on() && ui.input(|i| i.focused);
    let mut action = (held != view.held).then_some(CompareAction::Hold(held));
    let toggle=quiet_button(ui,if view.overlay {"Hide changes"}else{"Show changes"}).on_hover_text("Approximate surface comparison, not measured volume. Triangle centres within 0.01 mm count as unchanged.");
    super::widget_map::note(ui.ctx(), || "compare-overlay".into(), toggle.rect);
    if toggle.clicked() {
        action = Some(CompareAction::Overlay);
    }
    let close =
        quiet_button(ui, "End").on_hover_text("End comparison and release the captured geometry");
    super::widget_map::note(ui.ctx(), || "compare-end".into(), close.rect);
    if close.clicked() {
        action = Some(CompareAction::Close);
    }
    if view.held {
        text(ui, "Original", TEXT1);
    } else if view.busy {
        text(ui, "Comparing…", TEXT2);
    } else if view.overlay {
        text(ui, "Approx.", TEXT2);
        let palette = mode.colors();
        let color = |[r, g, b]: [f32; 3]| {
            egui::Color32::from_rgb((255. * r) as u8, (255. * g) as u8, (255. * b) as u8)
        };
        text(ui, "+ Added", color(palette.valid));
        text(ui, "− Removed", color(palette.failed));
        text(ui, "Unchanged", TEXT2);
    }
    action
}

/// What is happening: the activity, a recording, a script, the selection.
fn draw_left(ui: &mut egui::Ui, inputs: &StatusBarInputs<'_>, result: &mut StatusBarResult) {
    if inputs.workspace {
        result.compare = compare(ui, inputs.comparison, inputs.visual_mode);
    }
    draw_activity(ui, inputs, &mut result.cancel_kernel);
    let shown = inputs.shown;
    if inputs.recording {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SPACE_2;
            dot(ui, DANGER);
            text(ui, "Recording", TEXT1);
            if quiet_button(ui, "Stop")
                .on_hover_text("Save what was recorded as a new script")
                .clicked()
            {
                result.stop_recording = true;
            }
        });
    }
    if let Some(script) = inputs.script_running {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SPACE_2;
            ui.add(egui::Spinner::new().size(11.0).color(ACCENT));
            text(ui, format!("Running {script}"), TEXT1);
            if quiet_button(ui, "Stop").clicked() {
                result.stop_script = true;
            }
        });
    }
    let (what, name) = match (
        inputs
            .items
            .and_then(|i| i.selection.as_deref())
            .or(inputs.picks),
        inputs.preselect,
    ) {
        (Some(sel), _) => ("Selected", sel),
        (None, Some(pre)) => ("Under the cursor", pre),
        (None, None) => return,
    };
    if !shown.selection {
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_1;
        text(ui, what, TEXT3);
        text(ui, name, TEXT1);
    });
}

/// The readouts, laid out from the right edge: the 6-DoF device, performance,
/// the server, then what the bench or the cursor says.
fn draw_right(ui: &mut egui::Ui, inputs: &StatusBarInputs<'_>) -> StatusBarResult {
    let mut result = StatusBarResult::default();
    let shown = inputs.shown;
    // A separator goes between two groups that both show.
    let mut drawn = false;
    let mut group = |ui: &mut egui::Ui, on: bool| {
        if on && drawn {
            vseparator(ui, 12.0);
        }
        drawn |= on;
        on
    };
    // The panels' switches at the end, the assistant outermost.
    let panels = inputs.panels;
    if group(ui, shown.panel_switches) {
        result.toggle_assistant = panel_button(ui, "assistant", "Assistant", panels.assistant);
        result.toggle_console = panel_button(ui, "console", "Console", panels.console);
        result.toggle_log = panel_button(ui, "log", "Log panel", panels.log);
    }
    if group(ui, true) {
        let tip = match &inputs.recompute_key {
            Some(key) => format!("Recompute every body ({key})"),
            None => "Recompute every body".to_owned(),
        };
        result.recompute = bar_button(ui, "refresh", false, &tip);
    }
    if let Some(device) = inputs.nav_device.filter(|_| group(ui, shown.device)) {
        text(ui, device, TEXT3).on_hover_text("6-DoF mouse connected");
    }

    // Two numbers because they are two things: UI frames presented, and
    // how often the 3D scene was drawn again under them.
    let fps = match inputs.fps {
        Some(fps) if fps > 0.0 => format!("{fps:.0} fps"),
        Some(_) => "… fps".to_string(),
        // The loop is about to sleep; a frozen number would read as a live
        // measurement.
        None => "idle".to_string(),
    };
    let scene = if inputs.fps.is_none() || inputs.scene_redraws_per_s == 0 {
        "cached".to_string()
    } else {
        format!("{}/s", inputs.scene_redraws_per_s)
    };
    if group(ui, shown.performance) {
        mono_label(ui, format!("{fps} · {scene}"), FONT_XS, TEXT3).on_hover_text(
            "Frames drawn per second, and how often the 3D scene was drawn again \
             (cached while nothing in it changes)",
        );
    }
    if group(ui, shown.server) {
        draw_server(ui, inputs.server);
    }

    let coords = coords_text(inputs).filter(|_| shown.coordinates);
    let mode = inputs
        .items
        .and_then(|i| i.mode.as_deref())
        .filter(|_| shown.mode);
    let dimensions = inputs.dimensions.filter(|_| shown.size);
    group(
        ui,
        coords.is_some() || dimensions.is_some() || mode.is_some(),
    );
    if let Some(mode) = mode {
        text(ui, mode, TEXT2);
    }
    if let Some(dim) = dimensions {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SPACE_1;
            mono_label(ui, dim, FONT_XS, TEXT2);
            text(ui, "Size", TEXT3);
        })
        .response
        .on_hover_text("The selection's bounding box along X, Y and Z");
    }
    if let Some(coords) = coords {
        mono_label(ui, coords, FONT_XS, TEXT2).on_hover_text("The point under the cursor");
    }
    if let Some(text) = quick_measure_text(inputs.quick_measure).filter(|_| shown.quick_measure)
        && group(ui, true)
    {
        mono_label(ui, text, FONT_XS, TEXT2).on_hover_text(format!(
            "What the selection measures\n{}",
            inputs.quick_measure.join("\n")
        ));
    }
    if let Some(mass) = inputs.mass.filter(|_| shown.mass)
        && group(ui, true)
    {
        result.mass_material = mass_readout(ui, mass, inputs.mass_material, inputs.display_unit);
    }
    result
}

/// The selection's volume and mass, then the material picker; laid right
/// to left as the bar's readouts are. The material picked, when one was.
fn mass_readout(
    ui: &mut egui::Ui,
    mass: &super::SelectionMass,
    material: usize,
    unit: Unit,
) -> Option<usize> {
    use super::host_tasks::MATERIALS;
    let (name, density) = MATERIALS[material.min(MATERIALS.len() - 1)];
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_1;
        ui.menu_button(RichText::new(name).font(sans(FONT_XS)).color(TEXT2), |ui| {
            ui_kit::widgets::fitted_menu(ui, |ui| {
                for (i, (name, density)) in MATERIALS.iter().enumerate() {
                    let row = egui::Button::selectable(
                        i == material,
                        RichText::new(format!("{name}  ·  {density:.2} g/cm³")).font(sans(FONT_SM)),
                    );
                    if ui.add(row).clicked() {
                        picked = Some(i);
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text("The material the mass is reckoned in");
        if mass.parts.is_empty() {
            text(ui, "Measuring…", TEXT3);
            return;
        }
        let (volume, grams) = mass.totals(density);
        let approx = if mass.approximate { "≈ " } else { "" };
        let shown = format!(
            "{approx}{} · {approx}{}",
            super::property_panel::format_mass(grams),
            core_document::format_volume_mm3(volume, unit, 2),
        );
        let own = mass.own_materials();
        let mut tip = format!(
            "The selection's mass in {name} ({density:.2} g/cm³) and its volume, over {} \
             bod{}",
            mass.parts.len(),
            if mass.parts.len() == 1 { "y" } else { "ies" }
        );
        if own > 0 {
            tip.push_str(&format!(
                "; {own} with a material of its own weighed at that"
            ));
        }
        if mass.measuring {
            tip.push_str("; still measuring the rest");
        }
        mono_label(ui, shown, FONT_XS, TEXT2).on_hover_text(tip);
    });
    picked
}

/// The quick measure's first lines, as many as the bar has room for; the
/// rest show on hover.
fn quick_measure_text(lines: &[String]) -> Option<String> {
    const SHOWN: usize = 3;
    let mut text = lines
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ");
    if lines.len() > SHOWN {
        text.push_str(" …");
    }
    (!lines.is_empty()).then_some(text)
}

/// The extent of `bounds` (millimetres, document axes) along X, Y and Z,
/// in that order whatever way up the view is, in `unit`.
pub fn size_text(bounds: ([f32; 3], [f32; 3]), unit: Unit) -> String {
    let size = (Vec3::from_array(bounds.1) - Vec3::from_array(bounds.0)).abs();
    format!(
        "{:.1} × {:.1} × {:.1} {}",
        unit.from_mm(size.x),
        unit.from_mm(size.y),
        unit.from_mm(size.z),
        unit.short_label()
    )
}

/// The document server: a dot while all is well, words when it is not.
fn draw_server(ui: &mut egui::Ui, server: &ServerBadge) {
    let (color, words, hover) = if server.standalone {
        (
            WARNING,
            Some("No server".to_string()),
            "The document server is not running: printCAD reads and writes files \
             itself, with no edit log beside them and no one else editing"
                .to_string(),
        )
    } else if !server.connected {
        (
            DANGER,
            Some("Server lost".to_string()),
            format!(
                "The connection to the {} was lost; save to keep your work",
                server.name
            ),
        )
    } else if server.peers > 0 {
        let peers = if server.peers == 1 {
            "1 peer".to_string()
        } else {
            format!("{} peers", server.peers)
        };
        (
            ACCENT,
            Some(peers.clone()),
            format!("Served by the {}, with {peers} editing too", server.name),
        )
    } else {
        (SUCCESS, None, format!("Served by the {}", server.name))
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_1;
        if let Some(words) = words {
            text(ui, words, TEXT2);
        }
        dot(
            ui,
            color.gamma_multiply(if server.connected && !server.standalone {
                0.7
            } else {
                1.0
            }),
        );
    })
    .response
    .on_hover_text(hover);
}

/// Where the cursor is, while it is over something (or what the bench
/// says in its place): each axis by its direction, in the document's unit.
fn coords_text(inputs: &StatusBarInputs<'_>) -> Option<String> {
    if let Some(coords) = inputs.items.and_then(|i| i.coords.as_deref()) {
        return Some(coords.to_owned());
    }
    let pos = inputs.hovered_point?;
    let canonical = inputs
        .axis_system
        .world_to_canonical(Vec3::from_array(pos))
        .to_array();
    let axes = [
        inputs.axis_system.horizontal(),
        inputs.axis_system.vertical(),
        inputs.axis_system.depth(),
    ];
    let unit = inputs.display_unit;
    let values = axes
        .iter()
        .zip(canonical)
        .map(|(axis, mm)| format!("{} {:.2}", axis.signed_label(), unit.from_mm(mm)))
        .collect::<Vec<_>>()
        .join("  ");
    Some(format!("{values} {}", unit.short_label()))
}

fn activity_active(inputs: &StatusBarInputs<'_>) -> bool {
    inputs.operation.is_some()
        || inputs.pending_imports > 0
        || inputs.pending_document_open > 0
        || inputs.document_saving
        || inputs.export_waiting
}

fn elapsed_text(elapsed: std::time::Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds >= 3600 {
        format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60)
    } else if seconds >= 60 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

/// Busy work owns the row. Cancellation and elapsed time keep their room;
/// the details truncate into one label with the full activity on hover.
fn draw_activity(ui: &mut egui::Ui, inputs: &StatusBarInputs<'_>, cancel: &mut Option<u64>) {
    if !activity_active(inputs) {
        if !inputs.shown.state {
            return;
        }
        let (color, title) = match inputs.items.and_then(|i| i.state.clone()) {
            Some((rgb_color, title)) => (rgb(rgb_color, 1.0), title),
            None => (SUCCESS, "Ready".to_string()),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SPACE_2;
            dot(ui, color);
            text(ui, title, TEXT2);
        });
        return;
    }

    ui.spacing_mut().item_spacing.x = SPACE_2;
    let compact = ui.available_width() < 640.0;
    let mut parts = Vec::new();
    let mut context = Vec::new();
    if let Some(operation) = inputs.operation {
        if let Some(geometry) = operation.geometry {
            context.push(geometry.to_owned());
        }
        if operation.queued_edits > 0 {
            context.push(format!("{} queued edits", operation.queued_edits));
        }
        if compact {
            parts.append(&mut context);
        }
        parts.push(operation.title.clone());
        if let Some(stage) = &operation.stage {
            parts.push(stage.clone());
        }
        parts.append(&mut context);
    } else if inputs.pending_imports == 1 {
        parts.push("Working…".to_owned());
    } else if inputs.pending_imports > 1 {
        parts.push(format!("Working… ({} jobs)", inputs.pending_imports));
    }
    if inputs.export_waiting {
        parts.push("Export waiting for the rebuild…".to_owned());
    }
    if inputs.document_saving {
        parts.push("Saving…".to_owned());
    }
    if inputs.pending_document_open > 0 {
        parts.push("Opening…".to_owned());
    }
    let mut hover = parts.join("\n");
    let progress = match inputs.operation {
        Some(operation) => operation.progress,
        None => inputs.save_progress,
    }
    .filter(|(_, total)| *total > 0);
    if let Some(operation) = inputs.operation {
        hover.push_str(&format!("\nElapsed: {}", elapsed_text(operation.elapsed)));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
    if let Some((done, total)) = progress {
        if inputs.operation.is_some() {
            hover.push_str(&format!("\n{done} of {total}"));
        } else {
            hover.push_str(&format!(
                "\n{:.1} of {:.1} MB",
                megabytes(done),
                megabytes(total)
            ));
        }
    }

    if let Some(token) = inputs.operation.and_then(|operation| operation.token) {
        let button = ui
            .push_id(("operation_cancel", token), |ui| quiet_button(ui, "Cancel"))
            .inner;
        super::widget_map::note(ui.ctx(), || "operation-cancel".into(), button.rect);
        if button
            .on_hover_text(format!("Cancel this operation\n{hover}"))
            .clicked()
        {
            *cancel = Some(token);
        }
    }
    match progress {
        Some((done, total)) => {
            progress_bar(ui, done, total, hover.clone());
            if !compact {
                mono_label(ui, percent(done, total), FONT_XS, TEXT2).on_hover_text(&hover);
            }
        }
        None => {
            ui.add(egui::Spinner::new().size(11.0).color(ACCENT))
                .on_hover_text(&hover);
        }
    }
    if let Some(operation) = inputs.operation {
        mono_label(ui, elapsed_text(operation.elapsed), FONT_XS, TEXT2).on_hover_text(&hover);
    }
    text(ui, parts.join(" · "), TEXT1).on_hover_text(hover);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(server: &ServerBadge) -> StatusBarInputs<'_> {
        StatusBarInputs {
            workspace: false,
            comparison: None,
            visual_mode: Default::default(),
            fps: Some(60.0),
            scene_redraws_per_s: 0,
            hovered_point: None,
            axis_system: AxisSystem::default(),
            display_unit: Unit::Mm,
            pending_imports: 0,
            pending_document_open: 0,
            operation: None,
            server,
            document_saving: false,
            export_waiting: false,
            save_progress: None,
            nav_device: None,
            items: None,
            preselect: None,
            picks: None,
            dimensions: None,
            quick_measure: &[],
            script_running: None,
            recording: false,
            panels: Panels::default(),
            shown: settings::StatusBarSettings::default(),
            recompute_key: None,
            mass: None,
            mass_material: 0,
        }
    }

    /// One frame of the bar alone in an 800 × 600 window; what it answered.
    fn frame(ctx: &egui::Context, time: f64, events: Vec<egui::Event>) -> StatusBarResult {
        let server = ServerBadge {
            connected: true,
            ..Default::default()
        };
        render_bar(ctx, &inputs(&server), 800.0, time, events).0
    }

    fn render_bar(
        ctx: &egui::Context,
        inputs: &StatusBarInputs<'_>,
        width: f32,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (StatusBarResult, egui::FullOutput) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(width, 600.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut result = StatusBarResult::default();
        let mut out = ctx.run_ui(input, |ui| {
            result = draw_status_bar(ui, inputs);
        });
        out.textures_delta.clear();
        (result, out)
    }

    fn painted_text(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        fn collect(shape: &egui::Shape, texts: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => texts.push((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, texts);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for shape in &output.shapes {
            collect(&shape.shape, &mut texts);
        }
        texts
    }

    fn operation(token: Option<u64>) -> OperationStatus {
        OperationStatus {
            token,
            title: "Body Bracket / Feature Fillet".to_owned(),
            stage: Some("Tessellating faces".to_owned()),
            progress: Some((1, 4)),
            elapsed: std::time::Duration::from_secs(65),
            queued_edits: 3,
            geometry: Some("Last valid shape"),
        }
    }

    #[test]
    fn busy_details_keep_cancellation_and_elapsed_visible_without_competing_readouts() {
        let server = ServerBadge::default();
        let operation = operation(Some(41));
        for width in [280.0, 640.0, 1600.0] {
            let ctx = egui::Context::default();
            ui_kit::theme::apply_theme(&ctx);
            let mut inputs = inputs(&server);
            inputs.operation = Some(&operation);
            inputs.shown.state = false;
            inputs.picks = Some("A very long selected body name");
            inputs.nav_device = Some("A connected navigation device");
            inputs.recording = true;
            inputs.script_running = Some("A running script");
            let (_, output) = render_bar(&ctx, &inputs, width, 0.0, vec![]);
            let texts = painted_text(&output);
            let rect = |label: &str| texts.iter().find(|(text, _)| text == label).unwrap().1;
            let cancel = rect("Cancel");
            let elapsed = rect("1m 05s");
            let (summary, details) = texts
                .iter()
                .find(|(text, _)| text.contains("Body Bracket / Feature Fillet"))
                .unwrap();
            for detail in ["Tessellating faces", "Last valid shape", "3 queued edits"] {
                assert!(summary.contains(detail), "{summary}");
            }
            for competing in [
                "Selected",
                "A very long selected body name",
                "A connected navigation device",
                "Recording",
                "Running A running script",
                "60 fps · cached",
            ] {
                assert!(!texts.iter().any(|(text, _)| text == competing));
            }
            assert!(cancel.right() < elapsed.left());
            assert!(elapsed.right() < details.left());
            // Half a point permits the text painter's pixel rounding.
            assert!(details.right() <= width - 10.0 + 0.5, "{details:?}");
            assert!(cancel.left() >= 0.0 && cancel.bottom() <= 600.0);
            assert!(details.top() >= 600.0 - STATUS_BAR);
            if width < 660.0 {
                assert!(summary.starts_with("Last valid shape · 3 queued edits"));
            } else {
                assert!(texts.iter().any(|(text, _)| text == "25%"));
            }
        }
    }

    #[test]
    fn cancel_targets_the_pressed_operation_and_not_its_replacement() {
        let server = ServerBadge::default();
        let original = operation(Some(41));
        for (replacement, expected) in [(Some(41), Some(41)), (Some(42), None), (None, None)] {
            let ctx = egui::Context::default();
            ui_kit::theme::apply_theme(&ctx);
            let mut inputs = inputs(&server);
            inputs.operation = Some(&original);
            let (_, output) = render_bar(&ctx, &inputs, 280.0, 0.0, vec![]);
            let at = painted_text(&output)
                .iter()
                .find(|(text, _)| text == "Cancel")
                .unwrap()
                .1
                .center();
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            render_bar(
                &ctx,
                &inputs,
                280.0,
                0.1,
                vec![egui::Event::PointerMoved(at)],
            );
            render_bar(&ctx, &inputs, 280.0, 0.2, vec![press(true)]);
            let replacement = operation(replacement);
            inputs.operation = Some(&replacement);
            let (result, output) = render_bar(&ctx, &inputs, 280.0, 0.3, vec![press(false)]);
            assert_eq!(result.cancel_kernel, expected);
            assert_eq!(
                painted_text(&output)
                    .iter()
                    .any(|(text, _)| text == "Cancel"),
                replacement.token.is_some()
            );
        }
    }

    #[test]
    fn a_compact_operations_hover_exposes_all_details() {
        let ctx = egui::Context::default();
        ui_kit::theme::apply_theme(&ctx);
        let server = ServerBadge::default();
        let operation = operation(Some(41));
        let mut inputs = inputs(&server);
        inputs.operation = Some(&operation);
        inputs.export_waiting = true;
        inputs.document_saving = true;
        inputs.pending_document_open = 1;
        let (_, output) = render_bar(&ctx, &inputs, 280.0, 0.0, vec![]);
        let at = painted_text(&output)
            .iter()
            .find(|(text, _)| text == "Cancel")
            .unwrap()
            .1
            .center();
        render_bar(
            &ctx,
            &inputs,
            280.0,
            0.1,
            vec![egui::Event::PointerMoved(at)],
        );
        render_bar(&ctx, &inputs, 280.0, 2.0, vec![]);
        let (_, output) = render_bar(&ctx, &inputs, 280.0, 2.1, vec![]);
        let texts = painted_text(&output);
        let (hover, _) = texts
            .iter()
            .find(|(text, _)| text.starts_with("Cancel this operation\n"))
            .unwrap();
        for detail in [
            "Body Bracket / Feature Fillet",
            "Tessellating faces",
            "Last valid shape",
            "3 queued edits",
            "Elapsed: 1m 05s",
            "1 of 4",
            "Export waiting for the rebuild…",
            "Saving…",
            "Opening…",
        ] {
            assert!(hover.contains(detail), "{hover}");
        }
    }

    #[test]
    fn file_activity_stays_visible_with_the_state_readout_hidden() {
        let server = ServerBadge::default();
        for (saving, opening, exporting, expected) in [
            (true, 0, false, "Saving…"),
            (false, 1, false, "Opening…"),
            (false, 0, true, "Export waiting for the rebuild…"),
        ] {
            let ctx = egui::Context::default();
            ui_kit::theme::apply_theme(&ctx);
            let mut inputs = inputs(&server);
            inputs.shown.state = false;
            inputs.document_saving = saving;
            inputs.pending_document_open = opening;
            inputs.export_waiting = exporting;
            inputs.save_progress = saving.then_some((1024, 4096));
            let (_, output) = render_bar(&ctx, &inputs, 800.0, 0.0, vec![]);
            let texts = painted_text(&output);
            assert!(texts.iter().any(|(text, _)| text == expected));
            assert!(
                !texts
                    .iter()
                    .any(|(text, _)| text == "Ready" || text == "Cancel")
            );
            assert_eq!(texts.iter().any(|(text, _)| text == "25%"), saving);
        }
    }

    #[test]
    fn unmeasured_work_uses_a_spinner_instead_of_a_percentage() {
        let ctx = egui::Context::default();
        ui_kit::theme::apply_theme(&ctx);
        let server = ServerBadge::default();
        for progress in [None, Some((0, 0))] {
            let mut operation = operation(None);
            operation.progress = progress;
            let mut inputs = inputs(&server);
            inputs.operation = Some(&operation);
            let (_, output) = render_bar(&ctx, &inputs, 800.0, 0.5, vec![]);
            let texts = painted_text(&output);
            assert!(!texts.iter().any(|(text, _)| text.contains('%')));
            assert!(output.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::Shape::Path(path) if path.stroke.width > 0.0
            )));
        }
    }

    /// The mass weighs each body at its own material where it has one,
    /// the picked one otherwise: 2 cm³ of PLA and 1 cm³ of steel.
    #[test]
    fn the_mass_takes_a_bodys_own_material_first() {
        let mass = super::super::SelectionMass {
            parts: vec![(2000.0, None), (1000.0, Some(7.85))],
            ..Default::default()
        };
        let (volume, grams) = mass.totals(1.24);
        assert_eq!(volume, 3000.0);
        assert!((grams - (2.0 * 1.24 + 7.85)).abs() < 1e-4, "{grams}");
        assert_eq!(mass.own_materials(), 1);
    }

    /// The bar shows the quick measure's first three lines; more are
    /// marked as more, and nothing picked shows nothing.
    #[test]
    fn the_quick_measure_shows_its_first_lines() {
        let lines = [
            "Least distance 2.00 mm",
            "Angle 90.00°",
            "Total length 6.00 mm",
        ]
        .map(String::from);
        assert_eq!(
            quick_measure_text(&lines).unwrap(),
            "Least distance 2.00 mm · Angle 90.00° · Total length 6.00 mm"
        );
        let more = [lines.as_slice(), &["Path through 4 picks 9.00 mm".into()]].concat();
        assert!(quick_measure_text(&more).unwrap().ends_with("6.00 mm …"));
        assert_eq!(quick_measure_text(&[]), None);
    }

    #[test]
    fn the_size_reads_x_then_y_then_z() {
        // A 20 × 30 × 40 box standing up Z, which the default view puts up.
        let bounds = ([5.0, -10.0, 0.0], [25.0, 20.0, 40.0]);
        assert_eq!(size_text(bounds, Unit::Mm), "20.0 × 30.0 × 40.0 mm");
        assert_eq!(size_text(bounds, Unit::Cm), "2.0 × 3.0 × 4.0 cm");
    }

    #[test]
    fn the_panel_switches_answer_a_click() {
        let ctx = egui::Context::default();
        ui_kit::theme::apply_theme(&ctx);
        frame(&ctx, 0.0, vec![]);
        // The switches sit at the bar's right end: the assistant last, the
        // console before it, the log before that, each 18 wide.
        let y = 600.0 - STATUS_BAR / 2.0;
        for (x, which) in [
            (800.0 - 10.0 - 9.0, 0),
            (800.0 - 10.0 - 18.0 - SPACE_3 - 9.0, 1),
            (800.0 - 10.0 - 2.0 * (18.0 + SPACE_3) - 9.0, 2),
        ] {
            let t = 1.0 + which as f64;
            let at = egui::pos2(x, y);
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(&ctx, t, vec![egui::Event::PointerMoved(at)]);
            frame(&ctx, t + 0.1, vec![press(true)]);
            let result = frame(&ctx, t + 0.2, vec![press(false)]);
            let clicked = [
                result.toggle_assistant,
                result.toggle_console,
                result.toggle_log,
            ][which];
            assert!(clicked, "switch {which} at {at:?} answered {result:?}");
        }
    }
}
