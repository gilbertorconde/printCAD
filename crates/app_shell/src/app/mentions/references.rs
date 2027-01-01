//! Resolve chat references by document and object identity, never by a
//! nearby substitute. Mesh indices are read afresh from the current mesh.

use assistant::mentions::Mention;
use core_document::{BodyId, Document, FeatureId, NoteId};
use glam::Vec3;
use kernel_api::TriMesh;
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    pub body: BodyId,
    pub point: [f32; 3],
    pub face: Option<u32>,
    pub edge: Option<u32>,
}

/// Every target of a geometry mention, or none if any target is lost or
/// ambiguous. Blocks without document identity remain readable chat
/// history, but cannot safely identify geometry in the current document.
pub(crate) fn resolve(doc: &Document, m: &Mention) -> Option<Vec<Target>> {
    let fields: Value = serde_json::from_str(
        m.block
            .strip_prefix("<printcad:mention>")?
            .strip_suffix("</printcad:mention>")?,
    )
    .ok()?;
    if uuid(&fields["document"])? != doc.id()
        || fields["token"].as_str()? != m.token
        || fields["kind"].as_str()? != m.kind
    {
        return None;
    }
    match m.kind.as_str() {
        "note" => Some(vec![note_target(doc, &fields)?]),
        "selection" => {
            let mut targets = Vec::new();
            for key in ["faces", "edges", "bodies", "features"] {
                let Some(items) = fields.get(key) else {
                    continue;
                };
                for item in items.as_array()? {
                    let target = match key {
                        "faces" => face_target(
                            doc,
                            body_id(&item["body"])?,
                            name(&item["name"])?,
                            point(&item["local_point"])?,
                        )?,
                        "edges" => edge_target(
                            doc,
                            body_id(&item["body"])?,
                            names(&item["faces"])?,
                            point(&item["local_point"])?,
                        )?,
                        "bodies" => body_target(doc, body_id(item)?)?,
                        "features" => {
                            let id = FeatureId(uuid(&item["id"])?);
                            body_target(doc, doc.get_feature_meta(id)?.body?)?
                        }
                        _ => unreachable!(),
                    };
                    if !targets.contains(&target) {
                        targets.push(target);
                    }
                }
            }
            (!targets.is_empty()).then_some(targets)
        }
        _ => None,
    }
}

fn uuid(value: &Value) -> Option<Uuid> {
    Uuid::parse_str(value.as_str()?).ok()
}

fn body_id(value: &Value) -> Option<BodyId> {
    Some(BodyId(uuid(value.get("id").unwrap_or(value))?))
}

fn name(value: &Value) -> Option<u64> {
    value
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| value.as_u64())
}

fn names(value: &Value) -> Option<[u64; 2]> {
    let values = value.as_array()?;
    if values.len() != 2 {
        return None;
    }
    Some([name(&values[0])?, name(&values[1])?])
}

fn point(value: &Value) -> Option<[f32; 3]> {
    let values = value.as_array()?;
    if values.len() != 3 {
        return None;
    }
    let p = [
        values[0].as_f64()? as f32,
        values[1].as_f64()? as f32,
        values[2].as_f64()? as f32,
    ];
    p.iter().all(|v| v.is_finite()).then_some(p)
}

fn unique(mut items: impl Iterator<Item = u32>) -> Option<u32> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn has_name(mesh: &TriMesh, face: usize, name: u64) -> bool {
    mesh.face_names.get(face) == Some(&name)
        || mesh
            .face_other_names
            .get(face)
            .is_some_and(|other| other.contains(&name))
}

fn face_target(doc: &Document, body: BodyId, name: u64, local: [f32; 3]) -> Option<Target> {
    doc.body(body)?;
    if name == 0 {
        return None;
    }
    let mesh = &doc.derived().imported_geometry(body)?.mesh;
    let count = mesh.face_names.len().max(mesh.face_other_names.len());
    let face = unique(
        (0..count)
            .filter(|&i| has_name(mesh, i, name))
            .map(|i| i as u32),
    )?;
    let wanted = Vec3::from(doc.body_placement(body).point(local));
    let point = nearest_face_point(mesh, Some(face), wanted)?;
    Some(Target {
        body,
        point,
        face: Some(face),
        edge: None,
    })
}

fn edge_target(doc: &Document, body: BodyId, faces: [u64; 2], local: [f32; 3]) -> Option<Target> {
    doc.body(body)?;
    if faces.contains(&0) {
        return None;
    }
    let mesh = &doc.derived().imported_geometry(body)?.mesh;
    let current_name = |wanted| {
        let count = mesh.face_names.len().max(mesh.face_other_names.len());
        let mut found = (0..count).filter(|&i| has_name(mesh, i, wanted));
        let Some(face) = found.next() else {
            return Some(wanted);
        };
        if found.next().is_some() {
            return None;
        }
        mesh.face_names.get(face).copied().filter(|name| *name != 0)
    };
    let mut faces = [current_name(faces[0])?, current_name(faces[1])?];
    faces.sort_unstable();
    let edge = unique(mesh.edge_faces.iter().enumerate().filter_map(|(i, pair)| {
        let mut pair = *pair;
        pair.sort_unstable();
        (pair == faces).then_some(i as u32)
    }))?;
    let wanted = Vec3::from(doc.body_placement(body).point(local));
    let point = mesh
        .edges
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, ends)| {
            if mesh.edge_ids.get(i) != Some(&edge) {
                return None;
            }
            let a = Vec3::from(*mesh.positions.get(ends[0] as usize)?);
            let b = Vec3::from(*mesh.positions.get(ends[1] as usize)?);
            Some(core_document::mesh_query::nearest_on_segment(wanted, a, b))
        })
        .filter(|p| p.is_finite())
        .min_by(|a, b| {
            a.distance_squared(wanted)
                .total_cmp(&b.distance_squared(wanted))
        })?
        .to_array();
    Some(Target {
        body,
        point,
        face: None,
        edge: Some(edge),
    })
}

fn nearest_face_point(mesh: &TriMesh, face: Option<u32>, wanted: Vec3) -> Option<[f32; 3]> {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, corners)| {
            if face.is_some_and(|face| mesh.faces.get(i) != Some(&face)) {
                return None;
            }
            let a = Vec3::from(*mesh.positions.get(corners[0] as usize)?);
            let b = Vec3::from(*mesh.positions.get(corners[1] as usize)?);
            let c = Vec3::from(*mesh.positions.get(corners[2] as usize)?);
            Some(core_document::mesh_query::closest_on_triangle(
                wanted, a, b, c,
            ))
        })
        .filter(|p| p.is_finite())
        .min_by(|a, b| {
            a.distance_squared(wanted)
                .total_cmp(&b.distance_squared(wanted))
        })
        .map(|p| p.to_array())
}

fn body_target(doc: &Document, body: BodyId) -> Option<Target> {
    doc.body(body)?;
    let geometry = doc.derived().imported_geometry(body)?;
    let (min, max) = geometry.bounds()?;
    let middle = (Vec3::from(min) + Vec3::from(max)) * 0.5;
    let point = nearest_face_point(&geometry.mesh, None, middle).or_else(|| {
        geometry
            .mesh
            .positions
            .iter()
            .copied()
            .find(|p| p.iter().all(|v| v.is_finite()))
    })?;
    Some(Target {
        body,
        point,
        face: None,
        edge: None,
    })
}

fn note_target(doc: &Document, fields: &Value) -> Option<Target> {
    let id = NoteId(uuid(&fields["note_id"])?);
    let (body, note) = doc.note(id)?;
    if body_id(&fields["body"])? != body || uuid(&fields["id"])? != id.0 {
        return None;
    }
    if let Some(anchor) = note.sketch {
        let node = doc.get_feature_meta(anchor.feature)?;
        if node.body != Some(body) {
            return None;
        }
        let (placed, _) = doc.derived().sketch_note_spot(id)?;
        if placed.lost {
            return None;
        }
    } else if let Some(edge) = note.edge {
        return edge_target(doc, body, edge.faces, note.at);
    } else if let Some(face) = note.face {
        return face_target(doc, body, face.name, note.at);
    }
    doc.body(body)?;
    let placed = doc.note_placed(body, note);
    (!placed.lost && placed.at.iter().all(|v| v.is_finite())).then_some(Target {
        body,
        point: placed.at,
        face: None,
        edge: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use assistant::mentions::mention;
    use core_document::{BodyPlacement, EdgeKey, FaceKey, Note};
    use serde_json::{Map, json};

    fn mesh() -> TriMesh {
        TriMesh {
            positions: vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
            indices: vec![0, 1, 2],
            faces: vec![0],
            face_names: vec![10],
            edges: vec![0, 1],
            edge_ids: vec![0],
            edge_faces: vec![[10, 20]],
            ..Default::default()
        }
    }

    fn set_mesh(doc: &mut Document, body: BodyId, mesh: TriMesh) {
        doc.derived_mut()
            .set_imported_geometry(body, crate::test_support::geometry(mesh));
    }

    fn selection(doc: &Document, body: BodyId, fields: Value) -> Mention {
        let mut fields = fields.as_object().unwrap().clone();
        fields.insert("document".into(), json!(doc.id()));
        if let Some(faces) = fields.get_mut("faces").and_then(Value::as_array_mut) {
            for face in faces {
                face["body"] = json!({"id": body.0});
                face["local_point"] = json!([0.5, 0.5, 0.0]);
            }
        }
        if let Some(edges) = fields.get_mut("edges").and_then(Value::as_array_mut) {
            for edge in edges {
                edge["body"] = json!({"id": body.0});
                edge["local_point"] = json!([0.5, 0.0, 0.0]);
            }
        }
        mention("@selection", "selection", fields)
    }

    #[test]
    fn named_faces_and_edges_follow_rebuild_and_placement_not_mesh_indices() {
        let mut doc = Document::new("Part");
        let body = doc.create_body(None);
        set_mesh(&mut doc, body, mesh());
        let face = selection(&doc, body, json!({"faces": [{"name": "10"}]}));
        let edge = selection(&doc, body, json!({"edges": [{"faces": ["10", "20"]}]}));
        assert_eq!(resolve(&doc, &face).unwrap()[0].face, Some(0));
        assert_eq!(resolve(&doc, &edge).unwrap()[0].edge, Some(0));
        let mut rebuilt = mesh();
        rebuilt.faces = vec![1];
        rebuilt.face_names = vec![30, 40];
        rebuilt.face_other_names = vec![vec![], vec![10]];
        rebuilt.edge_ids = vec![1];
        rebuilt.edge_faces = vec![[30, 40], [20, 40]];
        for p in &mut rebuilt.positions {
            p[2] = 3.0;
        }
        set_mesh(&mut doc, body, rebuilt);
        doc.set_body_placement(
            body,
            BodyPlacement {
                translation: [5.0, 0.0, 7.0],
                ..BodyPlacement::IDENTITY
            },
        );
        let f = &resolve(&doc, &face).unwrap()[0];
        assert_eq!((f.face, f.edge), (Some(1), None));
        assert_eq!(f.point, [5.5, 0.5, 10.0]);
        let e = &resolve(&doc, &edge).unwrap()[0];
        assert_eq!((e.face, e.edge), (None, Some(1)));
        assert_eq!(e.point, [5.5, 0.0, 10.0]);
    }

    #[test]
    fn lost_or_ambiguous_names_and_missing_document_identity_never_guess() {
        let mut doc = Document::new("Part");
        let body = doc.create_body(None);
        set_mesh(&mut doc, body, mesh());
        let face = selection(&doc, body, json!({"faces": [{"name": "10"}]}));
        let edge = selection(&doc, body, json!({"edges": [{"faces": ["10", "20"]}]}));
        let mut ambiguous = mesh();
        ambiguous.face_names.push(10);
        ambiguous.edge_faces.push([20, 10]);
        ambiguous.faces.push(1);
        ambiguous.indices.extend([0, 1, 2]);
        ambiguous.edges.extend([0, 2]);
        ambiguous.edge_ids.push(1);
        set_mesh(&mut doc, body, ambiguous);
        assert!(resolve(&doc, &face).is_none());
        assert!(resolve(&doc, &edge).is_none());
        let mut replaced = mesh();
        replaced.face_names = vec![99];
        replaced.edge_faces = vec![[99, 98]];
        set_mesh(&mut doc, body, replaced);
        assert!(
            resolve(&doc, &face).is_none(),
            "same triangles, different face"
        );
        assert!(
            resolve(&doc, &edge).is_none(),
            "same segment, different edge"
        );
        set_mesh(&mut doc, body, mesh());
        let legacy = mention(
            "@selection",
            "selection",
            json!({
                "faces": [{"body": {"id": body.0}, "name": "10", "local_point": [0.5, 0.5, 0.0]}],
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        assert!(resolve(&doc, &legacy).is_none());
        let wrong_document = mention(
            "@selection",
            "selection",
            json!({
                "document": Uuid::new_v4(),
                "faces": [{"body": {"id": body.0}, "name": "10", "local_point": [0.5, 0.5, 0.0]}],
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        assert!(resolve(&doc, &wrong_document).is_none());
        let unnamed = selection(&doc, body, json!({"faces": [{"name": "0"}]}));
        assert!(resolve(&doc, &unnamed).is_none());
        for pair in [json!([]), json!(["10"]), json!(["10", "0"])] {
            let malformed = selection(&doc, body, json!({"edges": [{"faces": pair}]}));
            assert!(resolve(&doc, &malformed).is_none());
        }
        for fields in [
            json!({"faces": [{"name": "10"}, {"name": "99"}]}),
            json!({"edges": [{"faces": ["10", "20"]}, {"faces": ["98", "99"]}]}),
        ] {
            let partly_lost = selection(&doc, body, fields);
            assert!(
                resolve(&doc, &partly_lost).is_none(),
                "never a partial substitute"
            );
        }
    }

    #[test]
    fn note_ids_follow_current_anchors_and_report_real_loss() {
        let mut doc = Document::new("Part");
        let body = doc.create_body(None);
        set_mesh(&mut doc, body, mesh());
        let mut mentions = Vec::new();
        for (face, edge) in [
            (Some(FaceKey { name: 10, index: 0 }), None),
            (
                None,
                Some(EdgeKey {
                    faces: [10, 20],
                    index: 0,
                }),
            ),
            (None, None),
        ] {
            let note = Note {
                face,
                edge,
                ..Note::pinned("Here".into(), [0.5, 0.0, 0.0], [0.5, 0.0, 1.0], None)
            };
            let id = doc.add_note(body, note).unwrap();
            let mut fields = Map::new();
            super::super::note_fields(&doc, id, &mut fields).unwrap();
            fields.insert("document".into(), json!(doc.id()));
            let m = mention(&format!("@#{}", mentions.len() + 1), "note", fields);
            assert!(resolve(&doc, &m).is_some());
            mentions.push((id, m));
        }
        doc.set_body_placement(
            body,
            BodyPlacement {
                translation: [0.0, 0.0, 4.0],
                ..BodyPlacement::IDENTITY
            },
        );
        let target = &resolve(&doc, &mentions[2].1).unwrap()[0];
        assert_eq!(target.point, [0.5, 0.0, 4.0]);
        assert_eq!((target.face, target.edge), (None, None));
        let mut moved = doc.note(mentions[2].0).unwrap().1.clone();
        moved.at = [1.0, 0.0, 0.0];
        assert!(doc.set_note(moved));
        assert_eq!(
            resolve(&doc, &mentions[2].1).unwrap()[0].point,
            [1.0, 0.0, 4.0]
        );
        let mut replaced = mesh();
        replaced.face_names = vec![99];
        replaced.edge_faces = vec![[99, 98]];
        set_mesh(&mut doc, body, replaced);
        assert!(resolve(&doc, &mentions[0].1).is_none());
        assert!(resolve(&doc, &mentions[1].1).is_none());
        assert!(resolve(&doc, &mentions[2].1).is_some());
        assert!(doc.remove_note(mentions[2].0));
        assert!(resolve(&doc, &mentions[2].1).is_none());
    }
}
