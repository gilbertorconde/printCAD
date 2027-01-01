//! The right "Task" panel: hosts the active workbench's edit session, or
//! while it has none the application's own task (placement, appearance, a
//! feature's place in history), under one header (the task's name, what it
//! edits, its state as a pill, Cancel and Done) and above the body the
//! task draws.

use core_document::{StatusTone, TaskInfo, TaskOutcome, TaskRequest};
use egui::RichText;
use ui_kit::tokens::*;
use ui_kit::widgets::{Note, primary_button, secondary_button, status_pill};
use ui_kit::{sans, sans_semibold};

use super::ActiveWorkbench;
use super::host_ctx::{PanelWriteback, flush_ctx_logs, panel_ctx};
use crate::contract::HostCtxParams;

pub const TASK_PANEL_WIDTH: f32 = 300.0;

#[derive(Default)]
pub struct TaskPanelResult {
    pub writeback: PanelWriteback,
    /// The task closed this frame.
    pub outcome: Option<TaskOutcome>,
    /// The task, a bench's or the application's, closed by its Cancel:
    /// what it did while open is taken back.
    pub take_back: bool,
    /// A task that holds its edits as one undo step is open after this
    /// frame.
    pub open: bool,
    /// The application's own task ended this frame.
    pub host_end: Option<super::host_tasks::HostTaskEnd>,
    /// What the application's own task asked of the host.
    pub commands: Vec<super::UiCommand>,
}

pub struct TaskPanelInputs<'a> {
    pub(super) controls: Controls<'a>,
    pub active_workbench: ActiveWorkbench,
    pub document: &'a mut core_document::Document,
    pub registry: &'a mut core_document::DocumentService,
    pub host: HostCtxParams,
    pub active_document_object: Option<core_document::FeatureId>,
    pub task: Option<&'a TaskInfo>,
    pub edit_impact: Option<&'a str>,
    /// The application's own task, shown while no bench has one open.
    pub host_task: Option<&'a mut super::host_tasks::HostTask>,
    /// The faces selected in the view: each its body and index.
    pub picked_faces: &'a [(core_document::BodyId, u32)],
    pub picked_edges: &'a [(core_document::BodyId, [f32; 3])],
    pub custom_colors: &'a [[f32; 3]],
    pub printing: &'a settings::PrintingSettings,
    pub print_layout: Option<&'a doc_render::print_layout::Layout>,
    pub marking: Option<(usize, usize)>,
}

pub fn draw_task_panel(ui: &mut egui::Ui, inputs: TaskPanelInputs<'_>) -> TaskPanelResult {
    let TaskPanelInputs {
        controls,
        active_workbench,
        document,
        registry,
        host,
        active_document_object,
        task,
        edit_impact,
        host_task,
        picked_faces,
        picked_edges,
        custom_colors,
        printing,
        print_layout,
        marking,
    } = inputs;
    let mut result = TaskPanelResult::default();
    let request = controls.request(ui);

    // A bench's task first; the application's own while none is open.
    let Some(info) = task else {
        let Some(host_task) = host_task else {
            return result;
        };
        result.open = true;
        let header = Header {
            title: host_task.title(document),
            subtitle: String::new(),
            status: None,
            action: None,
            confirmable: host_task.confirmable(),
        };
        panel(ui, &header, controls, None, request, |ui, request| {
            result.take_back = request.cancel;
            result.host_end = host_task.show(
                ui,
                super::host_tasks::HostTaskInputs {
                    document,
                    picked_faces,
                    picked_edges,
                    registry: &*registry,
                    custom_colors,
                    printing,
                    print_layout,
                    marking,
                },
                request.accept,
                request.cancel,
                &mut result.commands,
            );
        });
        if result.host_end.is_some() {
            result.open = false;
        }
        result.take_back &= matches!(
            result.host_end,
            Some(super::host_tasks::HostTaskEnd::Cancelled)
        );
        return result;
    };
    if registry.workbench_mut(&active_workbench.0).is_err() {
        return result;
    }
    let mut wb = bench_panel::bench_ui(registry, &active_workbench.0);
    // A stepwise task leaves each edit its own undo step.
    result.open = !info.stepwise;
    let header = Header {
        title: info.title.clone(),
        subtitle: info.subtitle.clone(),
        status: info.status.clone(),
        action: wb.as_deref().and_then(|b| b.status_action()),
        confirmable: info.confirmable,
    };
    let clicked = panel(ui, &header, controls, None, request, |ui, request| {
        let mut ctx = panel_ctx(document, &host, active_document_object);
        let outcome = match wb.as_deref_mut() {
            Some(wb) => wb.ui_task_panel(ui, &mut ctx, request),
            None => TaskOutcome::Open,
        };
        match outcome {
            TaskOutcome::Open => {}
            outcome => {
                result.take_back = request.cancel && outcome == TaskOutcome::Cancelled;
                result.outcome = Some(outcome);
                result.open = false;
            }
        }
        result.writeback = PanelWriteback::take(&mut ctx, active_document_object);
        flush_ctx_logs(&mut ctx);
        if let Some(report) = edit_impact {
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Edit impact");
                let copy = ui.button("Copy report");
                super::widget_map::note(ui.ctx(), || "impact-copy".into(), copy.rect);
                if copy.clicked() {
                    ui.ctx().copy_text(report.to_owned());
                }
            });
            ui.label(report);
        }
    });
    if clicked
        && result.outcome.is_none()
        && let Some(wb) = wb
    {
        wb.toggle_status();
        ui.ctx().request_repaint();
    }
    result
}

/// The strip under the view the active bench fills, when it has one: a
/// band across the view's bottom, above the status bar.
pub fn draw_viewport_strip(
    ui: &mut egui::Ui,
    active_workbench: &ActiveWorkbench,
    document: &mut core_document::Document,
    registry: &mut core_document::DocumentService,
    host: &HostCtxParams,
    active_document_object: Option<core_document::FeatureId>,
) -> Option<PanelWriteback> {
    if !registry
        .workbench_mut(&active_workbench.0)
        .ok()?
        .has_viewport_strip()
    {
        return None;
    }
    let wb = bench_panel::bench_ui(registry, &active_workbench.0);
    let mut writeback = None;
    egui::Panel::bottom("bench_strip")
        .frame(
            egui::Frame::new()
                .fill(BG1)
                .inner_margin(egui::Margin::symmetric(12, 6)),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().hline(
                rect.x_range(),
                rect.top() - 6.0,
                egui::Stroke::new(1.0, BORDER),
            );
            let mut ctx = panel_ctx(document, host, active_document_object);
            if let Some(wb) = wb {
                wb.ui_viewport_strip(ui, &mut ctx);
            }
            writeback = Some(PanelWriteback::take(&mut ctx, active_document_object));
            flush_ctx_logs(&mut ctx);
        });
    writeback
}

pub(super) fn draw_repair(
    ui: &mut egui::Ui,
    view: &crate::contract::RepairView,
    mut controls: Controls<'_>,
    commands: &mut Vec<crate::contract::UiCommand>,
) {
    use crate::contract::{RepairAction as Action, UiCommand};
    let header = Header {
        title: "Repair reference".into(),
        subtitle: view.name.clone(),
        status: None,
        action: None,
        confirmable: true,
    };
    controls.step = if view.ready {
        core_document::workbench::TaskStep::Ready
    } else {
        core_document::workbench::TaskStep::Waiting(if view.busy {
            "Checking replacement"
        } else {
            "Preview a replacement first"
        })
    };
    let request = controls.request(ui);
    panel(
        ui,
        &header,
        controls,
        Some("Reconnect"),
        request,
        |ui, request| {
            let mut send = |action| commands.push(UiCommand::Repair(action));
            if request.cancel {
                send(Action::Cancel);
                return;
            }
            if request.accept && view.ready {
                send(Action::Apply);
                return;
            }
            ui.strong("Input to replace");
            for (i, target) in view.targets.iter().enumerate() {
                let button = ui.selectable_label(view.selected == Some(i), &target.label);
                super::widget_map::note(ui.ctx(), || format!("repair-input-{i}"), button.rect);
                if button.clicked() {
                    send(Action::Target(i));
                }
            }
            ui.separator();
            if let Some(target) = view.selected.and_then(|i| view.targets.get(i)) {
                if let Some([x, y, z]) = target.previous {
                    ui.label(format!(
                        "Dashed marker: previous pick at {x:.2}, {y:.2}, {z:.2} mm"
                    ));
                } else {
                    ui.label("Previous position unavailable");
                }
                ui.label("Pick one replacement in the view or the tree. Preview checks it without editing the document.");
                ui.strong(&view.selection);
                let preview = ui.add_enabled(
                    !view.busy && !view.selection.is_empty(),
                    egui::Button::new("Preview replacement"),
                );
                super::widget_map::note(ui.ctx(), || "repair-preview".into(), preview.rect);
                if preview.clicked() {
                    send(Action::Preview);
                }
                if view.busy {
                    ui.spinner();
                }
                if !view.report.is_empty() {
                    ui.separator();
                    ui.label(&view.report);
                }
                if view.ready {
                    ui.strong("Done reconnects this input. Cancel keeps the original.");
                } else if request.accept {
                    ui.label("Preview a compatible replacement first.");
                }
            } else {
                ui.label("Choose the input that lost its reference.");
            }
        },
    );
}

pub(super) fn draw_similar(
    ui: &mut egui::Ui,
    view: &crate::contract::SimilarView,
    controls: Controls<'_>,
    commands: &mut Vec<crate::contract::UiCommand>,
) {
    use crate::contract::{SimilarAction, UiCommand};
    let header = Header {
        title: "Select similar".into(),
        subtitle: String::new(),
        status: None,
        action: None,
        confirmable: true,
    };
    let request = controls.request(ui);
    panel(
        ui,
        &header,
        controls,
        Some("Apply selection"),
        request,
        |ui, request| {
            if request.cancel {
                commands.push(UiCommand::Similar(SimilarAction::Cancel));
            } else if request.accept {
                commands.push(UiCommand::Similar(SimilarAction::Apply));
            } else {
                super::similar::draw(ui, view, commands);
                if view.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking the solid…");
                    });
                }
            }
        },
    );
}

#[derive(Clone, Copy)]
pub(super) struct Controls<'a> {
    pub map: &'a crate::keymap::Keymap,
    pub active: &'a core_document::WorkbenchId,
    pub confirm: bool,
    pub step: core_document::workbench::TaskStep,
}

impl Controls<'_> {
    fn request(self, ui: &egui::Ui) -> TaskRequest {
        TaskRequest {
            accept: self.confirm
                && matches!(self.step, core_document::workbench::TaskStep::Ready)
                && !ui.ctx().egui_wants_keyboard_input()
                && !egui::Popup::is_any_open(ui.ctx()),
            cancel: false,
        }
    }
    fn show(self, ui: &mut egui::Ui, preview: Option<&str>) {
        use core_document::workbench::TaskStep;
        let (accept, back) = match self.step {
            TaskStep::Ready if preview.is_some() => (preview.unwrap_or("Done"), "Cancel preview"),
            TaskStep::Ready => ("Done", "Keep task open"),
            TaskStep::Inner { confirm, back } => (confirm, back),
            TaskStep::Waiting(reason) => (
                reason,
                if preview.is_some() {
                    "Cancel preview"
                } else {
                    "Back one step"
                },
            ),
        };
        let label = |id: &str, verb: &str| {
            self.map
                .task_label(id, self.active)
                .map(|key| format!("{key}: {verb}"))
        };
        let enter = if matches!(self.step, TaskStep::Waiting(_)) {
            Some(accept.to_owned())
        } else {
            label("task.confirm", accept)
        };
        let escape = label("task.back", back);
        let hint = if ui.ctx().egui_wants_keyboard_input() {
            "Enter: edit field · Escape: leave field".to_string()
        } else {
            match (enter, escape) {
                (Some(a), Some(b)) => format!("{a} · {b}"),
                (Some(a), None) | (None, Some(a)) => a,
                _ => return,
            }
        };
        let r = ui.label(RichText::new(&hint).font(sans(FONT_SM)).color(TEXT2));
        super::widget_map::note(ui.ctx(), || format!("task-keys:{hint}"), r.rect);
    }
}

/// What the panel's header shows.
struct Header {
    title: String,
    subtitle: String,
    status: Option<core_document::TaskStatus>,
    action: Option<&'static str>,
    /// Cancel beside Done; otherwise Done alone.
    confirmable: bool,
}

/// The panel: its header and the task's body, which gets the request the
/// keys and buttons made.
fn panel(
    ui: &mut egui::Ui,
    header: &Header,
    controls: Controls<'_>,
    preview: Option<&str>,
    mut request: TaskRequest,
    body: impl FnOnce(&mut egui::Ui, TaskRequest),
) -> bool {
    let mut clicked = false;
    egui::Panel::right("task_panel")
        .resizable(true)
        .default_size(TASK_PANEL_WIDTH)
        .size_range(260.0..=(ui.available_width() - 180.).clamp(260., 480.))
        .frame(egui::Frame::new().fill(BG1))
        .show(ui, |ui| {
            super::panel_contents(ui, |ui| {
                // Nothing paints past the panel, whatever a bench's editor asks.
                ui.set_clip_rect(ui.max_rect());
                let rect = ui.max_rect().intersect(ui.clip_rect());
                ui.painter().vline(
                    rect.left() + 0.5,
                    rect.y_range(),
                    egui::Stroke::new(1.0, BORDER),
                );
                let done = egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 14,
                        right: 12,
                        top: 12,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        let done = header_row(ui, header);
                        ui.add_space(SPACE_1);
                        controls.show(ui, preview);
                        done
                    })
                    .inner;
                clicked = done.1;
                let done = done.0;
                request.accept |= done.accept;
                request.cancel |= done.cancel;
                let strip = ui.min_rect();
                ui.painter().hline(
                    strip.x_range(),
                    strip.bottom() - 0.5,
                    egui::Stroke::new(1.0, BORDER),
                );

                egui::ScrollArea::both()
                    .id_salt("task_body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width().max(236.));
                                body(ui, request);
                            });
                    });
            })
        });
    clicked
}

/// The header's row: the title, what it edits and the state on the left,
/// Cancel and Done at the right. Which button was pressed.
fn header_row(ui: &mut egui::Ui, header: &Header) -> (TaskRequest, bool) {
    let mut clicked = false;
    let mut pressed = TaskRequest::default();
    let row = ui.available_rect_before_wrap();
    // The buttons first, from the right edge, so the text knows its room.
    let mut buttons = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(egui::Layout::right_to_left(egui::Align::Min)),
    );
    buttons.spacing_mut().item_spacing.x = SPACE_2;
    let done = primary_button(&mut buttons, "Done").on_hover_text("Keep the changes and close");
    super::widget_map::note(ui.ctx(), || "task-done".into(), done.rect);
    if done.clicked() {
        pressed.accept = true;
    }
    if header.confirmable {
        let cancel = secondary_button(&mut buttons, "Cancel")
            .on_hover_text("Put everything back as it was and close");
        super::widget_map::note(ui.ctx(), || "task-cancel".into(), cancel.rect);
        pressed.cancel = cancel.clicked();
    }
    let taken = buttons.min_rect();
    let text_rect = egui::Rect::from_min_max(
        row.min,
        egui::pos2((taken.left() - SPACE_2).max(row.left()), row.bottom()),
    );
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    text.spacing_mut().item_spacing.y = 2.0;
    text.add(
        egui::Label::new(
            RichText::new(&header.title)
                .font(sans_semibold(FONT_MD))
                .color(TEXT1),
        )
        .truncate(),
    );
    // A subtitle that only repeats the title ("Pad" named Pad) is left out.
    if !header.subtitle.is_empty() && header.subtitle != header.title {
        text.add(
            egui::Label::new(
                RichText::new(&header.subtitle)
                    .font(sans(FONT_XS))
                    .color(TEXT3),
            )
            .truncate(),
        );
    }
    if let Some(status) = &header.status {
        text.add_space(SPACE_1);
        let note = match status.tone {
            StatusTone::Info => Note::Info,
            StatusTone::Good => Note::Success,
            StatusTone::Warning => Note::Warning,
            StatusTone::Bad => Note::Error,
        };
        let pill = status_pill(
            &mut text,
            note,
            &status.text,
            header.action.unwrap_or(&status.detail),
        );
        if header.action.is_some() {
            super::widget_map::note(ui.ctx(), || "task-status".into(), pill.rect);
            clicked = pill
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
        }
    }
    let used = text.min_rect().union(taken);
    ui.allocate_rect(
        egui::Rect::from_min_max(row.min, egui::pos2(row.right(), used.bottom())),
        egui::Sense::hover(),
    );
    (pressed, clicked)
}
