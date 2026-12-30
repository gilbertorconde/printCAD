//! The dress-ups and face edits: fillets, chamfers, drafts, offsets, moved,
//! deleted and opened faces, scaling, and sketches projected onto faces.

use super::{
    datum_direction, face_pick_plane, face_probe, load_sketch, mat_mul, mat_rotation,
    mat_translation, profile_of, sketch_profile, target_plane,
};
use core_document::{BuildError, BuildPlan, Document, FeatureId, WorkbenchFeature};
use kernel_api::{EdgeSelection, SolidOp};

use crate::feature::{DesignFeature, FacePick};

fn face_points(picks: &[FacePick]) -> Vec<[f64; 3]> {
    picks
        .iter()
        .map(|p| [p.point[0] as f64, p.point[1] as f64, p.point[2] as f64])
        .collect()
}

/// The name of each pick, in order.
fn face_names(picks: &[FacePick]) -> Vec<kernel_api::TopoName> {
    picks.iter().map(|p| p.name).collect()
}

/// What the kernel rounds or bevels for `edges`; a pair of faces is no
/// selection of edges, and only a fillet takes one, as a blend.
pub(super) fn edge_selection(edges: &crate::feature::EdgeSel) -> Result<EdgeSelection, String> {
    Ok(match edges {
        crate::feature::EdgeSel::BetweenFaces(_) => {
            return Err("a chamfer takes edges, not a pair of faces".into());
        }
        crate::feature::EdgeSel::All => EdgeSelection::All,
        crate::feature::EdgeSel::Faces(picks) => {
            EdgeSelection::OfPickedFaces(picks.iter().map(face_probe).collect())
        }
        crate::feature::EdgeSel::Edges(picks) => EdgeSelection::Picked(
            picks
                .iter()
                .map(|p| kernel_api::EdgeProbe {
                    faces: p.faces,
                    point: p.point.map(f64::from),
                    direction: p.direction.map(f64::from),
                })
                .collect(),
        ),
    })
}

/// A variable fillet's law past its start radius: `end` at the run's end,
/// `points` between in the order of their places, `reversed` from the
/// run's other end.
fn variable_radius(
    end: f32,
    points: &[crate::feature::RadiusPoint],
    reversed: bool,
) -> Result<kernel_api::VariableRadius, String> {
    if end <= 0.0 {
        return Err("a variable fillet's end radius must be positive".into());
    }
    let mut between: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for point in points {
        if !(point.at > 0.0 && point.at < 1.0) {
            return Err(format!(
                "a variable fillet's point at {} lies off its run: each lies between 0 and 1",
                point.at
            ));
        }
        if point.radius <= 0.0 {
            return Err("a variable fillet's radii must be positive".into());
        }
        between.push([f64::from(point.at), f64::from(point.radius)]);
    }
    between.sort_by(|a, b| a[0].total_cmp(&b[0]));
    if between.windows(2).any(|w| w[0][0] == w[1][0]) {
        return Err("two of a variable fillet's points are at one place".into());
    }
    Ok(kernel_api::VariableRadius {
        end: f64::from(end),
        between,
        reversed,
    })
}

/// A picked edge as the kernel finds it again.
/// The op a fillet or chamfer builds, its size checked; `None` for any
/// other feature.
pub(crate) fn edge_op(part: &DesignFeature) -> Result<Option<SolidOp>, String> {
    Ok(Some(match part {
        DesignFeature::Fillet {
            radius,
            edges,
            follow_tangent,
            corner,
            mode,
            radius2,
            flip,
            profile,
            rho,
            points,
            overflow,
            ..
        } => {
            if *radius <= 0.0 {
                return Err("fillet radius must be positive".into());
            }
            let variable = (*mode == crate::feature::FilletMode::Variable)
                .then(|| variable_radius(*radius2, points, *flip))
                .transpose()?;
            let distances = match mode {
                crate::feature::FilletMode::Radius
                | crate::feature::FilletMode::Auto
                | crate::feature::FilletMode::Variable => None,
                crate::feature::FilletMode::TwoDistances => {
                    if *radius2 <= 0.0 {
                        return Err("a fillet's second distance must be positive".into());
                    }
                    let profile = match profile {
                        crate::feature::FilletProfile::Elliptical => {
                            kernel_api::RoundProfile::Elliptical
                        }
                        crate::feature::FilletProfile::Conic => {
                            if !(*rho > 0.0 && *rho < 1.0) {
                                return Err("a conic fillet's rho lies between 0 and 1".into());
                            }
                            kernel_api::RoundProfile::Conic {
                                rho: f64::from(*rho),
                            }
                        }
                    };
                    Some(kernel_api::RoundDistances {
                        other: f64::from(*radius2),
                        flip: *flip,
                        profile,
                    })
                }
            };
            match edges {
                crate::feature::EdgeSel::BetweenFaces(picks) => match picks.as_slice() {
                    [a, b] => SolidOp::BlendFaces {
                        radius: *radius as f64,
                        faces: [face_probe(a), face_probe(b)],
                    },
                    _ => {
                        return Err(format!(
                            "a fillet between faces takes two faces, it has {}",
                            picks.len()
                        ));
                    }
                },
                edges => SolidOp::Fillet {
                    radius: *radius as f64,
                    edges: edge_selection(edges)?,
                    follow_tangent: *follow_tangent,
                    corner: *corner,
                    distances,
                    auto: *mode == crate::feature::FilletMode::Auto,
                    variable,
                    overflow: *overflow,
                },
            }
        }
        DesignFeature::Chamfer {
            size,
            mode,
            size2,
            angle_deg,
            flip,
            edges,
            follow_tangent,
            corner,
            overflow,
            ..
        } => {
            if *size <= 0.0 {
                return Err("chamfer size must be positive".into());
            }
            let spec = match mode {
                crate::feature::ChamferMode::EqualDistance => {
                    kernel_api::ChamferSpec::EqualDistance {
                        distance: *size as f64,
                    }
                }
                crate::feature::ChamferMode::Auto => kernel_api::ChamferSpec::Auto {
                    distance: *size as f64,
                },
                crate::feature::ChamferMode::TwoDistances => {
                    if !(*size2 > 0.0 && size2.is_finite()) {
                        return Err("a chamfer's second size must be positive".into());
                    }
                    kernel_api::ChamferSpec::TwoDistances {
                        distance1: *size as f64,
                        distance2: *size2 as f64,
                    }
                }
                crate::feature::ChamferMode::DistanceAngle => {
                    if !(*angle_deg > 0.0 && *angle_deg < 90.0) {
                        return Err(format!(
                            "a chamfer's angle lies between 0 and 90 degrees, not {angle_deg}"
                        ));
                    }
                    kernel_api::ChamferSpec::DistanceAngle {
                        distance: *size as f64,
                        angle_deg: *angle_deg as f64,
                    }
                }
            };
            SolidOp::Chamfer {
                spec,
                flip: *flip,
                edges: edge_selection(edges)?,
                follow_tangent: *follow_tangent,
                corner: *corner,
                overflow: *overflow,
            }
        }
        _ => return Ok(None),
    }))
}

/// Where a datum's origin stands in the body's frame: a datum point, or
/// the origin of any other datum.
fn datum_origin(document: &Document, datum: FeatureId) -> Result<[f64; 3], String> {
    let data = document
        .feature_values(datum)
        .ok_or("the datum it scales about is gone")?;
    let made = core_document::DatumFeature::from_json(data)
        .map_err(|_| "what it scales about is not a datum".to_string())?;
    Ok(made.frame().origin.map(f64::from))
}

/// The ops of a dress-up or a face edit, added to the plan.
pub(super) fn plan_dressup(
    document: &Document,
    plan: &mut BuildPlan,
    id: FeatureId,
    feature: &DesignFeature,
    fail: &impl Fn(String) -> BuildError,
) -> Result<(), BuildError> {
    match feature {
        DesignFeature::Fillet { .. } | DesignFeature::Chamfer { .. } => {
            plan.ops.extend(edge_op(feature).map_err(fail)?);
        }
        DesignFeature::Draft {
            angle_deg,
            neutral,
            faces,
            reversed,
            neutral_plane,
            pull,
            both_ways,
        } => {
            if faces.is_empty() {
                return Err(fail(
                    "no faces to tilt: pick them in the Draft's panel, or set its faces, \
                     each {point, normal} in the body's own frame"
                        .into(),
                ));
            }
            let (neutral_point, neutral_normal) = match neutral_plane {
                Some(target) => target_plane(document, target).map_err(&fail)?,
                None => face_pick_plane(neutral),
            };
            // The pull: along an edge or datum line when one is given,
            // else along the neutral plane's normal; reversed turns it.
            let along = match pull {
                Some(crate::feature::PullRef::Edge(edge)) => Some(edge.direction.map(f64::from)),
                Some(crate::feature::PullRef::Datum(datum)) => {
                    Some(datum_direction(document, *datum).map_err(&fail)?)
                }
                None => None,
            };
            let pull = match (along, *reversed) {
                (Some(d), false) => Some(d),
                (Some(d), true) => Some([-d[0], -d[1], -d[2]]),
                (None, true) => Some([-neutral_normal[0], -neutral_normal[1], -neutral_normal[2]]),
                (None, false) => None,
            };
            plan.ops.push(SolidOp::Draft {
                angle_deg: *angle_deg as f64,
                neutral_point,
                neutral_normal,
                pull_dir: pull,
                faces: face_points(faces),
                face_names: face_names(faces),
                both_ways: *both_ways,
            });
        }
        DesignFeature::OffsetFaces { faces, distance } => {
            if faces.is_empty() {
                return Err(fail("select at least one face to offset".into()));
            }
            plan.ops.push(SolidOp::OffsetFaces {
                faces: face_points(faces),
                face_names: face_names(faces),
                distance: f64::from(*distance),
            });
        }
        DesignFeature::MoveFaces {
            faces,
            translation,
            angle_deg,
            axis_point,
            axis_dir,
        } => {
            if faces.is_empty() {
                return Err(fail("select at least one face to move".into()));
            }
            let mut transform = mat_translation(translation.map(f64::from));
            if angle_deg.abs() > 1e-6 {
                let turn = mat_rotation(
                    axis_point.map(f64::from),
                    axis_dir.map(f64::from),
                    f64::from(*angle_deg),
                )
                .map_err(&fail)?;
                transform = mat_mul(&transform, &turn);
            }
            plan.ops.push(SolidOp::MoveFaces {
                faces: face_points(faces),
                face_names: face_names(faces),
                transform,
            });
        }
        DesignFeature::Project {
            sketch,
            faces,
            mode,
            height,
            wrap,
            tight_wrap_bounds,
        }
        | DesignFeature::Text {
            sketch,
            faces,
            mode,
            height,
            wrap,
            tight_wrap_bounds,
            ..
        } => {
            if faces.is_empty() {
                return Err(fail(
                    "select at least one face to project the sketch onto".into(),
                ));
            }
            let profile = match feature {
                // With the numbers formulas set, off the face and, round a
                // whole turn, spread round the cylinder as the build finds
                // them.
                DesignFeature::Text {
                    wrap,
                    along,
                    full_turn,
                    radius,
                    size,
                    ..
                } => {
                    if !(*size > 0.0 && size.is_finite()) {
                        return Err(fail(format!(
                            "the text's size must be above zero, not {size}"
                        )));
                    }
                    let mut laid = load_sketch(document, *sketch).map_err(&fail)?;
                    let stored = document
                        .get_feature_data(id)
                        .and_then(|data| DesignFeature::from_json(data).ok());
                    crate::text_feature::take_formulas(&mut laid.sketch, feature, stored.as_ref())
                        .map_err(&fail)?;
                    crate::text_feature::stand_off(&mut laid, &faces[0]);
                    if *wrap && !*along && *full_turn {
                        crate::text_feature::lay_round(&mut laid.sketch, *radius).map_err(&fail)?;
                    }
                    profile_of(&laid, &[]).map_err(&fail)?
                }
                _ => sketch_profile(document, *sketch, &[]).map_err(&fail)?,
            };
            let faces = faces.iter().map(face_probe).collect();
            let (mode, height) = (*mode, f64::from(*height));
            plan.ops.push(if *wrap {
                SolidOp::Wrap {
                    profile,
                    faces,
                    mode,
                    height,
                    tight_wrap_bounds: *tight_wrap_bounds,
                }
            } else {
                SolidOp::Project {
                    profile,
                    faces,
                    mode,
                    height,
                }
            });
        }
        DesignFeature::OffsetSolid { distance } => {
            if *distance == 0.0 || !distance.is_finite() {
                return Err(fail("give a distance other than zero".into()));
            }
            plan.ops.push(SolidOp::OffsetSolid {
                distance: f64::from(*distance),
            });
        }
        DesignFeature::Scale {
            factor,
            per_axis,
            factors,
            about,
        } => {
            let factors = if *per_axis { *factors } else { [*factor; 3] };
            if factors.iter().any(|f| !f.is_finite() || *f <= 0.0) {
                return Err(fail("every scale factor must be above zero".into()));
            }
            let centre = match about {
                crate::feature::ScaleCentre::Origin => Some([0.0; 3]),
                crate::feature::ScaleCentre::BodyCentre => None,
                crate::feature::ScaleCentre::Datum { datum } => {
                    Some(datum_origin(document, *datum).map_err(&fail)?)
                }
            };
            plan.ops.push(SolidOp::Scale {
                factors: factors.map(f64::from),
                centre,
            });
        }
        DesignFeature::DeleteFaces { faces } => {
            if faces.is_empty() {
                return Err(fail("select at least one face to delete".into()));
            }
            plan.ops.push(SolidOp::RemoveFaces {
                faces: face_points(faces),
                face_names: face_names(faces),
            });
        }
        DesignFeature::Defeature {
            rounds,
            round_radius,
            chamfers,
            chamfer_width,
            holes,
            hole_diameter,
            slots,
            slot_width,
        } => {
            if !(*rounds || *chamfers || *holes || *slots) {
                return Err(fail(
                    "turn on rounds, chamfers, holes or slots to find something to remove".into(),
                ));
            }
            let limit = |on: bool, size: f32, what: &str| -> Result<Option<f64>, BuildError> {
                if !on {
                    return Ok(None);
                }
                if !(size.is_finite() && size > 0.0) {
                    return Err(fail(format!("the {what} must be above zero")));
                }
                Ok(Some(f64::from(size)))
            };
            let op = SolidOp::Defeature {
                max_round_radius: limit(*rounds, *round_radius, "round radius")?,
                max_chamfer_width: limit(*chamfers, *chamfer_width, "chamfer width")?,
                max_hole_diameter: limit(*holes, *hole_diameter, "hole diameter")?,
                max_slot_width: limit(*slots, *slot_width, "slot width")?,
            };
            plan.ops.push(op);
        }
        DesignFeature::Thickness {
            value,
            faces,
            inward,
            join,
            both_sides,
        } => {
            // No face opened seals the hollow: a closed shell.
            if !(*value > 0.0 && value.is_finite()) {
                return Err(fail("the thickness must be positive".into()));
            }
            plan.ops.push(SolidOp::Thickness {
                value: *value as f64,
                open_faces: face_points(faces),
                open_face_names: face_names(faces),
                inward: *inward,
                join: *join,
                both_sides: *both_sides,
            });
        }
        _ => {}
    }
    Ok(())
}
