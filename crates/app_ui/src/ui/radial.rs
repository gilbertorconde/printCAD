//! The radial menu over the view (`app/radial.rs` opens it and starts
//! what is let go on): the slices round the press, clockwise from the
//! top, the one pointed at lit and named in the middle.

use crate::contract::RadialView;
use egui::{Align2, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use ui_kit::sans_medium;
use ui_kit::tokens::*;

/// From the middle to the slices' icons, and their chips' radius, in
/// points.
const REACH: f32 = 64.0;
const CHIP: f32 = 18.0;

pub fn draw(ctx: &egui::Context, viewport: Rect, view: &RadialView) {
    let scale = ctx.pixels_per_point();
    let centre = viewport.min + vec2(view.centre[0], view.centre[1]) / scale;
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("radial_menu"),
    ));
    let outer = RadialView::RADIUS;
    painter.circle(
        centre,
        outer,
        BG1.gamma_multiply(0.92),
        Stroke::new(1.0, BORDER_STRONG),
    );
    painter.circle_stroke(centre, 24.0, Stroke::new(1.0, BORDER));
    let share = std::f32::consts::TAU / view.slices.len().max(1) as f32;
    for (i, (icon, label, enabled)) in view.slices.iter().enumerate() {
        if label.is_empty() {
            continue;
        }
        let turn = i as f32 * share;
        let at: Pos2 = centre + Vec2::new(turn.sin(), -turn.cos()) * REACH;
        let lit = *enabled && view.pointed == Some(i);
        painter.circle(
            at,
            CHIP,
            if lit { ACCENT_DIM } else { BG2 },
            Stroke::new(1.0, if lit { ACCENT } else { BORDER }),
        );
        if let Some(texture) = ui_kit::icon::texture(ctx, icon) {
            let rect = Rect::from_center_size(at, Vec2::splat(18.0));
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let tint = if !enabled {
                TEXT3
            } else if lit {
                TEXT1
            } else {
                TEXT2
            };
            painter.image(texture.id(), rect, uv, tint);
        }
    }
    let named = view.pointed.and_then(|i| view.slices.get(i));
    if let Some((_, label, _)) = named {
        let y = centre.y + outer + RadialView::CAPTION / 2.0;
        let text = painter.layout_no_wrap(label.clone(), sans_medium(FONT_SM), TEXT1);
        let x = if text.size().x >= viewport.width() {
            viewport.center().x
        } else {
            let half = text.size().x / 2.0;
            centre
                .x
                .clamp(viewport.left() + half, viewport.right() - half)
        };
        painter.with_clip_rect(viewport).galley(
            Align2::CENTER_CENTER
                .anchor_size(pos2(x, y), text.size())
                .min,
            text,
            TEXT1,
        );
    }
    painter.circle_filled(centre, 3.0, TEXT3);
}
