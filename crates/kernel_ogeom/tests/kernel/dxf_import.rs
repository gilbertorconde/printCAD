//! A DXF drawing becomes a sketch through the sketcher's command, read by
//! the real kernel: the path File › Import and a script both take.

use core_document::{CommandArgs, Document, FeatureId, Recorded, WorkbenchFeature};
use scripting::ScriptEngine;

use super::common::{Benches, with_benches};
use serde_json::json;
use sketch_model::SketchFeature;
use sketch_model::sketch::{GeometryElement, Sketch};

impl Benches {
    fn new() -> Self {
        with_benches(
            Document::new("drawing"),
            [Box::new(wb_sketch::SketchWorkbench::default())
                as Box<dyn core_document::Workbench>],
        )
    }

    fn sketch(&self, id: &str) -> Sketch {
        SketchFeature::from_json(self.document.get_feature_data(feature(id)).unwrap())
            .unwrap()
            .sketch
    }
}

fn feature(id: &str) -> FeatureId {
    serde_json::from_value(json!(id)).unwrap()
}

/// A DXF as a file on disk, named `name` in a directory of its own.
fn dxf_file(name: &str, text: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("printcad-dxf-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// Group codes and values, one per line each.
fn dxf(entities: &[(&str, &str)]) -> String {
    let mut out = String::from("0\nSECTION\n2\nENTITIES\n");
    for (code, value) in entities {
        out.push_str(&format!("{code}\n{value}\n"));
    }
    out.push_str("0\nENDSEC\n0\nEOF\n");
    out
}

/// A square drawn as one polyline closing on its first vertex, a line on
/// its own beside it, and a hidden centre line.
fn square_line_and_hidden() -> String {
    let mut e: Vec<(&str, &str)> = vec![("0", "POLYLINE"), ("8", "0"), ("66", "1"), ("70", "0")];
    for (x, y) in [
        ("0.0", "0.0"),
        ("20.0", "0.0"),
        ("20.0", "20.0"),
        ("0.0", "20.0"),
        ("0.0", "0.0"),
    ] {
        e.extend([("0", "VERTEX"), ("8", "0"), ("10", x), ("20", y)]);
    }
    e.push(("0", "SEQEND"));
    e.extend([
        ("0", "LINE"),
        ("8", "0"),
        ("10", "30.0"),
        ("20", "0.0"),
        ("11", "30.0"),
        ("21", "20.0"),
    ]);
    e.extend([
        ("0", "LINE"),
        ("8", "HIDDEN"),
        ("10", "10.0"),
        ("20", "-5.0"),
        ("11", "10.0"),
        ("21", "25.0"),
    ]);
    dxf(&e)
}

fn lines(sketch: &Sketch) -> Vec<&sketch_model::sketch::Line> {
    sketch
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::Line(l) => Some(l),
            _ => None,
        })
        .collect()
}

#[test]
fn a_drawing_imports_as_a_sketch_whose_outline_shares_its_corners() {
    let path = dxf_file("bracket.dxf", &square_line_and_hidden());
    let mut host = Benches::new();
    // File › Import finds the command by the file's extension.
    let (_, import) = host.registry.file_import_for(&path).expect("an importer");
    assert_eq!(import.command, "sketch.import_dxf");
    let mut engine = ScriptEngine::new();
    let out = engine.run_script(
        &format!(
            "sketch = pc.sketch.import_dxf{{path = {:?}}}\nprint(sketch)",
            path.display().to_string()
        ),
        "import.lua",
        &mut host,
    );
    assert_eq!(out.error, None);
    let id = out.printed.concat();

    let node = host.document.get_feature_meta(feature(&id)).unwrap();
    assert_eq!(node.name, "bracket", "named after the file");
    assert!(node.body.is_some(), "in a body");

    let sketch = host.sketch(&id);
    let all = lines(&sketch);
    assert_eq!(all.len(), 6, "four sides, the lone line, the hidden one");
    let construction: Vec<_> = all
        .iter()
        .filter(|l| sketch.is_construction(l.id))
        .collect();
    assert_eq!(construction.len(), 1, "the hidden line is construction");

    // The square's four sides stand on four points, each shared by two.
    let sides: Vec<_> = all
        .iter()
        .filter(|l| {
            let a = sketch.point_position(l.start).unwrap();
            let b = sketch.point_position(l.end).unwrap();
            a.x <= 20.0 && b.x <= 20.0 && !sketch.is_construction(l.id)
        })
        .collect();
    assert_eq!(sides.len(), 4);
    let mut corners: Vec<_> = sides.iter().flat_map(|l| [l.start, l.end]).collect();
    corners.sort();
    corners.dedup();
    assert_eq!(corners.len(), 4, "consecutive sides share their corner");

    // The lone line leaves the outline open, so the profile is the square
    // alone once the line is construction too.
    let mut only_square = sketch.clone();
    for l in lines(&sketch) {
        if !sides.iter().any(|s| s.id == l.id) {
            only_square.set_construction(l.id, true);
        }
    }
    let wires = sketch_model::profile::extract_wires(&only_square).expect("a closed square");
    assert_eq!(wires.len(), 1);
    assert_eq!(wires[0].segments.len(), 4);
}

#[test]
fn a_recorded_import_replays_as_the_same_sketch() {
    let path = dxf_file("plate.dxf", &square_line_and_hidden());
    let mut host = Benches::new();
    let args: CommandArgs = [
        ("path".to_string(), json!(path.display().to_string())),
        ("scale".to_string(), json!(2.0)),
    ]
    .into_iter()
    .collect();
    let result = scripting::Host::call(&mut host, "sketch.import_dxf", args.clone()).unwrap();
    let first = host.sketch(result.as_str().unwrap());

    let mut recorder = scripting::Recorder::default();
    recorder.push(&Recorded {
        id: "sketch.import_dxf".to_string(),
        args,
        result,
    });
    let script = recorder.script("an import");
    let mut replay = Benches::new();
    let out = ScriptEngine::new().run_script(
        &format!("{script}\nprint(sketch1)"),
        "replay.lua",
        &mut replay,
    );
    assert_eq!(out.error, None, "{script}");
    let again = replay.sketch(&out.printed.concat());

    let ends = |s: &Sketch| -> Vec<[f64; 4]> {
        lines(s)
            .iter()
            .map(|l| {
                let a = s.point_position(l.start).unwrap();
                let b = s.point_position(l.end).unwrap();
                [a.x, a.y, b.x, b.y]
            })
            .collect()
    };
    assert_eq!(ends(&first), ends(&again));
    assert!(ends(&first).iter().any(|e| e[2] == 40.0), "scaled by 2");
}

#[test]
fn a_file_that_is_not_a_drawing_makes_nothing() {
    let path = dxf_file("broken.dxf", "0\nSECTION\n2");
    let mut host = Benches::new();
    let args: CommandArgs = [("path".to_string(), json!(path.display().to_string()))]
        .into_iter()
        .collect();
    assert!(scripting::Host::call(&mut host, "sketch.import_dxf", args).is_err());
    assert!(host.document.bodies().is_empty(), "no body made for it");
}

#[test]
fn arcs_and_circles_import_as_sketch_arcs_and_circles() {
    let text = dxf(&[
        ("0", "CIRCLE"),
        ("8", "0"),
        ("10", "0.0"),
        ("20", "0.0"),
        ("40", "5.0"),
        ("0", "ARC"),
        ("8", "0"),
        ("10", "20.0"),
        ("20", "0.0"),
        ("40", "4.0"),
        ("50", "0.0"),
        ("51", "90.0"),
        // A closed LWPOLYLINE of two half-circle bulges: a slot end to end.
        ("0", "LWPOLYLINE"),
        ("8", "0"),
        ("90", "2"),
        ("70", "1"),
        ("10", "40.0"),
        ("20", "0.0"),
        ("42", "1.0"),
        ("10", "50.0"),
        ("20", "0.0"),
        ("42", "1.0"),
    ]);
    let path = dxf_file("round.dxf", &text);
    let mut host = Benches::new();
    let args: CommandArgs = [("path".to_string(), json!(path.display().to_string()))]
        .into_iter()
        .collect();
    let id = scripting::Host::call(&mut host, "sketch.import_dxf", args).unwrap();
    let sketch = host.sketch(id.as_str().unwrap());

    let circles: Vec<f64> = sketch
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::Circle(c) => Some(c.radius),
            _ => None,
        })
        .collect();
    assert_eq!(circles, vec![5.0]);
    let arcs: Vec<f64> = sketch
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::Arc(a) => Some(a.radius),
            _ => None,
        })
        .collect();
    assert_eq!(arcs.len(), 3, "the arc and the slot's two halves");
    assert!(arcs.iter().all(|r| *r == 4.0 || *r == 5.0), "{arcs:?}");
    // Circle, and the slot closed on its two bulges; the lone arc is open.
    let mut closed_only = sketch.clone();
    for g in &sketch.geometry {
        if let GeometryElement::Arc(a) = g
            && a.radius == 4.0
        {
            closed_only.set_construction(a.id, true);
        }
    }
    assert_eq!(
        sketch_model::profile::extract_wires(&closed_only)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_polyline_header_point_is_not_a_vertex() {
    // An R12 POLYLINE carries a point of its own (its elevation in 30),
    // written as zeros; only the VERTEX entities are the curve.
    let mut e: Vec<(&str, &str)> = vec![
        ("0", "POLYLINE"),
        ("8", "0"),
        ("66", "1"),
        ("10", "0.0"),
        ("20", "0.0"),
        ("30", "0.0"),
        ("70", "0"),
    ];
    for (x, y) in [("5.0", "5.0"), ("15.0", "5.0")] {
        e.extend([("0", "VERTEX"), ("8", "0"), ("10", x), ("20", y)]);
    }
    e.push(("0", "SEQEND"));
    let path = dxf_file("header.dxf", &dxf(&e));
    let mut host = Benches::new();
    let args: CommandArgs = [("path".to_string(), json!(path.display().to_string()))]
        .into_iter()
        .collect();
    let id = scripting::Host::call(&mut host, "sketch.import_dxf", args).unwrap();
    let sketch = host.sketch(id.as_str().unwrap());
    assert_eq!(lines(&sketch).len(), 1, "one segment, (5, 5) to (15, 5)");
}

/// Exported in inches, a sketch's DXF declares them and keeps its parts on
/// their layers: the circle as itself, the construction dashed, the
/// picture's edges, and its text with the traceability line as text; read
/// back as a sketch, the circle is its size again in millimetres.
#[test]
fn a_sketch_exports_as_layered_dxf_that_imports_back_to_scale() {
    let dir = dxf_file("sheet.dxf", "").parent().unwrap().to_path_buf();
    let png = dir.join("square.png");
    image::GrayImage::from_fn(100, 100, |x, y| {
        image::Luma([if (25..75).contains(&x) && (25..75).contains(&y) {
            20
        } else {
            230
        }])
    })
    .save(&png)
    .unwrap();
    let mut host = Benches::new();
    let call = |host: &mut Benches, id: &str, args: serde_json::Value| {
        let args: CommandArgs = serde_json::from_value(args).unwrap();
        scripting::Host::call(host, id, args).unwrap()
    };
    let s = call(&mut host, "sketch.new", json!({"plane": "XY"}));
    let s = s.as_str().unwrap().to_string();
    call(
        &mut host,
        "sketch.circle",
        json!({"sketch": s, "x": 0, "y": 0, "radius": 25.4}),
    );
    call(
        &mut host,
        "sketch.line",
        json!({"sketch": s, "x1": -30, "y1": 0, "x2": 30, "y2": 0}),
    );
    call(
        &mut host,
        "sketch.text",
        json!({"sketch": s, "text": "M4", "at": [0, -40]}),
    );
    call(
        &mut host,
        "sketch.image",
        json!({"sketch": s, "path": png.display().to_string()}),
    );
    let data = host.document.get_feature_data(feature(&s)).unwrap();
    let mut sketch = SketchFeature::from_json(data).unwrap();
    let controls = [[0.0, 25.4], [25.4, 25.4], [25.4, 0.0]].map(|[x, y]| {
        sketch
            .sketch
            .add_geometry(GeometryElement::Point(sketch_model::sketch::Point::new(
                sketch_model::sketch::Vec2D::new(x, y),
            )))
    });
    let mut quarter = sketch_model::sketch::BSpline::new(controls.to_vec(), false);
    quarter.degree = 2;
    quarter.weights = vec![1.0, std::f64::consts::FRAC_1_SQRT_2, 1.0];
    sketch
        .sketch
        .add_geometry(GeometryElement::BSpline(quarter));
    let axis = lines(&sketch.sketch)[0].id;
    sketch.sketch.set_construction(axis, true);
    sketch.sketch.images[0].scale = sketch_model::sketch::ImageScale::Calibrated {
        by: "a distance".into(),
    };
    host.document
        .update_feature_data(feature(&s), sketch.to_json())
        .unwrap();

    let path = dir.join("sheet.dxf");
    let out = call(
        &mut host,
        "sketch.export_dxf",
        json!({"sketch": s, "path": path.display().to_string(), "units": "inch"}),
    );
    assert_eq!(out["construction"], 1, "{out}");
    assert!(
        out["edges"].as_u64().unwrap() >= 1,
        "the square's edge: {out}"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    let drawing = kernel_ogeom::dxf::read_dxf(&text).unwrap();
    assert_eq!(drawing.unit_mm, Some(25.4));
    let circle = drawing
        .curves
        .iter()
        .find(|c| matches!(c.shape, kernel_api::DrawingShape::Circle { .. }))
        .expect("the circle written as a circle");
    assert_eq!(circle.layer, "ELEMENTS");
    assert!(!circle.hidden);
    assert!(
        matches!(circle.shape, kernel_api::DrawingShape::Circle { radius, .. } if (radius - 1.0).abs() < 1e-12)
    );
    let on = |layer: &str| {
        drawing
            .curves
            .iter()
            .filter(|c| c.layer == layer)
            .collect::<Vec<_>>()
    };
    assert!(on("CONSTRUCTION").iter().all(|c| c.hidden) && on("CONSTRUCTION").len() == 1);
    assert!(on("PICTURE_EDGES").iter().all(|c| c.hidden) && !on("PICTURE_EDGES").is_empty());
    let notes: Vec<&str> = drawing
        .texts
        .iter()
        .filter(|t| t.layer == "NOTES")
        .map(|t| t.text.as_str())
        .collect();
    assert!(notes.contains(&"M4"), "{notes:?}");
    let trace = notes
        .iter()
        .find(|t| t.starts_with("Sketch"))
        .expect("a traceability line");
    assert!(
        trace.contains("1:1 in inch") && trace.contains("mm/px (calibrated by a distance)"),
        "{trace}"
    );

    let back = call(
        &mut host,
        "sketch.import_dxf",
        json!({"path": path.display().to_string()}),
    );
    let read = host.sketch(back.as_str().unwrap());
    let quarter = read
        .geometry
        .iter()
        .find_map(|g| match g {
            GeometryElement::BSpline(b) => Some(b),
            _ => None,
        })
        .expect("editable rational quarter circle");
    assert!(!read.is_construction(quarter.id));
    let mid = quarter.points(&read, 2).unwrap()[1];
    let expected = 25.4 * std::f64::consts::FRAC_1_SQRT_2;
    assert!(
        (mid.x - expected).abs() < 1e-9 && (mid.y - expected).abs() < 1e-9,
        "{mid:?}"
    );
    let radii: Vec<f64> = read
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::Circle(c) => Some(c.radius),
            _ => None,
        })
        .collect();
    assert!(radii.iter().any(|r| (r - 25.4).abs() < 1e-9), "{radii:?}");
}
