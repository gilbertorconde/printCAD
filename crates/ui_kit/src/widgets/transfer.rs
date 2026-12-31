//! Measure keeps the last numeric editor, not keyboard focus: picking in the
//! view takes focus away. Only that editor can collect the next pass's edit.

use std::ops::RangeInclusive;

use egui::{Context, Id, Response, Ui};

#[derive(Clone, Copy, PartialEq)]
struct Unit {
    powers: (i8, i8),
    per_unit: f64,
}

impl Unit {
    fn from_suffix(suffix: &str) -> Option<Self> {
        let suffix = suffix.trim();
        if matches!(suffix, "°" | "deg") {
            return Some(Self {
                powers: (0, 1),
                per_unit: 1.0,
            });
        }
        let (unit, power) = if let Some(unit) = suffix.strip_suffix('²') {
            (unit, 2)
        } else if let Some(unit) = suffix.strip_suffix('³') {
            (unit, 3)
        } else {
            (suffix, 1)
        };
        let mm: f64 = match unit {
            "mm" => 1.0,
            "cm" => 10.0,
            "m" => 1000.0,
            "in" => 25.4,
            "ft" => 304.8,
            _ => return None,
        };
        Some(Self {
            powers: (power, 0),
            per_unit: mm.powi(i32::from(power)),
        })
    }
}

#[derive(Clone, Copy)]
struct Target {
    input: Id,
    owner: Option<Id>,
    unit: Unit,
    min: f64,
    max: f64,
    pass: u64,
    pending: Option<f64>,
}

fn slot(ctx: &Context) -> Id {
    Id::new(("measure_numeric_target", ctx.viewport_id()))
}

fn current(ctx: &Context) -> Option<Target> {
    let key = slot(ctx);
    let target = ctx.data(|d| d.get_temp::<Target>(key))?;
    // egui advances the pass counter before the host handles UI commands.
    (ctx.cumulative_pass_nr() <= target.pass + 1).then_some(target)
}

/// Forget the previous document's editor, or yield to a non-numeric editor.
pub fn clear_measure_target(ctx: &Context) {
    let key = slot(ctx);
    ctx.data_mut(|d| d.remove::<Target>(key));
}

/// Whether the most recently focused number still has an editable field.
pub fn can_send_measure(ctx: &Context) -> bool {
    current(ctx).is_some_and(|t| t.pending.is_none())
}

/// Queue a quantity in millimetres (raised to `length_power`) or degrees.
/// The field reports it to its owner through the same edit as a typed number.
pub fn send_measure(
    ctx: &Context,
    mm_or_degrees: f64,
    length_power: i8,
    angle_power: i8,
) -> Result<(), String> {
    let mut target =
        current(ctx).ok_or_else(|| "Select an editable numeric field first".to_owned())?;
    if target.pending.is_some() {
        return Err("A measurement is already on its way to the field".into());
    }
    if target.unit.powers != (length_power, angle_power) {
        return Err("The measurement and field have different units of measure".into());
    }
    let value = mm_or_degrees / target.unit.per_unit;
    if !value.is_finite() || !(target.min..=target.max).contains(&value) {
        return Err("The measurement is outside the field's range".into());
    }
    target.pending = Some(value);
    let key = slot(ctx);
    ctx.data_mut(|d| d.insert_temp(key, target));
    ctx.request_repaint();
    Ok(())
}

/// Called only for the numeric DragValue, never an expression or its preview.
/// `owner` also distinguishes formula slots that reuse a layout position.
pub fn number(
    ui: &Ui,
    response: &mut Response,
    owner: Option<Id>,
    suffix: &str,
    range: &RangeInclusive<f64>,
) -> Option<f64> {
    let ctx = ui.ctx();
    let active = response.has_focus() || response.drag_started();
    let previous = current(ctx).filter(|t| t.input == response.id);
    if !active && previous.is_none() {
        return None;
    }
    let unit = Unit::from_suffix(suffix);
    let Some(unit) = unit.filter(|_| {
        response.enabled()
            && ui.is_rect_visible(response.rect)
            && ui.memory(|m| m.allows_interaction(response.layer_id))
    }) else {
        clear_measure_target(ctx);
        return None;
    };
    let same = previous.filter(|t| t.owner == owner && t.unit == unit);
    if !active && same.is_none() {
        clear_measure_target(ctx);
        return None;
    }
    let target = Target {
        input: response.id,
        owner,
        unit,
        min: *range.start(),
        max: *range.end(),
        pass: ctx.cumulative_pass_nr(),
        pending: None,
    };
    let key = slot(ctx);
    ctx.data_mut(|d| d.insert_temp(key, target));
    let value = same.and_then(|t| t.pending).filter(|v| range.contains(v))?;
    response.surrender_focus();
    response.mark_changed();
    ctx.request_repaint();
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{QtyEdit, QtyField};

    fn field(ctx: &Context, name: &str, unit: &str, value: &mut f64, dim: bool) -> QtyEdit {
        let mut edit = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.push_id(name, |ui| {
                edit = Some(
                    QtyField::new(value)
                        .unit(unit)
                        .range(0.0..=90.0)
                        .dim(dim)
                        .show_settling(ui),
                );
            });
        });
        output.textures_delta.clear();
        edit.unwrap()
    }

    fn select(ctx: &Context, value: &mut f64, unit: &str) {
        let draw = |v: &mut f64| field(ctx, "width", unit, v, false).response.unwrap();
        draw(value).request_focus();
        draw(value).surrender_focus();
        for _ in 0..3 {
            draw(value);
        }
        assert!(can_send_measure(ctx));
    }

    #[test]
    fn send_after_blur_converts_without_rounding_and_settles_once() {
        let ctx = Context::default();
        let mut value = 3.0;
        select(&ctx, &mut value, "in");
        assert!(send_measure(&ctx, 45.0, 0, 1).is_err());
        assert!(send_measure(&ctx, 25.4, 2, 0).is_err());
        assert!(send_measure(&ctx, 3000.0, 1, 0).is_err());
        send_measure(&ctx, 3.175, 1, 0).unwrap();
        let edit = field(&ctx, "width", "in", &mut value, false);
        assert_eq!(value, 0.125);
        assert!(edit.changed && edit.settled && edit.response.unwrap().changed());
        assert!(!field(&ctx, "width", "in", &mut value, false).changed);
    }

    #[test]
    fn disabled_or_replaced_field_cannot_deliver_a_queued_value_later() {
        for (name, disabled) in [("width", true), ("height", false)] {
            let ctx = Context::default();
            let mut value = 3.0;
            select(&ctx, &mut value, "mm");
            send_measure(&ctx, 12.0, 1, 0).unwrap();
            field(&ctx, name, "mm", &mut value, disabled);
            assert!(send_measure(&ctx, 15.0, 1, 0).is_err());
            field(&ctx, "width", "mm", &mut value, false);
            assert_eq!(value, 3.0);
            assert!(!can_send_measure(&ctx));
        }
    }
}
