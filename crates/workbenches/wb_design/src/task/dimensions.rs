//! Driving labels use the task's declared fields, including their bindings
//! and drag limits. They never intercept a press on a grip.
use crate::handles;
use bench_api::{Quantity, Widget};
use core_document::{FeatureId, WorkbenchRuntimeContext};
use egui::{Area, Id, Pos2, Rect, Vec2};
use ui_kit::tokens::*;

fn place(view: Rect, head: Pos2, size: Vec2, taken: &[Rect]) -> Option<Rect> {
    let room = view.shrink(4.);
    if !view.contains(head) || size.x > room.width() || size.y > room.height() {
        return None;
    }
    for dy in [0., -32., 32., -64., 64., -96., 96.] {
        for side in [1., -1.] {
            let center = head + egui::vec2(side * (size.x * 0.5 + 18.), dy);
            let rect = Rect::from_center_size(room.shrink2(size * 0.5).clamp(center), size);
            if !taken.iter().any(|r| r.intersects(rect.expand(3.))) {
                return Some(rect);
            }
        }
    }
    None
}

fn field<'a>(widgets: &'a [Widget], pointer: &str) -> Option<&'a Quantity> {
    let mut found = None;
    for widget in widgets {
        widget.walk(&mut |w| {
            if let Widget::Quantity(q) = w
                && q.enabled
                && q.shown.is_none()
                && q.bind.as_ref().is_some_and(|b| b.key == pointer)
            {
                found = Some(q);
            }
        });
        if found.is_some() {
            break;
        }
    }
    found
}

#[derive(Debug, Clone)]
pub(super) struct Editor {
    pointer: String,
    at: Pos2,
    opening: bool,
}

pub(super) fn draw(
    ui: &egui::Ui,
    ctx: &WorkbenchRuntimeContext,
    feature: FeatureId,
    widgets: &[Widget],
    editor: &mut Option<Editor>,
    out: &mut bench_panel::PanelOutput,
) {
    let (x, y, w, h) = ctx.viewport;
    let scale = ctx.pixels_per_point.max(0.5);
    let view = Rect::from_min_size(
        egui::pos2(x as f32 / scale, y as f32 / scale),
        egui::vec2(w as f32, h as f32) / scale,
    );
    if !view.is_positive() || ctx.view_proj.is_none() {
        return;
    }
    let root = Id::new(("driving_dimension", ctx.document.id(), feature));
    if let Some(open) = editor {
        let Some(q) = field(widgets, &open.pointer) else {
            *editor = None;
            return;
        };
        let id = root.with(&open.pointer);
        let opening = open.opening;
        Area::new(id.with("edit"))
            .order(ui_kit::VIEW_LAYER)
            .fixed_pos(open.at)
            .constrain_to(view)
            .default_size(egui::vec2(215., 55.))
            .fade_in(false)
            .movable(false)
            .show(ui.ctx(), |ui| {
                if ui.is_sizing_pass() {
                    ui.set_min_size(egui::vec2(215., 55.));
                    return;
                }
                open.opening = false;
                ui.set_width(215.);
                egui::Frame::new()
                    .fill(BG1)
                    .inner_margin(4)
                    .corner_radius(4)
                    .show(ui, |ui| {
                        bench_panel::edit_quantity(ui, id, q, ctx.document, opening, out);
                    });
            });
        if !opening && out.focused.as_ref() != Some(&q.id) {
            *editor = None;
        }
        return;
    }
    let mut anchors = Vec::new();
    let mut taken = Vec::new();
    for handle in handles::dimensions_of(
        ctx.document,
        feature,
        glam::Vec3::from_array(ctx.camera_position),
    ) {
        let Some((u, v)) = handles::head_at(ctx, &handle) else {
            continue;
        };
        let head = view.min + egui::vec2(u, v) / scale;
        taken.push(Rect::from_center_size(head, Vec2::splat(22.)));
        anchors.push((handle, head));
    }
    for (handle, head) in anchors {
        let Some(q) = field(widgets, &handle.pointer) else {
            continue;
        };
        let formula = ctx.document.feature_formula(feature, &handle.pointer);
        let prefix = if formula.is_some() { "fx" } else { "Drive" };
        let text = format!("{prefix} · {} {}", q.label, handle.text());
        let galley = ui
            .painter()
            .layout_no_wrap(text, ui_kit::mono_medium(FONT_SM), TEXT1);
        let size = galley.size() + egui::vec2(14., 8.);
        let Some(rect) = place(view, head, size, &taken) else {
            continue;
        };
        taken.push(rect);
        let id = root.with(&handle.pointer);
        let response = Area::new(id)
            .order(ui_kit::VIEW_LAYER)
            .fixed_pos(rect.min)
            .default_size(size)
            .constrain_to(view)
            .fade_in(false)
            .movable(false)
            .sense(egui::Sense::click())
            .show(ui.ctx(), |ui| {
                ui.set_min_size(size);
                let rect = ui.min_rect();
                ui.painter().rect(
                    rect,
                    4.,
                    BG2,
                    egui::Stroke::new(1., ACCENT),
                    egui::StrokeKind::Inside,
                );
                ui.painter()
                    .galley(rect.center() - galley.size() * 0.5, galley, TEXT1);
            })
            .response
            .on_hover_cursor(egui::CursorIcon::Text)
            .on_hover_ui(|ui| {
                if let Some(source) = formula {
                    ui.label(format!("Formula: {source}"));
                }
                ui.label("Driving value · Double-click to edit");
            });
        if response.double_clicked() {
            *editor = Some(Editor {
                pointer: handle.pointer,
                at: rect.min,
                opening: true,
            });
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_stay_inside_the_view_and_clear_grips_and_each_other() {
        let view = Rect::from_min_size(egui::pos2(115., 80.), egui::vec2(290., 200.));
        let head = egui::pos2(390., 90.);
        let size = egui::vec2(118., 24.);
        let grip = Rect::from_center_size(head, Vec2::splat(22.));
        let a = place(view, head, size, &[grip]).unwrap();
        let b = place(view, head, size, &[grip, a]).unwrap();
        assert!(view.contains_rect(a) && view.contains_rect(b));
        assert!(!a.intersects(grip) && !b.intersects(grip) && !a.intersects(b));
        assert!(place(view, egui::pos2(0., 0.), size, &[]).is_none());
    }
}
