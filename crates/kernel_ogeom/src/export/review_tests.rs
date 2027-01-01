use super::*;
use ogeom::math::Frame;

fn body<'a>(name: &str, brep: Option<&'a [u8]>, mesh: &'a TriMesh) -> ExportBody<'a> {
    ExportBody {
        name: name.into(),
        brep,
        transform: None,
        mesh,
        finish: None,
        scale: None,
        rounds: None,
        colors: None,
    }
}

fn box_blob() -> Vec<u8> {
    let tol = tess::tolerances();
    let mut model = Model::with_tolerances(tol);
    let shape = ogeom::algo::make_box(&mut model, Frame::WORLD, (4.0, 6.0, 8.0), tol)
        .unwrap()
        .shape;
    tess::write_blob(&model, &shape).unwrap()
}

fn placed() -> [[f64; 4]; 4] {
    [
        [0.0, -1.0, 0.0, 30.0],
        [1.0, 0.0, 0.0, 20.0],
        [0.0, 0.0, 1.0, 10.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn corners(mesh: &TriMesh) -> Vec<[f32; 3]> {
    mesh.indices
        .iter()
        .map(|i| mesh.positions[*i as usize])
        .collect()
}

fn assert_stream(output: &Exported, reviews: &[ReviewMesh], format: ExportFormat) {
    assert_eq!(output.written, reviews.len());
    assert_eq!(
        output.triangles,
        reviews
            .iter()
            .map(|r| r.mesh.indices.len() / 3)
            .sum::<usize>()
    );
    match format {
        ExportFormat::Stl => {
            let count = u32::from_le_bytes(output.bytes[80..84].try_into().unwrap());
            assert_eq!(count as usize, output.triangles);
            let mut written: Vec<[f32; 3]> = Vec::new();
            for triangle in output.bytes[84..].as_chunks::<50>().0 {
                for vertex in 0..3 {
                    written.push(std::array::from_fn(|axis| {
                        let at = 12 + vertex * 12 + axis * 4;
                        f32::from_le_bytes(triangle[at..at + 4].try_into().unwrap())
                    }));
                }
            }
            let preview: Vec<_> = reviews.iter().flat_map(|r| corners(&r.mesh)).collect();
            assert_eq!(written, preview);
        }
        ExportFormat::ThreeMf => {
            let read = ogeom::io::read_3mf(&output.bytes, tess::tolerances()).unwrap();
            assert_eq!(read.objects.len(), reviews.len());
            for (object, review) in read.objects.iter().zip(reviews) {
                let written: Vec<[f32; 3]> = object
                    .mesh
                    .triangles
                    .iter()
                    .flat_map(|t| {
                        t.map(|i| {
                            object.mesh.positions[i as usize]
                                .to_array()
                                .map(|c| c as f32)
                        })
                    })
                    .collect();
                assert_eq!(written, corners(&review.mesh));
            }
        }
        _ => unreachable!(),
    }
}

#[test]
fn review_matches_bytes_after_finish_placement_scale_welding_and_material_grouping() {
    let blob = box_blob();
    let empty = TriMesh::default();
    // Loose tetrahedron corners exercise welding independently of solid meshing.
    let tetra = TriMesh {
        positions: vec![
            [0., 0., 0.],
            [0., 2., 0.],
            [2., 0., 0.],
            [0., 0., 0.],
            [2., 0., 0.],
            [0., 0., 2.],
            [0., 0., 0.],
            [0., 0., 2.],
            [0., 2., 0.],
            [2., 0., 0.],
            [0., 2., 0.],
            [0., 0., 2.],
        ],
        indices: (0..12).collect(),
        faces: vec![0, 1, 0, 1],
        ..Default::default()
    };
    let finish = |mut mesh: TriMesh| {
        for point in &mut mesh.positions {
            point[2] += 1.0;
        }
        mesh
    };
    let mut modified = body("modified", Some(&blob), &empty);
    modified.finish = Some(&finish);
    modified.transform = Some(placed());
    modified.scale = Some([2.0, 1.0, 1.0]);
    let mut painted = body("tetra", None, &tetra);
    painted.colors = Some(ExportColors {
        body: [1.0, 0.0, 0.0],
        faces: vec![(1, [0.0, 1.0, 0.0])],
        material: Some("PLA".into()),
    });
    let bodies = [body("empty", None, &empty), modified, painted];
    for format in [ExportFormat::Stl, ExportFormat::ThreeMf] {
        let detail = TessellationSettings::default();
        let regular = export_with_metadata(&bodies, &[], &[], &[], format, &detail).unwrap();
        let (output, reviews) = export_for_review(&bodies, &[], &[], &[], format, &detail).unwrap();
        assert_eq!(output.bytes, regular.bytes);
        assert_stream(&output, &reviews, format);
        assert_eq!(
            reviews.iter().map(|r| r.index).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            reviews[0].mesh.bounds(),
            Some(([21., 20., 11.], [33., 24., 19.]))
        );
        assert_eq!(reviews[1].mesh.positions.len(), 4);
        assert!(reviews.iter().all(|r| r.deviation_mm.is_none()));
        if format == ExportFormat::ThreeMf {
            let read = ogeom::io::read_3mf(&output.bytes, tess::tolerances()).unwrap();
            assert_eq!(read.objects[1].volumes.len(), 2);
        }
    }
}

#[test]
fn review_measures_curved_chords_and_planar_faces_in_the_placed_frame() {
    let tol = tess::tolerances();
    let mut model = Model::with_tolerances(tol);
    let cylinder = ogeom::algo::make_cylinder(&mut model, Frame::WORLD, 10.0, 5.0, tol)
        .unwrap()
        .shape;
    let cylinder = tess::write_blob(&model, &cylinder).unwrap();
    let block = box_blob();
    let empty = TriMesh::default();
    let mut round = body("round", Some(&cylinder), &empty);
    round.transform = Some(placed());
    let mut planar = body("planar", Some(&block), &empty);
    planar.transform = Some(placed());
    let bodies = [round, planar];
    let detail = TessellationSettings {
        linear_deflection_mode: kernel_api::LinearDeflectionMode::AbsoluteMm,
        chord_tolerance: 0.2,
        angular_tolerance_deg: 45.0,
        ..Default::default()
    };
    let (output, reviews) =
        export_for_review(&bodies, &[], &[], &[], ExportFormat::Stl, &detail).unwrap();
    assert_stream(&output, &reviews, ExportFormat::Stl);
    let measured = reviews[0].deviation_mm.expect("exact cylinder distance");
    assert!(measured > 1e-4 && measured < 0.5, "measured {measured}");
    assert!(reviews[1].deviation_mm.expect("exact planar distance") < 1e-6);
    // Independent analytic distance to the capped cylinder: the minimum of
    // its cylindrical wall and its two circular end faces.
    let mesh = &reviews[0].mesh;
    let mut analytic = 0.0_f64;
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] =
            std::array::from_fn::<_, 3, _>(|k| mesh.positions[t[k] as usize].map(f64::from));
        for p in [
            a,
            b,
            c,
            std::array::from_fn(|k| (a[k] + b[k]) / 2.0),
            std::array::from_fn(|k| (b[k] + c[k]) / 2.0),
            std::array::from_fn(|k| (c[k] + a[k]) / 2.0),
            std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0),
        ] {
            let radius = (p[0] - 30.0).hypot(p[1] - 20.0);
            let z = p[2] - 10.0;
            let radial_excess = (radius - 10.0).max(0.0);
            let wall = (radius - 10.0).abs().hypot((-z).max(z - 5.0).max(0.0));
            let end = z.abs().min((z - 5.0).abs()).hypot(radial_excess);
            analytic = analytic.max(wall.min(end));
        }
    }
    assert!(
        (measured - analytic).abs() < 1e-5,
        "{measured} vs {analytic}"
    );
}

#[test]
fn round_compensation_is_reviewed_but_not_reported_as_chord_deviation() {
    let tol = tess::tolerances();
    let mut model = Model::with_tolerances(tol);
    let shape = ogeom::algo::make_cylinder(&mut model, Frame::WORLD, 3.0, 5.0, tol)
        .unwrap()
        .shape;
    let blob = tess::write_blob(&model, &shape).unwrap();
    let empty = TriMesh::default();
    let mut compensated = body("boss", Some(&blob), &empty);
    compensated.rounds = Some([0.0, 0.4]);
    compensated.transform = Some(placed());
    let (output, reviews) = export_for_review(
        &[compensated],
        &[],
        &[],
        &[],
        ExportFormat::Stl,
        &TessellationSettings::default(),
    )
    .unwrap();
    assert_stream(&output, &reviews, ExportFormat::Stl);
    assert!(reviews[0].deviation_mm.is_none());
    let radius = reviews[0]
        .mesh
        .positions
        .iter()
        .map(|p| (f64::from(p[0]) - 30.0).hypot(f64::from(p[1]) - 20.0))
        .fold(0.0_f64, f64::max);
    assert!((radius - 3.4).abs() < 1e-5, "{radius}");
}

#[test]
fn open_exact_faces_and_individually_modified_solids_have_no_deviation_claim() {
    let blob = box_blob();
    let (model, solid) = tess::read_blob(&blob).unwrap();
    let faces = ogeom::topo::explore_unique(&model, &solid, ogeom::topo::ShapeType::Face).unwrap();
    let open = tess::write_blob(&model, &faces[0]).unwrap();
    let empty = TriMesh::default();
    let finish = |mesh| mesh;
    let mut finished = body("finished", Some(&blob), &empty);
    finished.finish = Some(&finish);
    let mut scaled = body("scaled", Some(&blob), &empty);
    scaled.scale = Some([1.1, 1.0, 1.0]);
    let bodies = [body("open", Some(&open), &empty), finished, scaled];
    let (output, reviews) = export_for_review(
        &bodies,
        &[],
        &[],
        &[],
        ExportFormat::Stl,
        &TessellationSettings::default(),
    )
    .unwrap();
    assert_stream(&output, &reviews, ExportFormat::Stl);
    assert_eq!(reviews.len(), 3);
    assert!(reviews.iter().all(|review| review.deviation_mm.is_none()));
}

#[test]
fn exact_review_returns_the_written_model_without_meshes() {
    let blob = box_blob();
    let empty = TriMesh::default();
    let bodies = [body("exact", Some(&blob), &empty)];
    for format in [
        ExportFormat::Step,
        ExportFormat::StepNurbs,
        ExportFormat::Iges,
        ExportFormat::IgesFaces,
    ] {
        let (output, reviews) = export_for_review(
            &bodies,
            &[],
            &[],
            &[],
            format,
            &TessellationSettings::default(),
        )
        .unwrap();
        assert!(reviews.is_empty());
        assert_eq!(output.written, 1);
        assert_eq!(output.triangles, 0);
        assert!(!output.bytes.is_empty());
        if matches!(format, ExportFormat::Step | ExportFormat::StepNurbs) {
            assert!(output.bytes.starts_with(b"ISO-10303-21;"));
        } else {
            assert!(
                std::str::from_utf8(&output.bytes)
                    .unwrap()
                    .lines()
                    .any(|line| line.as_bytes().get(72) == Some(&b'S'))
            );
        }
    }
}
