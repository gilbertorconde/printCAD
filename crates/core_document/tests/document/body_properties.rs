//! What the tree's menus set on a body: frozen, selectable, material,
//! face colours, shading and how it lies for printing, each one undoable
//! op.

use core_document::{Document, FaceColor, FaceKey, Material, TriMesh, mesh_with_face_colors};

#[test]
fn body_properties_are_ops_that_replay() {
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    doc.set_body_frozen(body, true);
    doc.set_body_selectable(body, false);
    doc.set_body_material(
        body,
        Some(Material {
            name: "PLA".into(),
            density: 1.24,
        }),
    );
    doc.set_face_color(body, 2, 77, Some([1.0, 0.0, 0.0]));
    doc.set_face_color(body, 2, 77, Some([0.0, 1.0, 0.0]));
    let smooth = core_document::Shading::Smooth { crease_deg: 45.0 };
    doc.set_body_shading(body, smooth);
    let down = core_document::PrintRest::Face(FaceKey { name: 77, index: 2 });
    doc.set_body_print_rest(body, Some(down));
    let down = core_document::PrintRest::direction([0.0, -3.0, 4.0]).unwrap();
    doc.set_body_print_rest(body, Some(down));
    assert!(doc.body_frozen(body));
    assert!(!doc.body_selectable(body));
    let entry = doc.body(body).unwrap();
    assert_eq!(entry.material.as_ref().unwrap().density, 1.24);
    assert_eq!(entry.face_colors.len(), 1);
    assert_eq!(entry.face_colors[0].color, [0.0, 1.0, 0.0]);
    assert_eq!(entry.shading, smooth);
    assert_eq!(entry.print_rest, Some(down));

    let mut replica = Document::new("t");
    for op in doc.take_pending_ops() {
        replica.apply_remote_op(&op);
    }
    assert_eq!(
        replica.replicated_projection()["bodies"],
        doc.replicated_projection()["bodies"]
    );
}

/// How a part lies for printing is one undo step; setting it again as it
/// is records nothing.
#[test]
fn a_chosen_print_rest_undoes() {
    use core_document::PrintRest;
    use core_document::history::OpJournal;
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    let mut journal = OpJournal::new(16);
    journal.note(&mut doc);
    for rest in [
        PrintRest::AsModelled,
        PrintRest::Face(FaceKey { name: 77, index: 2 }),
        PrintRest::direction([1.0, -2.0, 3.0]).unwrap(),
    ] {
        doc.set_body_print_rest(body, Some(rest));
        journal.note(&mut doc);
        doc.set_body_print_rest(body, Some(rest));
        journal.note(&mut doc);
        assert_eq!(doc.body_print_rest(body), Some(rest));
        let loaded = crate::support::reloaded(&mut doc);
        assert_eq!(loaded.body_print_rest(body), Some(rest));
        assert_eq!(loaded.body_placement(body), doc.body_placement(body));
        assert!(journal.undo(&mut doc).is_some());
        assert_eq!(doc.body_print_rest(body), None);
        assert!(journal.redo(&mut doc).is_some());
        assert_eq!(doc.body_print_rest(body), Some(rest));
        doc.set_body_print_rest(body, None);
        journal.note(&mut doc);
    }
}

#[test]
fn print_directions_are_finite_unit_vectors_quantized_to_millionths() {
    use core_document::PrintRest;
    for down in [[0.0; 3], [f64::NAN, 0.0, 1.0], [0.0, f64::INFINITY, 0.0]] {
        assert_eq!(PrintRest::direction(down), None);
    }
    for scale in [1.0, 1e-300, 1e300] {
        let rest = PrintRest::direction([0.0, -3.0 * scale, 4.0 * scale]).unwrap();
        assert_eq!(rest, PrintRest::Direction([0, -600_000, 800_000]));
        assert_eq!(rest.down(), Some([0.0, -0.6, 0.8]));
    }
    let oblique = PrintRest::direction([899_996.51, 308_225.795, 308_225.795]).unwrap();
    assert_eq!(oblique, PrintRest::Direction([899_996, 308_226, 308_226]));
    assert_eq!(PrintRest::direction(oblique.down().unwrap()), Some(oblique));
    assert_eq!(PrintRest::Direction([0; 3]).down(), None);
    assert_eq!(PrintRest::AsModelled.down(), None);
    assert_eq!(PrintRest::Face(FaceKey { name: 77, index: 2 }).down(), None);
    let down = PrintRest::Direction([1, -1, 1]).down().unwrap();
    assert!((down.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 1e-14);
}

/// A colour written as `{name, index, color}` in a file, and a
/// `SetFaceColor` op whose face carried a colour of its own, still read.
#[test]
fn face_colours_of_the_older_shape_read() {
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    let _ = doc.take_pending_ops();
    let op: core_document::op::DocumentOp = serde_json::from_value(serde_json::json!({
        "SetFaceColor": {
            "id": body,
            "face": {"name": 77, "index": 2, "color": [0.0, 0.0, 0.0]},
            "color": [1.0, 0.0, 0.0]
        }
    }))
    .expect("an op of the older shape reads");
    doc.apply_remote_op(&op);
    let colour = doc.body(body).unwrap().face_colors[0];
    assert_eq!(colour.face, FaceKey { name: 77, index: 2 });
    assert_eq!(colour.color, [1.0, 0.0, 0.0]);

    let kept: FaceColor =
        serde_json::from_str(r#"{"name": 77, "index": 2, "color": [1.0, 0.0, 0.0]}"#).unwrap();
    assert_eq!(kept, colour);
    assert_eq!(
        serde_json::to_value(colour).unwrap(),
        serde_json::json!({"name": 77, "index": 2, "color": [1.0, 0.0, 0.0]})
    );
}

#[test]
fn a_coloured_face_takes_its_colour_to_its_edge() {
    // Two triangles, two faces, sharing an edge.
    let mesh = TriMesh {
        positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        indices: vec![0, 1, 2, 1, 3, 2],
        faces: vec![0, 1],
        ..Default::default()
    };
    let red = [1.0, 0.0, 0.0];
    let grey = [0.5; 3];
    let colored = mesh_with_face_colors(
        &mesh,
        &[FaceColor {
            face: FaceKey { name: 0, index: 1 },
            color: red,
        }],
        grey,
    );
    for (t, face) in colored.faces.iter().enumerate() {
        for k in 0..3 {
            let v = colored.indices[t * 3 + k] as usize;
            let want = if *face == 1 { red } else { grey };
            assert_eq!(colored.colors[v], want, "triangle {t}");
        }
    }
}
