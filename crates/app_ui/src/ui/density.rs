//! Apply interface preferences at the window boundary. Geometry and input
//! use the same effective pixels per point as the UI.
use settings::{UiDensity, UserSettings};
use ui_kit::tokens::{INPUT, SPACE_1, SPACE_2};

#[derive(Default)]
pub(super) struct Display {
    applied: Option<(UiDensity, f32)>,
}

fn fitted_scale(density: UiDensity, percent: f32, window: egui::Vec2) -> f32 {
    let factor = match density {
        UiDensity::Compact => 0.9,
        UiDensity::Comfortable => 1.,
        UiDensity::Touch => 1.2,
    };
    let requested = percent.clamp(75., 175.) * 0.01 * factor;
    // Reserve space for the menus and an editable task. A minimized window
    // has no useful dimensions and must not change the chosen scale.
    if window.x <= 0. || window.y <= 0. {
        return requested;
    }
    requested.min((window.x / 600.).min(window.y / 400.).max(0.65))
}

impl Display {
    pub(super) fn apply(&mut self, ctx: &egui::Context, s: &UserSettings, window: egui::Vec2) {
        let density = s.ui_density;
        let zoom = fitted_scale(density, s.interface_scale, window);
        if self.applied == Some((density, zoom)) {
            return;
        }
        if self.applied.is_none_or(|(last, _)| last != density) {
            let (gap, padding, target) = match density {
                UiDensity::Compact => (egui::vec2(5., 2.), egui::vec2(5., 2.), 22.),
                UiDensity::Comfortable => {
                    (egui::vec2(SPACE_2, SPACE_1), egui::vec2(SPACE_2, 3.), INPUT)
                }
                UiDensity::Touch => (egui::vec2(10., 7.), egui::vec2(10., 5.), 32.),
            };
            ctx.all_styles_mut(|style| {
                style.spacing.item_spacing = gap;
                style.spacing.button_padding = padding;
                style.spacing.interact_size = egui::Vec2::splat(target);
            });
        }
        ctx.set_zoom_factor(zoom);
        self.applied = Some((density, zoom));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_small_window_limits_zoom_without_losing_the_requested_scale() {
        let ctx = egui::Context::default();
        let mut display = Display::default();
        let mut s = UserSettings {
            ui_density: UiDensity::Touch,
            interface_scale: 150.,
            ..Default::default()
        };
        let mut draw = |s: &UserSettings, window| {
            display.apply(&ctx, s, window);
            let mut output = ctx.run_ui(Default::default(), |_| {});
            output.textures_delta.clear();
            (
                ctx.zoom_factor(),
                ctx.global_style().spacing.interact_size.y,
            )
        };
        let large = egui::vec2(1920., 1080.);
        let touch = draw(&s, large);
        let (scale, _) = draw(&s, egui::vec2(720., 480.));
        assert!(720. / scale >= 599. && 480. / scale >= 399.);
        assert!(scale < touch.0);
        assert_eq!(draw(&s, large), touch);
        s.ui_density = UiDensity::Compact;
        let compact = draw(&s, large);
        assert!(compact.0 < touch.0 && compact.1 < touch.1);
    }
}
