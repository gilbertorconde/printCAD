//! The plan tests of holes: their sizes, seats, points and threads.

use super::*;
use crate::build::holes;

#[test]
fn hole_feature_emits_cut_circles() {
    let (mut doc, body, base_sketch) = doc_with_body_sketch();
    add(&mut doc, body, pad(base_sketch, 5.0), "Pad");

    let mut hole_sketch = Sketch::new("holes");
    for x in [2.0f64, 8.0] {
        let center =
            hole_sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, 2.5))));
        hole_sketch.add_geometry(GeometryElement::Circle(Circle::new(center, 1.0)));
    }
    let hole_sketch_id = add_sketch(&mut doc, body, hole_sketch);
    let counterbored = hole(hole_sketch_id, |h| {
        *h.depth = 4.0;
        *h.cut = HoleCut::Counterbore {
            diameter: 6.0,
            depth: 1.5,
        };
    });
    add(&mut doc, body, counterbored, "Hole");

    let plan = body_build_ops(&doc, body).unwrap();
    // Pad + hole drill + counterbore.
    assert_eq!(plan.ops.len(), 3);
    assert_eq!(plan.op_features[1], plan.op_features[2]);
    for op in &plan.ops[1..] {
        assert_eq!(boolean_of(op), BooleanOp::Cut);
        let SolidOp::Sweep { profile, .. } = op else {
            panic!("hole ops are sweeps");
        };
        assert_eq!(profile.wires.len(), 2, "one wire per hole center");
    }
}

/// An M6 hole 10 deep, its thread modeled `length` long or cleared
/// with `clearance`; the ops it makes.
fn m6_hole(
    threaded: bool,
    length: crate::feature::ThreadLength,
    clearance: Option<f32>,
) -> (DesignFeature, Vec<SolidOp>) {
    let (mut doc, body, base_sketch) = doc_with_body_sketch();
    add(&mut doc, body, pad(base_sketch, 20.0), "Pad");
    let sketch = points_sketch(&mut doc, body, &[(2.0, 2.5)]);
    let m6 = hole(sketch, |h| {
        *h.clearance = clearance;
        *h.thread_length = length;
        *h.depth = 10.0;
        *h.thread = Some(ThreadSpec::new(ThreadStandard::IsoMetricCoarse, "M6"));
        *h.threaded = threaded;
        *h.modeled_thread = threaded;
        *h.thread_depth = 4.0;
    });
    let ops = hole_ops(&doc, &m6).unwrap();
    (m6, ops)
}

/// A 5 mm hole at `sketch`'s points showing an M6 thread, as `edit`
/// changes it.
fn cosmetic_m6(sketch: FeatureId, edit: impl FnOnce(&mut HoleFields)) -> DesignFeature {
    hole(sketch, |h| {
        *h.diameter = 5.0;
        *h.thread = Some(ThreadSpec::new(ThreadStandard::IsoMetricCoarse, "M6"));
        *h.threaded = true;
        *h.cosmetic_thread = true;
        edit(h);
    })
}

/// The requested end, measured from the drilling plane.
fn thread_run(ops: &[SolidOp]) -> f64 {
    let Some(SolidOp::BoreThread { form, .. }) = ops.last() else {
        panic!("a bore thread")
    };
    form.length.expect("a blind hole")
}

#[test]
fn a_modeled_thread_runs_as_long_as_asked() {
    use crate::feature::ThreadLength;
    // M6 coarse: pitch 1.
    let given = thread_run(&m6_hole(true, ThreadLength::Given, None).1);
    let whole = thread_run(&m6_hole(true, ThreadLength::HoleDepth, None).1);
    let run_out = thread_run(&m6_hole(true, ThreadLength::RunOut, None).1);
    assert!((given - 4.0).abs() < 1e-9, "{given}");
    assert!((whole - 10.0).abs() < 1e-9, "{whole}");
    assert!((run_out - 7.0).abs() < 1e-9, "{run_out}");
}

/// A threaded metric hole drills the table's tap size, a clearance hole
/// the fit's size, or a clearance of its own in the fit's place.
#[test]
fn a_metric_hole_takes_its_size_from_the_table_or_a_clearance_of_its_own() {
    use crate::feature::ThreadLength;
    let (tapped, _) = m6_hole(true, ThreadLength::Given, None);
    assert!((hole_diameter(&tapped) - 5.0).abs() < 1e-6, "M6 tap drill");
    let (normal, _) = m6_hole(false, ThreadLength::Given, None);
    assert!(
        (hole_diameter(&normal) - 6.6).abs() < 1e-4,
        "ISO 273 normal"
    );
    let (own, _) = m6_hole(false, ThreadLength::Given, Some(6.3));
    assert!((hole_diameter(&own) - 6.3).abs() < 1e-6);
}

/// A cosmetic M6 thread down a 10 mm hole: a helix per hole of the
/// thread's 1 mm pitch, ten turns, just inside the 5 mm tap bore, and
/// its designation in the hole's name; none without the switch.
#[test]
fn a_cosmetic_thread_draws_a_helix_down_the_bore() {
    let (mut doc, body, _) = doc_with_body_sketch();
    let holes = points_sketch(&mut doc, body, &[(3.0, 4.0)]);
    let mut hole = cosmetic_m6(holes, |h| *h.depth = 10.0);
    assert_eq!(hole.cosmetic_thread().as_deref(), Some("M6"));
    let unadded = FeatureId(uuid::Uuid::nil());
    let lines = cosmetic_thread_lines(&doc, unadded, &hole);
    assert_eq!(lines.edges.len() / 2, 10 * holes::THREAD_SEGMENTS_PER_TURN);
    let bore = f64::from(hole_diameter(&hole)) * 0.5;
    for p in &lines.positions {
        let r = (f64::from(p[0]) - 3.0).hypot(f64::from(p[1]) - 4.0);
        assert!(
            r < bore && r > bore * 0.95,
            "just inside the bore: {r} of {bore}"
        );
        assert!((-10.0..=0.0).contains(&p[2]), "down the hole: {}", p[2]);
    }
    set_hole(&mut hole, |h| *h.cosmetic_thread = false);
    assert!(
        cosmetic_thread_lines(&doc, unadded, &hole)
            .positions
            .is_empty()
    );

    // The document keeps the thread once evaluated: its designation,
    // where its bore opens and which way it runs, until the hole
    // leaves the build.
    set_hole(&mut hole, |h| *h.cosmetic_thread = true);
    let id = add(&mut doc, body, hole.clone(), "Hole");
    let mut registry = core_document::DocumentService::default();
    registry
        .register_workbench(Box::new(crate::DesignWorkbench::default()))
        .unwrap();
    registry.evaluate(&mut doc);
    let threads = doc.derived().cosmetic_threads();
    assert_eq!(threads.len(), 1, "{threads:?}");
    let thread = &threads[0];
    assert_eq!((thread.feature, thread.body), (id, body));
    assert_eq!(thread.label(), "M6 thread");
    assert_eq!(thread.mouth, [3.0, 4.0, 0.0]);
    assert_eq!(thread.axis, [0.0, 0.0, -1.0]);
    assert!((thread.radius - f64::from(hole_diameter(&hole)) * 0.5).abs() < 1e-9);
    doc.set_feature_suppressed(id, true);
    registry.evaluate(&mut doc);
    assert!(
        doc.derived().cosmetic_threads().is_empty(),
        "a suppressed hole"
    );
}

/// A mirror or a pattern threads its copies of a threaded hole, across
/// a mirror cut to the same hand; a skipped copy has none, and a mirror
/// of the whole body takes the hole too.
#[test]
fn copies_of_a_threaded_hole_are_threaded() {
    use crate::feature::MirrorPlane;
    let (mut doc, body, _) = doc_with_body_sketch();
    let holes = points_sketch(&mut doc, body, &[(3.0, 4.0)]);
    let hole = add(
        &mut doc,
        body,
        cosmetic_m6(holes, |h| *h.depth = 10.0),
        "Hole",
    );
    let mirror = |originals: Vec<FeatureId>, skipped: Vec<u32>| DesignFeature::Mirrored {
        originals,
        plane: MirrorPlane::YZ,
        refine: false,
        boolean_tolerance: None,
        skipped,
    };
    let copy = add(&mut doc, body, mirror(vec![hole], vec![]), "Mirrored");
    let bores = threaded_bores_of(&doc, body, copy);
    assert_eq!(bores.len(), 1, "{bores:?}");
    assert_eq!((bores[0].hole, bores[0].mouth), (hole, [-3.0, 4.0, 0.0]));
    assert_eq!(bores[0].into, [0.0, 0.0, -1.0]);
    // Which way each helix turns about its bore, looking down it.
    let hand = |lines: &kernel_api::TriMesh, centre: [f64; 2]| {
        let at = |i: usize| {
            let p = lines.positions[i];
            (f64::from(p[0]) - centre[0], f64::from(p[1]) - centre[1])
        };
        let ((ax, ay), (bx, by)) = (at(0), at(1));
        (ax * by - ay * bx).signum()
    };
    let own = cosmetic_thread_lines(
        &doc,
        hole,
        &DesignFeature::from_json(doc.feature_values(hole).unwrap()).unwrap(),
    );
    let copied = copied_thread_lines(&doc, body, copy);
    assert_eq!(copied.edges.len(), own.edges.len());
    assert_eq!(
        hand(&copied, [-3.0, 4.0]),
        hand(&own, [3.0, 4.0]),
        "the same hand"
    );

    let skipped = add(&mut doc, body, mirror(vec![hole], vec![1]), "Skipped");
    assert!(threaded_bores_of(&doc, body, skipped).is_empty());
    let whole = add(&mut doc, body, mirror(vec![], vec![]), "Whole body");
    let bores = threaded_bores_of(&doc, body, whole);
    assert!(
        bores.iter().any(|b| b.mouth == [-3.0, 4.0, 0.0])
            && bores.iter().any(|b| b.mouth == [3.0, 4.0, 0.0]),
        "the hole and the first mirror's copy, each mirrored: {bores:?}"
    );
}

/// A copy is threaded where the solid shows its bore: a rim of the
/// bore's radius round its mouth, not merely a solid face there.
#[test]
fn a_copy_is_threaded_where_the_solid_shows_its_bore() {
    let bore = Bore {
        hole: FeatureId(uuid::Uuid::nil()),
        mouth: [10.0, 0.0, 5.0],
        into: [0.0, 0.0, -1.0],
        across: [1.0, 0.0, 0.0],
    };
    let rim = |r: f32| kernel_api::TriMesh {
        positions: (0..12)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 12.0;
                [10.0 + r * a.cos(), r * a.sin(), 5.0]
            })
            .collect(),
        ..Default::default()
    };
    assert!(bore_drawn(&rim(1.25), &bore, 1.25));
    assert!(!bore_drawn(&rim(4.0), &bore, 1.25), "another round there");
    assert!(!bore_drawn(&kernel_api::TriMesh::default(), &bore, 1.25));
}

/// A cosmetic thread through all of an 8 mm plate asks the build how far
/// its bore runs, of the solid the hole leaves, and stops where the build
/// measured the bore leaving the plate, a thread depth longer than the
/// hole there too; with no measure it draws nothing.
#[test]
fn a_cosmetic_thread_through_all_stops_where_the_build_measured_its_bore() {
    let (mut doc, body, base) = doc_with_body_sketch();
    add(&mut doc, body, pad(base, 8.0), "Pad");
    let holes = points_sketch(&mut doc, body, &[(3.0, 4.0)]);
    let hole = |thread_depth: f32| {
        cosmetic_m6(holes, |h| {
            *h.depth = 0.0;
            *h.through_all = true;
            *h.thread_depth = thread_depth;
        })
    };
    let id = add(&mut doc, body, hole(0.0), "Hole");
    let plan = body_build_ops(&doc, body).unwrap();
    let asked = measure_probes(&doc, body, &plan);
    let bore = kernel_api::ShapeProbe::Bore {
        origin: [3.0, 4.0, 0.0],
        axis: [0.0, 0.0, -1.0],
        radius: 2.5,
    };
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!((asked[0].feature, asked[0].probe.probe), (id, bore));
    assert_eq!(
        asked[0].probe.after_op,
        plan.ops.len(),
        "after the hole's cut"
    );

    assert!(
        cosmetic_thread_lines(&doc, id, &hole(0.0))
            .positions
            .is_empty(),
        "no measure, no thread"
    );
    doc.derived_mut().set_probed_references(
        id,
        core_document::ProbedReferences {
            probes: vec![bore],
            answers: vec![Ok(kernel_api::ProbeAnswer::Bore {
                low: 0.0,
                high: 8.0,
            })],
        },
    );
    for thread_depth in [0.0, 30.0] {
        let lines = cosmetic_thread_lines(&doc, id, &hole(thread_depth));
        let deepest = lines
            .positions
            .iter()
            .map(|p| p[2])
            .fold(f32::INFINITY, f32::min);
        assert!(
            (deepest + 8.0).abs() < 1e-5,
            "thread depth {thread_depth}: ends at {deepest}, not -8"
        );
        assert!(lines.positions.iter().all(|p| p[2] <= 1e-4));
    }
}

/// A size the table does not have is an error on the hole, whatever
/// its thread settings, never a panic.
#[test]
fn a_hole_of_a_size_the_table_lacks_fails_cleanly() {
    for (threaded, modeled_thread) in [(false, false), (true, false), (true, true)] {
        let error = hole_plan(|h| {
            *h.thread = Some(ThreadSpec::new(ThreadStandard::IsoMetricCoarse, "M999"));
            *h.threaded = threaded;
            *h.modeled_thread = modeled_thread;
            *h.thread_depth = 3.0;
        })
        .unwrap_err();
        assert!(
            error.contains("no ISO metric coarse size \"M999\""),
            "threaded {threaded}, modeled {modeled_thread}: {error}"
        );
    }
}

/// A padded body with one hole position and a hole, as `edit` changes
/// it, drilled there: the hole's ops, or its build error.
fn hole_plan(edit: impl FnOnce(&mut HoleFields)) -> Result<Vec<SolidOp>, String> {
    let (mut doc, body, base_sketch) = doc_with_body_sketch();
    add(&mut doc, body, pad(base_sketch, 10.0), "Pad");
    let holes = points_sketch(&mut doc, body, &[(2.0, 2.5)]);
    add(&mut doc, body, hole(holes, edit), "Hole");
    body_build_ops(&doc, body)
        .map(|plan| plan.ops[1..].to_vec())
        .map_err(|e| e.message)
}

fn blind_distance(op: &SolidOp) -> (f64, f64) {
    let SolidOp::Sweep {
        kind:
            SweepKind::Extrude {
                termination: ExtrudeTermination::Blind { distance },
                taper_deg,
                ..
            },
        ..
    } = op
    else {
        panic!("a blind extrude: {op:?}");
    };
    (*distance, *taper_deg)
}

fn cone_of(op: &SolidOp) -> (f64, f64, f64, [f64; 3]) {
    let SolidOp::Primitive {
        kind:
            kernel_api::PrimitiveKind::Cone {
                radius1,
                radius2,
                height,
                ..
            },
        placement,
        op,
    } = op
    else {
        panic!("a cone: {op:?}");
    };
    assert_eq!(*op, BooleanOp::Cut);
    (*radius1, *radius2, *height, placement.origin)
}

#[test]
fn an_angled_point_adds_a_cone_below_the_wall_or_within_the_depth() {
    let point = |in_depth: bool| {
        hole_plan(|h| {
            *h.drill_point = DrillPoint::Angled { angle_deg: 118.0 };
            *h.point_in_depth = in_depth;
        })
        .unwrap()
    };
    let tip = 1.5 / 59f64.to_radians().tan();
    let below = point(false);
    assert_eq!(below.len(), 2);
    assert!((blind_distance(&below[0]).0 - 6.0).abs() < 1e-9);
    let (r1, r2, h, origin) = cone_of(&below[1]);
    assert!((r1 - 1.5).abs() < 1e-9 && r2 == 0.0 && (h - tip).abs() < 1e-9);
    assert!(
        (origin[2] + 6.0).abs() < 1e-9,
        "at the wall's end: {origin:?}"
    );
    let within = point(true);
    assert!((blind_distance(&within[0]).0 - (6.0 - tip)).abs() < 1e-9);
    let (.., origin) = cone_of(&within[1]);
    assert!((origin[2] + 6.0 - tip).abs() < 1e-9);
    // Through all has no bottom to point.
    let through = hole_plan(|h| {
        *h.drill_point = DrillPoint::Angled { angle_deg: 118.0 };
        *h.through_all = true;
    })
    .unwrap();
    assert_eq!(through.len(), 1);
}

#[test]
fn a_point_deeper_than_the_hole_is_an_error() {
    let error = hole_plan(|h| {
        *h.depth = 0.5;
        *h.drill_point = DrillPoint::Angled { angle_deg: 135.0 };
        *h.point_in_depth = true;
    })
    .unwrap_err();
    assert!(error.contains("drill point is deeper"), "{error}");
}

#[test]
fn a_tapered_hole_narrows_its_extrude_and_its_point() {
    let ops = hole_plan(|h| {
        *h.taper_deg = 3.0;
        *h.drill_point = DrillPoint::Angled { angle_deg: 118.0 };
    })
    .unwrap();
    let (distance, taper) = blind_distance(&ops[0]);
    assert!((distance - 6.0).abs() < 1e-9 && (taper + 3.0).abs() < 1e-9);
    let (r1, ..) = cone_of(&ops[1]);
    assert!((r1 - (1.5 - 6.0 * 3f64.to_radians().tan())).abs() < 1e-9);
    let closed = hole_plan(|h| *h.taper_deg = 40.0).unwrap_err();
    assert!(closed.contains("taper closes"), "{closed}");
}

#[test]
fn spotface_and_counterdrill_cut_their_mouths() {
    let spot = hole_plan(|h| {
        *h.cut = HoleCut::Spotface {
            diameter: 6.0,
            depth: 0.5,
        }
    })
    .unwrap();
    assert_eq!(spot.len(), 2);
    assert!((blind_distance(&spot[1]).0 - 0.5).abs() < 1e-9);
    let drill = hole_plan(|h| {
        *h.cut = HoleCut::Counterdrill {
            diameter: 5.0,
            depth: 2.0,
            angle_deg: 90.0,
        }
    })
    .unwrap();
    assert_eq!(drill.len(), 3, "drill, bore, cone");
    assert!((blind_distance(&drill[1]).0 - 2.0).abs() < 1e-9);
    let (r1, r2, h, origin) = cone_of(&drill[2]);
    assert!((r1 - 2.5).abs() < 1e-9 && (r2 - 1.5).abs() < 1e-9 && (h - 1.0).abs() < 1e-9);
    assert!((origin[2] + 2.0).abs() < 1e-9);
    let narrow = hole_plan(|h| {
        *h.cut = HoleCut::Spotface {
            diameter: 2.0,
            depth: 0.5,
        }
    })
    .unwrap_err();
    assert!(narrow.contains("spotface diameter"), "{narrow}");
}

#[test]
fn a_screw_seat_takes_its_size_from_the_metric_thread() {
    let seat = |standard: ThreadStandard, size: &str, seat: ScrewSeat| {
        hole_plan(|h| {
            *h.thread = Some(ThreadSpec::new(standard, size));
            *h.cut = HoleCut::Seat { seat };
        })
    };
    let bore = seat(ThreadStandard::IsoMetricCoarse, "M6", ScrewSeat::SocketHead).unwrap();
    assert!((blind_distance(&bore[1]).0 - 6.4).abs() < 1e-6);
    let SolidOp::Sweep { profile, .. } = &bore[1] else {
        panic!()
    };
    let ProfileSegment::Circle { radius, .. } = profile.wires[0].segments[0] else {
        panic!()
    };
    assert!((radius - 5.5).abs() < 1e-6, "DIN 974-1 Ø11");
    let sink = seat(
        ThreadStandard::IsoMetricFine,
        "M8x1",
        ScrewSeat::Countersunk,
    )
    .unwrap();
    assert_eq!(sink.len(), 2);
    let inch = seat(ThreadStandard::Unc, "1/4-20", ScrewSeat::SocketHead).unwrap_err();
    assert!(inch.contains("ISO metric"), "{inch}");
    let small = seat(
        ThreadStandard::IsoMetricCoarse,
        "M2",
        ScrewSeat::Countersunk,
    )
    .unwrap_err();
    assert!(small.contains("no ISO 10642 seat for M2"), "{small}");
}

#[test]
fn a_modeled_thread_takes_its_standards_form_hand_and_taper() {
    let thread = |spec: ThreadSpec| {
        let ops = hole_plan(|h| {
            *h.thread = Some(spec);
            *h.threaded = true;
            *h.modeled_thread = true;
            *h.thread_depth = 4.0;
        })
        .unwrap();
        if let Some(SolidOp::BoreThread {
            radius,
            slope,
            form,
            ..
        }) = ops.last()
        {
            return (
                form.pitch,
                form.left_handed,
                slope.atan().to_degrees(),
                radius + form.depth,
                form.flank_deg / 2.0,
            );
        }
        let Some(SolidOp::Sweep {
            profile,
            kind:
                SweepKind::Helix {
                    pitch,
                    left_handed,
                    cone_angle_deg,
                    ..
                },
            ..
        }) = ops.last()
        else {
            panic!("a helix last: {ops:?}");
        };
        let corners: Vec<[f64; 2]> = profile.wires[0]
            .segments
            .iter()
            .map(|s| match s {
                ProfileSegment::Line { start, .. } => *start,
                _ => panic!(),
            })
            .collect();
        // The flank's slope: out from the wall to the major radius, and
        // along the axis from root to crest.
        let flank = ((corners[1][1] - corners[0][1]) / (corners[1][0] - corners[0][0]))
            .atan()
            .to_degrees();
        (*pitch, *left_handed, *cone_angle_deg, corners[1][0], flank)
    };
    let (pitch, left, cone, major, flank) =
        thread(ThreadSpec::new(ThreadStandard::IsoMetricCoarse, "M6"));
    assert!((pitch - 1.0).abs() < 1e-9 && !left && cone == 0.0);
    assert!((major - 3.0).abs() < 1e-9 && (flank - 30.0).abs() < 1e-6);

    let mut lh = ThreadSpec::new(ThreadStandard::Bsw, "1/4");
    lh.left_handed = true;
    let (pitch, left, _, _, flank) = thread(lh);
    assert!((pitch - 25.4 / 20.0).abs() < 1e-9 && left);
    assert!((flank - 27.5).abs() < 1e-6, "55° Whitworth form: {flank}");

    let (_, _, cone, major, flank) = thread(ThreadSpec::new(ThreadStandard::BspTaper, "1/4"));
    assert!((cone + crate::hole_tables::pipe_taper_deg()).abs() < 1e-9);
    assert!((major - 13.157 * 0.5).abs() < 1e-9 && (flank - 27.5).abs() < 1e-6);

    // NPT's depth and flanks leave less than a pitch's eighth for the flat.
    let (_, _, cone, major, _) = thread(ThreadSpec::new(ThreadStandard::Npt, "1/2"));
    let taper = crate::hole_tables::pipe_taper_deg();
    assert!((cone + taper).abs() < 1e-9, "narrows 1:16: {cone}");
    let npt = ThreadStandard::Npt.size("1/2").unwrap();
    let pitch = 25.4 / 14.0;
    assert!(
        (major - (npt.major * 0.5 + pitch / 32.0)).abs() < 1e-9,
        "a pitch above the face, a pitch's taper wider"
    );

    let mut g = ThreadSpec::new(ThreadStandard::IsoMetricCoarse, "M6");
    g.class = "6G".into();
    let (.., major, _) = thread(g);
    assert!((major - (3.0 + 0.026 * 0.5)).abs() < 1e-9, "6G sits EI out");
}

#[test]
fn a_thread_the_standard_lacks_fails_cleanly() {
    let mut spec = ThreadSpec::new(ThreadStandard::Unc, "1/4-20");
    spec.class = "6H".into();
    let error = hole_plan(|h| *h.thread = Some(spec)).unwrap_err();
    assert!(error.contains("UNC has no class 6H"), "{error}");
}

#[test]
fn a_tapered_standard_tapers_the_tapped_drill_only() {
    let drilled = |threaded: bool| {
        hole_plan(|h| {
            *h.thread = Some(ThreadSpec::new(ThreadStandard::BspTaper, "1/4"));
            *h.threaded = threaded;
            *h.taper_deg = 7.0;
        })
        .unwrap()
    };
    let (_, taper) = blind_distance(&drilled(true)[0]);
    assert!((taper + crate::hole_tables::pipe_taper_deg()).abs() < 1e-9);
    let (_, taper) = blind_distance(&drilled(false)[0]);
    assert!((taper + 7.0).abs() < 1e-9, "a clearance hole keeps its own");
}

/// A hole starts on its sketch's plane, carried along the drill onto
/// another sketch's plane, then its offset further in; the plane it
/// starts on is a dependency.
#[test]
fn a_hole_starts_where_its_start_says() {
    let (mut doc, body, sketch_id) = doc_with_body_sketch();
    let mut lifted = Sketch::new("lifted");
    lifted.plane.origin = [0.0, 0.0, 7.0];
    let lifted = add_sketch(&mut doc, body, lifted);
    let mut hole = match DesignFeature::from_json(&serde_json::json!({"Hole": {
        "sketch": sketch_id, "diameter": 2.0, "depth": 3.0, "through_all": false,
    }})) {
        Ok(hole) => hole,
        Err(e) => panic!("{e}"),
    };
    let start_z = |doc: &Document, hole: &DesignFeature| {
        let sketch = load_sketch(doc, sketch_id).unwrap();
        hole_plane(doc, hole, &sketch).unwrap().0.origin[2]
    };
    assert!(start_z(&doc, &hole).abs() < 1e-9);
    if let DesignFeature::Hole { start, .. } = &mut hole {
        start.offset = 2.0;
    }
    assert!(
        (start_z(&doc, &hole) + 2.0).abs() < 1e-9,
        "into the material"
    );
    if let DesignFeature::Hole { start, .. } = &mut hole {
        start.at = Some(lifted);
    }
    assert!((start_z(&doc, &hole) - 5.0).abs() < 1e-9);
    assert!(hole.dependencies().contains(&lifted));
}
/// The segments of the drill's outline round the first centre: the first
/// op's first wire.
fn drill_outline(ops: &[SolidOp]) -> Vec<ProfileSegment> {
    let SolidOp::Sweep { profile, .. } = &ops[0] else {
        panic!("the drill is a sweep: {:?}", ops[0]);
    };
    profile.wires[0].segments.clone()
}

/// The points an outline runs through, its arcs' middles among them.
fn outline_points(segments: &[ProfileSegment]) -> Vec<[f64; 2]> {
    segments
        .iter()
        .flat_map(|s| match s {
            ProfileSegment::Line { start, end } => vec![*start, *end],
            ProfileSegment::Arc { start, mid, end } => vec![*start, *mid, *end],
            other => panic!("a print outline is lines and arcs: {other:?}"),
        })
        .collect()
}

/// A hole 2 mm across at (5, 4) of a sketch standing on the front plane,
/// so it drills across the build direction, shaped `shape`; its ops.
fn lying_hole(shape: crate::feature::HoleShape) -> Result<Vec<SolidOp>, String> {
    let (mut doc, body, base_sketch) = doc_with_body_sketch();
    add(&mut doc, body, pad(base_sketch, 10.0), "Pad");
    let mut sketch = Sketch::new("front");
    sketch.plane = sketch_model::sketch::SketchPlane::xz();
    sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(5.0, 4.0))));
    let at = add_sketch(&mut doc, body, sketch);
    let lying = hole(at, |h| {
        *h.diameter = 2.0;
        *h.through_all = true;
        *h.shape = shape;
    });
    hole_ops(&doc, &lying)
}

/// A teardrop's point stands toward the body's +Z, its sides leaning the
/// angle from it and tangent to the circle; a flat top cuts the point off
/// at the circle's top.
#[test]
fn a_teardrop_points_up_the_build_direction() {
    use crate::feature::HoleShape;
    let up = [0.0, 0.0, 1.0];
    let (centre, r) = ([5.0, 4.0], 1.0f64);
    for angle in [45.0f32, 30.0] {
        let theta = f64::from(angle).to_radians();
        let ops = lying_hole(HoleShape::Teardrop {
            angle_deg: angle,
            up,
        })
        .unwrap();
        let points = outline_points(&drill_outline(&ops));
        // The point: r / sin θ above the centre, on the sketch's y (world Z).
        let apex = [centre[0], centre[1] + r / theta.sin()];
        assert!(
            points
                .iter()
                .any(|p| (p[0] - apex[0]).hypot(p[1] - apex[1]) < 1e-9),
            "{angle}°: {points:?}"
        );
        // Every other point lies on the circle, none above the tangents.
        for p in points.iter().filter(|p| (p[1] - apex[1]).abs() > 1e-9) {
            let off = (p[0] - centre[0]).hypot(p[1] - centre[1]);
            assert!((off - r).abs() < 1e-9, "{angle}°: {p:?} off the circle");
            assert!(p[1] - centre[1] <= r * theta.sin() + 1e-9, "{p:?}");
        }

        let ops = lying_hole(HoleShape::FlatTop {
            angle_deg: angle,
            up,
        })
        .unwrap();
        let points = outline_points(&drill_outline(&ops));
        let top = points.iter().map(|p| p[1]).fold(f64::MIN, f64::max);
        assert!((top - (centre[1] + r)).abs() < 1e-9, "{angle}°: flat at r");
        let flat: Vec<_> = points
            .iter()
            .filter(|p| (p[1] - top).abs() < 1e-9)
            .map(|p| p[0] - centre[0])
            .collect();
        // Half the flat: where the sides cross the circle's top line.
        let half = (r / theta.sin() - r) * theta.tan();
        assert!(
            flat.iter().any(|x| (x - half).abs() < 1e-9)
                && flat.iter().any(|x| (x + half).abs() < 1e-9),
            "{angle}°: {flat:?} against ±{half}"
        );
    }
}

/// A teardrop drilled along its own up direction has no side to point
/// to, and says so.
#[test]
fn a_teardrop_along_its_up_direction_is_refused() {
    let (mut doc, body, base_sketch) = doc_with_body_sketch();
    add(&mut doc, body, pad(base_sketch, 10.0), "Pad");
    let at = points_sketch(&mut doc, body, &[(5.0, 2.5)]);
    let upright = hole(at, |h| {
        *h.shape = crate::feature::HoleShape::Teardrop {
            angle_deg: 45.0,
            up: [0.0, 0.0, 1.0],
        };
    });
    let refused = hole_ops(&doc, &upright).unwrap_err();
    assert!(refused.contains("up"), "{refused}");
}

/// A bridge layer leaves the drill out of the first `floor + layer` of
/// the hole, the cut's floor and the layer under it: the drill starts
/// there and runs the rest of the depth. A hole with no cut has no floor
/// to bridge, and says so.
#[test]
fn a_bridge_layer_starts_the_drill_below_the_cuts_floor() {
    let (mut doc, body, base_sketch) = doc_with_body_sketch();
    add(&mut doc, body, pad(base_sketch, 10.0), "Pad");
    let at = points_sketch(&mut doc, body, &[(5.0, 2.5)]);
    let bridged = |cut: HoleCut| {
        hole(at, |h| {
            *h.depth = 8.0;
            *h.cut = cut;
            *h.bridge = Some(0.2);
        })
    };
    // The drill's start along the hole, and how far it runs from there.
    let drill = |feature: &DesignFeature| {
        let ops = hole_ops(&doc, feature).unwrap();
        let SolidOp::Sweep { profile, .. } = &ops[0] else {
            panic!("the drill is a sweep");
        };
        // The sketch stands on z 0, drilled down -Z.
        (-profile.plane.origin[2], extrude_distance(&ops[0]))
    };
    let (start, run) = drill(&bridged(HoleCut::Counterbore {
        diameter: 6.0,
        depth: 2.0,
    }));
    assert!((start - 2.2).abs() < 1e-6, "{start}");
    assert!((run - 5.8).abs() < 1e-6, "{run}");
    // A 90° countersink 6 across over a 3 mm hole ends 1.5 down.
    let (start, _) = drill(&bridged(HoleCut::Countersink {
        diameter: 6.0,
        angle_deg: 90.0,
    }));
    assert!((start - 1.7).abs() < 1e-6, "{start}");
    // A counterdrill's floor is the foot of its cone: 2 + (3 - 1.5) / tan 45°.
    let (start, _) = drill(&bridged(HoleCut::Counterdrill {
        diameter: 6.0,
        depth: 2.0,
        angle_deg: 90.0,
    }));
    assert!((start - 3.7).abs() < 1e-6, "{start}");

    let refused = hole_ops(&doc, &bridged(HoleCut::None)).unwrap_err();
    assert!(refused.contains("bridge"), "{refused}");
}

/// A hole saved before its print shape and bridge read as round and
/// open; a script names a shape alone for its usual angle facing +Z.
#[test]
fn a_hole_without_print_fields_reads_round_and_a_shape_reads_by_name() {
    use crate::feature::HoleShape;
    let (mut doc, body, _) = doc_with_body_sketch();
    let at = points_sketch(&mut doc, body, &[(1.0, 1.0)]);
    let mut json = serde_json::to_value(hole(at, |_| {})).unwrap();
    let fields = json["Hole"].as_object_mut().unwrap();
    assert!(fields.remove("shape").is_some() && fields.remove("bridge").is_some());
    let old: DesignFeature = serde_json::from_value(json.clone()).unwrap();
    let DesignFeature::Hole { shape, bridge, .. } = old else {
        panic!("a hole");
    };
    assert_eq!((shape, bridge), (HoleShape::Round, None));

    json["Hole"]["shape"] = serde_json::json!("Teardrop");
    let named: DesignFeature = serde_json::from_value(json.clone()).unwrap();
    assert!(matches!(
        named,
        DesignFeature::Hole {
            shape: HoleShape::Teardrop {
                angle_deg: 45.0,
                up: [0.0, 0.0, 1.0]
            },
            ..
        }
    ));
    json["Hole"]["shape"] = serde_json::json!({"FlatTop": {"angle_deg": 40.0}});
    let given: DesignFeature = serde_json::from_value(json).unwrap();
    assert!(matches!(
        given,
        DesignFeature::Hole {
            shape: HoleShape::FlatTop {
                angle_deg: 40.0,
                ..
            },
            ..
        }
    ));
}
