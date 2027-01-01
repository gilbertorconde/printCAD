//! The Measure card and the dimensions that can stay on the view after it closes.

use core_document::{
    Unit,
    expr::{self, Quantity},
};
use egui::{Area, Button, ComboBox, Context, Id, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use ui_kit::tokens::*;
use ui_kit::widgets::{
    Card, QtyField, ToolButtonState, badge, fitted_menu, icon_button, key_chip,
    section_fold_actions, section_header, text, tool_button,
};

use crate::contract::{
    MeasureAction as Action, MeasureBar, MeasureDimension, MeasureMode, UiCommand,
};
use UiCommand::Measure;

pub(super) fn card(
    ctx: &Context,
    viewport: Rect,
    top: f32,
    bar: &MeasureBar,
    commands: &mut Vec<UiCommand>,
) {
    let width = (viewport.width() - 4.0 * SPACE_2 - 2.0).min(294.0);
    let height = viewport.height() - top - 3.0 * SPACE_2 - 2.0;
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let area = Area::new(Id::new("view_toolbar_measure"))
        .order(super::VIEW_LAYER)
        .default_pos(viewport.min + egui::vec2(SPACE_2, top))
        .constrain_to(viewport)
        .movable(true)
        .show(ctx, |ui| {
            Card::floating().border(BORDER_STRONG).show(ui, |ui| {
                ui.set_width(width);
                ui.set_max_height(height);
                ui.spacing_mut().item_spacing = Vec2::splat(SPACE_1);
                ui.horizontal(|ui| {
                    ui_kit::icon::draw(ui, "measure", SPACE_4, ACCENT);
                    ui.label(text("Measure", FONT_LG, TEXT1).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, "close", "Close Measure · Esc").clicked() {
                            commands.push(UiCommand::ToggleMeasure);
                        }
                        ui.add(
                            egui::Label::new(text(
                                format!("{} picked", bar.labels.len()),
                                FONT_SM,
                                TEXT2,
                            ))
                            .truncate(),
                        );
                    });
                });
                egui::ScrollArea::vertical()
                    .min_scrolled_height(0.0)
                    .max_height(ui.available_height().max(0.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if let Some(ready) = bar.repairing {
                            ui.horizontal(|ui| {
                                if ui.button("Cancel").clicked() {
                                    commands.push(Measure(Action::CancelRepair));
                                }
                                if ui
                                    .add_enabled(
                                        ready && !bar.rows.is_empty(),
                                        Button::new("Reconnect"),
                                    )
                                    .clicked()
                                {
                                    commands.push(Measure(Action::Reconnect));
                                }
                            });
                        } else {
                            controls(ui, bar, commands);
                        }
                        if !bar.notice.is_empty() {
                            ui.label(text(&bar.notice, FONT_SM, WARNING));
                        }
                        if !bar.rows.is_empty() {
                            ui.separator();
                            results(ui, bar, commands);
                        }
                        if bar.repairing.is_none() {
                            picks(ui, bar, commands);
                            history(ui, bar, commands);
                        }
                    });
            });
        });
    ctx.move_to_top(area.response.layer_id);
}

fn controls(ui: &mut Ui, bar: &MeasureBar, commands: &mut Vec<UiCommand>) {
    use MeasureMode::*;
    const MODES: [(MeasureMode, &str); 9] = [
        (Auto, "Auto"),
        (Distance, "Distance"),
        (Angle, "Angle"),
        (Diameter, "Diameter"),
        (Thickness, "Thickness"),
        (Clearance, "Clearance"),
        (Path, "Path"),
        (Area, "Area"),
        (Bounds, "Bounds"),
    ];
    ui.horizontal_wrapped(|ui| {
        let mut mode = bar.mode;
        let name = MODES.iter().find(|(m, _)| *m == mode).unwrap().1;
        ComboBox::from_id_salt("mode")
            .width(96.0)
            .selected_text(name)
            .show_ui(ui, |ui| {
                for (kind, name) in MODES {
                    ui.selectable_value(&mut mode, kind, name);
                }
            })
            .response
            .on_hover_text("Measurement mode");
        if mode != bar.mode {
            commands.push(Measure(Action::Mode(mode)));
        }
        let mut unit = bar.unit;
        let doc = format!("Doc · {}", bar.document_unit.short_label());
        ComboBox::from_id_salt("unit")
            .width(88.0)
            .selected_text(unit.map_or(doc.as_str(), |u| u.short_label()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut unit, None, &doc);
                for u in Unit::ALL {
                    ui.selectable_value(&mut unit, Some(u), u.short_label());
                }
            })
            .response
            .on_hover_text("Display units · Doc follows the document");
        if unit != bar.unit {
            commands.push(UiCommand::SetMeasureUnit(unit));
        }
        let mut precision = bar.precision;
        ComboBox::from_id_salt("precision")
            .width(76.0)
            .selected_text(format!("{precision} dec"))
            .show_ui(ui, |ui| {
                for n in 0..=6 {
                    ui.selectable_value(&mut precision, n, format!("{n} dec"));
                }
            })
            .response
            .on_hover_text("Decimal places");
        if precision != bar.precision {
            commands.push(Measure(Action::Precision(precision)));
        }
    });
    ui.horizontal(|ui| {
        key_chip(ui, "Tab");
        let snap = if bar.snap.is_empty() {
            "Cycle snap"
        } else {
            &bar.snap
        };
        if ui
            .add(
                Button::new(text(snap, FONT_SM, TEXT2))
                    .truncate()
                    .frame_when_inactive(false),
            )
            .on_hover_text("Cycle the snap target under the pointer")
            .clicked()
        {
            commands.push(Measure(Action::CycleSnap));
        }
    });
    if bar.mode == Thickness {
        ui.horizontal_wrapped(|ui| {
            let mut on = bar.heatmap;
            if ui.checkbox(&mut on, "Heatmap").changed() {
                commands.push(Measure(Action::Heatmap(on)));
            }
            ui.label(text("Threshold", FONT_SM, TEXT2));
            let mut mm = bar.threshold_mm;
            if QtyField::mm(&mut mm).width(88.0).speed(0.05).show(ui) {
                commands.push(Measure(Action::Threshold(mm)));
            }
        });
    }
}

fn formatted(bar: &MeasureBar, quantity: Quantity) -> String {
    let unit = bar.unit.unwrap_or(bar.document_unit);
    let scale = expr::mm_per(unit).powi(i32::from(quantity.dim.length));
    let mut value = format!("{:.*}", bar.precision, quantity.value / scale);
    let suffix = quantity.dim.unit_text(unit.short_label());
    if !suffix.is_empty() {
        value.push(' ');
        value.push_str(&suffix);
    }
    value
}

fn delta_color(label: &str) -> Option<egui::Color32> {
    match label {
        "ΔX" => Some(AXIS_X),
        "ΔY" => Some(AXIS_Y),
        "ΔZ" => Some(AXIS_Z),
        _ => None,
    }
}

fn results(ui: &mut Ui, bar: &MeasureBar, commands: &mut Vec<UiCommand>) {
    ui.horizontal_wrapped(|ui| {
        if bar.preview {
            badge(ui, "PREVIEW", WARNING);
        }
        ui.label(text(&bar.rows[0].label, FONT_SM, TEXT2).strong());
    });
    value_row(ui, bar, 0, commands);
    let mut details = 0;
    for (i, row) in bar.rows.iter().enumerate().skip(1) {
        if delta_color(&row.label).is_some() {
            value_row(ui, bar, i, commands);
        } else {
            details += 1;
        }
    }
    if details > 0 && section_header(ui, "details", "Details", Some(details), false) {
        for (i, row) in bar.rows.iter().enumerate().skip(1) {
            if delta_color(&row.label).is_none() {
                value_row(ui, bar, i, commands);
            }
        }
    }
}

fn value_row(ui: &mut Ui, bar: &MeasureBar, i: usize, commands: &mut Vec<UiCommand>) {
    let row = &bar.rows[i];
    let value = formatted(bar, row.quantity);
    let primary = i == 0;
    let (size, color) = if primary {
        (FONT_XL, if bar.preview { WARNING } else { ACCENT_HOVER })
    } else {
        (FONT_SM, TEXT1)
    };
    ui.push_id(("reading", i), |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("…", |ui| {
                    fitted_menu(ui, |ui| {
                        if ui.button("Copy with units").clicked() {
                            ui.ctx().copy_text(value.clone());
                            ui.close();
                        }
                        if ui.button("Copy number only").clicked() {
                            let number = value.split_once(' ').map_or(value.as_str(), |(v, _)| v);
                            ui.ctx().copy_text(number.to_owned());
                            ui.close();
                        }
                        ui.separator();
                        for (title, action, enabled, why) in [
                            ("Create parameter", Action::Parameter(i), true, ""),
                            (
                                "Create reference",
                                Action::Reference(i),
                                row.referenceable,
                                "This measurement has no stable geometry reference",
                            ),
                            (
                                "Send to field",
                                Action::Send(i),
                                bar.can_send,
                                "Select a numeric field first",
                            ),
                        ] {
                            let why = if bar.preview {
                                "Pick to keep this preview first"
                            } else {
                                why
                            };
                            if ui
                                .add_enabled(enabled && !bar.preview, Button::new(title))
                                .on_disabled_hover_text(why)
                                .clicked()
                            {
                                commands.push(Measure(action));
                                ui.close();
                            }
                        }
                    });
                })
                .response
                .on_hover_text("Copy or use this value");
                if !primary {
                    let room = ui.available_width();
                    let value_width = (room * 0.6).max(room - 120.0);
                    ui.allocate_ui_with_layout(egui::vec2(value_width, CHIP), *ui.layout(), |ui| {
                        copy_value(ui, &value, size, color);
                    });
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if primary {
                        copy_value(ui, &value, size, color);
                    } else {
                        let tint = delta_color(&row.label).unwrap_or(TEXT2);
                        ui.add(egui::Label::new(text(&row.label, FONT_SM, tint)).truncate())
                            .on_hover_text(&row.label);
                    }
                });
            });
        });
    });
}

fn copy_value(ui: &mut Ui, value: &str, size: f32, color: egui::Color32) {
    let label = RichText::new(value)
        .font(ui_kit::mono_medium(size))
        .color(color);
    if ui
        .add(Button::new(label).truncate().frame_when_inactive(false))
        .on_hover_text(format!("Copy {value}"))
        .clicked()
    {
        ui.ctx().copy_text(value.to_owned());
    }
}

fn picks(ui: &mut Ui, bar: &MeasureBar, commands: &mut Vec<UiCommand>) {
    let count = bar.labels.len();
    if count == 0 {
        ui.label(text("Pick a face, edge, datum or point.", FONT_SM, TEXT2));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!bar.preview && !bar.rows.is_empty(), Button::new("Pin"))
            .on_hover_text("Keep this dimension in the view")
            .clicked()
        {
            commands.push(Measure(Action::Pin));
        }
        if ui.button("Remove last").clicked() {
            commands.push(UiCommand::RemoveLastMeasure);
        }
        if ui
            .button("Clear")
            .on_hover_text("Clear the current picks")
            .clicked()
        {
            commands.push(UiCommand::ClearMeasure);
        }
    });
    if let Some(pair) = &bar.pair {
        if !section_header(ui, "compare", "Compare", None, count > 2) {
            return;
        }
        let mut chosen = [pair[0].0, pair[1].0];
        for (slot, (index, details)) in pair.iter().enumerate() {
            let Some(label) = bar.labels.get(*index) else {
                continue;
            };
            if count > 2 {
                ComboBox::from_id_salt(("pick", slot))
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for (i, name) in bar.labels.iter().enumerate() {
                            if i != chosen[1 - slot] {
                                ui.selectable_value(&mut chosen[slot], i, name);
                            }
                        }
                    });
            } else {
                ui.label(text(label, FONT_SM, TEXT1));
            }
            if !details.is_empty() {
                ui.label(text(details, FONT_SM, TEXT2));
            }
        }
        if chosen != [pair[0].0, pair[1].0] {
            commands.push(UiCommand::CompareMeasure(chosen));
        }
    } else if let Some(label) = bar.labels.first() {
        ui.add(egui::Label::new(text(label, FONT_SM, TEXT2)).truncate())
            .on_hover_text(label);
        ui.label(text("Pick another to compare.", FONT_SM, TEXT2));
    }
}

fn history(ui: &mut Ui, bar: &MeasureBar, commands: &mut Vec<UiCommand>) {
    if bar.history.is_empty() {
        return;
    }
    let visibility = if bar.pins_visible {
        ("eye", "Hide all pins")
    } else {
        ("eye-off", "Show all pins")
    };
    let (open, toggle) = section_fold_actions(
        ui,
        "history",
        "History",
        Some(bar.history.len()),
        None,
        false,
        &[visibility],
    );
    if toggle.is_some() {
        commands.push(Measure(Action::TogglePins));
    }
    if !open {
        return;
    }
    let linked = ui.data(|d| d.get_temp::<u64>(Id::new("measure_hover")));
    for entry in &bar.history {
        let value = entry.value.map(|q| formatted(bar, q));
        let row = ui.push_id(("history", entry.id), |ui| {
            ui.horizontal(|ui| {
                let pin = if entry.pinned { "Unpin" } else { "Pin" };
                if tool_button(
                    ui,
                    "pin",
                    pin,
                    TREE_ROW,
                    ToolButtonState {
                        active: entry.pinned,
                        enabled: true,
                        ..Default::default()
                    },
                )
                .clicked()
                {
                    commands.push(Measure(Action::TogglePin(entry.id)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, "delete", "Delete measurement").clicked() {
                        commands.push(Measure(Action::Delete(entry.id)));
                    }
                    if let Some(value) = &value
                        && icon_button(ui, "copy", "Copy saved value").clicked()
                    {
                        ui.ctx().copy_text(value.clone());
                    }
                    if entry.stale {
                        if ui
                            .button("Repair")
                            .on_hover_text("Replace lost picks")
                            .clicked()
                        {
                            commands.push(Measure(Action::Repair(entry.id)));
                        }
                    } else if entry.repaired && ui.button("Undo repair").clicked() {
                        commands.push(Measure(Action::UndoRepair(entry.id)));
                    }
                    let title = match &value {
                        Some(value) => format!("{value} · {}", entry.title),
                        None => entry.title.clone(),
                    };
                    if ui
                        .add_enabled(
                            !entry.stale,
                            Button::selectable(
                                linked == Some(entry.id),
                                text(&title, FONT_SM, TEXT1),
                            )
                            .truncate()
                            .min_size(egui::vec2(ui.available_width(), CHIP)),
                        )
                        .on_hover_text(format!("Restore {title}"))
                        .on_disabled_hover_text(&title)
                        .clicked()
                    {
                        commands.push(Measure(Action::Restore(entry.id)));
                    }
                });
            });
        });
        if !entry.stale && ui.rect_contains_pointer(row.response.rect) {
            ui.data_mut(|d| d.insert_temp(Id::new("measure_row_hover"), entry.id));
        }
    }
}

/// Run after the card, including when Measure is closed. Only the individual
/// labels have hit areas; the drawing shares the scene's clipped paint layer.
pub(super) fn dimensions(
    ctx: &Context,
    viewport: Rect,
    dims: &[MeasureDimension],
    commands: &mut Vec<UiCommand>,
) {
    let mut hovered = ctx.data_mut(|d| d.remove_temp::<u64>(Id::new("measure_row_hover")));
    if viewport.is_positive() && !dims.is_empty() {
        let painter = ctx
            .layer_painter(egui::LayerId::new(
                egui::Order::Background,
                Id::new("screen_space"),
            ))
            .with_clip_rect(viewport);
        for dim in dims {
            let [a, b] = dim.ends.map(|p| viewport.min + Vec2::from(p));
            let midpoint = a + (b - a) * 0.5;
            let center = midpoint + Vec2::from(dim.offset);
            let mut bounds = Rect::from_two_pos(a, b);
            bounds.extend_with(center);
            if !center.is_finite() || !bounds.intersects(viewport) {
                continue;
            }
            let ink = if dim.preview { WARNING } else { ACCENT };
            let galley = painter.layout_no_wrap(
                format!("Ref · {}", dim.label),
                ui_kit::mono_medium(FONT_MD),
                ink,
            );
            let size = galley.size() + Vec2::from(PILL_PAD) * 2.0 + Vec2::splat(SPACE_1);
            let room =
                Rect::from_center_size(viewport.center(), (viewport.size() - size).max(Vec2::ZERO));
            let center = room.clamp(center);
            let label = Rect::from_center_size(center, size);
            let area = Area::new(Id::new(("measure_dimension", dim.id)))
                .order(super::VIEW_LAYER)
                .fixed_pos(label.min)
                .default_size(size)
                .constrain_to(viewport)
                .fade_in(false)
                .sense(Sense::click_and_drag())
                .show(ctx, |ui| {
                    ui.set_min_size(size);
                    let rect = ui.min_rect();
                    let lit = dim.highlighted
                        || hovered == Some(dim.id)
                        || ui.rect_contains_pointer(rect);
                    let stroke = Stroke::new(if lit { 2.5 } else { 1.5 }, ink);
                    draw_dimension(&painter, [a, b], label, stroke);
                    ui.painter().rect(
                        rect,
                        RADIUS_MD,
                        if lit { BG3 } else { BG0 },
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                    ui.painter()
                        .galley(rect.center() - galley.size() * 0.5, galley, ink);
                });
            let response = area
                .response
                .on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text("Measured value · Read-only · Click to copy · Drag to move");
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &dim.label)
            });
            if response.clicked() {
                ctx.copy_text(dim.label.clone());
            }
            if response.hovered() || response.dragged() {
                hovered = Some(dim.id);
            }
            if response.dragged_by(egui::PointerButton::Primary) {
                let delta = if response.drag_started() {
                    response.total_drag_delta().unwrap_or_default()
                } else {
                    response.drag_delta()
                };
                let offset = room.clamp(center + delta) - midpoint;
                if offset != Vec2::from(dim.offset) {
                    commands.push(Measure(Action::Offset(dim.id, [offset.x, offset.y])));
                }
            }
        }
    }
    // One enter/leave edge for the card and the view together, even if the
    // pointer moved directly from one to the other or a label disappeared.
    ctx.data_mut(|data| {
        let key = Id::new("measure_hover");
        if data.get_temp::<u64>(key) != hovered {
            commands.push(Measure(Action::Highlight(hovered)));
            if let Some(id) = hovered {
                data.insert_temp(key, id);
            } else {
                data.remove::<u64>(key);
            }
        }
    });
}

/// Parallel to the measured span, through the label unless it would cover
/// an arrow. Longitudinal label motion must never move the witness points.
struct DimensionLine {
    tips: [Pos2; 2],
    axis: Vec2,
    foot: Pos2,
}

fn dimension_line([a, b]: [Pos2; 2], label: Rect) -> Option<DimensionLine> {
    let span = b - a;
    let length = span.length();
    if length < 1.0 {
        return None;
    }
    let axis = span / length;
    let normal = axis.rot90();
    let along = (label.center() - a).dot(axis);
    let mut height = (label.center() - a).dot(normal);
    let half = label.size() * 0.5;
    if along.abs().min((length - along).abs()) < half.dot(axis.abs()) + SPACE_2 {
        height += height.signum() * (half.dot(normal.abs()) + SPACE_2);
    }
    let shift = normal * height;
    Some(DimensionLine {
        tips: [a + shift, b + shift],
        axis,
        foot: a + shift + axis * along,
    })
}

fn draw_dimension(painter: &egui::Painter, ends: [Pos2; 2], label: Rect, stroke: Stroke) {
    let head = |tip: Pos2, back: Vec2| {
        let base = tip + back * 7.0;
        let wing = back.rot90() * 3.0;
        painter.line_segment([tip, base + wing], stroke);
        painter.line_segment([tip, base - wing], stroke);
    };
    let Some(DimensionLine {
        tips: [a, b],
        axis,
        foot,
    }) = dimension_line(ends, label)
    else {
        let p = ends[0];
        painter.line_segment([p, label.center()], stroke);
        head(p, (label.center() - p).normalized());
        return;
    };
    let witness = Stroke::new(1.0, stroke.color);
    for (p, tip) in ends.into_iter().zip([a, b]) {
        let extension = (tip - p).normalized();
        painter.line_segment([p, tip + extension * SPACE_1], witness);
    }
    let outside = a.distance(b) < SPACE_5;
    let extra = if outside { SPACE_3 } else { 0.0 };
    let start = a + axis * (foot - a).dot(axis).min(-extra);
    let end = b + axis * (foot - b).dot(axis).max(extra);
    painter.line_segment([start, end], stroke);
    painter.line_segment([foot, label.center()], witness);
    let back = if outside { -axis } else { axis };
    head(a, back);
    head(b, -back);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn dragging_beyond_an_oblique_span_keeps_both_witnesses_square() {
        let ends = [pos2(40.0, 60.0), pos2(100.0, 140.0)];
        let label = Rect::from_center_size(pos2(240.0, 160.0), vec2(70.0, 20.0));
        let line = dimension_line(ends, label).unwrap();
        let span = ends[1] - ends[0];
        // Subpixel tolerance for the f32 projection in viewport points.
        let tolerance = 0.001;
        assert!(((line.tips[1] - line.tips[0]) - span).length() < tolerance);
        for (p, tip) in ends.into_iter().zip(line.tips) {
            assert!((tip - p).dot(span.normalized()).abs() < tolerance);
        }
        assert!(line.foot.distance(label.center()) < tolerance);
    }

    #[test]
    fn short_spans_clear_the_label_and_coincident_picks_use_a_leader() {
        let a = pos2(40.0, 70.0);
        let b = pos2(45.0, 70.0);
        let label = Rect::from_center_size(pos2(42.0, 50.0), vec2(90.0, 22.0));
        let line = dimension_line([a, b], label).unwrap();
        assert!(line.tips.iter().all(|p| p.y < label.top()));
        assert_eq!(line.tips[1] - line.tips[0], b - a);
        assert!(dimension_line([a, a], label).is_none());
    }
}
