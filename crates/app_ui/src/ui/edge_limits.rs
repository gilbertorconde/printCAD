//! Optional lengths for the triangles of exact bodies.

use egui::Ui;
use kernel_api::TessellationSettings;
use ui_kit::widgets::{PrefRow, QtyField, pref_group, toggle};

pub(super) fn rows<'a>(min: &'a mut Option<f32>, max: &'a mut Option<f32>) -> [PrefRow<'a>; 2] {
    let floor = min.unwrap_or(0.001).max(0.001);
    let ceiling = max.unwrap_or(1.0e6).max(0.001);
    [
        row("Minimum edge", min, 0.05, 0.001, ceiling)
            .hint("Stop refinement before a split makes a shorter edge; trims may be shorter"),
        row("Maximum edge", max, 5.0, floor, 1.0e6_f32.max(floor))
            .hint("Limit triangle edges on exact bodies, including flat faces"),
    ]
}

fn row<'a>(
    label: &'static str,
    value: &'a mut Option<f32>,
    initial: f32,
    low: f32,
    high: f32,
) -> PrefRow<'a> {
    PrefRow::new(label, move |ui| {
        let mut enabled = value.is_some();
        let changed = toggle(ui, &mut enabled, label).changed();
        if changed {
            *value = enabled.then(|| initial.clamp(low, high));
        }
        let edited = value.as_mut().is_some_and(|v| {
            QtyField::mm(v)
                .range(f64::from(low)..=f64::from(high))
                .speed(0.01)
                .decimals(3)
                .width(90.0)
                .show(ui)
        });
        changed || edited
    })
}

pub(super) fn dialog(ui: &mut Ui, detail: &mut TessellationSettings) {
    pref_group(
        ui,
        "Triangle edges",
        rows(&mut detail.min_edge, &mut detail.max_edge).into(),
        "",
    );
}
