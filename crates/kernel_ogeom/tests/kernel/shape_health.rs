//! Every imported body carries the kernel checker's verdict, and a body's
//! snapshot can be run through the kernel's repair.

use kernel_api::{ImportedModel, TessellationSettings};
use kernel_ogeom::OgeomKernel;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn import(name: &str) -> (OgeomKernel, ImportedModel) {
    if name == "drive_frame_upper.step" {
        return (OgeomKernel::new(), crate::real_part().clone());
    }
    let kernel = OgeomKernel::new();
    let model = kernel
        .import_step(&fixture(name), &TessellationSettings::default())
        .expect("fixture imports");
    (kernel, model)
}

#[test]
fn a_clean_file_checks_clean() {
    let (_, model) = import("box_native.step");
    assert!(!model.bodies.is_empty());
    for body in &model.bodies {
        let health = body.health.as_ref().expect("every body is checked");
        assert_eq!(health.broken, 0, "{}", health.describe());
        assert!(!health.repaired);
    }
}

/// A box is a measure its own bounds can check.
#[test]
fn a_box_measures_its_volume_area_and_centre() {
    let (mut kernel, model) = import("box_native.step");
    let body = model.bodies.first().expect("one body");
    let props = kernel
        .physical_properties(&body.brep_blob)
        .expect("a closed box measures");
    let (lo, hi) = body.bounds_mm.expect("bounds");
    let size: Vec<f64> = (0..3).map(|i| f64::from(hi[i] - lo[i])).collect();
    let volume = size[0] * size[1] * size[2];
    let area = 2.0 * (size[0] * size[1] + size[1] * size[2] + size[0] * size[2]);
    assert!(!props.approximate, "flat faces have a closed form");
    let got = props.volume_mm3.expect("a closed box has a volume");
    assert!(
        (got - volume).abs() < 1e-3 * volume,
        "volume {got} vs {volume}"
    );
    assert!(
        (props.area_mm2 - area).abs() < 1e-3 * area,
        "area {} vs {area}",
        props.area_mm2
    );
    for i in 0..3 {
        let mid = f64::from(lo[i] + hi[i]) / 2.0;
        assert!((props.centre_mm[i] - mid).abs() < 1e-3, "centre axis {i}");
    }
}

/// An IGES file's colours come in as a STEP file's do: the box written
/// as IGES grey with one face red imports with that face red and every
/// other face grey.
#[test]
fn an_iges_files_face_colours_come_in() {
    use ogeom::doc::{Colour, ProductKind};
    use ogeom::topo::{Filter, ShapeType, explore};
    let step_text = std::fs::read_to_string(fixture("box_native.step")).expect("fixture");
    let tol = ogeom::core::Tolerances::millimetres();
    let mut read = ogeom::io::step::read_step(&step_text, tol).expect("fixture reads");
    let document = &mut read.document;
    let part = document
        .roots()
        .into_iter()
        .flat_map(|root| document.occurrences_of(root).unwrap_or_default())
        .map(|o| o.part)
        .next()
        .expect("the box is a part");
    let Some(ProductKind::Part { shape }) = document.get(part).map(|p| p.kind.clone()) else {
        panic!("the box's product holds its shape");
    };
    let faces = explore(document.model(), &shape, Filter::OfType(ShapeType::Face)).unwrap();
    let (grey, red) = ([0.5, 0.5, 0.5], [1.0, 0.0, 0.0]);
    let colour = |[r, g, b]: [f64; 3]| Colour { r, g, b, a: 1.0 };
    document.set_colour(&shape, colour(grey));
    document.set_colour(&faces[0], colour(red));
    let iges_text = ogeom::io::write_iges(document, tol).expect("the box writes as IGES");
    let dir = std::env::temp_dir().join(format!("printcad_iges_colours_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("staging folder");
    let path = dir.join("model.igs");
    std::fs::write(&path, iges_text).expect("staged");
    let imported = OgeomKernel::new()
        .import_step(&path, &TessellationSettings::default())
        .expect("the IGES file imports");
    let _ = std::fs::remove_dir_all(&dir);

    let colours = &imported.bodies[0].face_colors;
    assert_eq!(colours.len(), faces.len(), "{colours:?}");
    let near = |a: [f32; 3], b: [f64; 3]| (0..3).all(|k| (f64::from(a[k]) - b[k]).abs() < 0.01);
    assert_eq!(
        colours.iter().filter(|c| near(**c, red)).count(),
        1,
        "{colours:?}"
    );
    assert_eq!(
        colours.iter().filter(|c| near(**c, grey)).count(),
        faces.len() - 1,
        "{colours:?}"
    );
}

/// An IGES file imports through the same path as STEP: the bundled box,
/// written out as IGES by the kernel, comes back as one body of the same
/// size, checked like any other. A deck placing that file 50 up through
/// an external reference finds it beside itself and brings the box there.
#[test]
fn an_iges_file_imports_like_a_step_file() {
    let step_text = std::fs::read_to_string(fixture("box_native.step")).expect("fixture");
    let tol = ogeom::core::Tolerances::millimetres();
    let read = ogeom::io::step::read_step(&step_text, tol).expect("fixture reads");
    let iges_text = ogeom::io::write_iges(&read.document, tol).expect("the box writes as IGES");
    // The writer names its deck `model.igs`, the name a reference finds it by.
    let dir = std::env::temp_dir().join(format!("printcad_iges_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("staging folder");
    let path = dir.join("model.igs");
    std::fs::write(&path, iges_text).expect("staged");
    let assembly = dir.join("assembly.igs");
    std::fs::write(&assembly, referencing_deck("model.igs", 50.0)).expect("staged");

    let kernel = OgeomKernel::new();
    let from_iges = kernel
        .import_step(&path, &TessellationSettings::default())
        .expect("the IGES file imports");
    let placed = kernel
        .import_step(&assembly, &TessellationSettings::default())
        .expect("the referencing deck imports");
    let _ = std::fs::remove_dir_all(&dir);
    let (_, from_step) = import("box_native.step");

    assert_eq!(from_iges.bodies.len(), from_step.bodies.len());
    let (a, b) = (&from_iges.bodies[0], &from_step.bodies[0]);
    let (ia, ib) = (a.bounds_mm.expect("bounds"), b.bounds_mm.expect("bounds"));
    for axis in 0..3 {
        assert!((ia.0[axis] - ib.0[axis]).abs() < 1e-3, "min {axis}");
        assert!((ia.1[axis] - ib.1[axis]).abs() < 1e-3, "max {axis}");
    }
    assert!(!a.mesh.indices.is_empty(), "the IGES body draws");
    assert!(a.health.is_some(), "the IGES body is checked");

    assert_eq!(placed.bodies.len(), 1, "the referenced box is the body");
    let ip = placed.bodies[0].bounds_mm.expect("bounds");
    for axis in 0..3 {
        let lift = if axis == 2 { 50.0 } else { 0.0 };
        assert!((ip.0[axis] - ia.0[axis] - lift).abs() < 1e-3, "min {axis}");
        assert!((ip.1[axis] - ia.1[axis] - lift).abs() < 1e-3, "max {axis}");
    }
}

/// A millimetre IGES deck holding nothing but an external reference to the
/// whole of `file` (416, form 1) and the instance placing it `up` along Z
/// (408).
fn referencing_deck(file: &str, up: f64) -> String {
    let record = |body: &str, section: char, seq: usize| format!("{body:<72}{section}{seq:>7}\n");
    let mut out = record("external reference", 'S', 1);
    out += &record(
        "1H,,1H;,4Htest,12Hassembly.igs,4Htest,4Htest,32,38,6,308,15,4Htest,",
        'G',
        1,
    );
    out += &record(
        "1.0,2,2HMM,1,0.01,15H20261030.120000,1D-06,10.0,2Hme,",
        'G',
        2,
    );
    out += &record("4Hhere,11,0,15H20261030.120000;", 'G', 3);
    let params = [
        format!("416,{}H{file};", file.len()),
        format!("408,1,0.,0.,{up:?},1.;"),
    ];
    // The reference is owned by the instance (subordinate switch 01).
    let entries = [(416, "00010000"), (408, "00000000")];
    let mut directory = String::new();
    let mut parameters = String::new();
    for (i, ((kind, status), text)) in entries.iter().zip(&params).enumerate() {
        let de = 2 * i + 1;
        let first = format!(
            "{kind:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{status}",
            i + 1,
            0,
            0,
            0,
            0,
            0,
            0
        );
        directory += &record(&first, 'D', de);
        let second = format!(
            "{kind:>8}{:>8}{:>8}{:>8}{:>8}",
            0,
            0,
            1,
            if *kind == 416 { 1 } else { 0 }
        );
        directory += &record(&second, 'D', de + 1);
        parameters += &format!("{text:<64}{de:>8}P{:>7}\n", i + 1);
    }
    out += &directory;
    out += &parameters;
    out + &record(&format!("S{:>7}G{:>7}D{:>7}P{:>7}", 1, 3, 4, 2), 'T', 1)
}

/// The fixture written as IGES by the kernel, staged to a temp file of its
/// own: tests run side by side, and each removes its file when done.
fn fixture_as_iges(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static STAGED: AtomicUsize = AtomicUsize::new(0);
    let n = STAGED.fetch_add(1, Ordering::Relaxed);
    let tol = ogeom::core::Tolerances::millimetres();
    let text = std::fs::read_to_string(fixture(name)).expect("fixture");
    let read = ogeom::io::step::read_step(&text, tol).expect("fixture reads");
    let iges = ogeom::io::write_iges(&read.document, tol).expect("fixture writes as IGES");
    let path = std::env::temp_dir().join(format!(
        "printcad_{}_{}_{n}.igs",
        name.replace('.', "_"),
        std::process::id()
    ));
    std::fs::write(&path, iges).expect("staged");
    path
}

/// Repair names a swept face for what it is: a cylinder written as a
/// revolved line comes back a drum, so a bore brings its axis and the
/// solid measures exactly.
#[test]
fn repair_names_a_swept_drum_as_a_cylinder() {
    use ogeom::core::{OgeomResult, Tolerances};
    use ogeom::geom::{Curve, LineCurve, RevolutionSurface, Surface as _, SurfaceGeometry};
    use ogeom::math::{Axis, Frame};
    use ogeom::topo::Model;
    const T: Tolerances = Tolerances::millimetres();

    // A drum restated as the revolution of its ruling.
    let as_revolution = |s: &SurfaceGeometry| -> OgeomResult<Option<(SurfaceGeometry, bool)>> {
        let SurfaceGeometry::Cylinder(c) = s else {
            return Ok(None);
        };
        let (lo, hi) = c.domain().1;
        let f = c.cylinder().frame();
        let ruling = Axis {
            location: f.origin() + f.x().vector() * c.cylinder().radius(),
            direction: f.z(),
        };
        let axis = Axis {
            location: f.origin(),
            direction: f.z(),
        };
        let revolved: SurfaceGeometry = RevolutionSurface::new(
            LineCurve::over(ruling, lo, hi)?.into(),
            axis,
            core::f64::consts::TAU,
        )?
        .into();
        Ok(Some((revolved, false)))
    };
    let keep = |_: &Curve, _: (f64, f64)| -> OgeomResult<Option<(Curve, (f64, f64))>> { Ok(None) };
    let mut model = Model::new();
    let drum = ogeom::algo::make_cylinder(&mut model, Frame::WORLD, 2.0, 5.0, T)
        .unwrap()
        .shape;
    let swept = ogeom::algo::restate_geometry(&mut model, &drum, &as_revolution, &keep, T)
        .unwrap()
        .shape;
    let blob = ogeom::io::native::write(
        &model,
        std::slice::from_ref(&swept),
        ogeom::io::native::WriteOptions {
            triangulations: false,
        },
    )
    .unwrap()
    .into_bytes();

    let mut kernel = OgeomKernel::new();
    let before = kernel.physical_properties(&blob).unwrap();
    let repaired = kernel
        .repair_brep(&blob, &[], &TessellationSettings::default())
        .expect("the drum repairs");
    assert!(
        repaired.mended.iter().any(|m| m.contains("swept face")),
        "{:?}",
        repaired.mended
    );
    assert!(
        repaired
            .mesh
            .face_surfaces
            .iter()
            .any(|s| matches!(s, kernel_api::FaceSurface::Cylinder { .. })),
        "{:?}",
        repaired.mesh.face_surfaces
    );
    let after = kernel.physical_properties(&repaired.brep_blob).unwrap();
    let want = core::f64::consts::PI * 4.0 * 5.0;
    assert!(!after.approximate);
    assert!(
        (after.volume_mm3.unwrap() - want).abs() < 1e-9,
        "{after:?} (was {before:?})"
    );
}

/// A 10 mm cube with a 2 mm void at (4, 4, 4) whose faces are placed by a
/// location, as an assembly part's are, its faces and its shell both
/// written reversed (as some exporters do): the two reversals cancel, so
/// the void reads the right way out where it stands, measures as a void,
/// and a repair leaves it there.
#[test]
fn a_located_void_written_reversed_twice_reads_where_it_stands() {
    let blob = cube_with_inside_out_void();
    let mut kernel = OgeomKernel::new();
    let repaired = kernel
        .repair_brep(&blob, &[], &TessellationSettings::default())
        .unwrap();
    let read = kernel.physical_properties(&blob).unwrap();
    assert!((read.volume_mm3.unwrap() - 992.0).abs() < 1e-6, "{read:?}");
    assert_eq!(repaired.health.broken, 0, "{}", repaired.health.describe());
    let props = kernel.physical_properties(&repaired.brep_blob).unwrap();
    let volume = props.volume_mm3.unwrap();
    assert!((volume - 992.0).abs() < 1e-6, "{volume}");
    // The void stays in the middle, so the centre does too; a void moved to
    // the corner pulls it away.
    for c in props.centre_mm {
        assert!((c - 5.0).abs() < 1e-6, "{:?}", props.centre_mm);
    }
}

/// A 10 mm cube with a 2 mm void at (4, 4, 4) as a snapshot: the void's
/// faces drawn at the origin and placed by a location, as an assembly
/// part's are, facing into the box and their shell marked reversed as well,
/// so the void faces into the material (as some exporters write it).
fn cube_with_inside_out_void() -> Vec<u8> {
    use ogeom::core::Tolerances;
    use ogeom::math::{Frame, Transform, Vector};
    use ogeom::topo::{Filter, Location, Model, ShapeType, explore};

    let tol = Tolerances::millimetres();
    let mut model = Model::new();
    let shell_of = |model: &Model, shape| {
        explore(model, shape, Filter::OfType(ShapeType::Shell)).unwrap()[0].clone()
    };
    let outer = ogeom::algo::make_box(&mut model, Frame::WORLD, (10.0, 10.0, 10.0), tol)
        .unwrap()
        .shape;
    let local = ogeom::algo::make_box(&mut model, Frame::WORLD, (2.0, 2.0, 2.0), tol)
        .unwrap()
        .shape;
    let place = Location::of(model.add_datum(Transform::translation(Vector::new(4.0, 4.0, 4.0))));
    let faces: Vec<_> = explore(
        &model,
        &shell_of(&model, &local),
        Filter::OfType(ShapeType::Face),
    )
    .unwrap()
    .into_iter()
    .map(|f| f.reversed().moved(&place))
    .collect();
    let void = model.add_shell(&faces).unwrap().reversed();
    let outer_shell = shell_of(&model, &outer);
    let solid = ogeom::algo::make_solid(&mut model, &[outer_shell, void])
        .unwrap()
        .shape;
    ogeom::io::native::write(
        &model,
        std::slice::from_ref(&solid),
        ogeom::io::native::WriteOptions {
            triangulations: false,
        },
    )
    .unwrap()
    .into_bytes()
}

/// A 10 mm cube with a 2 mm cubic void at its middle, read from `name`:
/// what the checker says and the volume.
fn void_fixture(name: &str) -> (kernel_api::ShapeHealth, f64) {
    let (mut kernel, model) = import(name);
    let body = &model.bodies[0];
    let volume = kernel
        .physical_properties(&body.brep_blob)
        .unwrap()
        .volume_mm3
        .unwrap();
    (body.health.clone().unwrap(), volume)
}

/// A STEP solid with a void, written as the standard has it, imports as
/// the cube with a hole: the void subtracts and nothing is broken.
#[test]
fn a_step_void_imports_as_a_void() {
    let (health, volume) = void_fixture("void_in_step.step");
    assert_eq!(health.broken, 0, "{}", health.describe());
    assert!((volume - 992.0).abs() < 1e-6, "{volume}");
}

/// The same void written the wrong way out, its faces into the void and
/// its shell marked reversed besides (as one exporter writes them), still
/// imports as the cube with a hole it plainly is.
#[test]
fn a_step_void_written_the_wrong_way_out_imports_as_a_void() {
    let (health, volume) = void_fixture("void_reversed_twice.step");
    assert_eq!(health.broken, 0, "{}", health.describe());
    assert!((volume - 992.0).abs() < 1e-6, "{volume}");
}

/// A solid with a void, exported to STEP and read back, keeps its void.
#[test]
fn a_void_survives_a_step_export() {
    use kernel_ogeom::export::{ExportBody, ExportFormat, export};
    let (_, model) = import("void_in_step.step");
    let body = &model.bodies[0];
    let out = export(
        &[ExportBody {
            name: "cube".into(),
            brep: Some(&body.brep_blob),
            transform: None,
            mesh: &body.mesh,
            finish: None,
            scale: None,
            rounds: None,
            colors: None,
        }],
        ExportFormat::Step,
        &TessellationSettings::default(),
    )
    .unwrap();
    let path = std::env::temp_dir().join(format!("printcad-void-{}.step", std::process::id()));
    std::fs::write(&path, &out.bytes).unwrap();
    let back = OgeomKernel::new()
        .import_step(&path, &TessellationSettings::default())
        .unwrap();
    let _ = std::fs::remove_file(&path);
    let volume = OgeomKernel::new()
        .physical_properties(&back.bodies[0].brep_blob)
        .unwrap()
        .volume_mm3
        .unwrap();
    assert!((volume - 992.0).abs() < 1e-6, "{volume}");
}

/// Every body of the fixture `name`, run through the kernel's repair,
/// hands back a mesh, its colours and a clean verdict.
fn repairs_clean(name: &str) {
    let (mut kernel, model) = import(name);
    for body in &model.bodies {
        let result = kernel
            .repair_brep(
                &body.brep_blob,
                &body.face_colors,
                &TessellationSettings::default(),
            )
            .expect("the repair runs");
        assert!(result.health.repaired);
        assert!(!result.mesh.indices.is_empty(), "the mended shape draws");
        assert!(!result.brep_blob.is_empty());
        assert_eq!(
            result.face_colors.len(),
            body.face_colors.len(),
            "no faces were sewn, so every face keeps its colour"
        );
        let before = body.health.as_ref().expect("checked on import");
        assert!(
            result.health.broken <= before.broken,
            "a repair never adds defects"
        );
        // Its tolerance containment findings among them.
        assert_eq!(result.health.broken, 0, "{}", result.health.describe());
    }
}

/// A box run through the repair; the real part's is the heavy test's.
#[test]
fn a_repair_of_a_box_hands_back_a_mesh_and_the_checker_s_verdict() {
    repairs_clean("box_native.step");
}

/// The fixture `name` written as IGES keeps every record 80 columns wide,
/// and imports back as as many bodies.
fn round_trips_through_iges(name: &str) {
    let path = fixture_as_iges(name);
    let text = std::fs::read_to_string(&path).expect("staged file");
    let back = OgeomKernel::new().import_step(&path, &TessellationSettings::default());
    let _ = std::fs::remove_file(&path);
    let long = text.lines().filter(|l| l.len() != 80).count();
    assert_eq!(long, 0, "{long} records are not 80 columns");
    let (_, from_step) = import(name);
    let back = back.expect("the IGES file imports");
    assert_eq!(back.bodies.len(), from_step.bodies.len());
}

/// A box written as IGES; the real part's is the heavy test's.
#[test]
fn a_box_round_trips_through_iges() {
    round_trips_through_iges("box_native.step");
}

/// A 10 mm square prism with one corner bevelled `bevel` across, as an
/// imported snapshot: its bevel's edges top and bottom are `bevel·√2`
/// long.
fn bevelled_prism(bevel: f64) -> Vec<u8> {
    use ogeom::core::Tolerances;
    use ogeom::geom::PlaneSurface;
    use ogeom::math::{Direction, Plane, Point, Vector};
    use ogeom::topo::{Filter, Model, ShapeType, explore};

    let tol = Tolerances::millimetres();
    let mut model = Model::new();
    let corners = [
        Point::new(0.0, 0.0, 0.0),
        Point::new(10.0, 0.0, 0.0),
        Point::new(10.0, 10.0 - bevel, 0.0),
        Point::new(10.0 - bevel, 10.0, 0.0),
        Point::new(0.0, 10.0, 0.0),
    ];
    let wire = ogeom::algo::make_polygon(&mut model, &corners, true, tol)
        .unwrap()
        .shape;
    let edges = explore(&model, &wire, Filter::OfType(ShapeType::Edge)).unwrap();
    let plane = PlaneSurface::new(Plane::through(Point::ORIGIN, Direction::Z));
    let face = ogeom::algo::make_face_with_pcurves(&mut model, plane.into(), &[edges], tol)
        .unwrap()
        .shape;
    let solid = ogeom::algo::make_prism(&mut model, &face, Vector::Z * 10.0, tol)
        .unwrap()
        .shape;
    ogeom::io::native::write(
        &model,
        std::slice::from_ref(&solid),
        ogeom::io::native::WriteOptions {
            triangulations: false,
        },
    )
    .unwrap()
    .into_bytes()
}

/// The repair collapses edges far shorter than the part is large: a
/// bevel 1 µm across on a 10 mm prism comes back with fewer edges, its
/// volume the bevelled prism's, and the log told.
#[test]
fn repair_collapses_edges_too_short_for_the_part() {
    let bevel = 1e-3;
    let blob = bevelled_prism(bevel);
    let edges = |blob: &[u8]| super::common::count_shapes(blob, ogeom::topo::ShapeType::Edge);
    assert_eq!(edges(&blob), 15);
    let result = OgeomKernel::new()
        .repair_brep(&blob, &[], &TessellationSettings::default())
        .expect("the repair runs");
    assert!(
        edges(&result.brep_blob) < 15,
        "{} edges",
        edges(&result.brep_blob)
    );
    assert!(
        result.mended.iter().any(|m| m.contains("short edge")),
        "{:?}",
        result.mended
    );
    let exact = 10.0 * (100.0 - bevel * bevel / 2.0);
    let got = super::common::volume(&result.brep_blob);
    assert!((got - exact).abs() <= 1e-4, "{got} against {exact}");
    assert_eq!(result.health.broken, 0, "{}", result.health.describe());
}

/// What needs a big model or a long build, compiled and run only with the
/// `heavy-tests` feature (`node scripts/test-budget.mjs --heavy`).
#[cfg(feature = "heavy-tests")]
mod heavy {
    use super::*;

    /// Every body of the bundled real part, a big model, run through the
    /// repair hands back a mesh, its colours and a clean verdict.
    #[test]
    fn a_repair_hands_back_a_mesh_and_the_checker_s_verdict() {
        repairs_clean("drive_frame_upper.step");
    }

    /// The bundled real part, a big model, imports with every body checked
    /// clean.
    #[test]
    fn a_well_formed_export_checks_clean() {
        let (_, model) = import("drive_frame_upper.step");
        for body in &model.bodies {
            let health = body.health.as_ref().expect("every body is checked");
            assert_eq!(health.broken, 0, "{}", health.describe());
        }
    }

    /// A clean part takes features: a pocket cut down through its middle.
    /// The part is the bundled real one, a big model.
    #[test]
    fn a_clean_imported_part_takes_a_pocket() {
        use kernel_api::{BooleanOp, Placement, PrimitiveKind, SolidOp};
        let (mut kernel, model) = import("drive_frame_upper.step");
        let body = &model.bodies[0];
        let (lo, hi) = body.bounds_mm.expect("bounds");
        let pocket = SolidOp::Primitive {
            kind: PrimitiveKind::Cylinder {
                radius: 2.0,
                height: f64::from(hi[2] - lo[2]) + 2.0,
                angle_deg: 360.0,
            },
            placement: Placement {
                origin: [
                    f64::from(lo[0] + hi[0]) / 2.0,
                    f64::from(lo[1] + hi[1]) / 2.0,
                    f64::from(lo[2]) - 1.0,
                ],
                ..Placement::default()
            },
            op: BooleanOp::Cut,
        };
        let base = SolidOp::Shape {
            brep: body.brep_blob.clone(),
        };
        let built = kernel
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(&[base, pocket], &TessellationSettings::default())
                    .tags(&[1, 2]),
            )
            .expect("the pocket is cut");
        assert!(!built.mesh.indices.is_empty());
    }

    /// The real part written as IGES keeps every record 80 columns wide, and
    /// imports back as as many bodies.
    #[test]
    fn a_real_part_round_trips_through_iges() {
        round_trips_through_iges("drive_frame_upper.step");
    }

    /// Every face of a body meshes on itself: the carriage, a big model, is
    /// a few centimetres across, and so is its mesh.
    #[test]
    fn a_body_meshes_within_its_own_extent() {
        let (_, model) = import("monolith_carriage.step");
        let body = model.bodies.first().expect("one body");
        let (lo, hi) = body.mesh.bounds().expect("the body draws");
        for axis in 0..3 {
            let size = hi[axis] - lo[axis];
            assert!(size < 150.0, "the mesh spans {size} mm along axis {axis}");
        }
    }
}
