//! Admission of complete sketch inputs and the solid operation they plan.

use super::*;
use crate::test_support::{rail_sketch, two_rail_inputs};

fn feature([profile, first_rail, second_rail]: [FeatureId; 3]) -> DesignFeature {
    DesignFeature::TwoRail {
        profile,
        first_rail,
        second_rail,
        subtractive: false,
        refine: false,
        boolean_tolerance: None,
    }
}

fn line_ends(profile: &kernel_api::Profile) -> [[f64; 3]; 2] {
    let [ProfileSegment::Line { start, end }] = profile.wires[0].segments.as_slice() else {
        panic!("not one line: {profile:?}");
    };
    [start, end].map(|p| {
        std::array::from_fn(|k| {
            profile.plane.origin[k]
                + profile.plane.x_axis[k] * p[0]
                + profile.plane.y_axis[k] * p[1]
        })
    })
}

#[test]
fn two_rail_plans_ordered_drawn_rails_and_each_boolean_mode() {
    for (material, subtractive, expected) in [
        (false, false, BooleanOp::NewSolid),
        (true, false, BooleanOp::Fuse),
        (true, true, BooleanOp::Cut),
    ] {
        let (mut doc, body, [profile, first, second]) = two_rail_inputs();
        // A reversed drawn segment must reach the kernel reversed, where
        // its start away from the profile is refused rather than repaired.
        doc.update_feature_data(first, rail_sketch(0.0, 20.0, 0.0).to_json())
            .unwrap();
        if material {
            add(&mut doc, body, pad(profile, 2.0), "pad");
        }
        let tolerance = 0.05_f32;
        let mut sweep = feature([profile, second, first]);
        if let DesignFeature::TwoRail {
            subtractive: cut,
            refine,
            boolean_tolerance,
            ..
        } = &mut sweep
        {
            *cut = subtractive;
            *refine = true;
            *boolean_tolerance = Some(tolerance);
        }
        let id = add(&mut doc, body, sweep, "sweep");
        let plan = body_build_ops(&doc, body).unwrap();
        let index = usize::from(material);
        assert_eq!(
            plan.ops[index].boolean_tolerance(),
            Some(f64::from(tolerance))
        );
        let SolidOp::SweepTwoRails {
            first_rail,
            second_rail,
            op,
            ..
        } = plan.ops[index].inner()
        else {
            panic!("not a two-rail solid: {:?}", plan.ops[index]);
        };
        assert_eq!(*op, expected);
        assert_eq!(line_ends(first_rail), [[10.0, 0.0, 0.0], [10.0, 0.0, 20.0]]);
        assert_eq!(line_ends(second_rail), [[0.0, 0.0, 20.0], [0.0, 0.0, 0.0]]);
        assert!(matches!(plan.ops[index + 1], SolidOp::Refine));
        assert_eq!(&plan.op_features[index..], &[id, id]);
    }
    let (mut doc, body, inputs) = two_rail_inputs();
    let mut sweep = feature(inputs);
    if let DesignFeature::TwoRail { subtractive, .. } = &mut sweep {
        *subtractive = true;
    }
    let id = add(&mut doc, body, sweep, "cut");
    let error = body_build_ops(&doc, body).unwrap_err();
    assert_eq!(error.feature, Some(id));
    assert!(error.message.contains("existing material"), "{error:?}");
}

#[test]
fn two_rail_rejects_incomplete_and_multi_loop_profiles_without_pruning_curves() {
    for case in ["open", "loose", "branch", "two loops", "empty", "unsolved"] {
        let (mut doc, body, inputs) = two_rail_inputs();
        let mut sketch = doc.feature_as::<SketchFeature>(inputs[0]).unwrap();
        match case {
            "open" => {
                let last = sketch
                    .sketch
                    .geometry
                    .iter()
                    .rposition(|e| matches!(e, GeometryElement::Line(_)))
                    .unwrap();
                sketch.sketch.geometry.remove(last);
            }
            "loose" | "branch" => {
                let a = if case == "branch" {
                    sketch
                        .sketch
                        .geometry
                        .iter()
                        .find_map(|e| match e {
                            GeometryElement::Line(line) => Some(line.start),
                            _ => None,
                        })
                        .unwrap()
                } else {
                    sketch
                        .sketch
                        .add_geometry(GeometryElement::Point(Point::new(Vec2D::new(20.0, 0.0))))
                };
                let b = sketch
                    .sketch
                    .add_geometry(GeometryElement::Point(Point::new(Vec2D::new(25.0, 0.0))));
                sketch
                    .sketch
                    .add_geometry(GeometryElement::Line(Line::new(a, b)));
            }
            "two loops" => sketch
                .sketch
                .geometry
                .extend(crate::test_support::rect_sketch(2.0, 2.0).sketch.geometry),
            "empty" => sketch.sketch.geometry.clear(),
            "unsolved" => sketch.sketch.unsolved = true,
            _ => unreachable!(),
        }
        doc.update_feature_data(inputs[0], sketch.to_json())
            .unwrap();
        let before = doc.get_feature_data(inputs[0]).unwrap().clone();
        let id = add(&mut doc, body, feature(inputs), "sweep");
        let plan = body_plan(&doc, body).unwrap();
        let error = plan.failed.unwrap_or_else(|| panic!("accepted {case}"));
        assert_eq!(error.feature, Some(id), "{case}");
        assert!(error.message.contains("profile"), "{case}: {error:?}");
        assert!(plan.ops.is_empty(), "{case} must not build a partial tool");
        assert_eq!(doc.get_feature_data(inputs[0]), Some(&before), "{case}");
    }
}

#[test]
fn two_rail_rejects_malformed_rails_and_repeated_inputs() {
    for case in [
        "empty",
        "closed",
        "multiple",
        "missing point",
        "unsolved",
        "same rail",
        "profile rail",
        "missing sketch",
    ] {
        let (mut doc, body, mut inputs) = two_rail_inputs();
        let valid_inputs = inputs;
        let mut rail = doc.feature_as::<SketchFeature>(inputs[1]).unwrap();
        match case {
            "empty" => rail.sketch.geometry.clear(),
            "closed" => rail = rect_sketch(),
            "multiple" => rail
                .sketch
                .geometry
                .extend(rail_sketch(0.0, 30.0, 40.0).sketch.geometry),
            "missing point" => rail
                .sketch
                .geometry
                .retain(|e| !matches!(e, GeometryElement::Point(_))),
            "unsolved" => rail.sketch.unsolved = true,
            "same rail" => inputs[2] = inputs[1],
            "profile rail" => inputs[1] = inputs[0],
            "missing sketch" => inputs[1] = FeatureId::new(),
            _ => unreachable!(),
        }
        if !matches!(case, "same rail" | "profile rail" | "missing sketch") {
            doc.update_feature_data(inputs[1], rail.to_json()).unwrap();
        }
        // A missing sketch is a corrupt saved input, represented by its
        // payload without asking the document to add an invalid DAG edge.
        let id = add(&mut doc, body, feature(valid_inputs), "sweep");
        doc.update_feature_data(id, feature(inputs).to_json())
            .unwrap();
        let error = body_build_ops(&doc, body).unwrap_err();
        assert_eq!(error.feature, Some(id), "{case}");
        assert!(error.message.contains("rail"), "{case}: {error:?}");
    }
}
