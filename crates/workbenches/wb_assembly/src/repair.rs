//! Reconnect one joint end without recreating the joint or its drives.

use core_document::patch::{DataPatch, PathStep};
use core_document::repair::{Candidate, Pick, Target};
use core_document::{BodyId, Document, FeatureId, TriMesh, WorkbenchRuntimeContext};
use glam::Vec3;
use serde_json::json;

use crate::{
    Anchor, COUPLING_KIND, JOINT_KIND, JointFeature, JointKind, JointTool, SolveError, WORLD,
};

fn ends(joint: &JointFeature) -> impl Iterator<Item = (&'static str, &'static str, usize, Anchor)> {
    let second = joint.second.filter(|_| joint.kind == JointKind::Width);
    [
        ("moving", "Moving end", 0, joint.moving),
        ("fixed", "Fixed end", 1, joint.fixed),
    ]
    .into_iter()
    .chain(second.into_iter().flat_map(|[tab, wall]| {
        [
            ("second_moving", "Other tab face", 0, tab),
            ("second_fixed", "Other slot wall", 1, wall),
        ]
    }))
}

fn point(anchor: Anchor) -> [f32; 3] {
    match anchor {
        Anchor::Plane { point, .. } | Anchor::Axis { point, .. } | Anchor::Point { point } => point,
    }
}

fn owner(document: &Document, id: FeatureId) -> Option<(&core_document::FeatureNode, BodyId)> {
    let node = document.get_feature_meta(id)?;
    (node.workbench_id.as_str() == JOINT_KIND && !node.suppressed).then_some((node, node.body?))
}

pub(crate) fn targets(document: &Document, id: FeatureId) -> Vec<Target> {
    let Some((node, moving)) = owner(document, id) else {
        return Vec::new();
    };
    node.read_with::<JointFeature, _>(|joint| {
        if joint.kind == JointKind::Ground {
            return Vec::new();
        }
        ends(joint)
            .filter_map(|(key, label, end, anchor)| {
                let body = document.body([moving, joint.other_body][end])?;
                Some(Target {
                    key: key.into(),
                    label: format!("{label} · {}", body.name),
                    previous: Some(body.placement.point(point(anchor))),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Limit the chain walk to the chosen edge. At a shared vertex the nearest
/// segment of the full outline need not belong to the edge that was picked.
fn path(mesh: &TriMesh, index: u32, at: [f32; 3]) -> Result<Vec<[f32; 3]>, String> {
    let mut edge = TriMesh::default();
    for (&id, pair) in mesh.edge_ids.iter().zip(mesh.edges.as_chunks::<2>().0) {
        if id == index {
            for &vertex in pair {
                edge.edges.push(edge.positions.len() as u32);
                edge.positions.push(
                    *mesh
                        .positions
                        .get(vertex as usize)
                        .ok_or("Missing path vertex")?,
                );
            }
            edge.edge_ids.push(id);
        }
    }
    crate::shapes::edge_polyline(&edge, at)
        .filter(|line| line.len() == edge.edge_ids.len() + 1)
        .ok_or_else(|| "The selected edge is not a continuous path".into())
}

fn cam(mesh: &TriMesh, index: u32) -> Result<Vec<[f32; 3]>, String> {
    let mut shape = Vec::new();
    for (&face, triangle) in mesh.faces.iter().zip(mesh.indices.as_chunks::<3>().0) {
        if face == index {
            for &vertex in triangle {
                shape.push(
                    *mesh
                        .positions
                        .get(vertex as usize)
                        .ok_or("Missing cam vertex")?,
                );
            }
        }
    }
    if shape.is_empty() {
        return Err("The selected face has no cam surface".into());
    }
    Ok(shape)
}

/// A repair preserves the role of the end, even on a joint that can be
/// made several ways (a distance to a plane is not a distance to an axis).
fn replacement(
    doc: &Document,
    body: BodyId,
    old: Anchor,
    pick: Pick,
    tool: JointTool,
    end: usize,
    patch: &mut DataPatch,
) -> Result<(Anchor, kernel_api::TopoName, Option<f32>), String> {
    let part = doc.body(body).ok_or("The joint body was removed")?;
    let local = part.placement.inverse();
    let wrong_body = || format!("Pick geometry on {}", part.name);
    let mesh = || {
        doc.derived()
            .local_geometry(body)
            .map(|(mesh, _)| mesh)
            .ok_or("Missing body geometry")
    };
    match pick {
        Pick::Face {
            body: picked,
            index,
            face,
        } => {
            if picked != body {
                return Err(wrong_body());
            }
            let mesh = mesh()?;
            let name = mesh
                .face_names
                .get(index as usize)
                .copied()
                .unwrap_or_default();
            if !mesh.faces.contains(&index) || name != face.name {
                return Err("That face has changed. Pick it again.".into());
            }
            if name != 0
                && mesh
                    .face_names
                    .iter()
                    .filter(|&&n| n == name)
                    .nth(1)
                    .is_some()
            {
                return Err(
                    "Several faces share that name; this joint cannot track just one".into(),
                );
            }
            let face = face.moved(&local);
            let radius = Anchor::radius_of(&face);
            let anchor = match (tool, end, old) {
                (JointTool::Path, 1, _) => return Err("Pick the edge to follow".into()),
                (JointTool::Cam, 1, _) => {
                    patch.set(vec![PathStep::key("shape")], json!(cam(&mesh, index)?));
                    Anchor::Point { point: face.point }
                }
                (JointTool::Cam, 0, _) if radius.is_some() => {
                    let (p, axis) = face
                        .surface
                        .and_then(|s| s.axis())
                        .ok_or("Missing roller axis")?;
                    let d = Vec3::from(axis)
                        .try_normalize()
                        .ok_or("Invalid roller axis")?;
                    let p = Vec3::from(p);
                    Anchor::Point {
                        point: (p + d * (Vec3::from(face.point) - p).dot(d)).to_array(),
                    }
                }
                (_, _, Anchor::Plane { .. }) => {
                    Anchor::plane_of(&face).ok_or("Pick a flat face")?
                }
                (_, _, Anchor::Axis { .. }) => {
                    Anchor::axis_of(&face).ok_or("Pick a round face or an edge")?
                }
                (_, _, Anchor::Point { .. }) => Anchor::point_of(&face),
            };
            Ok((anchor, name, radius))
        }
        Pick::Edge {
            body: picked,
            index,
            edge,
        } => {
            if picked != body || edge.body != body.0 {
                return Err(wrong_body());
            }
            let mesh = mesh()?;
            if !mesh.edge_ids.contains(&index) {
                return Err("That edge is no longer available".into());
            }
            let edge = edge.moved(&local);
            let anchor = match (tool, end, old) {
                (JointTool::Cam, 1, _) => return Err("Pick the cam face".into()),
                (JointTool::Path, 1, _) => {
                    patch.set(
                        vec![PathStep::key("shape")],
                        json!(path(&mesh, index, edge.point)?),
                    );
                    Anchor::Point { point: edge.point }
                }
                (_, _, Anchor::Plane { .. }) => return Err("Pick a flat face".into()),
                (_, _, Anchor::Axis { .. }) => {
                    if mesh
                        .edge_curve(index)
                        .is_some_and(|c| matches!(c.kind, kernel_api::EdgeKind::Other))
                    {
                        return Err("Pick a straight or circular edge for an axis".into());
                    }
                    Anchor::axis_of_edge(&edge)
                }
                (_, _, Anchor::Point { .. }) => Anchor::point_of_edge(&edge),
            };
            Ok((anchor, 0, edge.circle.map(|c| c.radius)))
        }
        Pick::Feature(id) => {
            let node = doc.get_feature_meta(id).ok_or("The datum was removed")?;
            if node.body != Some(body) || node.suppressed {
                return Err(wrong_body());
            }
            let datum = doc
                .feature_as::<core_document::DatumFeature>(id)
                .ok_or("Pick a datum plane or line")?;
            let frame = datum.frame();
            let anchor = match (old, datum.shape) {
                (Anchor::Plane { .. }, core_document::DatumShape::Plane { .. }) => Anchor::Plane {
                    point: frame.origin,
                    normal: frame.normal,
                },
                (Anchor::Axis { .. }, core_document::DatumShape::Line { .. }) => Anchor::Axis {
                    point: frame.origin,
                    direction: frame.x_axis,
                },
                _ => return Err("The datum does not match this joint end".into()),
            };
            Ok((anchor, 0, None))
        }
    }
}

/// The solver reads evaluated values. Writing raw data alone can leave the
/// old end in that cache; keep the other joints' and couplings' values and
/// overlay just the proposed edit on the target's evaluated payload.
fn solve_and_record(doc: &mut Document, id: FeatureId, patch: DataPatch) -> Result<usize, String> {
    let mut values = core_document::evaluate::Evaluation::default();
    for (&feature, node) in doc.feature_tree().all_nodes() {
        if !matches!(node.workbench_id.as_str(), JOINT_KIND | COUPLING_KIND) || node.suppressed {
            continue;
        }
        let current = doc.feature_values(feature).ok_or("Missing joint data")?;
        if feature == id {
            let mut proposed = current.clone();
            patch.apply(&mut proposed).map_err(|e| e.to_string())?;
            if &proposed == current && current == node.data.as_ref() {
                return Err("That joint end is unchanged".into());
            }
            values.data.insert(feature, proposed);
        } else if !std::ptr::eq(current, node.data.as_ref()) {
            values.data.insert(feature, current.clone());
        }
    }
    let mut trial = doc.clone();
    trial.apply_evaluation(values);
    let moves = crate::solve(&trial).map_err(|SolveError::Conflict { joints, .. }| {
        format!("These joints cannot hold together: {}", joints.join(", "))
    })?;
    let counts = crate::counted_couplings(&trial, &moves);
    doc.patch_feature_data(id, patch)
        .map_err(|e| e.to_string())?;
    doc.clear_feature_dirty(id);
    for (id, coupling) in counts {
        crate::coupling::set_turn_counts(doc, &[(id, coupling.turns)]);
    }
    for &(body, placement) in &moves {
        doc.set_body_placement(body, placement);
    }
    Ok(moves.len())
}

pub(crate) fn reconnect(
    ctx: &mut WorkbenchRuntimeContext,
    id: FeatureId,
    key: &str,
    pick: Pick,
) -> Result<Candidate, String> {
    let doc = &mut *ctx.document;
    let (node, moving) = owner(doc, id).ok_or("Select an active joint")?;
    let joint = doc
        .feature_as::<JointFeature>(id)
        .ok_or("Cannot read this joint")?;
    let tool = JointTool::of_kind(&joint.kind).ok_or("A ground has no joint ends")?;
    if moving == joint.other_body
        || doc.body(moving).is_none()
        || (joint.other_body != WORLD && doc.body(joint.other_body).is_none())
    {
        return Err("The joint needs two distinct bodies or a body and the origin".into());
    }
    if crate::components::together(doc, moving, joint.other_body) {
        return Err("This joint is inactive inside a rigid component".into());
    }
    if let Some(error) = doc.formula_error(id) {
        return Err(error);
    }
    let (_, label, end, old) = ends(&joint)
        .find(|e| e.0 == key)
        .ok_or("Unknown joint end")?;
    let body = [moving, joint.other_body][end];
    let mut patch = DataPatch::new();
    let (anchor, name, radius) = replacement(doc, body, old, pick, tool, end, &mut patch)?;
    let (p, d) = anchor.parts();
    if !p.is_finite() || (!matches!(anchor, Anchor::Point { .. }) && d == glam::DVec3::ZERO) {
        return Err("The selected geometry has no usable point or direction".into());
    }
    let mut main = [joint.moving, joint.fixed];
    let mut second = joint.second;
    if key.starts_with("second_") {
        second.as_mut().ok_or("Missing width faces")?[end] = anchor;
        patch.set(vec![PathStep::key("second")], json!(second));
    } else {
        main[end] = anchor;
        patch.set(vec![PathStep::key(key)], json!(anchor));
        if joint.names[end] != name {
            let mut names = joint.names;
            names[end] = name;
            patch.set(vec![PathStep::key("names")], json!(names));
        }
    }
    if !tool.fits(&main[0], &main[1]) {
        return Err(tool.refusal().into());
    }
    match joint.kind {
        JointKind::Width => {
            let other = second.ok_or("Missing width faces")?[end];
            let (a, n) = main[end].parts();
            let (b, m) = other.parts();
            if n.dot(m).abs() < 0.999 || (a - b).dot(n).abs() <= crate::HOLDS_MM {
                return Err("Pick distinct parallel faces for a width".into());
            }
        }
        JointKind::Tangent { .. } if matches!(anchor, Anchor::Axis { .. }) => {
            let radius = radius
                .filter(|r| r.is_finite() && *r > 0.0)
                .ok_or("Pick a cylinder or a circular edge for tangency")?;
            if !node.formulas.contains_key("radius") {
                patch.set(
                    ["kind", "Tangent", "radius"].map(PathStep::key).into(),
                    json!(radius),
                );
            }
        }
        JointKind::Cam { .. } if end == 0 => {
            if joint.shape.len() < 3 {
                return Err("Pick the cam face first".into());
            }
            let radius = radius.unwrap_or_default();
            if !radius.is_finite() || radius < 0.0 {
                return Err("Invalid roller radius".into());
            }
            if !node.formulas.contains_key("radius") {
                patch.set(
                    ["kind", "Cam", "radius"].map(PathStep::key).into(),
                    json!(radius),
                );
            }
        }
        JointKind::Slider { turn, .. } => {
            // A slider holds a relative rotation, not an angular residual.
            // Carry its twist to the new line by the shorter rotation.
            let held = crate::joint::quat(turn);
            let from = held * main[0].parts().1;
            let to = main[1].parts().1;
            let onto = if from.dot(to) < 0.0 { -to } else { to };
            let turn = (glam::DQuat::from_rotation_arc(from, onto) * held).normalize();
            patch.set(
                ["kind", "Slider", "turn"].map(PathStep::key).into(),
                json!(turn.to_array()),
            );
        }
        JointKind::Path if end == 0 && joint.shape.len() < 2 => {
            return Err("Pick the path edge first".into());
        }
        _ => {}
    }
    let at = doc.body_placement(body).point(point(anchor));
    let moved = solve_and_record(doc, id, patch)?;
    Ok(Candidate {
        reason: format!("{} · {label} · {}", tool.label(), crate::moved_words(moved)),
        point: Some(at),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, imported, joint};
    use crate::tests::{face_up, scene};
    use core_document::BodyPlacement;

    #[test]
    fn a_named_face_on_a_placed_body_keeps_the_other_end_and_solves_the_offset() {
        let (mut doc, base, part) = scene();
        let local = face_up(0.0);
        let mesh = TriMesh {
            positions: vec![[0., 0., 0.], [10., 0., 0.], [0., 10., 0.]],
            indices: vec![0, 1, 2],
            faces: vec![0],
            face_names: vec![83],
            face_surfaces: vec![local.surface.unwrap()],
            ..Default::default()
        };
        doc.derived_mut()
            .set_imported_geometry(base, imported(mesh, None));
        let placement = BodyPlacement::new(
            glam::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            Vec3::new(10., 20., 30.),
        );
        doc.set_body_placement(base, placement);
        let plane = Anchor::plane_of(&local).unwrap();
        let mut mate = joint(
            JointKind::Mate {
                flip: true,
                offset: 3.,
            },
            plane,
            base,
            Anchor::plane_of(&face_up(9.)).unwrap(),
        );
        mate.names = [41, 72];
        mate.ends = [1., 0.];
        let id = doc
            .add_feature_in_body(mate, "Mate".into(), Some(part))
            .unwrap();
        let face = core_document::FaceRef {
            name: 83,
            ..face_up(0.0)
        }
        .moved(&placement);
        let pick = Pick::Face {
            body: base,
            index: 0,
            face,
        };
        let previous = targets(&doc, id)
            .into_iter()
            .find(|t| t.key == "moving")
            .unwrap();
        assert_eq!(previous.previous, Some([32., 2., 40.]));
        reconnect(&mut context(&mut doc), id, "fixed", pick).unwrap();
        let result = doc.feature_as::<JointFeature>(id).unwrap();
        assert_eq!(result.names, [41, 83]);
        assert_eq!(result.moving, plane);
        let held = doc.body_placement(part).point([2., 2., 1.]);
        // The held point is 3 mm out along the base's rotated normal (-Y).
        assert!((held[1] - 17.).abs() < crate::HOLDS_MM as f32);
    }

    #[test]
    fn a_conflict_records_neither_the_repair_nor_an_unrelated_move() {
        let (mut doc, base, part) = scene();
        let make = |height| {
            joint(
                JointKind::Mate {
                    flip: true,
                    offset: height,
                },
                Anchor::plane_of(&face_up(0.)).unwrap(),
                base,
                Anchor::plane_of(&face_up(0.)).unwrap(),
            )
        };
        let id = doc
            .add_feature_in_body(make(0.), "First".into(), Some(part))
            .unwrap();
        doc.add_feature_in_body(make(0.), "Second".into(), Some(part))
            .unwrap();
        let other = doc.create_body(Some("Other".into()));
        doc.add_feature_in_body(make(10.), "Independent".into(), Some(other))
            .unwrap();
        let datum = doc
            .add_feature_in_body(
                core_document::DatumFeature {
                    shape: core_document::DatumShape::Plane { size: 10.0 },
                    attachment: core_document::datum::DatumAttachment::BasePlane(
                        core_document::BasePlane::XY,
                    ),
                    offset: core_document::datum::AttachmentOffset {
                        translation: [0., 0., 5.],
                        ..Default::default()
                    },
                },
                "Plane".into(),
                Some(base),
            )
            .unwrap();
        let before = doc.mutation_seq();
        let why = reconnect(&mut context(&mut doc), id, "fixed", Pick::Feature(datum)).unwrap_err();
        assert!(why.contains("First") || why.contains("Second"), "{why}");
        assert_eq!(doc.mutation_seq(), before);
        assert_eq!(doc.body_placement(other), BodyPlacement::IDENTITY);
    }
}
