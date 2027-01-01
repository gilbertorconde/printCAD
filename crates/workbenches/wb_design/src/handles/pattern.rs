//! The final occurrence of an evenly spaced pattern: its span or spacing,
//! or its count while the spacing stays fixed.

use super::*;

const MOST_COUNT: u32 = 1000;

#[derive(Clone, Copy)]
struct Even {
    occurrences: u32,
    extent: f64,
    step_mode: bool,
    polar: bool,
}

impl Even {
    fn full_turn(self) -> bool {
        self.polar && !self.step_mode && (self.extent - 360.0).abs() < 1e-6
    }

    fn spacing(self) -> Option<f64> {
        if !(2..=MOST_COUNT).contains(&self.occurrences)
            || !self.extent.is_finite()
            || (self.polar && self.extent.abs() > 360.0)
        {
            return None;
        }
        let gaps = if self.step_mode {
            1
        } else if self.full_turn() {
            self.occurrences
        } else {
            self.occurrences - 1
        };
        let spacing = self.extent / f64::from(gaps);
        if spacing.abs() < 1e-9
            || (self.polar
                && self.step_mode
                && spacing.abs() * f64::from(self.occurrences) > 360.0 + 1e-6)
        {
            return None;
        }
        Some(spacing)
    }

    fn most_count(self, spacing: f64) -> u32 {
        let limit = if !self.polar {
            f64::from(f32::MAX)
        } else if self.step_mode || self.extent < 0.0 {
            360.0
        } else {
            // Positive 360° closes the ring instead of including its end.
            f64::from(f32::from_bits(360.0f32.to_bits() - 1))
        };
        let extra = u32::from(!self.step_mode || !self.polar);
        if !self.polar && self.step_mode {
            MOST_COUNT
        } else {
            ((limit / spacing.abs()).floor() + f64::from(extra)).clamp(0.0, f64::from(MOST_COUNT))
                as u32
        }
    }
}

pub(super) fn pattern_handles(
    maker: &Maker<'_>,
    part: &DesignFeature,
    count: bool,
) -> Vec<Option<Handle>> {
    let (originals, axis, reversed, pointer, even) = match part {
        DesignFeature::LinearPattern {
            originals,
            axis,
            length,
            occurrences,
            spacing_mode,
            reversed,
            spacings,
            ..
        } if spacings.is_empty() => (
            originals,
            axis,
            *reversed,
            "/length",
            Even {
                occurrences: *occurrences,
                extent: f64::from(*length),
                step_mode: *spacing_mode,
                polar: false,
            },
        ),
        DesignFeature::PolarPattern {
            originals,
            axis,
            angle_deg,
            occurrences,
            step_mode,
            reversed,
            angles,
            ..
        } if angles.is_empty() => (
            originals,
            axis,
            *reversed,
            "/angle_deg",
            Even {
                occurrences: *occurrences,
                extent: f64::from(*angle_deg),
                step_mode: *step_mode,
                polar: true,
            },
        ),
        _ => return Vec::new(),
    };
    let Some(spacing) = even.spacing() else {
        return Vec::new();
    };
    // A formula may derive the spacing from the count itself.
    if count
        && maker.variant().is_some_and(|variant| {
            maker
                .node
                .formulas
                .contains_key(&format!("/{variant}{pointer}"))
        })
    {
        return Vec::new();
    }
    let Some(anchor) = crate::instances::anchor_of(maker.document, originals) else {
        return Vec::new();
    };
    let Ok((pivot, along)) = crate::build::pattern_axis(maker.document, axis) else {
        return Vec::new();
    };
    let anchor = maker.world64(anchor);
    let along = maker.world_dir64(along) * if reversed { -1.0 } else { 1.0 };
    let gaps = (even.occurrences - 1) as f32;
    let scale = if count {
        spacing as f32
    } else if even.step_mode {
        gaps
    } else if even.full_turn() {
        gaps / even.occurrences as f32
    } else {
        1.0
    };
    let shape = if even.polar {
        let pivot = maker.world64(pivot);
        let centre = pivot + along * (anchor - pivot).dot(along);
        let radial = anchor - centre;
        Shape::Arc {
            centre,
            axis: along,
            from: radial.normalize_or_zero(),
            radius: radial.length(),
            base_deg: if count { -scale } else { 0.0 },
            scale,
        }
    } else {
        Shape::Line {
            origin: if count {
                anchor - along * scale
            } else {
                anchor
            },
            dir: along,
            scale,
        }
    };
    let mut handle = maker.handle(
        if count { "/occurrences" } else { pointer },
        shape,
        if count { Range::Count } else { Range::Signed },
    );
    if let Some(handle) = &mut handle {
        handle.beside = true;
        if count {
            handle.angle = false;
            handle.most = even.most_count(spacing) as f32;
            if handle.most < 2.0 || handle.value > handle.most {
                return Vec::new();
            }
        } else if even.polar {
            handle.most = if even.step_mode {
                360.0 / even.occurrences as f32
            } else {
                360.0
            };
        }
    }
    vec![handle]
}

/// Change a count without changing the gaps between occurrences. Read the
/// live span in double precision: rounding it at each move compounds error.
/// A full ring becomes an open span when its count changes.
pub(super) fn write_count(data: &mut Value, pointer: &str, value: f32) -> bool {
    let (variant, extent_key, mode_key, gaps_key, polar) = match pointer {
        "/LinearPattern/occurrences" => {
            ("LinearPattern", "length", "spacing_mode", "spacings", false)
        }
        "/PolarPattern/occurrences" => ("PolarPattern", "angle_deg", "step_mode", "angles", true),
        _ => return false,
    };
    let Some(fields) = data.get_mut(variant).and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(occurrences) = fields.get("occurrences").and_then(Value::as_u64) else {
        return false;
    };
    let Some(extent) = fields.get(extent_key).and_then(Value::as_f64) else {
        return false;
    };
    if !value.is_finite()
        || occurrences > u64::from(MOST_COUNT)
        || fields
            .get(gaps_key)
            .is_some_and(|gaps| !gaps.as_array().is_some_and(Vec::is_empty))
    {
        return false;
    }
    let step_mode = match fields.get(mode_key) {
        None => false,
        Some(Value::Bool(mode)) => *mode,
        _ => return false,
    };
    let even = Even {
        occurrences: occurrences as u32,
        extent,
        step_mode,
        polar,
    };
    let Some(spacing) = even.spacing() else {
        return false;
    };
    let most = even.most_count(spacing);
    if most < 2 || even.occurrences > most {
        return false;
    }
    let occurrences = value.round().clamp(2.0, most as f32) as u32;
    if occurrences == even.occurrences {
        return true;
    }
    if !step_mode {
        let extent = spacing * f64::from(occurrences - 1);
        fields.insert(extent_key.into(), serde_json::json!(extent));
    }
    fields.insert("occurrences".into(), serde_json::json!(occurrences));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterned(fields: Value) -> (Document, FeatureId) {
        let mut document = Document::new("Pattern grips");
        let body = document.create_body(None);
        document.set_body_placement(
            body,
            core_document::BodyPlacement::new(
                glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                Vec3::new(100.0, 20.0, 30.0),
            ),
        );
        let original = DesignFeature::from_json(&serde_json::json!({"Primitive": {
            "kind": {"Box": {"length": 2.0, "width": 3.0, "height": 4.0}},
            "placement": {"origin": [12.0, 3.0, 5.0],
                "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]},
            "subtractive": false,
        }}))
        .unwrap();
        let original = document
            .add_feature_in_body(original, "Original".into(), Some(body))
            .unwrap();
        let mut fields = fields;
        let (_, parameters) = fields.as_object_mut().unwrap().iter_mut().next().unwrap();
        parameters["originals"] = serde_json::json!([original]);
        let pattern = DesignFeature::from_json(&fields).unwrap();
        let feature = document
            .add_feature_in_body(pattern, "Pattern".into(), Some(body))
            .unwrap();
        (document, feature)
    }

    fn offered(document: &Document, feature: FeatureId, count: bool) -> Vec<Handle> {
        let node = document.get_feature_meta(feature).unwrap();
        let body = node.body.unwrap();
        let part = DesignFeature::from_json(document.feature_values(feature).unwrap_or(&node.data))
            .unwrap();
        let maker = Maker {
            document,
            body,
            node,
            feature,
            listed: crate::params::feature_parameters(node)
                .into_iter()
                .map(|parameter| parameter.pointer)
                .collect(),
            placement: document.body_placement(body),
        };
        pattern_handles(&maker, &part, count)
            .into_iter()
            .flatten()
            .collect()
    }

    #[test]
    fn linear_grips_end_on_the_final_instance_in_the_placed_body() {
        for (spacing_mode, length, reversed, local_x) in [
            (false, 12.0, false, 24.0),
            (true, 12.0, false, 48.0),
            (false, -12.0, false, 0.0),
            (true, -12.0, true, 48.0),
            (false, 12.0, true, 0.0),
        ] {
            let (document, feature) = patterned(serde_json::json!({"LinearPattern": {
                "axis": {"Custom": {"origin": [8.0, 9.0, 1.0], "dir": [2.0, 0.0, 0.0]}},
                "length": length, "occurrences": 4, "spacing_mode": spacing_mode,
                "reversed": reversed,
            }}));
            let expected = Vec3::new(105.0, 23.0, 30.0 - local_x);
            for count in [false, true] {
                let handles = offered(&document, feature, count);
                assert_eq!(handles.len(), 1);
                let handle = &handles[0];
                assert!(handle.position().abs_diff_eq(expected, 1e-4), "{handle:?}");
                assert!(handle.beside);
                assert!(!handle.angle);
                let last = crate::instances::occurrences_of(&document, None, feature)
                    .pop()
                    .unwrap();
                assert!(handle.position().abs_diff_eq(last.at, 1e-4));
                if count {
                    assert_eq!(handle.range, Range::Count);
                    assert_eq!(handle.most, 1000.0);
                    let spacing = if spacing_mode { length } else { length / 3.0 };
                    let sign = if reversed { -1.0 } else { 1.0 };
                    let next = Vec3::new(105.0, 23.0, 18.0 - spacing * 4.0 * sign);
                    assert!(handle.at(5.0).abs_diff_eq(next, 1e-4));
                }
            }
        }
    }

    #[test]
    fn polar_grips_follow_partial_full_and_stepped_angles_about_the_real_axis() {
        for (step_mode, angle, reversed, local) in [
            (false, 90.0, false, [2.0, 13.0, 5.0]),
            (false, 360.0, false, [2.0, -7.0, 5.0]),
            (true, 30.0, false, [2.0, 13.0, 5.0]),
            (false, -90.0, false, [2.0, -7.0, 5.0]),
            (false, -90.0, true, [2.0, 13.0, 5.0]),
            (true, 30.0, true, [2.0, -7.0, 5.0]),
        ] {
            let (document, feature) = patterned(serde_json::json!({"PolarPattern": {
                "axis": {"Custom": {"origin": [2.0, 3.0, 1.0], "dir": [0.0, 0.0, 2.0]}},
                "angle_deg": angle, "occurrences": 4, "step_mode": step_mode,
                "reversed": reversed,
            }}));
            let expected = Vec3::new(100.0 + local[2], 20.0 + local[1], 30.0 - local[0]);
            for count in [false, true] {
                let handles = offered(&document, feature, count);
                assert_eq!(handles.len(), 1, "{angle} {step_mode} {count}");
                let handle = &handles[0];
                assert!(handle.position().abs_diff_eq(expected, 1e-4), "{handle:?}");
                assert!(handle.beside);
                assert_eq!(handle.angle, !count);
                let last = crate::instances::occurrences_of(&document, None, feature)
                    .pop()
                    .unwrap();
                assert!(handle.position().abs_diff_eq(last.at, 1e-4));
            }
        }
    }

    #[test]
    fn unsupported_layouts_and_formula_driven_writes_have_no_grip() {
        for fields in [
            serde_json::json!({"LinearPattern": {"axis": "X", "length": 4.0,
                "occurrences": 4, "spacings": [1.0]}}),
            serde_json::json!({"PolarPattern": {"axis": "Z", "angle_deg": 90.0,
                "occurrences": 4, "angles": [10.0]}}),
            serde_json::json!({"LinearPattern": {"axis": "X", "length": 4.0,
                "occurrences": 1}}),
            serde_json::json!({"PolarPattern": {"axis": "Z", "angle_deg": 100.0,
                "occurrences": 4, "step_mode": true}}),
            serde_json::json!({"PolarPattern": {"axis": {"Custom": {
                "origin": [12.0, 3.0, 0.0], "dir": [0.0, 0.0, 1.0]}},
                "angle_deg": 90.0, "occurrences": 4}}),
        ] {
            let (document, feature) = patterned(fields);
            assert!(offered(&document, feature, false).is_empty());
            assert!(offered(&document, feature, true).is_empty());
        }
        let (mut document, feature) = patterned(serde_json::json!({"LinearPattern": {
            "axis": "X", "length": 12.0, "occurrences": 4,
        }}));
        document
            .set_feature_formula(feature, "/LinearPattern/length", Some("12 mm".into()))
            .unwrap();
        assert!(offered(&document, feature, false).is_empty());
        assert!(offered(&document, feature, true).is_empty());
        let mut data = document.get_feature_data(feature).unwrap().clone();
        data["LinearPattern"]["spacing_mode"] = serde_json::json!(true);
        document.update_feature_data(feature, data).unwrap();
        assert!(offered(&document, feature, true).is_empty());
        document
            .set_feature_formula(feature, "/LinearPattern/length", None)
            .unwrap();
        document
            .set_feature_formula(feature, "/LinearPattern/occurrences", Some("4".into()))
            .unwrap();
        assert!(offered(&document, feature, true).is_empty());
        assert_eq!(offered(&document, feature, false).len(), 1);
    }

    #[test]
    fn count_writes_preserve_spacing_on_repeated_live_spans() {
        for (variant, key, mode, extent) in [
            ("LinearPattern", "length", "spacing_mode", 1.000_003),
            ("LinearPattern", "length", "spacing_mode", -1.000_003),
            ("PolarPattern", "angle_deg", "step_mode", 101.000_003),
            ("PolarPattern", "angle_deg", "step_mode", -101.000_003),
        ] {
            let mut data = serde_json::json!({variant: {
                key: extent, "occurrences": 4, mode: false, "reversed": true,
            }});
            let pointer = format!("/{variant}/occurrences");
            let spacing = extent / 3.0;
            for _ in 0..1000 {
                for count in [2, 7, 3, 5, 4] {
                    assert!(write_count(&mut data, &pointer, count as f32));
                    assert_eq!(data[variant]["occurrences"], count);
                    let span = data[variant][key].as_f64().unwrap();
                    assert!((span / f64::from(count - 1) - spacing).abs() < 1e-10);
                    assert_eq!(data[variant][mode], false);
                    assert_eq!(data[variant]["reversed"], true);
                }
            }
        }
    }

    #[test]
    fn count_writes_keep_steps_fixed_and_clamp_to_valid_counts() {
        for (variant, key, mode, extent, maximum) in [
            (
                "LinearPattern",
                "length",
                "spacing_mode",
                -1.234_567_89,
                1000,
            ),
            ("PolarPattern", "angle_deg", "step_mode", -45.0, 8),
        ] {
            let mut data = serde_json::json!({variant: {
                key: extent, "occurrences": 4, mode: true,
            }});
            let pointer = format!("/{variant}/occurrences");
            for (requested, expected) in [(0.0, 2), (3.6, 4), (5000.0, maximum)] {
                assert!(write_count(&mut data, &pointer, requested));
                assert_eq!(data[variant]["occurrences"], expected);
                assert_eq!(data[variant][key].as_f64().unwrap(), extent);
            }
        }
    }

    #[test]
    fn a_full_ring_keeps_its_gaps_when_the_count_changes() {
        let mut data = serde_json::json!({"PolarPattern": {
            "angle_deg": 360.0, "occurrences": 8, "step_mode": false,
        }});
        let pointer = "/PolarPattern/occurrences";
        assert!(write_count(&mut data, pointer, 8.0));
        assert_eq!(data["PolarPattern"]["angle_deg"], 360.0);
        for (count, span) in [(5, 180.0), (8, 315.0), (3, 90.0), (8, 315.0)] {
            assert!(write_count(&mut data, pointer, count as f32));
            assert_eq!(data["PolarPattern"]["occurrences"], count);
            assert_eq!(data["PolarPattern"]["angle_deg"], span);
        }
        assert!(write_count(&mut data, pointer, 9.0));
        assert_eq!(data["PolarPattern"]["occurrences"], 8);
        assert_eq!(data["PolarPattern"]["angle_deg"], 315.0);
    }

    #[test]
    fn refused_count_writes_leave_the_entire_feature_unchanged() {
        for (mut data, pointer, value) in [
            (
                serde_json::json!({"LinearPattern": {"length": 12.0, "occurrences": 4,
                "spacings": [3.0]}}),
                "/LinearPattern/occurrences",
                5.0,
            ),
            (
                serde_json::json!({"PolarPattern": {"angle_deg": 90.0, "occurrences": 4,
                "angles": [30.0]}}),
                "/PolarPattern/occurrences",
                5.0,
            ),
            (
                serde_json::json!({"LinearPattern": {"length": 0.0, "occurrences": 4}}),
                "/LinearPattern/occurrences",
                5.0,
            ),
            (
                serde_json::json!({"LinearPattern": {"length": 12.0, "occurrences": 4}}),
                "/LinearPattern/occurrences",
                f32::NAN,
            ),
            (
                serde_json::json!({"LinearPattern": {"length": 12.0, "occurrences": 4}}),
                "/LinearPattern/length",
                5.0,
            ),
        ] {
            let before = data.clone();
            assert!(!write_count(&mut data, pointer, value));
            assert_eq!(data, before);
        }
    }
}
