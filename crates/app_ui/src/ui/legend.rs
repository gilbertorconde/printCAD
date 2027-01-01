//! The active scalar map's scale, tolerance markers and measured distribution.

use core_document::ScalarMap;
use egui::{Align2, Context, Rect, RichText, Sense, Vec2, pos2};
use ui_kit::tokens::*;
use ui_kit::widgets::{Card, mono_label};
use ui_kit::{mono, sans_medium};

/// Draw `map`'s legend; a scale in millimetres reads in `unit`.
pub(crate) fn draw(
    ctx: &Context,
    viewport: Rect,
    map: &ScalarMap,
    lift: f32,
    unit: core_document::Unit,
) {
    egui::Area::new(egui::Id::new("scalar_legend"))
        .order(super::VIEW_LAYER)
        .pivot(Align2::LEFT_BOTTOM)
        .fixed_pos(viewport.left_bottom() + Vec2::new(SPACE_3, -SPACE_3 - lift))
        .interactable(false)
        .show(ctx, |ui| {
            ui.set_max_width((viewport.width() - SPACE_5).max(SPACE_6));
            Card::floating().padding(SPACE_2).show(ui, |ui| {
                ui.label(
                    RichText::new(&map.legend.title)
                        .font(sans_medium(FONT_SM))
                        .color(TEXT1),
                );
                scale(ui, map, unit);
                for (colour, name) in [
                    (map.under, "Below minimum"),
                    (map.over, "Above maximum"),
                    (map.none, "Missing / unmeasured (NaN)"),
                ] {
                    ui.horizontal(|ui| {
                        let (swatch, _) =
                            ui.allocate_exact_size(Vec2::splat(FONT_XS), Sense::hover());
                        ui.painter().rect_filled(swatch, 0.0, rgb(colour));
                        ui.painter().rect_stroke(
                            swatch,
                            0.0,
                            egui::Stroke::new(1.0, TEXT2),
                            egui::StrokeKind::Inside,
                        );
                        mono_label(ui, name, FONT_XS, TEXT2);
                    });
                }
                if !map.legend.histogram.is_empty() {
                    mono_label(ui, "Histogram: samples per range bin", FONT_XS, TEXT2);
                }
                for (name, value) in &map.legend.stats {
                    mono_label(ui, format!("{name}: {value}"), FONT_XS, TEXT2);
                }
            });
        });
}

const MINIMUM: u8 = 1;
const MAXIMUM: u8 = 2;
const ZERO: u8 = 4;
const TOLERANCE_LOW: u8 = 8;
const TOLERANCE_HIGH: u8 = 16;

struct Tick {
    value: f32,
    roles: u8,
}

impl Tick {
    fn name(&self) -> String {
        let mut name = String::new();
        for (role, text) in [
            (MINIMUM, "Minimum"),
            (MAXIMUM, "Maximum"),
            (ZERO, "Zero"),
            (TOLERANCE_LOW, "Tolerance lower"),
            (TOLERANCE_HIGH, "Tolerance upper"),
        ] {
            if self.roles & role != 0 {
                if !name.is_empty() {
                    name.push_str(" / ");
                }
                name.push_str(text);
            }
        }
        name
    }
}

fn ticks(map: &ScalarMap) -> Vec<Tick> {
    let [low, high] = map.range;
    let mut ticks = Vec::with_capacity(5);
    ticks.push(Tick {
        value: low,
        roles: MINIMUM,
    });
    ticks.push(Tick {
        value: high,
        roles: MAXIMUM,
    });
    let mut add = |value, role| {
        if value >= low && value <= high {
            if let Some(tick) = ticks.iter_mut().find(|tick| tick.value == value) {
                tick.roles |= role;
            } else {
                ticks.push(Tick { value, roles: role });
            }
        }
    };
    if low < 0.0 && high > 0.0 {
        add(0.0, ZERO);
    }
    if let Some((low, high)) = map.legend.tolerance {
        add(low, TOLERANCE_LOW);
        add(high, TOLERANCE_HIGH);
    }
    ticks.sort_unstable_by(|a, b| a.value.total_cmp(&b.value));
    ticks
}

struct Numbers<'a> {
    divisor: f64,
    suffix: &'a str,
    decimals: usize,
    scientific: bool,
}

impl<'a> Numbers<'a> {
    fn new(map: &'a ScalarMap, unit: core_document::Unit) -> Self {
        let millimetres = map.legend.unit == "mm";
        let divisor = if millimetres {
            f64::from(unit.mm_per_unit())
        } else {
            1.0
        };
        let [low, high] = map.range;
        let (tolerance_low, tolerance_high) = map.legend.tolerance.unwrap_or((low, low));
        let mut values = [
            low,
            high,
            if low < 0.0 && high > 0.0 { 0.0 } else { low },
            tolerance_low,
            tolerance_high,
        ];
        values.sort_unstable_by(f32::total_cmp);
        let gap = values
            .windows(2)
            .map(|pair| (f64::from(pair[1]) - f64::from(pair[0])) / divisor)
            .filter(|gap| gap.is_finite() && *gap > 0.0)
            .fold(f64::INFINITY, f64::min);
        let base = if millimetres {
            unit.measure_decimals()
        } else {
            3
        };
        let decimals = base.max((1.0 - gap.log10()).ceil().max(0.0) as usize);
        let scientific = decimals > 8
            || values
                .iter()
                .any(|value| f64::from(value.abs()) / divisor >= 1e7);
        Self {
            divisor,
            suffix: if millimetres {
                unit.short_label()
            } else {
                &map.legend.unit
            },
            decimals,
            scientific,
        }
    }

    fn show(&self, value: f32) -> String {
        let value = if value == 0.0 {
            0.0
        } else {
            f64::from(value) / self.divisor
        };
        let number = if self.scientific {
            format!("{value:.8e}")
        } else {
            format!("{:.*}", self.decimals, value)
        };
        if self.suffix.is_empty() {
            number
        } else {
            format!("{number} {}", self.suffix)
        }
    }
}

/// Offsets rise from the minimum. Leaders keep close values tied to their true ticks.
fn label_offsets(ticks: &[Tick], range: [f32; 2], height: f32, spacing: f32) -> Vec<f32> {
    let low = f64::from(range[0]);
    let span = f64::from(range[1]) - low;
    let mut offsets: Vec<_> = ticks
        .iter()
        .map(|tick| ((f64::from(tick.value) - low) / span) as f32 * height)
        .collect();
    for i in 1..offsets.len() {
        offsets[i] = offsets[i].max(offsets[i - 1] + spacing);
    }
    if let Some(last) = offsets.last_mut() {
        *last = height;
    }
    for i in (0..offsets.len().saturating_sub(1)).rev() {
        offsets[i] = offsets[i].min(offsets[i + 1] - spacing);
    }
    offsets
}

fn rgb(colour: [f32; 3]) -> egui::Color32 {
    egui::Color32::from(egui::Rgba::from_rgb(colour[0], colour[1], colour[2]))
}

fn scale(ui: &mut egui::Ui, map: &ScalarMap, unit: core_document::Unit) {
    let height = SPACE_6 * 5.0;
    let histogram_width = SPACE_6 * 2.0;
    let ticks = ticks(map);
    let numbers = Numbers::new(map, unit);
    let label_max_width =
        (ui.available_width() - SPACE_4 - SPACE_2 * 2.0 - histogram_width).max(SPACE_6 * 3.0);
    let labels: Vec<_> = ticks
        .iter()
        .map(|tick| {
            ui.painter().layout(
                format!("{}: {}", tick.name(), numbers.show(tick.value)),
                mono(FONT_XS),
                TEXT2,
                label_max_width,
            )
        })
        .collect();
    let label_width = labels.iter().map(|text| text.size().x).fold(0.0, f32::max);
    let label_height = labels
        .iter()
        .map(|text| text.size().y)
        .fold(FONT_XS, f32::max);
    let height = height.max((ticks.len() - 1) as f32 * (label_height + SPACE_1));
    let offsets = label_offsets(&ticks, map.range, height, label_height + SPACE_1);
    let (area, _) = ui.allocate_exact_size(
        Vec2::new(
            SPACE_4 + SPACE_2 * 2.0 + histogram_width + label_width,
            height + label_height,
        ),
        Sense::hover(),
    );
    let bar = Rect::from_min_size(
        area.min + Vec2::new(0.0, label_height * 0.5),
        Vec2::new(SPACE_4, height),
    );
    let painter = ui.painter();
    let y = |t: f32| bar.bottom() - t * height;
    for i in 0..256 {
        let lo = i as f32 / 256.0;
        let hi = (i + 1) as f32 / 256.0;
        let middle = (lo + hi) * 0.5;
        let color = map.ramp_colour(map.position(middle).unwrap_or(middle));
        painter.rect_filled(
            Rect::from_min_max(pos2(bar.left(), y(hi)), pos2(bar.right(), y(lo))),
            0.0,
            rgb(color),
        );
    }
    let histogram_x = bar.right() + SPACE_2;
    let maximum = map
        .legend
        .histogram
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(1) as f32;
    let bins = map.legend.histogram.len() as f32;
    for (i, count) in map.legend.histogram.iter().enumerate() {
        let rect = Rect::from_min_max(
            pos2(histogram_x, y((i + 1) as f32 / bins)),
            pos2(
                histogram_x + histogram_width * *count as f32 / maximum,
                y(i as f32 / bins),
            ),
        );
        painter.rect_filled(rect, 0.0, TEXT3);
    }
    let fraction = |value: f32| {
        ((f64::from(value) - f64::from(map.range[0]))
            / (f64::from(map.range[1]) - f64::from(map.range[0]))) as f32
    };
    let label_x = histogram_x + histogram_width + SPACE_2;
    for ((tick, text), offset) in ticks.iter().zip(labels).zip(offsets) {
        let at = y(fraction(tick.value));
        let label_at = bar.bottom() - offset;
        let tolerance = tick.roles & (TOLERANCE_LOW | TOLERANCE_HIGH) != 0;
        let stroke = egui::Stroke::new(1.0, if tolerance { ACCENT } else { TEXT2 });
        painter.line_segment(
            [
                pos2(if tolerance { bar.left() } else { bar.right() }, at),
                pos2(label_x - SPACE_2, at),
            ],
            stroke,
        );
        painter.line_segment(
            [pos2(label_x - SPACE_2, at), pos2(label_x, label_at)],
            stroke,
        );
        painter.galley(pos2(label_x, label_at - text.size().y * 0.5), text, TEXT2);
    }
    if let Some((low, high)) = map.legend.tolerance {
        let bounds = [
            (
                if low == high {
                    "Tolerance lower / upper"
                } else {
                    "Tolerance lower"
                },
                low,
            ),
            ("Tolerance upper", high),
        ];
        for (index, (name, value)) in bounds.into_iter().enumerate() {
            if index == 1 && low == high {
                continue;
            }
            let outside = if value < map.range[0] {
                Some("below minimum")
            } else if value > map.range[1] {
                Some("above maximum")
            } else {
                None
            };
            if let Some(outside) = outside {
                mono_label(
                    ui,
                    format!("{name}: {} ({outside})", numbers.show(value)),
                    FONT_XS,
                    TEXT2,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{BodyId, MapLegend, Unit};
    use std::sync::Arc;

    fn sample_map(range: [f32; 2], tolerance: Option<(f32, f32)>) -> ScalarMap {
        ScalarMap {
            body: BodyId(uuid::Uuid::nil()),
            values: Arc::from([]),
            revision: 1,
            range,
            bands: 0,
            ramp: Arc::from([[0.0; 3], [1.0; 3]]),
            under: [0.0; 3],
            over: [1.0; 3],
            none: [0.5; 3],
            legend: MapLegend {
                unit: "mm".into(),
                tolerance,
                ..Default::default()
            },
        }
    }

    #[test]
    fn coincident_zero_and_tolerances_share_their_endpoint_labels() {
        let map = sample_map([0.0, 1.0], Some((0.0, 1.0)));
        let endpoints = ticks(&map);
        assert_eq!(endpoints.len(), 2);
        assert_eq!(endpoints[0].roles, MINIMUM | TOLERANCE_LOW);
        assert_eq!(endpoints[1].roles, MAXIMUM | TOLERANCE_HIGH);
        let map = sample_map([-1.0, 1.0], Some((0.0, 0.0)));
        let ticks = ticks(&map);
        assert_eq!(ticks.len(), 3);
        assert_eq!(ticks[1].roles, ZERO | TOLERANCE_LOW | TOLERANCE_HIGH);
    }

    #[test]
    fn nearby_tolerance_labels_do_not_overlap_or_round_to_the_same_value() {
        let map = sample_map([-1.0, 1.0], Some((-0.000001, 0.000001)));
        let ticks = ticks(&map);
        let positions = label_offsets(&ticks, map.range, 120.0, 16.0);
        assert_eq!(positions[0], 0.0);
        assert_eq!(positions[positions.len() - 1], 120.0);
        assert!(positions.windows(2).all(|pair| pair[1] - pair[0] >= 16.0));
        for unit in [Unit::Mm, Unit::In, Unit::M] {
            let numbers = Numbers::new(&map, unit);
            let labels: Vec<_> = ticks.iter().map(|tick| numbers.show(tick.value)).collect();
            assert!(labels.windows(2).all(|pair| pair[0] != pair[1]));
            assert!(
                labels
                    .iter()
                    .all(|label| label.ends_with(unit.short_label()))
            );
        }
    }

    #[test]
    fn display_units_convert_lengths_but_leave_angles_in_degrees() {
        let mut map = sample_map([0.0, 25.4], Some((-0.1, 30.0)));
        let numbers = Numbers::new(&map, Unit::In);
        assert_eq!(numbers.show(25.4), "1.0000 in");
        assert!(numbers.show(-0.1).starts_with('-'));
        assert_eq!(ticks(&map).len(), 2);
        map.legend.unit = "°".into();
        assert_eq!(Numbers::new(&map, Unit::In).show(25.4), "25.400 °");
    }
}
