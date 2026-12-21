use super::*;
use crate::sketch::ConstraintKind;
use core_document::Document;
use core_document::testing::call_checked;

fn call(doc: &mut Document, id: &str, args: Value) -> CommandResult {
    call_checked(&mut crate::SketchWorkbench::default(), doc, id, args)
}

/// A call that must succeed: its answer.
/// Whether the call is refused.
fn refused(doc: &mut Document, id: &str, args: Value) -> bool {
    call(doc, id, args).is_err()
}

fn ok(doc: &mut Document, id: &str, args: Value) -> Value {
    call(doc, id, args).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn feature_id(id: &Value) -> FeatureId {
    FeatureId(Uuid::parse_str(id.as_str().unwrap()).unwrap())
}

/// The stored sketch feature a command answered with the id of.
fn feature_of(doc: &Document, id: &Value) -> SketchFeature {
    SketchFeature::from_json(doc.get_feature_data(feature_id(id)).unwrap()).unwrap()
}

fn sketch_of(doc: &Document, id: &Value) -> Sketch {
    feature_of(doc, id).sketch
}

fn svg_fixture(bytes: &[u8]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("printcad-svg-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("badge.svg");
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn importing_svg_makes_a_named_sketch_and_reports_its_geometry() {
    let path = svg_fixture(
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="30mm" viewBox="0 0 40 30">
          <rect width="20" height="10"/>
          <circle cx="30" cy="5" r="2"/>
          <ellipse cx="30" cy="15" rx="3" ry="2"/>
          <path d="M0 20 C0 25 10 25 10 20 M20 20 A5 5 0 0 1 30 20"/>
          <line x1="0" y1="30" x2="10" y2="30" visibility="hidden"/>
        </svg>"#,
    );
    let mut doc = Document::new("t");
    let answer = ok(&mut doc, "sketch.import_svg", json!({"path": path}));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    let id = feature_id(&answer["sketch"]);
    assert_eq!(doc.get_feature_meta(id).unwrap().name, "badge");
    assert_eq!(doc.bodies().len(), 1);
    assert_eq!(
        doc.get_feature_meta(id).unwrap().body,
        Some(doc.bodies()[0].id)
    );
    assert_eq!(doc.feature_tree().all_nodes().count(), 1);
    let sketch = sketch_of(&doc, &answer["sketch"]);
    let mut counts = [0; 5];
    for element in &sketch.geometry {
        let kind = match element {
            GeometryElement::Line(_) => 0,
            GeometryElement::Arc(_) => 1,
            GeometryElement::Circle(_) => 2,
            GeometryElement::Ellipse(_) => 3,
            GeometryElement::BSpline(_) => 4,
            GeometryElement::Point(_) => continue,
            other => panic!("unexpected imported geometry: {other:?}"),
        };
        counts[kind] += 1;
    }
    assert_eq!(counts, [5, 1, 1, 1, 1]);
    for (field, count) in ["lines", "arcs", "circles", "ellipses", "splines"]
        .into_iter()
        .zip(counts)
    {
        assert_eq!(answer[field], json!(count), "{field}");
    }
    assert_eq!(sketch.construction.len(), 1);
    assert_eq!(answer["construction"], 1);
    assert_eq!(answer["scale"], 1.0);
    // Exact curve bounds are reported within 1e-9 mm.
    for (axis, expected) in [("width", 33.0), ("height", 30.0)] {
        let actual = answer["size"][axis].as_f64().unwrap();
        assert!((actual - expected).abs() < 1e-9, "{axis}: {actual}");
    }
    assert_eq!(
        answer["skipped"],
        json!({"text": 0, "images": 0, "other": 0, "uses": 0, "degenerate": 0})
    );
}

#[test]
fn importing_svg_into_a_sketch_reuses_its_existing_endpoint() {
    let path = svg_fixture(
        br#"<svg width="10mm" height="10mm" viewBox="0 0 10 10"><line x1="5" y1="0" x2="5" y2="-5"/></svg>"#,
    );
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 0, "y1": 0, "x2": 5, "y2": 0}),
    );
    let before = sketch_of(&doc, &s);
    let existing = before
        .geometry
        .iter()
        .find_map(|g| match g {
            GeometryElement::Line(line) => Some(line.clone()),
            _ => None,
        })
        .unwrap();
    let answer = ok(
        &mut doc,
        "sketch.import_svg",
        json!({"path": path, "sketch": s}),
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert_eq!(answer["sketch"], s);
    assert_eq!(answer["lines"], 1);
    let sketch = sketch_of(&doc, &s);
    let imported = sketch
        .geometry
        .iter()
        .find_map(|g| match g {
            GeometryElement::Line(line) if line.id != existing.id => Some(line),
            _ => None,
        })
        .unwrap();
    assert_eq!(imported.start, existing.end);
    assert_eq!(sketch.point_position(imported.start), Some(vec(5.0, 0.0)));
    assert_eq!(sketch.point_position(imported.end), Some(vec(5.0, 5.0)));
    assert_eq!(
        sketch
            .geometry
            .iter()
            .filter(|g| matches!(g, GeometryElement::Point(_)))
            .count(),
        3
    );
    assert_eq!(doc.feature_tree().all_nodes().count(), 1);
    assert_eq!(doc.bodies().len(), 1);
}

#[test]
fn importing_svg_targets_the_edited_sketch_unless_placement_is_given() {
    let path = svg_fixture(br#"<svg><line x2="10"/></svg>"#);
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let mut registered = WorkbenchContext::default();
    register(&mut registered);
    let spec = registered
        .commands()
        .iter()
        .find(|c| c.id == "sketch.import_svg")
        .unwrap();
    let mut bench = SketchWorkbench::default();
    for (placing, expected_features) in [(false, 1), (true, 2)] {
        let mut args = object(json!({"path": path}));
        if placing {
            args.insert("plane".into(), json!("XZ"));
        }
        spec.check(&args).unwrap();
        let answer = {
            let mut ctx = core_document::testing::ctx(&mut doc);
            ctx.active_document_object = Some(feature_id(&s));
            run_on(&mut bench, "sketch.import_svg", &args, &mut ctx).unwrap()
        };
        if placing {
            assert_ne!(answer["sketch"], s);
        } else {
            assert_eq!(answer["sketch"], s);
        }
        assert_eq!(answer["lines"], 1);
        assert_eq!(doc.feature_tree().all_nodes().count(), expected_features);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert_eq!(
        sketch_of(&doc, &s)
            .geometry
            .iter()
            .filter(|g| matches!(g, GeometryElement::Line(_)))
            .count(),
        1
    );
}

#[test]
fn refused_svg_imports_leave_the_document_unchanged() {
    let svg = br#"<svg><line x2="10"/></svg>"#.as_slice();
    let cases = [
        (svg, json!({"scale": 0}), "must be more than zero"),
        (svg, json!({"width": -1}), "must be more than zero"),
        (svg, json!({"attachment": {"unknown": 1}}), "attachment"),
        (
            svg,
            json!({"scale": 1, "width": 10}),
            "give scale or width, not both",
        ),
        (
            svg,
            json!({"sketch": Uuid::new_v4(), "plane": "XY"}),
            "a new sketch's placement cannot go with an existing sketch",
        ),
        (b"hello".as_slice(), json!({}), "the file is not an SVG"),
        (b"<html/>".as_slice(), json!({}), "its root is html"),
        ([0x1f, 0x8b, 0x08, 0].as_slice(), json!({}), ".svgz"),
        (
            b"<svg><text>A</text><text>B</text><text>C</text></svg>".as_slice(),
            json!({}),
            "3 text elements",
        ),
    ];
    for (bytes, mut args, expected) in cases {
        let path = svg_fixture(bytes);
        args["path"] = json!(path);
        let mut doc = Document::new("t");
        let before = serde_json::to_value(&doc).unwrap();
        let seq = doc.mutation_seq();
        let error = call(&mut doc, "sketch.import_svg", args)
            .unwrap_err()
            .to_string();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        assert!(error.contains(expected), "expected {expected:?}: {error}");
        assert_eq!(doc.mutation_seq(), seq, "{error}");
        assert_eq!(serde_json::to_value(&doc).unwrap(), before, "{error}");
        assert!(doc.bodies().is_empty(), "{error}");
        assert_eq!(doc.feature_tree().all_nodes().count(), 0, "{error}");
    }
}

#[test]
fn an_exported_svg_returns_to_the_same_corners_and_construction() {
    let path = svg_fixture(b"");
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    ok(
        &mut doc,
        "sketch.rect",
        json!({"sketch": s, "x": 0, "y": 0, "width": 40, "height": 30}),
    );
    let guide = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 50, "y1": 2, "x2": 60, "y2": 7}),
    );
    ok(
        &mut doc,
        "sketch.construction",
        json!({"sketch": s, "items": [guide]}),
    );
    ok(
        &mut doc,
        "sketch.export_svg",
        json!({"sketch": s, "path": path}),
    );
    let answer = ok(&mut doc, "sketch.import_svg", json!({"path": path}));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert_eq!(answer["lines"], 5);
    assert_eq!(answer["construction"], 1);
    assert_eq!(answer["skipped"]["text"], 1);
    let sketch = sketch_of(&doc, &answer["sketch"]);
    let mut drawn = Vec::new();
    let mut guides = Vec::new();
    for element in &sketch.geometry {
        if let GeometryElement::Line(line) = element {
            let ends = [
                sketch.point_position(line.start).unwrap(),
                sketch.point_position(line.end).unwrap(),
            ];
            if sketch.is_construction(line.id) {
                guides.push(ends);
            } else {
                drawn.push(ends);
            }
        }
    }
    assert_eq!(drawn.len(), 4);
    assert_eq!(guides.len(), 1);
    // The drawing contract allows 1e-4 mm for exported coordinates.
    let near = |a: Vec2D, b: [f64; 2]| (a.x - b[0]).abs() <= 1e-4 && (a.y - b[1]).abs() <= 1e-4;
    let same_edge = |actual: &[Vec2D; 2], expected: [[f64; 2]; 2]| {
        (near(actual[0], expected[0]) && near(actual[1], expected[1]))
            || (near(actual[1], expected[0]) && near(actual[0], expected[1]))
    };
    for edge in [
        [[0.0, 0.0], [40.0, 0.0]],
        [[40.0, 0.0], [40.0, 30.0]],
        [[40.0, 30.0], [0.0, 30.0]],
        [[0.0, 30.0], [0.0, 0.0]],
    ] {
        assert!(
            drawn.iter().any(|line| same_edge(line, edge)),
            "missing edge {edge:?}: {drawn:?}"
        );
    }
    assert!(same_edge(&guides[0], [[50.0, 2.0], [60.0, 7.0]]));
    let wires = crate::profile::extract_wires(&sketch).unwrap();
    assert_eq!(wires.len(), 1);
    assert_eq!(wires[0].segments.len(), 4);
}

/// A small picture written as a PNG file, and its bytes.
fn reference_png() -> (std::path::PathBuf, Vec<u8>) {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 100, 50, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let dir = std::env::temp_dir().join(format!("printcad-picture-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("reference.png");
    std::fs::write(&path, png.get_ref()).unwrap();
    (path, png.into_inner())
}

/// A picture file comes in as a document asset and lies in a new sketch named after it; it
/// moves, sizes and goes by its id.
#[test]
fn a_reference_picture_comes_in_and_is_placed() {
    let (path, png) = reference_png();
    let mut doc = Document::new("t");
    let args = json!({"path": path.display().to_string(), "width": 40.0});
    let made = ok(&mut doc, "sketch.image", args);
    let sketch = FeatureId(Uuid::parse_str(made["sketch"].as_str().unwrap()).unwrap());
    let image = made["image"].as_str().unwrap().to_string();
    let feature = SketchFeature::from_json(doc.get_feature_data(sketch).unwrap()).unwrap();
    assert_eq!(doc.get_feature_meta(sketch).unwrap().name, "reference");
    let placed = &feature.sketch.images[0];
    assert_eq!(placed.width, 40.0);
    let kept = doc.asset_bytes(placed.asset).map(<[u8]>::to_vec);
    assert_eq!(kept, Some(png));

    ok(
        &mut doc,
        "sketch.set_image",
        json!({"sketch": sketch.0.to_string(), "image": image, "x": 5.0, "angle": 30.0}),
    );
    let feature = SketchFeature::from_json(doc.get_feature_data(sketch).unwrap()).unwrap();
    let moved = &feature.sketch.images[0];
    assert_eq!(
        (moved.center.x, moved.angle_deg, moved.width),
        (5.0, 30.0, 40.0)
    );

    ok(
        &mut doc,
        "sketch.set_image",
        json!({"sketch": sketch.0.to_string(), "image": image, "remove": true}),
    );
    let feature = SketchFeature::from_json(doc.get_feature_data(sketch).unwrap()).unwrap();
    assert!(feature.sketch.images.is_empty());
    assert!(refused(
        &mut doc,
        "sketch.image",
        json!({"path": "/nonexistent/picture.png"})
    ));
}

/// `sketch.new{on = datum}` draws the sketch on the datum and keeps it
/// there: the sketch records the datum and depends on it; a plane set
/// outright later lets it go.
#[test]
fn a_sketch_made_on_a_datum_keeps_to_it() {
    use core_document::{AttachmentOffset, BasePlane, DatumAttachment, DatumFeature, DatumShape};
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    let datum = doc
        .add_feature_in_body(
            DatumFeature {
                shape: DatumShape::CoordinateSystem { size: 10.0 },
                attachment: DatumAttachment::BasePlane(BasePlane::XY),
                offset: AttachmentOffset {
                    tilt: [0.0; 2],
                    translation: [0.0, 0.0, 5.0],
                    rotation_deg: 0.0,
                    flip: false,
                },
            },
            "Frame".into(),
            Some(body),
        )
        .unwrap();
    let made = ok(
        &mut doc,
        "sketch.new",
        json!({"on": datum.0.to_string(), "plane": "xz", "offset": 2.0}),
    );
    let id = feature_id(&made);
    let feature = feature_of(&doc, &made);
    assert_eq!(
        feature.support,
        Some(DatumSupport {
            datum,
            plane: Some("XZ".into()),
            offset: 2.0,
            shift: [0.0, 0.0],
            turn: 0.0,
        })
    );
    assert_eq!(doc.feature_tree().dependencies(id), vec![datum]);
    assert_eq!(doc.get_feature_meta(id).unwrap().body, Some(body));

    ok(
        &mut doc,
        "sketch.set_plane",
        json!({"sketch": made, "normal": [0, 0, 1]}),
    );
    let feature = SketchFeature::from_json(doc.get_feature_data(id).unwrap()).unwrap();
    assert_eq!(feature.support, None);
    assert!(doc.feature_tree().dependencies(id).is_empty());
}

#[test]
fn a_new_sketch_can_be_a_generators() {
    let mut doc = Document::new("t");
    let made = ok(
        &mut doc,
        "sketch.new",
        json!({"plane": "XZ", "generator": "sprocket"}),
    );
    let id = feature_id(&made);
    let feature = feature_of(&doc, &made);
    assert!(matches!(
        feature.generator,
        Some(crate::generator::Generator::Sprocket(_))
    ));
    assert!(!feature.sketch.geometry.is_empty());
    assert_eq!(feature.plane.normal, SketchPlane::xz().normal);
    assert_eq!(doc.get_feature_meta(id).unwrap().name, "Sprocket");
    let again = ok(&mut doc, "sketch.new", json!({"generator": "sprocket"}));
    let again = feature_id(&again);
    assert_eq!(doc.get_feature_meta(again).unwrap().name, "Sprocket_2");
    assert!(refused(&mut doc, "sketch.new", json!({"generator": "cam"})));
}

#[test]
fn scripted_text_is_laid_out_and_changed() {
    let mut doc = Document::new("t");
    let sketch = ok(&mut doc, "sketch.new", json!({"plane": "XY"}));
    let made = ok(
        &mut doc,
        "sketch.text",
        json!({"sketch": sketch, "text": "Hi", "at": [2, 3], "size": 8}),
    );
    let id = feature_id(&sketch);
    let read = |doc: &Document| {
        SketchFeature::from_json(doc.get_feature_data(id).unwrap())
            .unwrap()
            .sketch
    };
    let s = read(&doc);
    assert_eq!(s.texts.len(), 1);
    assert_eq!(made["point"], json!(s.texts[0].anchor.to_string()));
    let wires = crate::profile::extract_wires(&s).unwrap().len();
    assert!(wires >= 3, "an H and an i: {wires}");
    ok(
        &mut doc,
        "sketch.text_edit",
        json!({"sketch": sketch, "block": made["text"], "text": "HHH"}),
    );
    let s = read(&doc);
    assert_eq!(s.texts[0].text, "HHH");
    assert_eq!(crate::profile::extract_wires(&s).unwrap().len(), 3);
    // An edit to nothing is refused and leaves the text as it was.
    let before = doc.get_feature_data(id).unwrap().clone();
    for blank in ["", "  \n"] {
        let edit = json!({"sketch": sketch, "block": made["text"], "text": blank});
        assert!(refused(&mut doc, "sketch.text_edit", edit));
        assert_eq!(doc.get_feature_data(id).unwrap(), &before);
    }
    assert!(refused(
        &mut doc,
        "sketch.text",
        json!({"sketch": sketch, "text": "x", "at": [0, 0], "font": "/no/such.ttf"})
    ));
}

#[test]
fn a_scripted_rectangle_is_one_closed_profile() {
    let mut doc = Document::new("t");
    let sketch = ok(&mut doc, "sketch.new", json!({"plane": "XZ"}));
    let lines = ok(
        &mut doc,
        "sketch.rect",
        json!({"sketch": sketch, "x": 0, "y": 0, "width": 20, "height": 10}),
    );
    assert_eq!(lines.as_array().unwrap().len(), 4);
    let id = feature_id(&sketch);
    let feature = feature_of(&doc, &sketch);
    let points = feature
        .sketch
        .geometry
        .iter()
        .filter(|g| matches!(g, GeometryElement::Point(_)))
        .count();
    assert_eq!(points, 4, "corners are shared");
    assert_eq!(
        crate::profile::extract_wires(&feature.sketch)
            .unwrap()
            .len(),
        1
    );
    assert!(doc.get_feature_meta(id).unwrap().body.is_some());
}

/// A negative horizontal or vertical distance puts the end that far
/// the other way; the line keeps its length and nothing conflicts.
#[test]
fn a_negative_axis_distance_runs_the_other_way() {
    for (kind, axis) in [("distance_x", 0), ("distance_y", 1)] {
        let mut doc = Document::new("t");
        let sketch = ok(&mut doc, "sketch.new", json!({}));
        let line = ok(
            &mut doc,
            "sketch.line",
            json!({"sketch": sketch, "x1": 0, "y1": 0, "x2": 5, "y2": 3}),
        );
        ok(
            &mut doc,
            "sketch.constrain",
            json!({"sketch": sketch, "kind": kind, "items": [line], "value": -7}),
        );
        let status = ok(&mut doc, "sketch.status", json!({"sketch": sketch}));
        assert_eq!(status["conflicting"], json!([]), "{kind}");
        let geometry = ok(&mut doc, "sketch.geometry", json!({"sketch": sketch}));
        let points = geometry
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["kind"] == "line")
            .unwrap()["points"]
            .clone();
        let d = points[1][axis].as_f64().unwrap() - points[0][axis].as_f64().unwrap();
        assert!((d + 7.0).abs() < 1e-3, "{kind}: {points}");
    }
}

/// What is left free: 5 for an arc, however drawn, and for an ellipse,
/// drawn off the origin and the axes, which would hold the points there.
#[test]
fn arcs_and_ellipses_count_five_degrees_of_freedom() {
    let dof = |tool: &str, points: Value| {
        let mut doc = Document::new("t");
        let sketch = ok(&mut doc, "sketch.new", json!({}));
        ok(
            &mut doc,
            "sketch.draw",
            json!({"sketch": sketch, "tool": tool, "points": points}),
        );
        ok(&mut doc, "sketch.status", json!({"sketch": sketch}))["dof"].clone()
    };
    assert_eq!(dof("arc3", json!([[1, 1], [11, 1], [6, 4]])), json!(5));
    assert_eq!(dof("ellipse", json!([[1, 1], [11, 1], [1, 5]])), json!(5));
}

/// A rounded rectangle, a slot and an arc slot keep their shape when
/// dragged: their tangents and equal radii are part of them, and none
/// of those constraints says again what the others already do.
#[test]
fn shapes_with_rounded_ends_hold_together_when_dragged() {
    for (tool, points, params, dof) in [
        (
            "rect_rounded",
            json!([[0, 0], [20, 10]]),
            json!({"fillet_radius": 2}),
            5,
        ),
        (
            "slot",
            json!([[1, 1], [21, 1]]),
            json!({"slot_width": 6}),
            5,
        ),
        (
            "arc_slot",
            json!([[1, 1], [21, 1], [1, 21]]),
            json!({"slot_width": 4}),
            6,
        ),
    ] {
        let mut doc = Document::new("t");
        let sketch = ok(&mut doc, "sketch.new", json!({}));
        ok(
            &mut doc,
            "sketch.draw",
            json!({"sketch": sketch, "tool": tool, "points": points, "params": params}),
        );
        let status = ok(&mut doc, "sketch.status", json!({"sketch": sketch}));
        assert_eq!(status["dof"], json!(dof), "{tool}");
        assert_eq!(status["redundant"], json!([]), "{tool}");
        let geometry = ok(&mut doc, "sketch.geometry", json!({"sketch": sketch}));
        let first = geometry
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["kind"] == "line" || g["kind"] == "arc")
            .unwrap()["id"]
            .clone();
        ok(
            &mut doc,
            "sketch.drag",
            json!({"sketch": sketch, "items": [first], "by": [1.5, 2.5]}),
        );
        let geometry = ok(&mut doc, "sketch.geometry", json!({"sketch": sketch}));
        let radii: Vec<f64> = geometry
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|g| g["radius"].as_f64())
            .collect();
        // The ends (all four corners, both caps) stay one size.
        let ends: Vec<f64> = match tool {
            "arc_slot" => radii[2..].to_vec(),
            _ => radii.clone(),
        };
        assert!(
            ends.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-3),
            "{tool}: {radii:?}"
        );
    }
}

/// Rows and columns are the array's, not a drawing tool's: sketch.draw
/// says so rather than ignoring them.
#[test]
fn array_settings_given_to_a_drawing_tool_are_refused() {
    let mut doc = Document::new("t");
    let sketch = ok(&mut doc, "sketch.new", json!({}));
    let error = call(
        &mut doc,
        "sketch.draw",
        json!({"sketch": sketch, "tool": "translate", "points": [[0, 0], [5, 0]],
               "params": {"array_rows": 3}}),
    )
    .unwrap_err();
    assert!(error.to_string().contains("sketch.array"), "{error}");
}

/// A rectangle keeps its sides level and upright, as the drawing
/// tool's does, and so do a polyline's level and upright segments.
#[test]
fn a_rectangle_and_a_polyline_hold_their_level_and_upright_sides() {
    let mut doc = Document::new("t");
    let sketch = ok(&mut doc, "sketch.new", json!({}));
    ok(
        &mut doc,
        "sketch.rect",
        json!({"sketch": sketch, "x": 0, "y": 0, "width": 10, "height": 5}),
    );
    ok(
        &mut doc,
        "sketch.polyline",
        json!({"sketch": sketch, "points": [[20, 0], [30, 0], [34, 6]]}),
    );
    let kinds: Vec<String> = ok(&mut doc, "sketch.constraints", json!({"sketch": sketch}))
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap().to_string())
        .collect();
    let count = |k: &str| kinds.iter().filter(|x| *x == k).count();
    assert_eq!(
        (count("Horizontal"), count("Vertical")),
        (3, 2),
        "{kinds:?}"
    );
}

#[test]
fn lines_drawn_end_to_end_share_their_points() {
    let mut doc = Document::new("t");
    let sketch = ok(&mut doc, "sketch.new", json!({}));
    for (x1, y1, x2, y2) in [(0, 0, 10, 0), (10, 0, 0, 10), (0, 10, 0, 0)] {
        ok(
            &mut doc,
            "sketch.line",
            json!({"sketch": sketch, "x1": x1, "y1": y1, "x2": x2, "y2": y2}),
        );
    }
    let listed = ok(&mut doc, "sketch.geometry", json!({"sketch": sketch}));
    let points = listed
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["kind"] == "point")
        .count();
    assert_eq!(points, 3);
}

/// A face given as an attachment is on the sketch's own body: the
/// sketch follows it unless told not to.
#[test]
fn an_attached_sketch_follows_its_face_unless_told_not_to() {
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    for (given, follows) in [(None, true), (Some(false), false)] {
        let mut face = json!({"point": [0, 0, 10], "normal": [0, 0, 1]});
        if let Some(given) = given {
            face["follows"] = json!(given);
        }
        let sketch = ok(
            &mut doc,
            "sketch.new",
            json!({"body": body.0.to_string(), "attachment": {"Face": {"face": face}}}),
        );
        let feature = feature_of(&doc, &sketch);
        let Some(core_document::DatumAttachment::Face { face }) =
            feature.attached.map(|a| a.attachment)
        else {
            panic!("attached on the face");
        };
        assert_eq!(face.follows, follows);
    }
}

#[test]
fn a_sketch_attached_by_three_points_lies_on_them() {
    use core_document::{DatumAttachment, PointAnchor};
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    let at = |point| PointAnchor::At { point };
    let attachment = DatumAttachment::ThreePoints {
        points: [
            at([0.0, 0.0, 5.0]),
            at([10.0, 0.0, 5.0]),
            at([0.0, 10.0, 5.0]),
        ],
    };
    let sketch = ok(
        &mut doc,
        "sketch.new",
        json!({"body": body.0.to_string(), "attachment": attachment}),
    );
    let feature = feature_of(&doc, &sketch);
    assert_eq!(feature.attached.map(|a| a.attachment), Some(attachment));
    let (o, n) = (feature.plane.origin, feature.plane.normal);
    assert!((o[2] - 5.0).abs() < 1e-5, "{o:?}");
    assert!((n[2].abs() - 1.0).abs() < 1e-5, "{n:?}");
    assert!(refused(
        &mut doc,
        "sketch.new",
        json!({"body": body.0.to_string(), "attachment": {"Nonsense": 1}})
    ));
}

#[test]
fn a_sketch_shifts_and_turns_on_its_datum_or_off_its_plane() {
    use core_document::{AttachmentOffset, BasePlane, DatumAttachment, DatumFeature, DatumShape};
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    let datum = doc
        .add_feature_in_body(
            DatumFeature {
                shape: DatumShape::Plane { size: 20.0 },
                attachment: DatumAttachment::BasePlane(BasePlane::XY),
                offset: AttachmentOffset::default(),
            },
            "Datum".into(),
            Some(body),
        )
        .unwrap();
    let sketch = ok(&mut doc, "sketch.new", json!({"on": datum.0.to_string()}));
    ok(
        &mut doc,
        "sketch.attachment",
        json!({"sketch": sketch, "offset": 3.0, "shift": [5.0, 0.0], "turn": 90.0}),
    );
    let feature = feature_of(&doc, &sketch);
    let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
    assert!(
        near(feature.plane.origin, [5.0, 0.0, 3.0]),
        "{:?}",
        feature.plane
    );
    assert!(
        near(feature.plane.x_axis, [0.0, 1.0, 0.0]),
        "{:?}",
        feature.plane
    );
    assert!(near(feature.plane.y_axis, [-1.0, 0.0, 0.0]));
    // A sketch on a base plane moves off it without a datum; given
    // again, each value replaces the last rather than adding to it.
    let free = ok(&mut doc, "sketch.new", json!({}));
    let placed = feature_of(&doc, &free).plane;
    for _ in 0..2 {
        ok(
            &mut doc,
            "sketch.attachment",
            json!({"sketch": free, "offset": 10.0, "shift": [2.0, 0.0], "turn": 90.0}),
        );
    }
    let feature = feature_of(&doc, &free);
    let lift = |v: [f64; 3], by: [f64; 3]| [v[0] + by[0], v[1] + by[1], v[2] + by[2]];
    let n = placed.normal.map(|c| c * 10.0);
    let x = placed.x_axis.map(|c| c * 2.0);
    assert!(
        near(feature.plane.origin, lift(lift(placed.origin, n), x)),
        "{:?}",
        feature.plane
    );
    assert!(
        near(feature.plane.x_axis, placed.y_axis),
        "{:?}",
        feature.plane
    );
    assert!(near(
        feature.offset.undo(feature.plane).origin,
        placed.origin
    ));
    ok(
        &mut doc,
        "sketch.attachment",
        json!({"sketch": free, "offset": 0.0, "shift": [0.0, 0.0], "turn": 0.0}),
    );
    assert!(near(feature_of(&doc, &free).plane.x_axis, placed.x_axis));
    assert!(near(feature_of(&doc, &free).plane.origin, placed.origin));
}

#[test]
fn another_sketch_and_a_datum_come_in_as_external_geometry_that_follows_them() {
    use core_document::{AttachmentOffset, BasePlane, DatumAttachment, DatumFeature, DatumShape};
    let mut doc = Document::new("t");
    let body = doc.create_body(None);
    let first = ok(&mut doc, "sketch.new", json!({"body": body.0.to_string()}));
    for (x1, y1, x2, y2) in [(0, 0, 10, 0), (10, 0, 10, 6), (10, 6, 0, 6), (0, 6, 0, 0)] {
        ok(
            &mut doc,
            "sketch.line",
            json!({"sketch": first, "x1": x1, "y1": y1, "x2": x2, "y2": y2}),
        );
    }
    let second = ok(&mut doc, "sketch.new", json!({"body": body.0.to_string()}));
    let made = ok(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": second, "from": first}),
    );
    assert_eq!(
        made["elements"].as_array().map(Vec::len),
        Some(12),
        "four lines and their points: {made}"
    );
    let copied = sketch_of(&doc, &second);
    assert_eq!(
        copied.external.len(),
        4,
        "the lines; their points go with them"
    );
    assert!(copied.external.values().all(|s| s.reference.is_some()));
    assert!(
        copied.external.values().all(|s| !s.defining),
        "said nothing, it only guides"
    );
    // Asked to count, it closes a profile of its own.
    let third = ok(&mut doc, "sketch.new", json!({"body": body.0.to_string()}));
    ok(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": third, "from": first, "counts": true}),
    );
    let counted = sketch_of(&doc, &third);
    assert!(counted.external.values().all(|s| s.defining));
    let wires = crate::profile::extract_wires(&counted).expect("the rectangle counts");
    assert_eq!(wires.len(), 1);
    let corner = copied.geometry.iter().any(|g| matches!(
        g,
        GeometryElement::Point(p) if (p.position.to_glam() - glam::DVec2::new(10.0, 6.0)).length() < 1e-4
    ));
    assert!(
        corner,
        "the far corner lands where it is in the other sketch"
    );

    // A datum plane standing on the XZ plane crosses this one along x.
    let datum = doc
        .add_feature_in_body(
            DatumFeature {
                shape: DatumShape::Plane { size: 20.0 },
                attachment: DatumAttachment::BasePlane(BasePlane::XZ),
                offset: AttachmentOffset::default(),
            },
            "Datum".into(),
            Some(body),
        )
        .unwrap();
    ok(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": second, "from": datum.0.to_string()}),
    );
    let with_datum = sketch_of(&doc, &second);
    let crossing = with_datum.geometry.iter().any(|g| matches!(
        g,
        GeometryElement::Point(p) if (p.position.to_glam() - glam::DVec2::new(10.0, 0.0)).length() < 1e-3
    ));
    assert!(
        crossing,
        "the crossing runs along x, 20 long about the origin"
    );
    assert!(
        refused(
            &mut doc,
            "sketch.external_from",
            json!({"sketch": second, "from": second})
        ),
        "not from itself"
    );

    // The first sketch's far corner moves; brought up to it again, the
    // copy follows.
    let first_id = feature_id(&first);
    let mut data = doc.get_feature_data(first_id).unwrap().clone();
    let mut edited = SketchFeature::from_json(&data).unwrap();
    for g in &mut edited.sketch.geometry {
        if let GeometryElement::Point(p) = g
            && (p.position.to_glam() - glam::DVec2::new(10.0, 6.0)).length() < 1e-4
        {
            p.position = crate::sketch::Vec2D::new(12.0, 7.0);
        }
    }
    data = edited.to_json();
    doc.update_feature_data(first_id, data).unwrap();
    let second_id = feature_id(&second);
    let mut feature = SketchFeature::from_json(doc.get_feature_data(second_id).unwrap()).unwrap();
    let placed = crate::placed_plane(&feature.plane, &crate::sketch_placement(&doc, second_id));
    for (source, group) in crate::sketch::external_groups(&feature.sketch) {
        let projected =
            crate::external_ref::project(&doc, &placed, source.reference.unwrap()).unwrap();
        crate::external::refresh_group(&mut feature.sketch, source, &group, &projected);
    }
    let moved = feature.sketch.geometry.iter().any(|g| matches!(
        g,
        GeometryElement::Point(p) if (p.position.to_glam() - glam::DVec2::new(12.0, 7.0)).length() < 1e-4
    ));
    assert!(moved, "the copy's corner followed");
}

fn line_length(sketch: &Sketch, id: &Value) -> f64 {
    let id = Uuid::parse_str(id.as_str().unwrap()).unwrap();
    let Some(GeometryElement::Line(l)) = sketch.get_geometry(id) else {
        panic!("not a line")
    };
    let (a, b) = (
        sketch.point_position(l.start).unwrap(),
        sketch.point_position(l.end).unwrap(),
    );
    (b - a).to_glam().length()
}

#[test]
fn constraints_drive_the_geometry_and_the_status_counts_them() {
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 1, "y1": 1, "x2": 9, "y2": 2}),
    );
    let free = ok(&mut doc, "sketch.status", json!({"sketch": s}))["dof"]
        .as_i64()
        .unwrap();
    ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "horizontal", "items": [line]}),
    );
    let dim = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "dimension", "items": [line], "value": 25}),
    );
    let sketch = sketch_of(&doc, &s);
    assert!((line_length(&sketch, &line) - 25.0).abs() < 1e-3);
    let status = ok(&mut doc, "sketch.status", json!({"sketch": s}));
    assert_eq!(status["dof"].as_i64().unwrap(), free - 2);
    assert_eq!(status["solved"], json!(true));

    ok(
        &mut doc,
        "sketch.set_value",
        json!({"sketch": s, "constraint": dim[0], "value": 40}),
    );
    assert!((line_length(&sketch_of(&doc, &s), &line) - 40.0).abs() < 1e-3);
    let listed = ok(&mut doc, "sketch.constraints", json!({"sketch": s}));
    assert_eq!(listed.as_array().unwrap().len(), 2);

    // The origin takes constraints by name.
    let start = sketch_of(&doc, &s)
        .geometry
        .iter()
        .find_map(|g| match g {
            GeometryElement::Line(l) => Some(l.start),
            _ => None,
        })
        .unwrap();
    ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "coincident", "items": [start.to_string(), "origin"]}),
    );
    let sketch = sketch_of(&doc, &s);
    assert!(sketch.point_position(start).unwrap().to_glam().length() < 1e-3);

    ok(
        &mut doc,
        "sketch.delete",
        json!({"sketch": s, "items": [dim[0]]}),
    );
    assert_eq!(sketch_of(&doc, &s).constraints.len(), 2);
    assert!(
        refused(
            &mut doc,
            "sketch.constrain",
            json!({"sketch": s, "kind": "parallel", "items": [line]})
        ),
        "parallel takes two lines"
    );
}

#[test]
fn a_sketch_takes_a_plane_of_its_own() {
    let mut doc = Document::new("t");
    let s = ok(
        &mut doc,
        "sketch.new",
        json!({"normal": [1, 0, 0], "origin": [5, 0, 0], "x_axis": [0, 1, 0]}),
    );
    let plane = sketch_of(&doc, &s).plane;
    assert_eq!(plane.origin, [5.0, 0.0, 0.0]);
    assert_eq!(plane.x_axis, [0.0, 1.0, 0.0]);
    assert_eq!(plane.y_axis, [0.0, 0.0, 1.0]);
    assert!(refused(
        &mut doc,
        "sketch.new",
        json!({"normal": [0, 0, 0]})
    ));
}

#[test]
fn bad_arguments_are_refused() {
    let mut doc = Document::new("t");
    let sketch = ok(&mut doc, "sketch.new", json!({}));
    assert!(refused(
        &mut doc,
        "sketch.circle",
        json!({"sketch": sketch, "x": 0, "y": 0, "radius": -1})
    ));
    assert!(refused(&mut doc, "sketch.new", json!({"plane": "AB"})));
    let not_a_sketch = Uuid::new_v4().to_string();
    assert!(refused(
        &mut doc,
        "sketch.point",
        json!({"sketch": not_a_sketch, "x": 0, "y": 0})
    ));
}

fn registry() -> core_document::DocumentService {
    let mut registry = core_document::DocumentService::default();
    registry
        .register_workbench(Box::new(crate::SketchWorkbench::default()))
        .unwrap();
    registry
}

/// The radius of the sketch's one circle, as `sketch.geometry` reads it.
fn listed_radius(doc: &mut Document, sketch: &Value) -> f64 {
    let listed = ok(doc, "sketch.geometry", json!({"sketch": sketch}));
    listed
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["kind"] == "circle")
        .and_then(|g| g["radius"].as_f64())
        .unwrap()
}

/// A sketch whose projected line's source is deleted warns of it on its
/// row, through the registry as the tree asks.
#[test]
fn a_projection_whose_source_is_gone_warns() {
    let registry = registry();
    let mut doc = Document::new("t");
    let base = ok(&mut doc, "sketch.new", json!({}));
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": base, "x1": 0, "y1": 0, "x2": 5, "y2": 1}),
    );
    let top = ok(&mut doc, "sketch.new", json!({"offset": 10}));
    ok(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": top, "from": base}),
    );
    let warning = |doc: &mut Document| {
        registry.evaluate(doc);
        let id = feature_id(&top);
        let node = doc.feature_tree().get_node(id).unwrap().clone();
        registry.feature_warning(doc, None, id, &node)
    };
    assert_eq!(warning(&mut doc), None, "its source stands");

    ok(
        &mut doc,
        "sketch.delete",
        json!({"sketch": base, "items": [line]}),
    );
    let said = warning(&mut doc).expect("a warning");
    assert!(said.starts_with("1 projected element"), "{said}");
}

/// A circle copied from another sketch takes the source's new radius
/// when the document is worked out, set by hand or by a formula, with
/// the copy never opened; its own stored data is the projection it was
/// made with.
#[test]
fn geometry_from_another_sketch_follows_it_without_the_sketch_being_opened() {
    let registry = registry();
    let mut doc = Document::new("t");
    let base = ok(&mut doc, "sketch.new", json!({}));
    let circle = ok(
        &mut doc,
        "sketch.circle",
        json!({"sketch": base, "x": 0, "y": 0, "radius": 2}),
    );
    let dim = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": base, "kind": "radius", "items": [circle], "value": 2}),
    )[0]
    .clone();
    let top = ok(&mut doc, "sketch.new", json!({"offset": 10}));
    ok(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": top, "from": base, "counts": true}),
    );
    registry.evaluate(&mut doc);
    assert!((listed_radius(&mut doc, &top) - 2.0).abs() < 1e-5);

    ok(
        &mut doc,
        "sketch.set_value",
        json!({"sketch": base, "constraint": dim, "value": 3}),
    );
    registry.evaluate(&mut doc);
    assert!((listed_radius(&mut doc, &top) - 3.0).abs() < 1e-5);
    let built = crate::stored_sketch(&doc, feature_id(&top)).unwrap();
    let wires = crate::profile::extract_wires(&built.sketch).unwrap();
    assert_eq!(wires.len(), 1, "the copy is the profile");

    doc.set_feature_formula(
        feature_id(&base),
        dim.as_str().unwrap(),
        Some("4 mm".into()),
    )
    .unwrap();
    registry.evaluate(&mut doc);
    assert!((listed_radius(&mut doc, &base) - 4.0).abs() < 1e-5);
    assert!((listed_radius(&mut doc, &top) - 4.0).abs() < 1e-5);
    let listed = ok(&mut doc, "sketch.constraints", json!({"sketch": base}));
    assert!((listed[0]["value"].as_f64().unwrap() - 4.0).abs() < 1e-5);
    // Derived: the copy's own data is as it was made.
    assert!(
        sketch_of(&doc, &top)
            .geometry
            .iter()
            .any(|g| matches!(g, GeometryElement::Circle(c) if (c.radius - 2.0).abs() < 1e-5))
    );
}

/// The `elements` an external call answers with go back to
/// `sketch.external_defining` as they come, its curves' end points with
/// them; anything else is still refused.
#[test]
fn external_elements_are_made_to_count_as_they_were_returned() {
    let mut doc = Document::new("t");
    let base = ok(&mut doc, "sketch.new", json!({}));
    ok(
        &mut doc,
        "sketch.rect",
        json!({"sketch": base, "x": 0, "y": 0, "width": 4, "height": 4}),
    );
    let top = ok(&mut doc, "sketch.new", json!({"offset": 10}));
    let made = ok(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": top, "from": base}),
    );
    assert!(crate::profile::extract_wires(&sketch_of(&doc, &top)).is_err());
    ok(
        &mut doc,
        "sketch.external_defining",
        json!({"sketch": top, "items": made["elements"]}),
    );
    assert_eq!(
        crate::profile::extract_wires(&sketch_of(&doc, &top))
            .unwrap()
            .len(),
        1
    );
    let own = ok(
        &mut doc,
        "sketch.point",
        json!({"sketch": top, "x": 20, "y": 20}),
    );
    assert!(refused(
        &mut doc,
        "sketch.external_defining",
        json!({"sketch": top, "items": [own]})
    ));
    // The same sketch again brings nothing twice.
    let again = call(
        &mut doc,
        "sketch.external_from",
        json!({"sketch": top, "from": base}),
    );
    assert!(again.is_err(), "{again:?}");
}

/// A radius turned into a diameter keeps its id and the circle's size,
/// its formula doubled; turned back, the formula is what it was.
#[test]
fn a_size_switches_between_radius_and_diameter_or_length_and_sweep() {
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let circle = ok(
        &mut doc,
        "sketch.circle",
        json!({"sketch": s, "x": 0, "y": 0, "radius": 2}),
    );
    let dim = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "radius", "items": [circle], "value": 2}),
    )[0]
    .clone();
    let key = dim.as_str().unwrap().to_string();
    doc.set_feature_formula(feature_id(&s), &key, Some("1 mm + 1 mm".into()))
        .unwrap();
    let switch = |doc: &mut Document, to: &str| {
        call(
            doc,
            "sketch.set_constraint",
            json!({"sketch": s, "items": [dim], "as": to}),
        )
    };
    switch(&mut doc, "diameter").unwrap();
    let held = sketch_of(&doc, &s)
        .constraints
        .iter()
        .find(|c| c.id.to_string() == key)
        .map(|c| c.kind.clone());
    assert!(
        matches!(held, Some(ConstraintKind::Diameter { diameter, .. }) if (diameter - 4.0).abs() < 1e-5),
        "{held:?}"
    );
    assert_eq!(
        doc.feature_formula(feature_id(&s), &key),
        Some("(1 mm + 1 mm) * 2")
    );
    switch(&mut doc, "radius").unwrap();
    assert_eq!(
        doc.feature_formula(feature_id(&s), &key),
        Some("1 mm + 1 mm")
    );
    assert!(switch(&mut doc, "chord").is_err());
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 0, "y1": 0, "x2": 5, "y2": 1}),
    );
    let length = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "distance", "items": [line], "value": 5}),
    );
    let refused = call(
        &mut doc,
        "sketch.set_constraint",
        json!({"sketch": s, "items": length, "as": "diameter"}),
    );
    assert!(refused.is_err(), "a length is no circle's size");
    // An arc's length dimension measures its sweep instead, at what the
    // arc measures, and back; a line's length takes neither.
    let arc = ok(
        &mut doc,
        "sketch.arc",
        json!({"sketch": s, "x": 20, "y": 0, "radius": 4, "start": 0, "end": 90}),
    );
    let along = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "arc_length", "items": [arc]}),
    );
    let kind_of = |doc: &Document| {
        sketch_of(doc, &s)
            .constraints
            .iter()
            .find(|c| json!([c.id.to_string()]) == along)
            .map(|c| c.kind.clone())
    };
    let to = |doc: &mut Document, as_: &str| {
        call(
            doc,
            "sketch.set_constraint",
            json!({"sketch": s, "items": along, "as": as_}),
        )
    };
    to(&mut doc, "angle").unwrap();
    let held = kind_of(&doc);
    assert!(
        matches!(held, Some(ConstraintKind::ArcAngle { angle_rad, .. }) if (angle_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-3),
        "{held:?}"
    );
    to(&mut doc, "length").unwrap();
    let held = kind_of(&doc);
    assert!(
        matches!(held, Some(ConstraintKind::ArcLength { length, .. }) if (length - std::f64::consts::TAU).abs() < 1e-2),
        "{held:?}"
    );
    assert!(
        call(
            &mut doc,
            "sketch.set_constraint",
            json!({"sketch": s, "items": length, "as": "angle"})
        )
        .is_err()
    );
}

/// Text in a font file named by its path keeps the font in the
/// document: changed after the file is gone, it is made again from the
/// kept copy, and a second text in the same file keeps no second one.
#[test]
fn a_font_file_is_kept_in_the_document() {
    let path = std::env::temp_dir().join(format!("printcad-font-{}.ttf", Uuid::new_v4()));
    std::fs::write(&path, crate::text::FONTS[2].1).unwrap();
    let font = path.to_string_lossy().to_string();
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let fonts = |doc: &Document| {
        doc.assets()
            .filter(|a| a.metadata.get("kind").and_then(|k| k.as_str()) == Some("font"))
            .count()
    };
    let made = ok(
        &mut doc,
        "sketch.text",
        json!({"sketch": s, "text": "A", "at": [0, 0], "font": font}),
    );
    assert_eq!(fonts(&doc), 1);
    std::fs::remove_file(&path).unwrap();
    call(
        &mut doc,
        "sketch.text_edit",
        json!({"sketch": s, "block": made["text"], "text": "AB", "size": 14}),
    )
    .expect("made again from the kept font");
    let block = sketch_of(&doc, &s).texts[0].clone();
    assert_eq!((block.text.as_str(), block.size), ("AB", 14.0));
    assert!(block.font_asset.is_some());

    std::fs::write(&path, crate::text::FONTS[2].1).unwrap();
    ok(
        &mut doc,
        "sketch.text",
        json!({"sketch": s, "text": "C", "at": [0, 20], "font": font}),
    );
    assert_eq!(fonts(&doc), 1, "the same file is kept once");
    std::fs::remove_file(&path).unwrap();
    let missing = call(
        &mut doc,
        "sketch.text",
        json!({"sketch": s, "text": "D", "at": [0, 40], "font": "/nowhere/font.ttf"}),
    );
    assert!(
        missing
            .unwrap_err()
            .to_string()
            .contains("cannot read the font")
    );
}

/// A font found installed by its family is kept in the document under
/// the family the font gives, and text in it is made again from the
/// kept copy once the document is read back where no such font is
/// installed.
#[test]
fn an_installed_font_is_kept_and_reopens_without_it() {
    const FAMILY: &str = "Printcad Kept Family";
    let installed = |family: &str| {
        family
            .eq_ignore_ascii_case(FAMILY)
            .then(|| crate::text::InstalledFont {
                family: FAMILY.to_string(),
                bytes: crate::text::FONTS[2].1.to_vec(),
                index: 0,
                file: Some("kept.ttf".to_string()),
            })
    };
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let mut spec = crate::text::TextSpec {
        text: "A".to_string(),
        font: "printcad kept family".to_string(),
        ..Default::default()
    };
    crate::text::load_font_from(&mut doc, &mut spec, &installed).unwrap();
    assert_eq!(spec.font, FAMILY, "the family as the font names it");
    let asset = spec.font_asset.expect("kept");
    assert_eq!(
        doc.get_asset(asset).unwrap().metadata["family"],
        json!(FAMILY)
    );
    let mut args = crate::text_args(&spec, None);
    args["sketch"] = s.clone();
    args["at"] = json!([0, 0]);
    let made = ok(&mut doc, "sketch.text", args);

    let bytes = doc.save_to_bytes(core_document::Compression::None).unwrap();
    let mut reopened = Document::load_from_bytes(bytes).unwrap();
    assert!(crate::text::installed_font(FAMILY).is_none());
    call(
        &mut reopened,
        "sketch.text_edit",
        json!({"sketch": s, "block": made["text"], "text": "AB"}),
    )
    .expect("made again from the kept font");
    let block = sketch_of(&reopened, &s).texts[0].clone();
    assert_eq!(block.text, "AB");
    assert_eq!(block.font, FAMILY);
    assert_eq!(block.font_asset, Some(asset));

    let missing = call(
        &mut reopened,
        "sketch.text",
        json!({"sketch": s, "text": "C", "at": [0, 20], "font": FAMILY}),
    );
    assert!(
        missing
            .unwrap_err()
            .to_string()
            .contains("is installed here"),
        "a family neither installed nor kept is refused with why"
    );
}

/// A text block's size set by a variable: the outlines the document
/// builds from are made again at its value, keeping their elements,
/// and the block's stored data is left as it was made.
#[test]
fn a_variable_sets_a_texts_size() {
    let registry = registry();
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let made = ok(
        &mut doc,
        "sketch.text",
        json!({"sketch": s, "text": "I", "at": [0, 0], "size": 10}),
    );
    let block = made["text"].as_str().unwrap().to_string();
    let sizes = doc.add_variable_set("Label").unwrap();
    doc.set_variable(sizes, "height", "10 mm", None).unwrap();
    doc.set_feature_formula(
        feature_id(&s),
        format!("{block}/size"),
        Some("Label.height".into()),
    )
    .unwrap();
    let height = |doc: &Document| {
        let built = crate::stored_sketch(doc, feature_id(&s)).unwrap().sketch;
        let ys: Vec<f64> = crate::text::outline_points(&built)
            .iter()
            .filter_map(|p| built.point_position(*p))
            .map(|p| p.y)
            .collect();
        let elements = built.texts[0].elements.clone();
        let top = ys.iter().copied().fold(f64::MIN, f64::max);
        let bottom = ys.iter().copied().fold(f64::MAX, f64::min);
        (top - bottom, elements)
    };
    registry.evaluate(&mut doc);
    let (small, elements) = height(&doc);
    doc.set_variable(sizes, "height", "25 mm", None).unwrap();
    registry.evaluate(&mut doc);
    let (large, kept) = height(&doc);
    assert!((large / small - 2.5).abs() < 1e-6, "{small} then {large}");
    assert_eq!(kept, elements, "the same elements, reshaped");
    let stored = sketch_of(&doc, &s).texts[0].clone();
    assert_eq!(stored.size, 10.0, "the stored data is as it was made");
}

#[test]
fn constraint_kinds_and_flags_are_checked() {
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 0, "y1": 0, "x2": 5, "y2": 1}),
    );
    let unknown = call(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "bogus", "items": [line]}),
    )
    .unwrap_err()
    .to_string();
    assert!(
        unknown.contains("no constraint") && unknown.contains("horizontal"),
        "{unknown}"
    );
    let flat = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "horizontal", "items": [line]}),
    );
    let set = |doc: &mut Document, args: Value| {
        let mut args = args;
        args["sketch"] = s.clone();
        call(doc, "sketch.set_constraint", args)
    };
    assert!(set(&mut doc, json!({"items": [line], "active": false})).is_err());
    assert!(set(&mut doc, json!({"items": flat, "driving": false})).is_err());
    assert!(set(&mut doc, json!({"items": flat, "active": false})).is_ok());
}

/// Two lengths for one line: the sketch does not solve, says so, and
/// gives no profile to build from until one goes.
#[test]
fn a_sketch_whose_constraints_conflict_gives_no_profile() {
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let sides = ok(
        &mut doc,
        "sketch.rect",
        json!({"sketch": s, "x": 0, "y": 0, "width": 4, "height": 4}),
    );
    // The bottom and the top of a rectangle are one length.
    let length = |doc: &mut Document, side: usize, value: f64| {
        ok(
            doc,
            "sketch.constrain",
            json!({"sketch": s, "kind": "distance", "items": [sides[side]], "value": value}),
        )
    };
    length(&mut doc, 0, 4.0);
    let second = length(&mut doc, 2, 8.0);
    let status = ok(&mut doc, "sketch.status", json!({"sketch": s}));
    assert_eq!(status["solved"], false);
    let why = crate::profile::extract_wires(&sketch_of(&doc, &s)).unwrap_err();
    assert!(why.to_string().contains("does not solve"), "{why}");
    ok(
        &mut doc,
        "sketch.delete",
        json!({"sketch": s, "items": second}),
    );
    assert!(crate::profile::extract_wires(&sketch_of(&doc, &s)).is_ok());
}

/// `ORDER` names every registered command once and nothing else, so a new
/// command takes its place in the scripting reference on purpose.
#[test]
fn the_order_names_every_command() {
    let mut registered = core_document::WorkbenchContext::default();
    register(&mut registered);
    let mut ids: Vec<&str> = registered
        .commands()
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    let mut listed = ORDER.to_vec();
    ids.sort_unstable();
    listed.sort_unstable();
    assert_eq!(ids, listed);
}

#[test]
fn every_section_of_the_sketcher_prose_names_a_command() {
    let bench = &mut crate::SketchWorkbench::default();
    for prose in [
        placement::prose(),
        draw::prose(),
        constrain::prose(),
        text::prose(),
        splines::prose(),
        external::prose(),
        images::prose(),
        scan::prose(),
        files::prose(),
        query::prose(),
        edit::prose(),
        crate::generator::prose(),
    ] {
        core_document::testing::assert_prose_names_commands(bench, prose);
    }
}

#[test]
fn a_projected_edge_closes_a_profile_once_it_counts() {
    use crate::sketch::{ExternalSource, GeometryElement, Line, Point, Vec2D};
    let mut sketch = Sketch::new("t");
    let mut p =
        |x: f64, y: f64| sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, y))));
    let (a, b, c) = (p(0.0, 0.0), p(10.0, 0.0), p(5.0, 8.0));
    sketch.add_geometry(GeometryElement::Line(Line::new(a, b)));
    sketch.add_geometry(GeometryElement::Line(Line::new(b, c)));
    let edge = sketch.add_geometry(GeometryElement::Line(Line::new(c, a)));
    sketch.external.insert(
        edge,
        ExternalSource {
            body: uuid::Uuid::new_v4(),
            point: [0.0; 3],
            direction: [1.0, 0.0, 0.0],
            section: false,
            defining: false,
            reference: None,
            faces: [0; 2],
        },
    );
    assert!(
        crate::profile::extract_wires(&sketch).is_err(),
        "a guide leaves the outline open"
    );
    set_external_defining(&mut sketch, &[edge], true);
    let wires = crate::profile::extract_wires(&sketch).expect("closed by the edge");
    assert_eq!(wires[0].segments.len(), 3);
}

/// Copied and pasted, a text stays text: a second block on its own
/// point and outlines.
#[test]
fn a_pasted_text_is_text_of_its_own() {
    let mut sketch = Sketch::new("t");
    let spec = crate::text::TextSpec {
        text: "L".to_string(),
        ..crate::text::TextSpec::default()
    };
    crate::text::add(&mut sketch, Vec2D::new(0.0, 0.0), &spec).unwrap();
    let first = sketch.texts[0].clone();
    let mut clip = Sketch::new("clipboard");
    crate::tools::copy_from(
        &sketch,
        &mut clip,
        &first.elements[1..2].iter().copied().collect(),
        &crate::tools::Similarity::translation(glam::DVec2::ZERO),
    );
    assert_eq!(clip.texts.len(), 1, "the clipboard holds the text");
    assert_eq!(clip.geometry.len(), 1 + first.elements.len());
    paste(&mut sketch, &clip, Vec2D::new(30.0, 0.0));

    assert_eq!(sketch.texts.len(), 2);
    let pasted = sketch.texts[1].clone();
    assert_ne!(pasted.anchor, first.anchor);
    assert!(pasted.elements.iter().all(|e| !first.elements.contains(e)));
    let at = sketch.point_position(pasted.anchor).unwrap();
    assert!((at.x - 30.0).abs() < 1e-4 && at.y.abs() < 1e-4, "{at:?}");
}

/// What an edit keeps as the read of the sketch it stored is what reading
/// the stored data afresh gives, solved positions and all.
#[test]
fn an_edited_sketch_reads_back_as_the_sketch_kept() {
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 1, "y1": 2, "x2": 9, "y2": 4}),
    );
    let edits = [
        (
            "sketch.circle",
            json!({"sketch": s, "x": 3, "y": 3, "radius": 2}),
        ),
        (
            "sketch.rect",
            json!({"sketch": s, "x": 10, "y": 0, "width": 5, "height": 4}),
        ),
        (
            "sketch.constrain",
            json!({"sketch": s, "kind": "horizontal", "items": [line]}),
        ),
        (
            "sketch.constrain",
            json!({"sketch": s, "kind": "dimension", "items": [line], "value": 25}),
        ),
    ];
    for (id, args) in edits {
        ok(&mut doc, id, args);
        let node = doc.get_feature_meta(feature_id(&s)).unwrap();
        let kept: SketchFeature = node.read().unwrap();
        let fresh = <SketchFeature as serde::Deserialize>::deserialize(&*node.data).unwrap();
        assert_eq!(kept.sketch, fresh.sketch, "{id}");
        assert_eq!(kept.to_json(), fresh.to_json(), "{id}");
    }
}

/// Notes on a sketch through the registry, as the app and scripts place
/// them: one on a line keeps to it as the line moves, one on its
/// dimension to the dimension's label, one on a point of the plane stays
/// put; all go where the body goes, and deleting the line loses the two
/// that stood on it, where they were.
#[test]
fn notes_on_a_sketch_follow_its_line_its_dimension_and_its_body() {
    use core_document::{Note, SketchAnchor};
    let registry = registry();
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 0, "y1": 0, "x2": 10, "y2": 0}),
    );
    let dim = ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "distance", "items": [line], "value": 10}),
    )[0]
    .clone();
    let sketch = feature_id(&s);
    let body = doc
        .get_feature_meta(sketch)
        .unwrap()
        .body
        .expect("in a body");
    let id = |v: &Value| Uuid::parse_str(v.as_str().unwrap()).unwrap();
    let on = |item: Option<Uuid>, at: [f32; 3], label: [f32; 3]| Note {
        sketch: Some(SketchAnchor {
            feature: sketch,
            item,
        }),
        ..Note::pinned("n".into(), at, label, None)
    };
    let notes = [
        on(Some(id(&line)), [8.0, 0.0, 0.0], [8.0, 5.0, 0.0]),
        on(Some(id(&dim)), [5.0, 0.0, 0.0], [5.0, 4.0, 0.0]),
        on(None, [3.0, -2.0, 0.0], [3.0, -6.0, 0.0]),
    ]
    .map(|note| doc.add_note(body, note).unwrap());
    let placed = |doc: &mut Document, n: usize| {
        registry.evaluate(doc);
        let (body, note) = doc.note(notes[n]).unwrap();
        doc.note_placed(body, note)
    };
    let near = |a: [f32; 3], b: [f32; 3]| glam::Vec3::from(a).distance(glam::Vec3::from(b)) < 1e-4;

    ok(
        &mut doc,
        "sketch.drag",
        json!({"sketch": s, "items": [line], "by": [0, 3]}),
    );
    let on_line = placed(&mut doc, 0);
    assert!(
        !on_line.lost && near(on_line.at, [8.0, 3.0, 0.0]),
        "{on_line:?}"
    );
    assert!(
        near(on_line.label, [8.0, 8.0, 0.0]),
        "the label moves alike"
    );
    let on_dim = placed(&mut doc, 1);
    assert!(
        !on_dim.lost && near(on_dim.at, [5.0, 3.0, 0.0]),
        "{on_dim:?}"
    );
    assert!(
        near(placed(&mut doc, 2).at, [3.0, -2.0, 0.0]),
        "the plane's point stays"
    );

    doc.set_body_placement(
        body,
        core_document::BodyPlacement::new(glam::Quat::IDENTITY, glam::Vec3::new(0.0, 0.0, 7.0)),
    );
    assert!(
        near(placed(&mut doc, 0).at, [8.0, 3.0, 7.0]),
        "it goes with the body"
    );

    ok(
        &mut doc,
        "sketch.delete",
        json!({"sketch": s, "items": [line]}),
    );
    for n in [0, 1] {
        let lost = placed(&mut doc, n);
        let stored = doc.note(notes[n]).unwrap().1.at;
        assert!(lost.lost, "note {n} is lost with the line");
        assert!(near(lost.at, [stored[0], stored[1], 7.0]), "where it was");
    }
    assert!(!placed(&mut doc, 2).lost);
}

/// Looking down on a sketch not under edit, the note tool's click lands
/// on the element under the cursor, at its nearest point, the end point
/// over the line it ends; off them, on the plane's point only when asked.
#[test]
fn the_note_tool_lands_on_an_element_or_the_plane() {
    use core_document::ViewportPick;
    let registry = registry();
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let line = ok(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 0, "y1": 0, "x2": 10, "y2": 0}),
    );
    registry.evaluate(&mut doc);
    let sketch = feature_id(&s);
    // The view's own convention: its projection flips Y, the screen's down.
    let view_proj = glam::Mat4::from_scale(glam::Vec3::new(1.0, -1.0, 1.0))
        * glam::camera::rh::proj::directx::orthographic(-20.0, 20.0, -20.0, 20.0, -100.0, 100.0)
        * glam::camera::rh::view::look_at_mat4(
            glam::Vec3::Z * 50.0,
            glam::Vec3::ZERO,
            glam::Vec3::Y,
        );
    let viewport = (0, 0, 400, 400);
    let at = |x: f32, y: f32, plane: bool| {
        let view_proj = view_proj.to_cols_array_2d();
        let cursor =
            core_document::runtime::world_to_viewport(view_proj, viewport, [x, y, 0.0]).unwrap();
        let pick = ViewportPick {
            view_proj,
            viewport,
            cursor,
        };
        registry.sketch_note_pick(&doc, sketch, &pick, 8.0, plane)
    };
    let hit = at(4.0, 0.3, false).expect("the line");
    assert_eq!(
        hit.item.map(|i| i.to_string()),
        line.as_str().map(String::from)
    );
    assert!(
        (hit.at[0] - 4.0).abs() < 1e-3 && hit.at[1].abs() < 1e-3,
        "{hit:?}"
    );
    assert!(
        hit.label[0] > hit.at[0] && hit.label[1] > hit.at[1],
        "up and to the right"
    );
    let end = at(10.0, 0.1, false).expect("the end");
    let sketch_now = sketch_of(&doc, &s);
    assert!(matches!(
        end.item.and_then(|i| sketch_now.get_geometry(i)),
        Some(crate::sketch::GeometryElement::Point(_))
    ));
    assert_eq!(at(5.0, 8.0, false), None);
    let plane = at(5.0, 8.0, true).expect("the plane");
    assert!(plane.item.is_none() && (plane.at[1] - 8.0).abs() < 1e-3);
}

/// Commands that only add store what they leave in memory: after each
/// one, among others that edit the sketch otherwise, a refused one, and
/// ones on a sketch an added-to solve cannot follow (an ellipse), the
/// stored data reads as the sketch kept for it, and the index kept beside
/// it answers as one worked out afresh from it.
#[test]
fn what_adding_commands_keep_is_what_they_store() {
    use sketch_model::adding::SketchIndex;
    let mut doc = Document::new("t");
    let s = ok(&mut doc, "sketch.new", json!({}));
    let id = feature_id(&s);
    let check = |doc: &Document, step: &str| {
        let node = doc.get_feature_meta(id).unwrap();
        let stored = SketchFeature::from_json(&node.data).unwrap();
        let kept: SketchFeature = node.read().unwrap();
        assert_eq!(kept.to_json(), stored.to_json(), "{step}");
        if let Some(index) = node.take_beside::<SketchIndex>() {
            let afresh = SketchIndex::of(&stored.sketch);
            assert!(index.sizes_match(&stored.sketch), "{step}");
            assert_eq!(index.plain(), afresh.plain(), "{step}");
            node.keep_beside(index);
        }
    };
    let line = |doc: &mut Document, from: (f64, f64), to: (f64, f64)| {
        ok(
            doc,
            "sketch.line",
            json!({"sketch": s, "x1": from.0, "y1": from.1, "x2": to.0, "y2": to.1}),
        )
    };
    let first = line(&mut doc, (0.0, 0.0), (10.0, 1.0));
    check(&doc, "a line");
    ok(
        &mut doc,
        "sketch.circle",
        json!({"sketch": s, "x": 10, "y": 1, "radius": 2}),
    );
    check(&doc, "a circle on its end");
    ok(
        &mut doc,
        "sketch.constrain",
        json!({"sketch": s, "kind": "horizontal", "items": [first]}),
    );
    check(&doc, "a constraint");
    line(&mut doc, (10.0, 0.0), (10.0, 8.0));
    check(&doc, "a line from the moved end");
    ok(
        &mut doc,
        "sketch.rect",
        json!({"sketch": s, "x": 20, "y": 0, "width": 5, "height": 3}),
    );
    check(&doc, "a rectangle, held level and upright");
    assert!(refused(
        &mut doc,
        "sketch.line",
        json!({"sketch": s, "x1": 1, "y1": 1, "x2": 1, "y2": 1})
    ));
    check(&doc, "a refused line");
    ok(
        &mut doc,
        "sketch.arc",
        json!({"sketch": s, "x": 0, "y": 0, "radius": 4, "start": 0, "end": 90}),
    );
    ok(
        &mut doc,
        "sketch.point",
        json!({"sketch": s, "x": 4, "y": 0}),
    );
    check(&doc, "an arc and a point on its end");
    ok(
        &mut doc,
        "sketch.draw",
        json!({"sketch": s, "tool": "ellipse", "points": [{"x": 40, "y": 0}, {"x": 46, "y": 0}, {"x": 40, "y": 2}]}),
    );
    check(&doc, "an ellipse");
    line(&mut doc, (40.0, 0.0), (50.0, 5.0));
    ok(
        &mut doc,
        "sketch.polyline",
        json!({"sketch": s, "points": [{"x": 0, "y": 20}, {"x": 5, "y": 20}, {"x": 5, "y": 25}]}),
    );
    check(&doc, "lines beside an ellipse");
    let sketch = sketch_of(&doc, &s);
    assert!(sketch.geometry.len() > 20);
}
