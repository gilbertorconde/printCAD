//! Tests for the solid ops: termination modes, taper, loft, pipe, helix,
//! primitives, dress-ups, patterns, and body booleans.

use kernel_api::{
    BoolKind, BooleanOp, ChamferSpec, EdgeSelection, ExtrudeTermination, FaceProbe, Placement,
    PrimitiveKind, Profile, ProfilePlane, ProfileSegment, ProfileWire, RevolveTermination, SolidOp,
    SweepKind, TessellationSettings,
};

use super::common::{
    assert_close, chain, circle_wire, count_shapes, is_sound, new_kernel, plane_at_z, primitive,
    rect_wire, translate, try_chain, volume, xy_plane,
};

/// A `length` × `width` × `height` box primitive at the origin.
fn box_of(length: f64, width: f64, height: f64) -> SolidOp {
    primitive(PrimitiveKind::Box {
        length,
        width,
        height,
    })
}

/// The 20 × 20 × 10 block most chains start from.
fn block() -> SolidOp {
    blind_pad(
        vec![rect_wire(0.0, 0.0, 20.0, 20.0)],
        10.0,
        BooleanOp::NewSolid,
    )
}

fn blind_pad(wires: Vec<ProfileWire>, distance: f64, op: BooleanOp) -> SolidOp {
    extrude(wires, ExtrudeTermination::Blind { distance }, false, op)
}

fn extrude(
    wires: Vec<ProfileWire>,
    termination: ExtrudeTermination,
    reversed: bool,
    op: BooleanOp,
) -> SolidOp {
    extrude_on(xy_plane(), wires, termination, reversed, op)
}

#[test]
fn ellipse_and_bspline_profiles_pad() {
    let ellipse = ProfileWire {
        names: Vec::new(),
        segments: vec![ProfileSegment::Ellipse {
            center: [0.0, 0.0],
            major: [8.0, 0.0],
            ratio: 0.5,
        }],
    };
    let result = chain(&[blind_pad(vec![ellipse], 4.0, BooleanOp::NewSolid)]);
    let (min, max) = result.bounds_mm.expect("bounds");
    assert_close(max[0] - min[0], 16.0, 0.1, "major extent");
    assert_close(max[1] - min[1], 8.0, 0.1, "minor extent");

    let spline = ProfileWire {
        names: Vec::new(),
        segments: vec![ProfileSegment::BSpline {
            control_points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            periodic: true,
        }],
    };
    let result = chain(&[blind_pad(vec![spline], 4.0, BooleanOp::NewSolid)]);
    assert!(!result.mesh.positions.is_empty());
    assert_close(
        result.bounds_mm.unwrap().1[2],
        4.0,
        1e-3,
        "spline pad height",
    );
}

/// A spline of its own degree and knots pads, and a rational one draws an
/// exact conic: a quarter disc bounded by a rational quadratic has a
/// quarter of the disc's area.
#[test]
fn nurbs_profiles_pad_exactly() {
    let mut kernel = new_kernel();
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let quarter = ProfileWire {
        names: Vec::new(),
        segments: vec![
            ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            },
            ProfileSegment::Nurbs {
                degree: 2,
                knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                control_points: vec![[10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                weights: vec![1.0, w, 1.0],
                periodic: false,
            },
            ProfileSegment::Line {
                start: [0.0, 10.0],
                end: [0.0, 0.0],
            },
        ],
    };
    let result = chain(&[blind_pad(vec![quarter], 2.0, BooleanOp::NewSolid)]);
    let props = kernel
        .physical_properties(&result.brep_blob)
        .expect("the pad measures");
    let volume = props.volume_mm3.expect("a closed solid");
    let exact = std::f64::consts::PI * 100.0 / 4.0 * 2.0;
    assert!(
        (volume - exact).abs() < 1e-3 * exact,
        "volume {volume} vs {exact}"
    );

    // A quintic over knots of its own, closed with a line, and a
    // quadratic ring.
    let open = ProfileWire {
        names: Vec::new(),
        segments: vec![
            ProfileSegment::Nurbs {
                degree: 5,
                knots: vec![
                    0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.3, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0,
                ],
                control_points: vec![
                    [0.0, 0.0],
                    [3.0, 6.0],
                    [7.0, 8.0],
                    [11.0, 7.0],
                    [15.0, 5.0],
                    [18.0, 2.0],
                    [20.0, 0.0],
                ],
                weights: Vec::new(),
                periodic: false,
            },
            ProfileSegment::Line {
                start: [20.0, 0.0],
                end: [0.0, 0.0],
            },
        ],
    };
    let ring = ProfileWire {
        names: Vec::new(),
        segments: vec![ProfileSegment::Nurbs {
            degree: 2,
            knots: Vec::new(),
            control_points: vec![[30.0, 0.0], [40.0, 0.0], [40.0, 10.0], [30.0, 10.0]],
            weights: Vec::new(),
            periodic: true,
        }],
    };
    let result = chain(&[blind_pad(vec![open, ring], 3.0, BooleanOp::NewSolid)]);
    let (min, max) = result.bounds_mm.expect("bounds");
    assert_close(min[0], 0.0, 1e-3, "the open spline's start");
    assert!(max[0] > 35.0 && max[0] <= 40.001, "the ring: {max:?}");
    assert_close(max[2], 3.0, 1e-3, "pad height");
}

#[test]
fn primitives_build_with_expected_bounds() {
    let cases: Vec<(PrimitiveKind, [f32; 3])> = vec![
        (
            PrimitiveKind::Box {
                length: 10.0,
                width: 20.0,
                height: 5.0,
            },
            [10.0, 20.0, 5.0],
        ),
        (
            PrimitiveKind::Cylinder {
                radius: 5.0,
                height: 12.0,
                angle_deg: 360.0,
            },
            [10.0, 10.0, 12.0],
        ),
        (
            PrimitiveKind::Sphere {
                radius: 6.0,
                angle1_deg: -90.0,
                angle2_deg: 90.0,
                angle3_deg: 360.0,
            },
            [12.0, 12.0, 12.0],
        ),
        (
            PrimitiveKind::Cone {
                radius1: 6.0,
                radius2: 2.0,
                height: 9.0,
                angle_deg: 360.0,
            },
            [12.0, 12.0, 9.0],
        ),
        (
            PrimitiveKind::Torus {
                radius1: 10.0,
                radius2: 2.0,
                angle1_deg: -180.0,
                angle2_deg: 180.0,
                angle3_deg: 360.0,
            },
            [24.0, 24.0, 4.0],
        ),
        (
            PrimitiveKind::Ellipsoid {
                radius1: 8.0,
                radius2: 5.0,
                radius3: 3.0,
                angle1_deg: -90.0,
                angle2_deg: 90.0,
                angle3_deg: 360.0,
            },
            [16.0, 10.0, 6.0],
        ),
        (
            PrimitiveKind::Prism {
                sides: 6,
                circumradius: 5.0,
                height: 7.0,
                skew_x_deg: 0.0,
                skew_y_deg: 0.0,
            },
            [10.0, 8.66, 7.0],
        ),
        (
            PrimitiveKind::Wedge {
                xmin: 0.0,
                xmax: 10.0,
                ymin: 0.0,
                ymax: 8.0,
                zmin: 0.0,
                zmax: 10.0,
                x2min: 3.0,
                x2max: 7.0,
                z2min: 3.0,
                z2max: 7.0,
            },
            [10.0, 8.0, 10.0],
        ),
    ];

    for (kind, expected_extent) in cases {
        let label = format!("{kind:?}");
        let ops = [primitive(kind)];
        let result = try_chain(&ops).unwrap_or_else(|e| panic!("primitive {label}: {e}"));
        let (min, max) = result.bounds_mm.expect("bounds");
        for axis in 0..3 {
            assert_close(
                max[axis] - min[axis],
                expected_extent[axis],
                0.25,
                &format!("{label} extent[{axis}]"),
            );
        }
    }
}

/// A picked point names the edge beside it; one in the middle of a face
/// names none, and the fillet says so rather than rounding whichever edge
/// happens to be nearest.
#[test]
fn an_edge_pick_far_from_every_edge_fails() {
    let fillet_at = |point: [f64; 3]| {
        try_chain(&[
            block(),
            SolidOp::Fillet {
                radius: 2.0,
                edges: EdgeSelection::Near(vec![point]),
                follow_tangent: false,
                corner: Default::default(),
                distances: None,
                auto: false,
                variable: None,
                overflow: Default::default(),
            },
        ])
    };
    fillet_at([10.0, 0.5, 10.0]).expect("a pick beside the edge rounds it");
    let err = fillet_at([10.0, 10.0, 10.0]).expect_err("the face's middle names no edge");
    assert!(
        err.message.contains("no edge near the pick"),
        "{}",
        err.message
    );
}

/// A picked edge is the nearest one that runs the way the pick says: near
/// a corner the direction tells the edges apart, and a pick whose
/// direction no edge near it takes names none.
#[test]
fn an_edge_pick_takes_the_edge_running_its_way() {
    use kernel_api::EdgeProbe;
    let fillet_at = |point: [f64; 3], direction: [f64; 3]| {
        let result = try_chain(&[
            block(),
            SolidOp::Fillet {
                radius: 2.0,
                edges: EdgeSelection::Picked(vec![EdgeProbe {
                    faces: [0, 0],
                    point,
                    direction,
                }]),
                follow_tangent: false,
                corner: Default::default(),
                distances: None,
                auto: false,
                variable: None,
                overflow: Default::default(),
            },
        ])?;
        let volume = volume(&result.brep_blob);
        Ok::<f64, kernel_api::ChainError>(volume)
    };
    // A rounded edge of length l takes (1 - pi/4) r^2 l away.
    let taken = |l: f64| 4000.0 - (1.0 - std::f64::consts::FRAC_PI_4) * 4.0 * l;
    let along_top = fillet_at([10.0, 0.5, 9.5], [1.0, 0.0, 0.0]).expect("the top edge rounds");
    assert!((along_top - taken(20.0)).abs() < 0.05, "{along_top}");
    // By the corner, nearer the top edge than the upright one.
    let upright = fillet_at([0.4, 0.6, 9.8], [0.0, 0.0, 1.0]).expect("the upright edge rounds");
    assert!((upright - taken(10.0)).abs() < 0.05, "{upright}");
    let err = fillet_at([10.0, 0.5, 9.5], [0.0, 0.0, 1.0]).expect_err("no upright edge there");
    assert!(err.message.contains("runs along"), "{}", err.message);
}

#[test]
fn draft_tilts_side_faces() {
    // Draft one side face about the bottom neutral plane. A positive angle
    // leans the face inward (mold-release style), which leaves the bounds
    // unchanged (the base edge stays put), so lean it OUTWARD: the top edge
    // then extends past x=20 by tan(angle) * height.
    let result = chain(&[
        block(),
        SolidOp::Draft {
            both_ways: false,
            face_names: Vec::new(),
            angle_deg: -10.0,
            neutral_point: [0.0, 0.0, 0.0],
            neutral_normal: [0.0, 0.0, 1.0],
            pull_dir: None,
            faces: vec![[20.0, 10.0, 5.0]],
        },
    ]);
    let (min, max) = result.bounds_mm.expect("bounds");
    let lean = (10.0_f32.to_radians().tan()) * 10.0;
    assert_close(max[0], 20.0 + lean, 0.1, "drafted top edge leans outward");
    assert_close(min[0], 0.0, 1e-3, "opposite face untouched");
}

/// A drafted wall takes the round tangent to it along, and the round the
/// wall beyond it: the walk stops at sharp edges, so the far walls stay.
#[test]
fn draft_carries_the_rounds_tangent_to_a_wall() {
    use kernel_api::EdgeProbe;
    let result = chain(&[
        block(),
        SolidOp::Fillet {
            radius: 2.0,
            edges: EdgeSelection::Picked(vec![EdgeProbe {
                faces: [0, 0],
                point: [20.0, 0.0, 5.0],
                direction: [0.0, 0.0, 1.0],
            }]),
            follow_tangent: false,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
        SolidOp::Draft {
            both_ways: false,
            face_names: Vec::new(),
            angle_deg: -10.0,
            neutral_point: [0.0, 0.0, 0.0],
            neutral_normal: [0.0, 0.0, 1.0],
            pull_dir: None,
            faces: vec![[20.0, 10.0, 5.0]],
        },
    ]);
    let (min, max) = result.bounds_mm.expect("bounds");
    let lean = (10.0_f32.to_radians().tan()) * 10.0;
    assert_close(max[0], 20.0 + lean, 0.1, "the picked wall leans out");
    assert_close(
        min[1],
        -lean,
        0.1,
        "the wall past the round leans out with it",
    );
    assert_close(min[0], 0.0, 1e-3, "the far wall stays");
    assert_close(max[1], 20.0, 1e-3, "the back wall stays");
}

/// Copies without their original: the whole solid gives way to its
/// copies, and a feature named an original leaves the solid as it was.
#[test]
fn transform_copies_leaves_the_original_out() {
    let block = blind_pad(
        vec![rect_wire(0.0, 0.0, 10.0, 10.0)],
        5.0,
        BooleanOp::NewSolid,
    );
    let moved = chain(&[
        block.clone(),
        SolidOp::TransformCopies {
            transforms: vec![translate(20.0, 0.0, 0.0), translate(40.0, 0.0, 0.0)],
            originals: vec![],
        },
    ]);
    let (min, max) = moved.bounds_mm.expect("bounds");
    assert_close(min[0], 20.0, 1e-3, "the block itself gone");
    assert_close(max[0], 50.0, 1e-3, "the last copy");

    let refused = try_chain(&[
        block.clone(),
        SolidOp::TransformCopies {
            transforms: vec![],
            originals: vec![],
        },
    ]);
    assert!(refused.is_err(), "nothing left");

    let boss = blind_pad(vec![circle_wire(5.0, 5.0, 2.0)], 10.0, BooleanOp::Fuse);
    let copied = chain(&[
        blind_pad(
            vec![rect_wire(0.0, 0.0, 10.0, 30.0)],
            5.0,
            BooleanOp::NewSolid,
        ),
        boss,
        SolidOp::TransformCopies {
            transforms: vec![translate(20.0, 0.0, 0.0)],
            originals: vec![1],
        },
    ]);
    let (min, max) = copied.bounds_mm.expect("bounds");
    assert_close(min[0], 0.0, 1e-3, "the plate");
    assert_close(max[0], 27.0, 1e-3, "the copy past the plate");
    let volume = volume(&copied.brep_blob);
    let want = 10.0 * 30.0 * 5.0 + std::f64::consts::PI * 4.0 * 10.0;
    assert!(
        (volume - want).abs() < 0.5,
        "one boss: {volume} against {want}"
    );
}

/// A body boolean's common keeps only what the tool body shares with the
/// block: the cylinder's footprint, the block's height.
#[test]
fn a_body_boolean_keeps_what_the_tool_shares() {
    let tool = chain(&[blind_pad(
        vec![circle_wire(10.0, 10.0, 4.0)],
        20.0,
        BooleanOp::NewSolid,
    )]);
    let common = chain(&[
        block(),
        SolidOp::Boolean {
            tool_brep: tool.brep_blob,
            kind: BoolKind::Common,
            tool_transform: None,
        },
    ]);
    let want = std::f64::consts::PI * 16.0 * 10.0;
    let got = volume(&common.brep_blob);
    assert!((got - want).abs() < 1e-3, "{got} against {want}");
}

/// A cut whose first tool splits the block in two still takes its later
/// tools out of the pieces: a slot across the full width, then a hole.
#[test]
fn a_cut_that_splits_the_block_takes_its_later_tools_from_each_piece() {
    let cut = chain(&[
        block(),
        extrude_on(
            plane_at_z(-1.0),
            vec![rect_wire(-1.0, 8.0, 21.0, 12.0), circle_wire(5.0, 4.0, 2.0)],
            ExtrudeTermination::Blind { distance: 12.0 },
            false,
            BooleanOp::Cut,
        ),
    ]);
    let want = 4000.0 - 20.0 * 4.0 * 10.0 - std::f64::consts::PI * 4.0 * 10.0;
    let got = volume(&cut.brep_blob);
    assert!((got - want).abs() < 0.5, "{got} against {want}");
    let solids = count_shapes(&cut.brep_blob, ogeom::topo::ShapeType::Solid);
    assert_eq!(solids, 2, "the slot leaves two pieces");
    assert!(is_sound(&cut.brep_blob));
}

/// A dress-up the box cannot take fails, and the failure names the op: a
/// fillet wider than a face it runs along, which would take the whole
/// face and more.
fn refused_at_its_op(what: &str, dress_up: SolidOp) {
    let err = try_chain(&[block(), dress_up]).expect_err(what);
    assert_eq!(
        err.op_index, 1,
        "{what}: failure attributed to the dress-up"
    );
}

fn near_top_edge() -> EdgeSelection {
    EdgeSelection::Near(vec![[10.0, 0.0, 10.0]])
}

#[test]
fn a_fillet_too_big_for_the_box_is_refused_at_its_op() {
    refused_at_its_op(
        "a 12 mm fillet on a 10 mm face",
        SolidOp::Fillet {
            radius: 12.0,
            edges: near_top_edge(),
            follow_tangent: false,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
    );
}

/// A chamfer wider than the block's 10 mm front rolls over the front's
/// convex foot as a notch rather than being refused: 12 mm off the top
/// edge's 20 mm length takes 1400 mm³.
#[test]
fn a_chamfer_wider_than_the_front_rolls_over_as_a_notch() {
    let built = chain(&[
        block(),
        SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: 12.0 },
            flip: false,
            edges: near_top_edge(),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
        },
    ]);
    let removed = 4000.0 - volume(&built.brep_blob);
    assert!((removed - 1400.0).abs() < 1e-6, "{removed} mm³ taken");
    assert!(is_sound(&built.brep_blob));
}

/// A fillet or chamfer of size `refused` refused names the edges that
/// fail and only them: a block with a 1 mm step on top, 5 mm deep, whose
/// step's back edge cannot take the size, among two edges that round
/// alone and together; and the largest size that fits all three, which a
/// preview of a size that builds reports as what a drag stops at.
fn names_its_failing_edge(dress_up: &dyn Fn(f64) -> SolidOp, refused: f64) {
    let step = extrude_on(
        plane_at_z(10.0),
        vec![rect_wire(0.0, 0.0, 20.0, 5.0)],
        ExtrudeTermination::Blind { distance: 1.0 },
        false,
        BooleanOp::Fuse,
    );
    let at = |size: f64| try_chain(&[block(), step.clone(), dress_up(size)]);
    let err = at(refused).expect_err("the step's back edge fails");
    assert_eq!(err.op_index, 2);
    let [failing] = err.edges.failing.as_slice() else {
        panic!("one edge named: {}", err.message);
    };
    assert_eq!((failing.index, failing.of), (1, 3), "{}", err.message);
    assert!(err.message.contains("edge 2 of 3: "), "{}", err.message);
    let [x, y, z] = failing.probe.point;
    assert!((y - 5.0).abs() < 1e-6 && (z - 11.0).abs() < 1e-6 && x > 0.0 && x < 20.0);
    assert!(failing.points.len() >= 2);
    // The largest size that fits builds, and 5 % more does not.
    let whole = err.edges.fits.expect("a smaller size fits");
    let fits = refused * whole;
    if let Some(alone) = failing.fits {
        assert!(
            alone >= whole - 1e-9,
            "{alone}: the edge alone takes no less"
        );
    }
    at(fits).unwrap_or_else(|e| panic!("{fits} fits: {e}"));
    assert!(at(fits * 1.05).is_err(), "{fits} is the largest that fits");
    // Previewed at a size that builds, the build says where it stops.
    let ops = [block(), step.clone(), dress_up(0.5)];
    let detail = kernel_api::TessellationSettings::default();
    let previewed = new_kernel()
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(&ops, &detail).preview(Some(2..3)))
        .expect("half a millimetre builds");
    let limit = previewed.size_limit.expect("the preview's limit");
    assert_eq!(limit.op_index, 2);
    assert_eq!(Some(limit.key), dress_up(1.0).size_limit_key());
    let largest = limit.largest.expect("a size that fails");
    at(largest).unwrap_or_else(|e| panic!("the limit {largest} builds: {e}"));
    assert!(at(largest * 1.05).is_err(), "{largest} is the largest");
}

/// The edge picks of [`names_its_failing_edge`]: the step's back edge
/// among two that round alone and together.
fn step_picks() -> EdgeSelection {
    EdgeSelection::Near(vec![
        [10.0, 20.0, 10.0],
        [10.0, 5.0, 11.0],
        [20.0, 20.0, 5.0],
    ])
}

#[test]
fn a_refused_chamfer_names_its_failing_edge() {
    names_its_failing_edge(
        &|size| SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: size },
            flip: false,
            edges: step_picks(),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
        },
        2.0,
    );
}

/// A chamfer mitred to a point and trimmed through what it reaches is
/// refused naming its failing edge as the default chamfer is.
#[test]
fn a_refused_point_chamfer_under_overflow_names_its_failing_edge() {
    names_its_failing_edge(
        &|size| SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: size },
            flip: false,
            edges: step_picks(),
            follow_tangent: false,
            corner: kernel_api::ChamferCorner::Point,
            overflow: kernel_api::Overflow {
                trim_through: true,
                ..Default::default()
            },
        },
        2.0,
    );
}

/// A chamfer mitred to a point that the block cannot take is refused as a
/// facet chamfer is: with the largest size that fits every edge, which
/// builds, and without the kernel's pointer into its own documentation.
#[test]
fn a_refused_point_chamfer_offers_the_size_that_fits() {
    let at = |distance: f64| {
        try_chain(&[
            block(),
            SolidOp::Chamfer {
                spec: ChamferSpec::EqualDistance { distance },
                flip: false,
                edges: EdgeSelection::All,
                follow_tangent: false,
                corner: kernel_api::ChamferCorner::Point,
                overflow: Default::default(),
            },
        ])
    };
    // Two 8 mm bevels meet past the middle of the block's 10 mm sides.
    let err = at(8.0).expect_err("8 mm bevels overlap on a 10 mm side");
    assert_eq!(err.op_index, 1);
    assert!(!err.message.contains("docs/"), "{}", err.message);
    let fits = 8.0 * err.edges.fits.expect("a smaller chamfer fits");
    assert!(fits > 4.9 && fits <= 5.0, "{fits}: half the 10 mm side");
    at(fits).unwrap_or_else(|e| panic!("{fits} fits: {}", e.message));
}

/// A dress-up of every edge of a 20 x 20 x 2 plate at 1.5 mm, too big
/// for its 2 mm sides, whose top and bottom bands overlap across that
/// wall while each edge builds alone: the kernel's refusal comes at the
/// dress-up's op and names one edge on each side of the wall, never an
/// upright one, and the largest size that fits is half the wall.
fn names_both_sides_of_a_wall(dress_up: SolidOp) {
    let plate = box_of(20.0, 20.0, 2.0);
    let err =
        try_chain(&[plate, dress_up]).expect_err("top and bottom bands overlap on the 2 mm sides");
    assert_eq!(err.op_index, 1, "refused at the dress-up");
    let [a, b] = err.edges.failing.as_slice() else {
        panic!("a pair named: {}", err.message);
    };
    assert!(
        [a, b]
            .iter()
            .all(|f| f.of == 12 && f.probe.direction[2].abs() < 1e-9),
        "{}",
        err.message
    );
    assert!(
        (a.probe.point[2] - b.probe.point[2]).abs() > 1.0,
        "one on top, one below: {}",
        err.message
    );
    let fits = 1.5 * err.edges.fits.expect("a smaller size fits");
    assert!((fits - 1.0).abs() < 0.01, "{fits} mm fits");
}

/// Two bevels overlapping across a thin wall, each edge bevelling alone:
/// the refusal names one edge on each side of the wall, never an upright
/// one, and the largest distance that fits is half the wall
/// ([`names_both_sides_of_a_wall`]).
#[test]
fn a_chamfer_overlapping_across_a_wall_names_both_sides() {
    names_both_sides_of_a_wall(SolidOp::Chamfer {
        spec: ChamferSpec::EqualDistance { distance: 1.5 },
        flip: false,
        edges: EdgeSelection::All,
        follow_tangent: false,
        corner: Default::default(),
        overflow: Default::default(),
    });
}

/// The size limit a preview of `op(small)` on `base` finds.
fn previewed_limit(base: &SolidOp, op: SolidOp) -> kernel_api::SizeLimit {
    let ops = [base.clone(), op];
    let detail = kernel_api::TessellationSettings::default();
    new_kernel()
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(&ops, &detail).preview(Some(1..2)))
        .expect("the small size builds")
        .size_limit
        .expect("the preview's limit")
}

/// The relative step past a limit the kernel's reading is refused within.
const PAST_LIMIT: f64 = 1.0 + 1e-4;

/// A round of two edges meeting at a corner of a 20 x 20 x 10 block, the
/// top's front and right edges: its limit is the largest radius that
/// builds, the 10 mm walls' reach, whichever way its corner closes, and a
/// ten-thousandth more is refused.
#[test]
fn a_fillet_chain_stops_at_the_largest_radius_that_builds() {
    let block = box_of(20.0, 20.0, 10.0);
    for corner in [
        kernel_api::FilletCorner::Setback,
        kernel_api::FilletCorner::RollingBall,
    ] {
        let round = |radius| SolidOp::Fillet {
            radius,
            edges: EdgeSelection::Near(vec![[10.0, 0.0, 10.0], [20.0, 10.0, 10.0]]),
            follow_tangent: false,
            corner,
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        };
        let largest = previewed_limit(&block, round(1.0))
            .largest
            .expect("the walls stop it");
        assert!(largest > 9.99 && largest <= 10.0, "{corner:?}: {largest}");
        try_chain(&[block.clone(), round(largest)])
            .unwrap_or_else(|e| panic!("{corner:?}: {largest} builds: {e}"));
        assert!(
            try_chain(&[block.clone(), round(largest * PAST_LIMIT)]).is_err(),
            "{corner:?}: {largest} is the largest"
        );
    }
}

/// A preview build told to leave its size limit for later answers with
/// its preview and no limit, naming the reading it left; read, the limit
/// is the one a build reads inline, and kept, the next build of the same
/// history at another radius has it at once. Another solid before the
/// round is another reading.
#[test]
fn a_limit_read_after_its_build_is_the_one_read_inline() {
    let round = |radius| SolidOp::Fillet {
        radius,
        edges: near_top_edge(),
        follow_tangent: false,
        corner: Default::default(),
        distances: None,
        auto: false,
        variable: None,
        overflow: Default::default(),
    };
    let detail = kernel_api::TessellationSettings::default();
    let mut cache = kernel_ogeom::ChainCache::default();
    let mut build = |base: &SolidOp, radius: f64| {
        let ops = [base.clone(), round(radius)];
        let result = new_kernel()
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(&ops, &detail)
                    .preview(Some(1..2))
                    .cache(Some(&mut cache))
                    .defer_limit(true),
            )
            .expect("the round builds");
        (result, cache.take_limit_reading())
    };
    let block = box_of(20.0, 20.0, 10.0);
    let (first, reading) = build(&block, 1.0);
    assert!(first.preview.is_some() && first.size_limit.is_none());
    let to_come = first.size_limit_to_come.expect("the limit is to come");
    assert_eq!(to_come.op_index, 1);
    let reading = reading.expect("left to read");
    assert_eq!(reading.id(), to_come.reading);
    let read = reading.read();
    assert_eq!(read, previewed_limit(&block, round(1.0)));
    reading.keep(&read);

    let (again, left) = build(&block, 2.0);
    assert_eq!(again.size_limit, Some(read));
    assert!(again.size_limit_to_come.is_none() && left.is_none());
    let (taller, _) = build(&box_of(20.0, 20.0, 12.0), 1.0);
    let other = taller.size_limit_to_come.expect("another limit to come");
    assert_ne!(other.reading, to_come.reading);
}

/// A variable round on the top front edge of a 40 x 30 x 10 block, 1 mm
/// at its start and 3 mm at its end: each radius stops at the largest it
/// builds at with the other held, the 10 mm wall's reach, under a key
/// that holds while that radius alone moves; a ten-thousandth more is
/// refused. Refused, the round says what share of its radii fits.
#[test]
fn a_variable_fillet_stops_each_radius_at_the_largest_that_builds() {
    let block = long_block();
    let round = |start: f64, end: f64| {
        variable_round(
            vec![[20.0, 0.0, 10.0]],
            start,
            kernel_api::VariableRadius {
                end,
                between: Vec::new(),
                reversed: false,
            },
        )
    };
    let limit = previewed_limit(&block, round(1.0, 3.0));
    assert_eq!(limit.key, round(2.0, 5.0).size_limit_key().unwrap());
    let [start, end] = limit.law.as_slice() else {
        panic!("a start and an end: {limit:?}");
    };
    assert_eq!(Some(start.key), round(2.0, 3.0).law_limit_key(0));
    assert_eq!(Some(end.key), round(1.0, 5.0).law_limit_key(1));
    assert_ne!(Some(start.key), round(1.0, 5.0).law_limit_key(0));
    let at = |freed: usize, value: f64| match freed {
        0 => try_chain(&[block.clone(), round(value, 3.0)]),
        _ => try_chain(&[block.clone(), round(1.0, value)]),
    };
    for (freed, law) in limit.law.iter().enumerate() {
        let largest = law.largest.expect("the wall stops it");
        assert!(
            largest > 9.99 && largest <= 10.0,
            "radius {freed}: {largest}"
        );
        at(freed, largest).unwrap_or_else(|e| panic!("radius {freed} at {largest}: {e}"));
        assert!(at(freed, largest * PAST_LIMIT).is_err(), "radius {freed}");
    }
    let refused = at(1, 30.0).expect_err("30 mm runs off the wall");
    assert!(
        refused
            .message
            .contains("its radii fit at 33.3 % of their size"),
        "{}",
        refused.message
    );
}

/// A chamfer of one edge, the top front of a 20 x 20 x 10 block, stops
/// at the largest size that builds and refuses a ten-thousandth more.
#[test]
fn a_one_edge_chamfer_stops_at_the_largest_size_that_builds() {
    let block = box_of(20.0, 20.0, 10.0);
    let bevel = |distance| SolidOp::Chamfer {
        spec: ChamferSpec::EqualDistance { distance },
        flip: false,
        edges: EdgeSelection::Near(vec![[10.0, 0.0, 10.0]]),
        follow_tangent: false,
        corner: Default::default(),
        overflow: Default::default(),
    };
    let largest = previewed_limit(&block, bevel(1.0))
        .largest
        .expect("a size that fails");
    try_chain(&[block.clone(), bevel(largest)])
        .unwrap_or_else(|e| panic!("{largest} builds: {}", e.message));
    assert!(
        try_chain(&[block.clone(), bevel(largest * PAST_LIMIT)]).is_err(),
        "{largest} is the largest"
    );
}

/// Bevels on the top and bottom front edges of a plate 2 mm thick, which
/// meet across its front at 1 mm each and run on past it along the ridge
/// their planes share, `d - 1` back from the front: the limit is read for
/// both edges built together, short of 21, where the ridge reaches the
/// plate's back. It builds, and a ten-thousandth more is refused.
#[test]
fn a_chamfer_of_two_edges_runs_on_along_their_ridge_to_its_limit() {
    let plate = box_of(20.0, 20.0, 2.0);
    for corner in [
        kernel_api::ChamferCorner::Facet,
        kernel_api::ChamferCorner::Point,
    ] {
        let largest = previewed_limit(&plate, front_pair(0.5, corner))
            .largest
            .expect("the back stops them");
        assert!(largest > 20.9 && largest < 21.0, "{corner:?}: {largest}");
        try_chain(&[plate.clone(), front_pair(largest, corner)])
            .unwrap_or_else(|e| panic!("{corner:?}: {largest} builds: {}", e.message));
        assert!(
            try_chain(&[plate.clone(), front_pair(largest * PAST_LIMIT, corner)]).is_err(),
            "{corner:?}: {largest} is the largest"
        );
    }
}

/// Equal bevels on the top and bottom front edges of a 20 x 20 x 2 plate.
fn front_pair(distance: f64, corner: kernel_api::ChamferCorner) -> SolidOp {
    SolidOp::Chamfer {
        spec: ChamferSpec::EqualDistance { distance },
        flip: false,
        edges: EdgeSelection::Near(vec![[10.0, 0.0, 2.0], [10.0, 0.0, 0.0]]),
        follow_tangent: false,
        corner,
        overflow: Default::default(),
    }
}
#[test]
fn a_chain_can_start_from_another_chains_snapshot_and_only_start_there() {
    let pad = blind_pad(
        vec![rect_wire(0.0, 0.0, 10.0, 5.0)],
        4.0,
        BooleanOp::NewSolid,
    );
    let built = chain(std::slice::from_ref(&pad));

    let cloned = chain(&[SolidOp::Shape {
        brep: built.brep_blob.clone(),
    }]);
    assert_eq!(cloned.bounds_mm, built.bounds_mm);

    let later = try_chain(&[
        pad,
        SolidOp::Shape {
            brep: built.brep_blob,
        },
    ]);
    assert!(later.is_err(), "a snapshot can only begin a chain");
}

#[test]
fn a_box_outline_names_its_twelve_edges() {
    let pad = blind_pad(
        vec![rect_wire(0.0, 0.0, 10.0, 5.0)],
        4.0,
        BooleanOp::NewSolid,
    );
    let built = chain(std::slice::from_ref(&pad));
    let mesh = &built.mesh;
    assert_eq!(
        mesh.edges.len() / 2,
        mesh.edge_ids.len(),
        "one id per segment"
    );
    let distinct: std::collections::HashSet<u32> = mesh.edge_ids.iter().copied().collect();
    assert_eq!(distinct.len(), 12, "a box has twelve edges");
    for pair in mesh.edges.chunks(2) {
        let a = mesh.positions[pair[0] as usize];
        let b = mesh.positions[pair[1] as usize];
        let len = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        assert!(len > 1e-3, "a straight edge is one segment, never a dot");
    }
}

/// The distinct kernel faces a mesh was cut from.
fn face_count(mesh: &kernel_api::TriMesh) -> usize {
    mesh.faces
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

/// The volume a closed, outward-wound mesh encloses.
fn mesh_volume(mesh: &kernel_api::TriMesh) -> f64 {
    let mut six_v = 0.0f64;
    for tri in mesh.indices.chunks(3) {
        let p = |i: u32| {
            let q = mesh.positions[i as usize];
            [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]
        };
        let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
        six_v += a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
    }
    six_v / 6.0
}

/// A fine triangulation, so a chord lies close to its curve.
fn fine_detail() -> TessellationSettings {
    TessellationSettings {
        linear_deflection_mode: kernel_api::LinearDeflectionMode::AbsoluteMm,
        chord_tolerance: 0.01,
        ..TessellationSettings::default()
    }
}

/// The edges of the face nearest a point rounded: four rounds meeting
/// pairwise at the face's corners mitre, the solid keeping its six faces,
/// trimmed, plus one band per edge and nothing else, and its height.
#[test]
fn fillets_of_one_face_meet_mitred_at_its_corners() {
    let result = chain(&[
        block(),
        SolidOp::Fillet {
            radius: 2.0,
            edges: EdgeSelection::OfFaces(vec![[10.0, 10.0, 10.0]]),
            follow_tangent: false,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
    ]);
    assert_eq!(
        face_count(&result.mesh),
        10,
        "six trimmed faces and four bands, no caps at the corners"
    );
    let (min, max) = result.bounds_mm.expect("bounds");
    assert_close(max[2], 10.0, 1e-3, "height preserved");
    assert_close(min[2], 0.0, 1e-3, "bottom untouched");
}

/// Four bevels meeting pairwise at the corners of a face mitre the same
/// way: ten faces, and the volume of the box less four wedges, each corner
/// overlap counted once.
#[test]
fn chamfers_of_one_face_meet_mitred_at_its_corners() {
    let result = chain(&[
        block(),
        SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: 1.0 },
            flip: false,
            edges: EdgeSelection::OfFaces(vec![[10.0, 10.0, 10.0]]),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
        },
    ]);
    assert_eq!(
        face_count(&result.mesh),
        10,
        "six trimmed faces and four bevels"
    );
    let expected = 4000.0 - 4.0 * (0.5 * 20.0) + 4.0 / 3.0;
    let volume = mesh_volume(&result.mesh);
    assert!(
        (volume - expected).abs() < 1e-2,
        "the box less four wedges, corners counted once: {volume} vs {expected}"
    );
}

/// Three rounds meeting at a box corner close it with the octant of the
/// sphere tangent to all three bands: a tenth face, on which every point
/// of the shell inside the corner cube lies.
#[test]
fn fillets_of_three_edges_round_their_corner() {
    let mut kernel = new_kernel();
    let radius = 2.0;
    let result = kernel
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(
            &[
                block(),
                SolidOp::Fillet {
                    radius,
                    edges: EdgeSelection::Near(vec![
                        [10.0, 20.0, 10.0],
                        [20.0, 10.0, 10.0],
                        [20.0, 20.0, 5.0],
                    ]),
                    follow_tangent: false,
                    corner: Default::default(),
                    distances: None,
                    auto: false,
                    variable: None,
                    overflow: Default::default(),
                },
            ],
            &fine_detail(),
        ))
        .expect("fillet the three edges at a corner");
    assert_eq!(
        face_count(&result.mesh),
        10,
        "six trimmed faces, three bands and the corner patch"
    );
    let centre = [20.0 - radius, 20.0 - radius, 10.0 - radius];
    let mesh = &result.mesh;
    for tri in mesh.indices.chunks(3) {
        let p = |i: u32| {
            let q = mesh.positions[i as usize];
            [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]
        };
        let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
        let at = [
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ];
        let inside_corner = (0..3).all(|i| at[i] > centre[i] + 1e-3);
        if !inside_corner {
            continue;
        }
        let d = (0..3)
            .map(|i| (at[i] - centre[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        assert!(
            (d - radius).abs() < 0.05,
            "a triangle at {at:?} lies {d:.3} from the corner sphere's centre, not {radius}"
        );
    }
}

/// A pad on a pad of the same footprint fuses into one block whose sides
/// are each split along the seam; refining merges every split side back
/// into one face, leaving the six a block has.
#[test]
fn refining_merges_the_faces_a_flush_fuse_splits() {
    let mut kernel = new_kernel();
    let detail = TessellationSettings::default();
    let stacked = || {
        let mut upper = blind_pad(vec![rect_wire(0.0, 0.0, 20.0, 20.0)], 10.0, BooleanOp::Fuse);
        if let SolidOp::Sweep { profile, .. } = &mut upper {
            profile.plane.origin = [0.0, 0.0, 10.0];
        }
        vec![block(), upper]
    };
    let split = kernel
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(&stacked(), &detail))
        .expect("stacked pads fuse");
    assert!(
        face_count(&split.mesh) > 6,
        "the fuse leaves each side in two pieces"
    );

    let mut refined_ops = stacked();
    refined_ops.push(SolidOp::Refine);
    let refined = chain(&refined_ops);
    assert_eq!(face_count(&refined.mesh), 6, "one face per side");
    let (min, max) = refined.bounds_mm.expect("bounds");
    assert_close(max[2] - min[2], 20.0, 1e-3, "the block keeps its height");
}

/// The refine after a feature merges what that feature made with its
/// neighbours and leaves the rest of the part as it stands: a split an
/// earlier feature left (its refine off) survives a later feature's refine
/// elsewhere, while the later feature's own split sides merge.
#[test]
fn a_refine_after_a_feature_looks_only_around_what_it_made() {
    let pad_at = |x: f64, z: f64, op| {
        let mut pad = blind_pad(vec![rect_wire(x, 0.0, x + 20.0, 20.0)], 10.0, op);
        if let SolidOp::Sweep { profile, .. } = &mut pad {
            profile.plane.origin = [0.0, 0.0, z];
        }
        pad
    };
    // Two blocks stacked flush, left unrefined: four split sides.
    let left = [
        pad_at(0.0, 0.0, BooleanOp::NewSolid),
        pad_at(0.0, 10.0, BooleanOp::Fuse),
    ];
    let split = chain(&left);
    let split_faces = face_count(&split.mesh);
    assert!(split_faces > 6);
    // Far to the side, a block on a block, refined.
    let mut ops = left.to_vec();
    ops.extend([
        pad_at(100.0, 0.0, BooleanOp::Fuse),
        pad_at(100.0, 10.0, BooleanOp::Fuse),
        SolidOp::Refine,
    ]);
    let built = chain(&ops);
    assert_eq!(
        face_count(&built.mesh),
        split_faces + 6,
        "the left stack keeps its splits; the right one, its last block's \
         sides merged across the seam with the first block's, is one block"
    );
}

/// Three pads, each refined, stepping up to the right: box A x -15..15
/// z 0..7, B x 0..15 z 7..14, C x 7..15 z 14..21, all y -7..7.
fn three_step_pads() -> Vec<SolidOp> {
    let pad = |x0: f64, z: f64, op| {
        let mut pad = blind_pad(vec![rect_wire(x0, -7.0, 15.0, 7.0)], 7.0, op);
        if let SolidOp::Sweep { profile, .. } = &mut pad {
            profile.plane.origin = [0.0, 0.0, z];
        }
        pad
    };
    vec![
        pad(-15.0, 0.0, BooleanOp::NewSolid),
        SolidOp::Refine,
        pad(0.0, 7.0, BooleanOp::Fuse),
        SolidOp::Refine,
        pad(7.0, 14.0, BooleanOp::Fuse),
        SolidOp::Refine,
    ]
}

/// The vertical edges of a snapshot's shape lying on the plane x = 15,
/// each as its lowest and highest z.
fn vertical_edges_at_x15(blob: &[u8]) -> Vec<(f64, f64)> {
    use ogeom::topo::{NodeData, ShapeType, explore_unique};
    let (model, shape) = super::common::read_shape(blob);
    explore_unique(&model, &shape, ShapeType::Edge)
        .unwrap()
        .iter()
        .filter_map(|edge| {
            let ends: Vec<[f64; 3]> = explore_unique(&model, edge, ShapeType::Vertex)
                .unwrap()
                .iter()
                .filter_map(|v| match model.node(v).map(|n| n.data()) {
                    Some(NodeData::Vertex(d)) => {
                        let p = v.transform(model.datums()).unwrap().apply(d.point);
                        Some([p.x, p.y, p.z])
                    }
                    _ => None,
                })
                .collect();
            let [a, b] = ends.as_slice() else { return None };
            let on_side = (a[0] - 15.0).abs() < 1e-6 && (b[0] - 15.0).abs() < 1e-6;
            let upright = (a[1] - b[1]).abs() < 1e-6 && (a[2] - b[2]).abs() > 1e-6;
            (on_side && upright).then(|| (a[2].min(b[2]), a[2].max(b[2])))
        })
        .collect()
}

/// Merging faces across a seam leaves the edges along it in pieces where
/// the seam met them; the refine joins them, so the stepped part's right
/// side is bounded by two whole 21 mm uprights and the part has the ten
/// faces its outline gives it.
#[test]
fn refining_joins_the_edges_a_merged_seam_leaves_split() {
    let built = chain(&three_step_pads());
    assert_eq!(
        super::common::count_shapes(&built.brep_blob, ogeom::topo::ShapeType::Face),
        10,
        "three tops, three risers counting the right side, bottom, left, front, back"
    );
    let mut uprights = vertical_edges_at_x15(&built.brep_blob);
    uprights.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(uprights.len(), 2, "one edge per corner: {uprights:?}");
    for (low, high) in uprights {
        assert!(
            low.abs() < 1e-6 && (high - 21.0).abs() < 1e-6,
            "{low}..{high}"
        );
    }
}

/// Rounding every edge of the refined step gives one cylinder per straight
/// edge of its outline, a prism on eight corners: 24, no upright rounded
/// in pieces.
#[test]
fn rounding_the_refined_step_makes_one_cylinder_per_edge() {
    let cylinders = rounded_step(kernel_api::FilletCorner::Setback)
        .mesh
        .face_surfaces
        .iter()
        .filter(|s| {
            matches!(s, kernel_api::FaceSurface::Cylinder { radius, .. } if (radius - 1.0).abs() < 1e-4)
        })
        .count();
    assert_eq!(cylinders, 24, "one round per edge of the step");
}

/// Rolling-ball corners on the refined step: the concave rounds run
/// through the inner corners and the convex ones sweep into them, every
/// face analytic, still one cylinder per edge.
#[test]
fn rolling_ball_corners_on_the_step_are_analytic() {
    use kernel_api::{FaceSurface, FilletCorner};
    let built = rounded_step(FilletCorner::RollingBall);
    let surfaces = &built.mesh.face_surfaces;
    assert!(
        !surfaces.iter().any(|s| matches!(s, FaceSurface::Other)),
        "no free-form patch"
    );
    let cylinders = surfaces
        .iter()
        .filter(|s| matches!(s, FaceSurface::Cylinder { .. }))
        .count();
    assert_eq!(cylinders, 24);
    assert!(super::common::is_sound(&built.brep_blob));
}

/// The contact planes move with a translated instance, including at
/// the inside corners where convex and concave rounds meet.
fn rounded_step(corner: kernel_api::FilletCorner) -> kernel_api::SolidBuildResult {
    let mut ops = three_step_pads();
    ops.push(SolidOp::Fillet {
        radius: 1.0,
        edges: EdgeSelection::All,
        follow_tangent: false,
        corner,
        distances: None,
        auto: false,
        variable: None,
        overflow: Default::default(),
    });
    let original = chain(&ops);
    ops.insert(
        ops.len() - 1,
        SolidOp::TransformCopies {
            transforms: vec![translate(50.0, -30.0, 12.0)],
            originals: vec![],
        },
    );
    let moved = chain(&ops);
    assert!(is_sound(&moved.brep_blob), "{corner:?}");
    let (low, high) = moved.bounds_mm.unwrap();
    assert_close(low[0], 35.0, 1e-3, "translated left wall");
    assert_close(high[2], 33.0, 1e-3, "translated top");
    let expected = volume(&original.brep_blob);
    let actual = volume(&moved.brep_blob);
    // Allow one part per million for integration of the corner patches.
    assert!(
        (actual - expected).abs() < expected * 1e-6,
        "{corner:?}: {actual} vs {expected}"
    );
    original
}

/// A cube rounded on every edge with rolling-ball corners is the cube
/// shrunk by the radius and grown back by a ball: its volume the core,
/// six slabs, twelve quarter cylinders and the eight octants of a sphere.
#[test]
fn a_cube_rounded_with_rolling_ball_corners_is_a_rounded_cube() {
    use kernel_api::FilletCorner;
    let (a, r): (f64, f64) = (20.0, 3.0);
    let core = a - 2.0 * r;
    let pi = std::f64::consts::PI;
    let want =
        core.powi(3) + 6.0 * core * core * r + 3.0 * pi * r * r * core + 4.0 / 3.0 * pi * r.powi(3);
    let ops = [
        box_of(a, a, a),
        SolidOp::Fillet {
            radius: r,
            edges: EdgeSelection::All,
            follow_tangent: false,
            corner: FilletCorner::RollingBall,
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
    ];
    assert_volume(&ops, want, "rolling-ball cube");
}

/// A box chamfered on every edge, its corners as facets against points:
/// each corner gains a triangle, and the facet takes off the tetrahedron
/// d³/12 past the point the mitred bevels meet at.
#[test]
fn facet_corners_cut_a_triangle_off_each_corner_of_a_box() {
    use kernel_api::ChamferCorner;
    let chamfered = |corner| {
        chain(&[
            block(),
            SolidOp::Chamfer {
                spec: ChamferSpec::EqualDistance { distance: 1.0 },
                flip: false,
                edges: EdgeSelection::All,
                follow_tangent: false,
                corner,
                overflow: Default::default(),
            },
        ])
    };
    let point = chamfered(ChamferCorner::Point);
    let facet = chamfered(ChamferCorner::Facet);
    assert_eq!(face_count(&facet.mesh), face_count(&point.mesh) + 8);
    let taken = volume(&point.brep_blob) - volume(&facet.brep_blob);
    assert!((taken - 8.0 / 12.0).abs() < 1e-6, "{taken}");
}

/// A round on one upright edge of a 20 mm cube meeting one face 2 mm from
/// the edge and the other 5 mm.
fn cube_rounded(profile: kernel_api::RoundProfile, flip: bool) -> kernel_api::SolidBuildResult {
    chain(&[
        box_of(20.0, 20.0, 20.0),
        SolidOp::Fillet {
            radius: 2.0,
            edges: EdgeSelection::Near(vec![[20.0, 20.0, 10.0]]),
            follow_tangent: false,
            corner: Default::default(),
            distances: Some(kernel_api::RoundDistances {
                other: 5.0,
                flip,
                profile,
            }),
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
    ])
}

/// What a round of two distances takes off is the corner of its section's
/// legs less the conic under them, swept along the edge: a quarter
/// ellipse's corner for the elliptical section, 1/6 of the legs' rectangle
/// for the parabola (a parabola's segment is 2/3 of its tangent triangle).
/// Flipped, the 2 mm lands on the other face.
#[test]
fn a_round_of_two_distances_takes_off_its_conic_corner() {
    use kernel_api::RoundProfile;
    let cube = 8000.0;
    let taken = |built: &kernel_api::SolidBuildResult| cube - volume(&built.brep_blob);
    let legs = 2.0 * 5.0;
    let elliptical = cube_rounded(RoundProfile::Elliptical, false);
    let want = legs * (1.0 - std::f64::consts::FRAC_PI_4) * 20.0;
    assert!(
        (taken(&elliptical) - want).abs() < want * 1e-4,
        "{}",
        taken(&elliptical)
    );
    let parabola = cube_rounded(RoundProfile::Conic { rho: 0.5 }, false);
    let want = legs / 6.0 * 20.0;
    assert!(
        (taken(&parabola) - want).abs() < want * 1e-4,
        "{}",
        taken(&parabola)
    );
    // How far each upright face reaches toward the rounded edge.
    let reach = |built: &kernel_api::SolidBuildResult| {
        let on = |axis: usize| {
            built
                .mesh
                .positions
                .iter()
                .filter(|p| (p[axis] - 20.0).abs() < 1e-4)
                .map(|p| p[1 - axis])
                .fold(f32::MIN, f32::max)
        };
        [on(0), on(1)]
    };
    let flipped = cube_rounded(RoundProfile::Elliptical, true);
    let [a, b] = reach(&elliptical);
    assert!(
        (a.min(b) - 15.0).abs() < 1e-3 && (a.max(b) - 18.0).abs() < 1e-3,
        "{a} {b}"
    );
    assert_eq!(reach(&flipped), [b, a]);
}

/// An automatic round on the top front edge of a plate 4 mm thick: one
/// that fits both faces is the round of its radius; one too wide for the
/// top stops its contact there, at the plate's back edge, and goes on
/// down the front, a quarter ellipse's corner 4 by 10 taken off. Previewed,
/// the build reads each face's way from the edge and its own limit, and
/// the size grows on until the front runs out too.
#[test]
fn an_auto_round_stops_at_a_narrow_face_and_grows_on_the_other() {
    let plate = || box_of(20.0, 4.0, 20.0);
    let round = |radius: f64| SolidOp::Fillet {
        radius,
        edges: EdgeSelection::Near(vec![[10.0, 0.0, 20.0]]),
        follow_tangent: false,
        corner: Default::default(),
        distances: None,
        auto: true,
        variable: None,
        overflow: Default::default(),
    };
    let taken = |radius: f64| 1600.0 - volume(&chain(&[plate(), round(radius)]).brep_blob);
    let corner = 1.0 - std::f64::consts::FRAC_PI_4;
    let fits = 9.0 * corner * 20.0;
    assert!((taken(3.0) - fits).abs() < fits * 1e-4, "{}", taken(3.0));
    let stopped = 4.0 * 10.0 * corner * 20.0;
    assert!(
        (taken(10.0) - stopped).abs() < stopped * 1e-4,
        "{}",
        taken(10.0)
    );

    let detail = kernel_api::TessellationSettings::default();
    let ops = [plate(), round(1.0)];
    let previewed = new_kernel()
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(&ops, &detail).preview(Some(1..2)))
        .expect("a 1 mm round builds");
    let limit = previewed.size_limit.expect("the preview's limit");
    let sides = limit.sides.expect("the faces beside the edge");
    let [x, y, z] = sides.at;
    assert!(y.abs() < 1e-6 && (z - 20.0).abs() < 1e-6 && x > 0.0 && x < 20.0);
    let mut read: Vec<([i64; 3], f64)> = sides
        .sides
        .iter()
        .map(|side| {
            (
                side.direction.map(|c| c.round() as i64),
                side.largest.expect("each face runs out"),
            )
        })
        .collect();
    read.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(read[0].0, [0, 1, 0], "the top runs back from the edge");
    assert_eq!(read[1].0, [0, 0, -1], "the front runs down");
    assert!(
        (read[0].1 - 4.0).abs() < 1e-3 && (read[1].1 - 20.0).abs() < 1e-3,
        "{read:?}"
    );
    let largest = limit.largest.expect("a size both faces stop");
    assert!((largest - read[1].1).abs() < 1e-9);
    // A drag stops a hundredth short of the limit, which builds.
    try_chain(&[plate(), round(largest - 0.01)])
        .unwrap_or_else(|e| panic!("{} builds: {e}", largest - 0.01));
}

/// An automatic chamfer on the top front edge of a plate 4 mm thick, as
/// the automatic round: one that fits both faces bevels its size each way;
/// one too wide for the top stops its leg at the plate's back edge and
/// goes on down the front, a 4 by 10 triangle taken off. Previewed, each
/// face's limit is read, and two distances' limits are each face's own,
/// whatever the distances are.
#[test]
fn an_auto_chamfer_stops_at_a_narrow_face_and_grows_on_the_other() {
    let plate = || box_of(20.0, 4.0, 20.0);
    let bevel = |spec| SolidOp::Chamfer {
        spec,
        flip: false,
        edges: EdgeSelection::Near(vec![[10.0, 0.0, 20.0]]),
        follow_tangent: false,
        corner: Default::default(),
        overflow: Default::default(),
    };
    let auto = |distance| bevel(ChamferSpec::Auto { distance });
    let taken = |op| 1600.0 - volume(&chain(&[plate(), op]).brep_blob);
    assert!(
        (taken(auto(3.0)) - 90.0).abs() < 1e-6,
        "{}",
        taken(auto(3.0))
    );
    assert!(
        (taken(auto(10.0)) - 400.0).abs() < 1e-3,
        "{}",
        taken(auto(10.0))
    );

    let limit_of = |op: SolidOp| {
        let detail = kernel_api::TessellationSettings::default();
        let ops = [plate(), op];
        new_kernel()
            .execute_solid_chain(kernel_ogeom::ChainRequest::new(&ops, &detail).preview(Some(1..2)))
            .expect("a small bevel builds")
            .size_limit
            .expect("the preview's limit")
    };
    let read = |limit: &kernel_api::SizeLimit| {
        let sides = limit.sides.expect("the faces beside the edge");
        let mut read: Vec<([i64; 3], f64)> = sides
            .sides
            .iter()
            .map(|s| (s.direction.map(|c| c.round() as i64), s.largest.unwrap()))
            .collect();
        read.sort_by(|a, b| a.1.total_cmp(&b.1));
        read
    };
    let automatic = limit_of(auto(1.0));
    let faces = read(&automatic);
    assert_eq!((faces[0].0, faces[1].0), ([0, 1, 0], [0, 0, -1]));
    assert!(
        (faces[0].1 - 4.0).abs() < 1e-3 && (faces[1].1 - 20.0).abs() < 1e-3,
        "{faces:?}"
    );
    let largest = automatic.largest.expect("a size both faces stop");
    assert!((largest - faces[1].1).abs() < 1e-9);
    try_chain(&[plate(), auto(largest - 0.01)])
        .unwrap_or_else(|e| panic!("{} builds: {e}", largest - 0.01));

    let two = |distance1, distance2| {
        bevel(ChamferSpec::TwoDistances {
            distance1,
            distance2,
        })
    };
    let (small, large) = (limit_of(two(1.0, 1.0)), limit_of(two(0.5, 3.0)));
    assert_eq!(small.key, large.key, "the limits hold for any distances");
    assert_eq!(read(&small), read(&large));
    let first = small.sides.unwrap().sides[0].largest;
    assert_eq!(small.largest, first, "the first distance stops at its face");
}

/// A round of two distances on several edges reads its drag handles at its
/// first edge, each face's limit the least over its edges: on a 30 x 10 x
/// 20 block, the top front edge (top 10 deep, front 20) and the bottom
/// left edge (bottom 30, left 20), which share no vertex.
#[test]
fn a_round_of_two_distances_on_two_edges_stops_at_the_nearer_face() {
    let round = |edges: Vec<[f64; 3]>| SolidOp::Fillet {
        radius: 1.0,
        edges: EdgeSelection::Near(edges),
        follow_tangent: false,
        corner: Default::default(),
        distances: Some(kernel_api::RoundDistances {
            other: 1.0,
            flip: false,
            profile: kernel_api::RoundProfile::Elliptical,
        }),
        auto: false,
        variable: None,
        overflow: Default::default(),
    };
    let sides_of = |edges: Vec<[f64; 3]>| {
        let detail = kernel_api::TessellationSettings::default();
        let ops = [box_of(30.0, 10.0, 20.0), round(edges)];
        new_kernel()
            .execute_solid_chain(kernel_ogeom::ChainRequest::new(&ops, &detail).preview(Some(1..2)))
            .expect("a 1 mm round builds")
            .size_limit
            .and_then(|limit| limit.sides)
            .expect("the faces beside the first edge")
    };
    let (top_front, bottom_left) = ([15.0, 0.0, 20.0], [0.0, 5.0, 0.0]);
    let alone = [sides_of(vec![top_front]), sides_of(vec![bottom_left])];
    let both = sides_of(vec![top_front, bottom_left]);
    assert_eq!(both.at, alone[0].at, "read at the first edge");
    for i in 0..2 {
        let least = alone
            .iter()
            .filter_map(|sides| sides.sides[i].largest)
            .reduce(f64::min);
        assert_eq!(both.sides[i].direction, alone[0].sides[i].direction);
        assert_eq!(both.sides[i].largest, least, "side {i}: {both:?}");
    }
    let mut most: Vec<f64> = both.sides.iter().filter_map(|s| s.largest).collect();
    most.sort_by(f64::total_cmp);
    assert!(
        (most[0] - 10.0).abs() < 1e-3,
        "the top's 10 stops a side: {most:?}"
    );
}

/// A variable round on a block's top edge: the radius runs from one end of
/// the run to the other, so the round's section, (1 - pi/4) r^2, grows
/// along the edge. Kept over the run's first half, it takes off the
/// integral of the section there, which tells which end it starts at.
fn variable_round(
    edges: Vec<[f64; 3]>,
    start: f64,
    variable: kernel_api::VariableRadius,
) -> SolidOp {
    SolidOp::Fillet {
        radius: start,
        edges: EdgeSelection::Near(edges),
        follow_tangent: false,
        corner: Default::default(),
        distances: None,
        auto: false,
        variable: Some(variable),
        overflow: Default::default(),
    }
}

/// A 40 x 30 x 10 block.
fn long_block() -> SolidOp {
    blind_pad(
        vec![rect_wire(0.0, 0.0, 40.0, 30.0)],
        10.0,
        BooleanOp::NewSolid,
    )
}

#[test]
fn a_variable_round_runs_from_its_start_radius_to_its_end() {
    let q = 1.0 - std::f64::consts::FRAC_PI_4;
    let linear = |reversed| kernel_api::VariableRadius {
        end: 3.0,
        between: Vec::new(),
        reversed,
    };
    let top_front = vec![[20.0, 0.0, 10.0]];
    // r running linearly from r0 to r1 over a length takes off
    // q (r0^2 + r0 r1 + r1^2) / 3 for each unit of it.
    let whole = |reversed| {
        let ops = [
            long_block(),
            variable_round(top_front.clone(), 1.0, linear(reversed)),
        ];
        12000.0 - volume(&chain(&ops).brep_blob)
    };
    for reversed in [false, true] {
        let taken = whole(reversed);
        let want = q * 40.0 * (1.0 + 3.0 + 9.0) / 3.0;
        assert!((taken - want).abs() < 1e-6 * want, "{taken} against {want}");
    }
    // The half from x = 0 to 20: r from 1 to 2, or from 3 to 2.
    let half = |reversed| {
        let ops = [
            long_block(),
            variable_round(top_front.clone(), 1.0, linear(reversed)),
            SolidOp::Primitive {
                kind: PrimitiveKind::Box {
                    length: 20.0,
                    width: 30.0,
                    height: 10.0,
                },
                placement: Default::default(),
                op: BooleanOp::Common,
            },
        ];
        6000.0 - volume(&chain(&ops).brep_blob)
    };
    let mut halves = [half(false), half(true)];
    halves.sort_by(f64::total_cmp);
    let (small, large) = (q * 20.0 * 7.0 / 3.0, q * 20.0 * 19.0 / 3.0);
    assert!(
        (halves[0] - small).abs() < 1e-6 * small && (halves[1] - large).abs() < 1e-6 * large,
        "reversed turns the run round: {halves:?} against {small} and {large}"
    );
}

/// Radii between the ends: the law runs through each, never past them,
/// so the round takes off more than the straight line between the ends
/// would, and no more than the largest radius all along.
#[test]
fn a_variable_round_passes_through_its_radii_between() {
    let q = 1.0 - std::f64::consts::FRAC_PI_4;
    let ops = [
        long_block(),
        variable_round(
            vec![[20.0, 0.0, 10.0]],
            1.0,
            kernel_api::VariableRadius {
                end: 1.0,
                between: vec![[0.5, 3.0]],
                reversed: false,
            },
        ),
    ];
    let taken = 12000.0 - volume(&chain(&ops).brep_blob);
    let straight = q * 40.0 * (1.0 + 3.0 + 9.0) / 3.0;
    assert!(
        taken > straight && taken < q * 40.0 * 9.0,
        "{taken}: between {straight} and {}",
        q * 40.0 * 9.0
    );
}

/// The edges of a variable round go as one run whichever order they are
/// picked in, starting at the free end of the first picked; edges that
/// branch at a vertex are refused by name.
#[test]
fn a_variable_round_takes_its_edges_as_one_run() {
    let run = kernel_api::VariableRadius {
        end: 2.0,
        between: Vec::new(),
        reversed: false,
    };
    // The top's front and right edges, in either order, the run either
    // way round.
    let (right, front) = ([40.0, 15.0, 10.0], [20.0, 0.0, 10.0]);
    let taken = |picks: Vec<[f64; 3]>, reversed: bool| {
        let ops = [
            long_block(),
            variable_round(
                picks,
                1.0,
                kernel_api::VariableRadius {
                    reversed,
                    ..run.clone()
                },
            ),
        ];
        let built = try_chain(&ops).unwrap_or_else(|e| panic!("{}", e.message));
        12000.0 - volume(&built.brep_blob)
    };
    let right_first = taken(vec![right, front], false);
    let front_first = taken(vec![front, right], false);
    assert!(right_first > 0.0 && front_first > 0.0);
    // Only the corner tells the two ways round apart.
    assert!(
        (front_first - right_first).abs() > 1e-2,
        "{front_first} against {right_first}"
    );
    let turned = taken(vec![front, right], true);
    assert!(
        (turned - right_first).abs() < 1e-6 * right_first,
        "{turned} against {right_first}"
    );
    // And the upright edge at their corner: three meet there.
    let three = [
        long_block(),
        variable_round(
            vec![[40.0, 15.0, 10.0], [20.0, 0.0, 10.0], [40.0, 0.0, 5.0]],
            1.0,
            run,
        ),
    ];
    let err = try_chain(&three).expect_err("three edges at one vertex");
    assert!(err.message.contains("branch"), "{}", err.message);
}

/// Rounds of two distances on several edges go to the kernel together, so
/// they close the corners where they meet.
#[test]
fn rounds_of_two_distances_on_every_edge_of_a_cube_build() {
    let built = try_chain(&[
        box_of(20.0, 20.0, 20.0),
        SolidOp::Fillet {
            radius: 2.0,
            edges: EdgeSelection::All,
            follow_tangent: false,
            corner: Default::default(),
            distances: Some(kernel_api::RoundDistances {
                other: 3.0,
                flip: false,
                profile: kernel_api::RoundProfile::Elliptical,
            }),
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
    ]);
    assert!(built.is_ok(), "{:?}", built.err());
}

/// Each face of a mesh says what surface it was cut from: a cylinder's side
/// knows its axis and radius, its caps are planes facing out.
#[test]
fn a_mesh_names_the_exact_surface_of_each_face() {
    use kernel_api::FaceSurface;
    let ops = [primitive(PrimitiveKind::Cylinder {
        radius: 5.0,
        height: 12.0,
        angle_deg: 360.0,
    })];
    let result = chain(&ops);
    let mesh = &result.mesh;
    let faces = mesh.faces.iter().copied().max().unwrap() as usize + 1;
    assert_eq!(mesh.face_surfaces.len(), faces, "one surface per face");
    let side = mesh
        .face_surfaces
        .iter()
        .find_map(|s| match s {
            FaceSurface::Cylinder { axis, radius, .. } => Some((*axis, *radius)),
            _ => None,
        })
        .expect("the side is a cylinder");
    assert!((side.1 - 5.0).abs() < 1e-4);
    assert!(
        (side.0[2].abs() - 1.0).abs() < 1e-5,
        "about Z: {:?}",
        side.0
    );
    let cap_normals: Vec<f32> = mesh
        .face_surfaces
        .iter()
        .filter_map(|s| match s {
            FaceSurface::Plane { normal, origin } => Some(normal[2] * (origin[2] - 6.0).signum()),
            _ => None,
        })
        .collect();
    assert_eq!(cap_normals.len(), 2);
    assert!(
        cap_normals.iter().all(|n| (*n - 1.0).abs() < 1e-5),
        "each cap faces away from the middle: {cap_normals:?}"
    );
}

/// An edge projects onto a plane as the sketch curve it is there: a
/// cylinder's rim onto its cap's plane is its circle, and a line along the
/// plane's normal is a point.
#[test]
fn an_edge_projects_onto_a_plane_as_an_exact_curve() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    let ops = [primitive(PrimitiveKind::Cylinder {
        radius: 5.0,
        height: 12.0,
        angle_deg: 360.0,
    })];
    let solid = chain(&ops);
    let raised = ProfilePlane {
        origin: [0.0, 0.0, 30.0],
        ..xy_plane()
    };
    let rim = kernel_ogeom::QUERIES
        .project_edge(&solid.brep_blob, [0.0, 5.0, 12.0], &raised)
        .expect("the rim projects");
    match rim {
        ProjectedEdge::Circle { centre, radius, .. } => {
            assert!(centre[0].abs() < 1e-9 && centre[1].abs() < 1e-9);
            assert!((radius - 5.0).abs() < 1e-9);
        }
        other => panic!("{other:?}"),
    }
    // The seam runs straight up the side, along the plane's normal.
    let seam = kernel_ogeom::QUERIES
        .project_edge(&solid.brep_blob, [5.0, 0.0, 6.0], &raised)
        .expect("the seam projects");
    assert!(matches!(seam, ProjectedEdge::Point(_)), "{seam:?}");
    // A point far from every edge names none.
    let far = kernel_ogeom::QUERIES.project_edge(&solid.brep_blob, [200.0, 200.0, 6.0], &raised);
    assert!(far.is_err(), "{far:?}");
}

/// A spline edge projects as the spline it is, not points along it: a pad
/// of a quintic's top rim comes back with the quintic's degree, knots and
/// control points.
#[test]
fn a_spline_edge_projects_as_its_spline() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    let knots = vec![
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.3, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0,
    ];
    let control = vec![
        [0.0, 0.0],
        [3.0, 6.0],
        [7.0, 8.0],
        [11.0, 7.0],
        [15.0, 5.0],
        [18.0, 2.0],
        [20.0, 0.0],
    ];
    let wire = ProfileWire {
        names: Vec::new(),
        segments: vec![
            ProfileSegment::Nurbs {
                degree: 5,
                knots: knots.clone(),
                control_points: control.clone(),
                weights: Vec::new(),
                periodic: false,
            },
            ProfileSegment::Line {
                start: [20.0, 0.0],
                end: [0.0, 0.0],
            },
        ],
    };
    let solid = chain(&[blind_pad(vec![wire], 3.0, BooleanOp::NewSolid)]);
    let raised = ProfilePlane {
        origin: [0.0, 0.0, 30.0],
        ..xy_plane()
    };
    let rim = kernel_ogeom::QUERIES
        .project_edge(&solid.brep_blob, [10.0, 7.0, 3.0], &raised)
        .expect("the rim projects");
    let ProjectedEdge::Spline {
        degree,
        knots: got_knots,
        control_points,
        weights,
    } = rim
    else {
        panic!("{rim:?}");
    };
    assert_eq!(degree, 5);
    assert_eq!(got_knots.len(), knots.len());
    assert!(weights.is_empty(), "not rational: {weights:?}");
    // The edge may run either way along the spline.
    let forward = control_points
        .iter()
        .zip(&control)
        .all(|(a, b)| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    let backward = control_points
        .iter()
        .zip(control.iter().rev())
        .all(|(a, b)| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    assert!(forward || backward, "{control_points:?}");
}

/// Where a plane cuts a cone, the edge projects as the conic it is: a
/// plane parallel to the axis leaves a hyperbola's branch, one parallel to
/// a ruling a parabola, each exact rather than points along it.
#[test]
fn a_cone_cut_by_a_plane_projects_as_its_conic() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    let cone = primitive(PrimitiveKind::Cone {
        radius1: 10.0,
        radius2: 0.0,
        height: 10.0,
        angle_deg: 360.0,
    });
    let near = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-6;

    // Everything past x = 3 cut away: on that plane (y, z) the rim is
    // (10 - z)² - y² = 9, the branch about (0, 10) opening down.
    let past_x = SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length: 20.0,
            width: 40.0,
            height: 20.0,
        },
        placement: Placement {
            origin: [3.0, -20.0, -5.0],
            ..Placement::default()
        },
        op: BooleanOp::Cut,
    };
    let solid = chain(&[cone.clone(), past_x]);
    let side = ProfilePlane {
        origin: [30.0, 0.0, 0.0],
        x_axis: [0.0, 1.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
    };
    let rim = kernel_ogeom::QUERIES
        .project_edge(&solid.brep_blob, [3.0, 4.0, 5.0], &side)
        .expect("the rim projects");
    let ProjectedEdge::Hyperbola {
        centre,
        major,
        minor,
        range,
    } = rim
    else {
        panic!("{rim:?}");
    };
    assert!(near(centre, [0.0, 10.0]), "{centre:?}");
    assert!(near(major, [0.0, -3.0]), "{major:?}");
    assert!(
        (minor[0].abs() - 3.0).abs() < 1e-6 && minor[1].abs() < 1e-6,
        "{minor:?}"
    );
    let at = |s: f64| {
        [
            centre[0] + major[0] * s.cosh() + minor[0] * s.sinh(),
            centre[1] + major[1] * s.cosh() + minor[1] * s.sinh(),
        ]
    };
    // The branch runs from base to base, or stops at its vertex where the
    // cone's seam splits it in two.
    let ends = [at(range.0), at(range.1)];
    let half = 91f64.sqrt();
    let on_base = |e: &[f64; 2]| e[1].abs() < 1e-6 && (e[0].abs() - half).abs() < 1e-6;
    let at_vertex = |e: &[f64; 2]| near(*e, [0.0, 7.0]);
    assert!(
        ends.iter().all(|e| on_base(e) || at_vertex(e)) && ends.iter().any(on_base),
        "{ends:?}"
    );

    // Everything past x + z = 5 cut away: the plane runs parallel to the
    // ruling on the -x side, and the rim on it is a parabola whose vertex
    // stands at (-2.5, 0, 7.5) and whose ends sit on the base circle.
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let x_axis = [s, 0.0, -s];
    let z_axis = [s, 0.0, s];
    let past_slant = SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length: 40.0,
            width: 40.0,
            height: 30.0,
        },
        placement: Placement {
            origin: [2.5 - 20.0 * x_axis[0], -20.0, 2.5 - 20.0 * x_axis[2]],
            x_axis,
            z_axis,
        },
        op: BooleanOp::Cut,
    };
    let solid = chain(&[cone, past_slant]);
    let slant = ProfilePlane {
        origin: [2.5, 0.0, 2.5],
        x_axis,
        y_axis: [0.0, 1.0, 0.0],
        normal: z_axis,
    };
    let rim = kernel_ogeom::QUERIES
        .project_edge(&solid.brep_blob, [0.0, 5.0, 5.0], &slant)
        .expect("the rim projects");
    let ProjectedEdge::Parabola {
        vertex,
        axis,
        focal,
        range,
    } = rim
    else {
        panic!("{rim:?}");
    };
    assert!(near(vertex, [-10.0 * s, 0.0]), "{vertex:?}");
    assert!(near(axis, [1.0, 0.0]), "{axis:?}");
    let at = |t: f64| {
        let along = t * t / (4.0 * focal);
        [
            vertex[0] + axis[0] * along - axis[1] * t,
            vertex[1] + axis[1] * along + axis[0] * t,
        ]
    };
    // The base circle meets x = 5 at y = ±√75, which stands 5/√2 along
    // the plane's x.
    let ends = [at(range.0), at(range.1)];
    let half = 75f64.sqrt();
    assert!(
        ends.iter()
            .all(|e| (e[0] - 5.0 * s).abs() < 1e-6 && (e[1].abs() - half).abs() < 1e-6),
        "{ends:?}"
    );
}

/// A parabola or a hyperbola edge projects as that conic, exact: every
/// point along the edge, dropped onto the plane, lies on the curve the
/// projection gives, between its ends.
#[test]
fn a_conic_edge_projects_as_its_conic() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    use ogeom::core::Tolerances;
    use ogeom::geom::{Curve, Curve3d as _, HyperbolaCurve, ParabolaCurve};
    use ogeom::math::{Direction, Frame, Hyperbola, Parabola, Point, Vector};
    let tol = Tolerances::millimetres();
    // Each conic in a plane tilted 30° about X, projected onto XY.
    let tilt = Direction::new(Vector::new(0.0, -0.5, 0.75f64.sqrt()), tol).unwrap();
    let frame = Frame::new(Point::new(1.0, 2.0, 5.0), tilt, Direction::X, tol).unwrap();
    let curves = [
        Curve::Parabola(
            ParabolaCurve::new(Parabola::new(frame, 2.0, tol).unwrap(), 100.0).unwrap(),
        ),
        Curve::Hyperbola(
            HyperbolaCurve::new(Hyperbola::new(frame, 4.0, 2.0, tol).unwrap(), 10.0).unwrap(),
        ),
    ];
    for curve in curves {
        let range = (-1.0, 1.5);
        let mut model = ogeom::topo::Model::new();
        let edge = ogeom::algo::make_edge(&mut model, curve.clone(), range, tol)
            .unwrap()
            .shape;
        let blob = ogeom::io::native::write(
            &model,
            std::slice::from_ref(&edge),
            ogeom::io::native::WriteOptions {
                triangulations: false,
            },
        )
        .unwrap()
        .into_bytes();
        let along: Vec<[f64; 2]> = (0..=20)
            .map(|i| {
                let t = range.0 + (range.1 - range.0) * f64::from(i) / 20.0;
                let p = curve.point_at(t, tol).unwrap();
                [p.x, p.y]
            })
            .collect();
        let mid = curve.point_at(0.25, tol).unwrap();
        let projected = kernel_ogeom::QUERIES
            .project_edge(&blob, [mid.x, mid.y, mid.z], &xy_plane())
            .expect("the conic projects");
        let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
        // Each point's parameter on the projected curve, and how far off
        // the curve it stands.
        let (on, ends): (Vec<(f64, f64)>, (f64, f64)) = match &projected {
            ProjectedEdge::Parabola {
                vertex,
                axis,
                focal,
                range,
            } => {
                let side = [-axis[1], axis[0]];
                let on = along
                    .iter()
                    .map(|p| {
                        let d = [p[0] - vertex[0], p[1] - vertex[1]];
                        let (u, s) = (dot(d, *axis), dot(d, side));
                        (s, (u - s * s / (4.0 * focal)).abs())
                    })
                    .collect();
                (on, *range)
            }
            ProjectedEdge::Hyperbola {
                centre,
                major,
                minor,
                range,
            } => {
                let on = along
                    .iter()
                    .map(|p| {
                        let d = [p[0] - centre[0], p[1] - centre[1]];
                        let c = dot(d, *major) / dot(*major, *major);
                        let s = (dot(d, *minor) / dot(*minor, *minor)).asinh();
                        (s, (c - s.cosh()).abs())
                    })
                    .collect();
                (on, *range)
            }
            other => panic!("{other:?}"),
        };
        for (s, off) in on {
            assert!(off < 1e-9, "{off} off {projected:?}");
            assert!(
                s >= ends.0 - 1e-9 && s <= ends.1 + 1e-9,
                "{s} past {ends:?}"
            );
        }
    }
}

/// An edge on an offset of a line or a circle, as a file may state one,
/// projects as the segment or arc it is: a sketch takes it as its own line
/// or arc, ends where the edge's are.
#[test]
fn an_offset_edge_projects_as_a_line_or_an_arc() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    use ogeom::core::Tolerances;
    use ogeom::geom::{CircleCurve, Curve, Curve3d as _, LineCurve, OffsetCurve};
    use ogeom::math::{Axis, Circle, Direction, Frame, Point, Vector};
    let tol = Tolerances::millimetres();
    let centre = Frame::new(Point::new(1.0, 2.0, 5.0), Direction::Z, Direction::X, tol).unwrap();
    let line = Axis {
        location: Point::new(1.0, 2.0, 3.0),
        direction: Direction::new(Vector::new(1.0, 1.0, 0.0), tol).unwrap(),
    };
    let offset = |basis: Curve| {
        Curve::Offset(Box::new(
            OffsetCurve::new(basis, 2.0, Direction::Z).unwrap(),
        ))
    };
    let rim = offset(Curve::Circle(CircleCurve::new(
        Circle::new(centre, 4.0, tol).unwrap(),
    )));
    let wall = offset(Curve::Line(LineCurve::new(line)));
    for (curve, range) in [(rim, (0.5, 2.0)), (wall, (-4.0, 6.0))] {
        let mut model = ogeom::topo::Model::new();
        let edge = ogeom::algo::make_edge(&mut model, curve.clone(), range, tol)
            .unwrap()
            .shape;
        let blob = ogeom::io::native::write(
            &model,
            std::slice::from_ref(&edge),
            ogeom::io::native::WriteOptions {
                triangulations: false,
            },
        )
        .unwrap()
        .into_bytes();
        let at = |t: f64| {
            let p = curve.point_at(t, tol).unwrap();
            [p.x, p.y]
        };
        let mid = curve.point_at((range.0 + range.1) / 2.0, tol).unwrap();
        let projected = kernel_ogeom::QUERIES
            .project_edge(&blob, [mid.x, mid.y, mid.z], &xy_plane())
            .expect("the offset edge projects");
        let ends = match projected {
            ProjectedEdge::Line { start, end } => [start, end],
            ProjectedEdge::Circle {
                centre,
                radius,
                range: (a, b),
            } => {
                assert!((centre[0] - 1.0).abs() < 1e-9 && (centre[1] - 2.0).abs() < 1e-9);
                assert!((radius - 6.0).abs() < 1e-9, "{radius}");
                [a, b].map(|a| [centre[0] + radius * a.cos(), centre[1] + radius * a.sin()])
            }
            other => panic!("{other:?}"),
        };
        for (got, want) in ends.iter().zip([at(range.0), at(range.1)]) {
            assert!(
                (got[0] - want[0]).hypot(got[1] - want[1]) < 1e-9,
                "{got:?} vs {want:?}"
            );
        }
    }
}

/// A profile's regions mesh where they stand, holes left open: a 10 × 10
/// square with a 4 × 4 hole covers 84 mm², all of it in the plane.
#[test]
fn a_profile_meshes_to_its_regions() {
    use kernel_api::KernelQueries;
    let profile = kernel_api::Profile {
        plane: ProfilePlane {
            origin: [0.0, 0.0, 5.0],
            ..xy_plane()
        },
        wires: vec![
            rect_wire(0.0, 0.0, 10.0, 10.0),
            rect_wire(3.0, 3.0, 7.0, 7.0),
        ],
    };
    let mesh = kernel_ogeom::QUERIES
        .profile_mesh(&profile)
        .expect("the profile meshes");
    let area: f64 = mesh
        .indices
        .chunks(3)
        .map(|t| {
            let p = |i: u32| mesh.positions[i as usize].map(f64::from);
            let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
            (u[0] * v[1] - u[1] * v[0]).abs() / 2.0
        })
        .sum();
    assert!((area - 84.0).abs() < 1e-3, "area {area}");
    assert!(mesh.positions.iter().all(|p| (p[2] - 5.0).abs() < 1e-5));
}

/// A half space bounded by a plane, the material on `inside`'s side.
fn half_space_at(
    model: &mut ogeom::topo::Model,
    origin: ogeom::math::Point,
    normal: ogeom::math::Direction,
    inside: ogeom::math::Point,
) -> ogeom::topo::Shape {
    let tol = ogeom::core::Tolerances::millimetres();
    let plane = ogeom::math::Plane::through(origin, normal);
    let surface = ogeom::geom::PlaneSurface::over(plane, (-1.0e6, 1.0e6), (-1.0e6, 1.0e6)).unwrap();
    let face = ogeom::algo::make_natural_face(model, ogeom::geom::SurfaceGeometry::Plane(surface))
        .unwrap()
        .shape;
    ogeom::algo::make_half_space(model, &face, inside, tol)
        .unwrap()
        .shape
}

/// A plane well clear of a box sections nothing from it.
#[test]
fn a_half_space_clear_of_a_solid_sections_nothing() {
    use ogeom::math::{Direction, Frame, Point};
    use ogeom::topo::{Model, ShapeType, explore_unique};
    let tol = ogeom::core::Tolerances::millimetres();
    let mut model = Model::new();
    let cube = ogeom::algo::make_box(&mut model, Frame::WORLD, (10.0, 10.0, 10.0), tol)
        .unwrap()
        .shape;
    let half = half_space_at(
        &mut model,
        Point::new(0.0, 0.0, 40.0),
        Direction::Z,
        Point::new(0.0, 0.0, 39.0),
    );
    let section = ogeom::boolean::section(&mut model, &cube, &half, tol)
        .unwrap()
        .shape;
    let edges = explore_unique(&model, &section, ShapeType::Edge).unwrap();
    assert!(edges.is_empty(), "{} edges", edges.len());
}

/// A face on its own is sectioned by a half space into the curves the
/// plane crosses it along, as its solid is.
#[test]
fn a_face_on_its_own_is_sectioned_by_a_half_space() {
    use ogeom::math::{Direction, Frame, Point};
    use ogeom::topo::{Model, ShapeType, explore_unique};
    let tol = ogeom::core::Tolerances::millimetres();
    let mut model = Model::new();
    let cube = ogeom::algo::make_box(&mut model, Frame::WORLD, (10.0, 10.0, 10.0), tol)
        .unwrap()
        .shape;
    let side = explore_unique(&model, &cube, ShapeType::Face)
        .unwrap()
        .into_iter()
        .find(|face| {
            ogeom::algo::shape_bounds(&model, face, tol)
                .unwrap()
                .high()
                .is_some_and(|p| p.x.abs() < 1e-3)
        })
        .expect("the side at x = 0");
    let half = half_space_at(
        &mut model,
        Point::new(0.0, 0.0, 4.0),
        Direction::Z,
        Point::new(0.0, 0.0, 3.0),
    );
    let section = ogeom::boolean::section(&mut model, &side, &half, tol)
        .expect("a face is sectioned")
        .shape;
    let edges = explore_unique(&model, &section, ShapeType::Edge).unwrap();
    assert_eq!(edges.len(), 1, "the line across the side at z = 4");
}

/// A plane cuts a face into the curves it crosses it along, in the plane's
/// own coordinates: a box's side into a line, a cylinder's side into its
/// circle across, or into two lines along it; a face the plane misses
/// comes to nothing.
#[test]
fn a_face_cut_by_a_plane_gives_the_curves_where_they_cross() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    let cube = chain(&[box_of(10.0, 10.0, 10.0)]);
    let side = kernel_ogeom::QUERIES
        .section_face(&cube.brep_blob, [0.0, 5.0, 5.0], &plane_at_z(4.0))
        .expect("the side is cut");
    let [ProjectedEdge::Line { start, end }] = side.as_slice() else {
        panic!("{side:?}");
    };
    let mut ys = [start[1], end[1]];
    ys.sort_by(f64::total_cmp);
    assert!(start[0].abs() < 1e-7 && end[0].abs() < 1e-7);
    assert!(
        ys[0].abs() < 1e-7 && (ys[1] - 10.0).abs() < 1e-7,
        "{side:?}"
    );
    let missed = kernel_ogeom::QUERIES
        .section_face(&cube.brep_blob, [0.0, 5.0, 5.0], &plane_at_z(40.0))
        .expect("a plane that misses cuts nothing");
    assert!(missed.is_empty(), "{missed:?}");

    let rod = chain(&[primitive(PrimitiveKind::Cylinder {
        radius: 5.0,
        height: 12.0,
        angle_deg: 360.0,
    })]);
    let across = kernel_ogeom::QUERIES
        .section_face(&rod.brep_blob, [5.0, 0.0, 6.0], &plane_at_z(6.0))
        .expect("the side is cut across");
    let circle = across.iter().find_map(|e| match e {
        ProjectedEdge::Circle { centre, radius, .. } => Some((*centre, *radius)),
        _ => None,
    });
    let arcs: f64 = across
        .iter()
        .map(|e| match e {
            ProjectedEdge::Circle { range, .. } => range.1 - range.0,
            _ => 0.0,
        })
        .sum();
    assert!(
        (arcs - std::f64::consts::TAU).abs() < 1e-6,
        "a whole turn: {across:?}"
    );
    let (centre, radius) = circle.unwrap();
    assert!(centre[0].abs() < 1e-7 && centre[1].abs() < 1e-7 && (radius - 5.0).abs() < 1e-7);
    // Through its axis, the side is cut along two lines.
    let upright = ProfilePlane {
        origin: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [0.0, -1.0, 0.0],
    };
    let along = kernel_ogeom::QUERIES
        .section_face(&rod.brep_blob, [5.0, 0.0, 6.0], &upright)
        .expect("the side is cut along");
    assert_eq!(along.len(), 2, "{along:?}");
    for edge in &along {
        let ProjectedEdge::Line { start, end } = edge else {
            panic!("{along:?}");
        };
        assert!((start[0].abs() - 5.0).abs() < 1e-7 && (start[0] - end[0]).abs() < 1e-7);
        assert!(((start[1] - end[1]).abs() - 12.0).abs() < 1e-7);
    }
}

/// A 10 mm cube with a 4 mm bore down its middle, along Z.
fn bored_cube() -> kernel_api::SolidBuildResult {
    let ops = [
        box_of(10.0, 10.0, 10.0),
        SolidOp::Primitive {
            kind: PrimitiveKind::Cylinder {
                radius: 2.0,
                height: 12.0,
                angle_deg: 360.0,
            },
            placement: Placement {
                origin: [5.0, 5.0, -1.0],
                ..Placement::default()
            },
            op: BooleanOp::Cut,
        },
    ];
    chain(&ops)
}

/// The length of a polyline.
fn run_length(points: &[[f64; 3]]) -> f64 {
    points
        .windows(2)
        .map(|w| {
            (0..3)
                .map(|i| (w[1][i] - w[0][i]).powi(2))
                .sum::<f64>()
                .sqrt()
        })
        .sum()
}

fn same_point(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
}

/// A plane across a bored cube cuts it into two closed loops, its square
/// outside and the bore's circle, each curve running on from the last;
/// asked of one face, only that face's line comes back, open; a plane
/// that misses cuts nothing.
#[test]
fn a_shape_cut_by_a_plane_gives_its_section_as_loops() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    let cube = bored_cube();
    let runs = kernel_ogeom::QUERIES
        .section(&cube.brep_blob, &plane_at_z(4.0), None)
        .expect("the cube is cut");
    assert_eq!(runs.len(), 2, "{runs:?}");
    let mut lengths: Vec<f64> = runs
        .iter()
        .map(|run| {
            assert!(run.closed, "{run:?}");
            for pair in run.curves.windows(2) {
                assert!(same_point(
                    *pair[0].points.last().unwrap(),
                    pair[1].points[0]
                ));
            }
            for curve in &run.curves {
                assert!(curve.points.iter().all(|p| (p[2] - 4.0).abs() < 1e-7));
            }
            run.curves.iter().map(|c| run_length(&c.points)).sum()
        })
        .collect();
    lengths.sort_by(f64::total_cmp);
    assert!(
        (lengths[0] - 4.0 * std::f64::consts::PI).abs() < 0.1,
        "{lengths:?}"
    );
    assert!((lengths[1] - 40.0).abs() < 1e-6, "{lengths:?}");
    let bore = runs
        .iter()
        .find(|run| {
            run.curves
                .iter()
                .all(|c| matches!(c.curve, ProjectedEdge::Circle { .. }))
        })
        .expect("the bore's run is circles");
    let ProjectedEdge::Circle { centre, radius, .. } = bore.curves[0].curve else {
        unreachable!()
    };
    assert!((centre[0] - 5.0).abs() < 1e-7 && (centre[1] - 5.0).abs() < 1e-7);
    assert!((radius - 2.0).abs() < 1e-7);

    let side = kernel_ogeom::QUERIES
        .section(&cube.brep_blob, &plane_at_z(4.0), Some([0.0, 5.0, 5.0]))
        .expect("the side is cut");
    let [run] = side.as_slice() else {
        panic!("{side:?}");
    };
    assert!(!run.closed && run.curves.len() == 1, "{run:?}");
    assert!(matches!(run.curves[0].curve, ProjectedEdge::Line { .. }));

    let missed = kernel_ogeom::QUERIES
        .section(&cube.brep_blob, &plane_at_z(40.0), None)
        .expect("a plane that misses cuts nothing");
    assert!(missed.is_empty(), "{missed:?}");
}

/// A plane along a round solid's seam keeps the curve on the seam: a
/// cylinder cut through its axis comes to one closed loop round its
/// outline, a torus cut across its middle to both its circles, the outer
/// one on the tube's seam, whether the whole shape or its one round face
/// is asked.
#[test]
fn a_plane_along_a_seam_keeps_the_curve_on_it() {
    use kernel_api::{KernelQueries, ProjectedEdge};
    let rod = chain(&[primitive(PrimitiveKind::Cylinder {
        radius: 5.0,
        height: 12.0,
        angle_deg: 360.0,
    })]);
    let upright = ProfilePlane {
        origin: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [0.0, -1.0, 0.0],
    };
    let runs = kernel_ogeom::QUERIES
        .section(&rod.brep_blob, &upright, None)
        .expect("the rod is cut");
    let [run] = runs.as_slice() else {
        panic!("{runs:?}");
    };
    assert!(run.closed, "{run:?}");
    let length: f64 = run.curves.iter().map(|c| run_length(&c.points)).sum();
    assert!((length - 44.0).abs() < 1e-6, "{length}");

    let ring = chain(&[primitive(PrimitiveKind::Torus {
        radius1: 8.0,
        radius2: 2.0,
        angle1_deg: 0.0,
        angle2_deg: 0.0,
        angle3_deg: 360.0,
    })]);
    let runs = kernel_ogeom::QUERIES
        .section(&ring.brep_blob, &plane_at_z(0.0), None)
        .expect("the ring is cut");
    let radii = |curves: &[ProjectedEdge]| {
        let mut turns: Vec<(f64, f64)> = Vec::new();
        for curve in curves {
            let ProjectedEdge::Circle {
                centre,
                radius,
                range,
            } = curve
            else {
                panic!("{curves:?}");
            };
            assert!(
                centre[0].abs() < 1e-7 && centre[1].abs() < 1e-7,
                "{curves:?}"
            );
            match turns.iter_mut().find(|(r, _)| (r - radius).abs() < 1e-7) {
                Some((_, swept)) => *swept += range.1 - range.0,
                None => turns.push((*radius, range.1 - range.0)),
            }
        }
        turns.sort_by(|a, b| a.0.total_cmp(&b.0));
        turns
    };
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs.iter().all(|run| run.closed), "{runs:?}");
    let whole: Vec<ProjectedEdge> = runs
        .iter()
        .flat_map(|run| run.curves.iter().map(|c| c.curve.clone()))
        .collect();
    let face = kernel_ogeom::QUERIES
        .section_face(&ring.brep_blob, [10.0, 0.0, 0.0], &plane_at_z(0.0))
        .expect("the ring's face is cut");
    for curves in [whole, face] {
        let turns = radii(&curves);
        assert_eq!(turns.len(), 2, "{curves:?}");
        for ((radius, swept), want) in turns.iter().zip([6.0, 10.0]) {
            assert!((radius - want).abs() < 1e-7, "{turns:?}");
            assert!(
                (swept - std::f64::consts::TAU).abs() < 1e-6,
                "once round: {turns:?}"
            );
        }
    }
}

/// A bored cube's top has two loops, its square first and then the bore's
/// rim, each edge running on from the last; the bore's own face has its
/// seam twice, once each way.
#[test]
fn a_face_s_loops_come_outer_first_each_edge_in_turn() {
    use kernel_api::KernelQueries;
    let cube = bored_cube();
    let top = kernel_ogeom::QUERIES
        .face_loops(&cube.brep_blob, [1.0, 1.0, 10.0])
        .expect("the top's loops");
    assert_eq!(top.len(), 2, "{top:?}");
    let length = |edges: &[kernel_api::LoopEdge]| -> f64 {
        edges.iter().map(|e| run_length(&e.points)).sum()
    };
    assert_eq!(top[0].len(), 4);
    assert!((length(&top[0]) - 40.0).abs() < 1e-6);
    assert!((length(&top[1]) - 4.0 * std::f64::consts::PI).abs() < 0.1);
    for edges in &top {
        assert!(edges.iter().all(|e| !e.seam));
        for (a, b) in edges.iter().zip(edges.iter().cycle().skip(1)) {
            assert!(
                same_point(*a.points.last().unwrap(), b.points[0]),
                "{edges:?}"
            );
            assert!(a.points.iter().all(|p| (p[2] - 10.0).abs() < 1e-7));
        }
    }

    let bore = kernel_ogeom::QUERIES
        .face_loops(&cube.brep_blob, [7.0, 5.0, 5.0])
        .expect("the bore's loops");
    let seams = bore.iter().flatten().filter(|e| e.seam).count();
    assert_eq!(seams, 2, "{bore:?}");
}

/// Two boxes where they overlap share a solid of the overlap's volume, in
/// the first box's frame; flush or apart, they share none.
#[test]
fn two_solids_overlap_by_the_volume_they_share() {
    use kernel_api::KernelQueries;
    let cube = [SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length: 10.0,
            width: 10.0,
            height: 10.0,
        },
        placement: Placement::default(),
        op: BooleanOp::NewSolid,
    }];
    let solid = chain(&cube);
    let blob = &solid.brep_blob;
    let shared = kernel_ogeom::QUERIES
        .overlap(blob, blob, &translate(6.0, 5.0, 0.0))
        .unwrap()
        .expect("they overlap");
    assert!(
        (shared.volume_mm3 - 4.0 * 5.0 * 10.0).abs() < 1e-6,
        "{}",
        shared.volume_mm3
    );
    let (lo, hi) = shared.mesh.bounds().expect("the shared solid is drawn");
    assert!(
        (lo[0] - 6.0).abs() < 1e-3 && (hi[0] - 10.0).abs() < 1e-3 && (lo[1] - 5.0).abs() < 1e-3,
        "{lo:?} {hi:?}"
    );
    let centre = shared.centre_mm;
    assert!(
        (centre[0] - 8.0).abs() < 1e-6 && (centre[1] - 7.5).abs() < 1e-6,
        "{centre:?}"
    );
    for apart in [translate(10.0, 0.0, 0.0), translate(30.0, 0.0, 0.0)] {
        let none = kernel_ogeom::QUERIES.overlap(blob, blob, &apart).unwrap();
        assert!(none.is_none(), "{apart:?}");
    }
}

/// A pad run from a sketch beside a cylinder toward its side stops on the
/// curved surface itself, not on a plane through where it is first met:
/// to the first face, up to the picked face, and up to it with an offset.
#[test]
fn a_pad_stops_exactly_on_a_curved_face() {
    let rod = primitive(PrimitiveKind::Cylinder {
        radius: 10.0,
        height: 20.0,
        angle_deg: 360.0,
    });
    // A 4 × 10 rectangle on the plane x = 30, facing +X, padded back
    // toward the rod (reversed).
    let beside = ProfilePlane {
        origin: [30.0, 0.0, 0.0],
        x_axis: [0.0, 1.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
    };
    let pad = |termination: ExtrudeTermination| {
        extrude_on(
            beside,
            vec![rect_wire(-2.0, 5.0, 2.0, 15.0)],
            termination,
            true,
            BooleanOp::Fuse,
        )
    };
    // The pad from x = 30 in to a cylinder of radius `r`, across y in
    // [-2, 2] and 10 high: 10 × ∫ (30 − √(r² − y²)) dy.
    let pad_volume = |r: f64| {
        let chord = 2.0 * (r * r - 4.0).sqrt() + r * r * (2.0 / r).asin();
        10.0 * (120.0 - chord)
    };
    let rod_volume = std::f64::consts::PI * 100.0 * 20.0;
    let cases = [
        ("to first", ExtrudeTermination::ToFirst, pad_volume(10.0)),
        (
            "up to face",
            ExtrudeTermination::UpToFace {
                name: 0,
                point: [10.0, 0.0, 10.0],
                normal: [1.0, 0.0, 0.0],
                offset: 0.0,
            },
            pad_volume(10.0),
        ),
        (
            "up to face, 1 mm off",
            ExtrudeTermination::UpToFace {
                name: 0,
                point: [10.0, 0.0, 10.0],
                normal: [1.0, 0.0, 0.0],
                offset: 1.0,
            },
            pad_volume(11.0),
        ),
    ];
    for (name, termination, want_pad) in cases {
        let solid = try_chain(&[rod.clone(), pad(termination)])
            .unwrap_or_else(|e| panic!("{name}: builds: {e}"));
        let volume = volume(&solid.brep_blob);
        let want = rod_volume + want_pad;
        assert!(
            (volume - want).abs() < 1e-3 * want,
            "{name}: volume {volume}, want {want}"
        );
    }
}

/// Up to a picked flat face: the base's face nearest the pick, pushed out
/// by the offset.
#[test]
fn a_pad_stops_on_the_picked_flat_face_and_its_offset() {
    // A 20 × 20 × 10 block with a 10 × 10 step, 5 high, on top.
    let block = block();
    let step = extrude_on(
        plane_at_z(10.0),
        vec![rect_wire(0.0, 0.0, 10.0, 10.0)],
        ExtrudeTermination::Blind { distance: 5.0 },
        false,
        BooleanOp::Fuse,
    );
    // A pad from z = 20 down beside the step, up to the block's top face
    // (picked at z = 10), 2 mm off it.
    let pad = extrude_on(
        plane_at_z(20.0),
        vec![rect_wire(12.0, 12.0, 18.0, 18.0)],
        ExtrudeTermination::UpToFace {
            name: 0,
            point: [15.0, 15.0, 10.0],
            normal: [0.0, 0.0, 1.0],
            offset: 2.0,
        },
        true,
        BooleanOp::Fuse,
    );
    let solid = chain(&[block, step, pad]);
    let volume = volume(&solid.brep_blob);
    // Block, step, and a 6 × 6 pad from z = 12 to z = 20.
    let want = 4000.0 + 500.0 + 36.0 * 8.0;
    assert!((volume - want).abs() < 1e-3, "volume {volume}, want {want}");
}

/// A pad up to a picked face, mirrored, stops on the face's mirror image
/// with its offset: the copy's stop is looked for where the copy is, not
/// on the original's face behind it.
#[test]
fn a_mirrored_pad_stops_on_the_mirror_of_its_face() {
    // From the plane x = 30 back toward the block, up to its face x = 20,
    // 2 mm off it: a 4 × 4 pad from x = 22 to 30.
    let beside = ProfilePlane {
        origin: [30.0, 0.0, 0.0],
        x_axis: [0.0, 1.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
    };
    let pad = extrude_on(
        beside,
        vec![rect_wire(8.0, 3.0, 12.0, 7.0)],
        ExtrudeTermination::UpToFace {
            name: 0,
            point: [20.0, 10.0, 5.0],
            normal: [1.0, 0.0, 0.0],
            offset: 2.0,
        },
        true,
        BooleanOp::Fuse,
    );
    let across_x10: [[f64; 4]; 4] = [
        [-1.0, 0.0, 0.0, 20.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    // The copy runs from x = -10 to the block's face x = 0, 2 mm off it.
    assert_volume(
        &[
            block(),
            pad,
            SolidOp::Transform {
                transforms: vec![across_x10],
                originals: vec![1],
            },
        ],
        4000.0 + 2.0 * 16.0 * 8.0,
        "block, pad and its mirror",
    );
}

/// The kernel's volume of the solid `ops` build.
fn volume_of(ops: &[SolidOp]) -> Result<f64, String> {
    try_chain(ops)
        .map(|built| volume(&built.brep_blob))
        .map_err(|e| e.to_string())
}

fn assert_volume(ops: &[SolidOp], want: f64, what: &str) {
    let got = volume_of(ops).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(
        (got - want).abs() <= want * 1e-4,
        "{what}: volume {got}, want {want}"
    );
}

/// `wire` walked the other way round: clockwise where it was
/// counter-clockwise.
fn walked_back(wire: &ProfileWire) -> ProfileWire {
    let mut segments = wire.segments.clone();
    segments.reverse();
    for s in &mut segments {
        if let ProfileSegment::Line { start, end } = s {
            std::mem::swap(start, end);
        }
    }
    ProfileWire::new(segments)
}

/// The XZ plane, v up along world Z: where a spine rising from the XY
/// plane is drawn.
fn xz_plane() -> ProfilePlane {
    ProfilePlane {
        origin: [0.0; 3],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [0.0, -1.0, 0.0],
    }
}

fn two_rail_solid(end: [f64; 2]) -> SolidOp {
    let rail = |x, end| Profile {
        plane: xz_plane(),
        wires: vec![ProfileWire::new(vec![ProfileSegment::Line {
            start: [x, 0.],
            end,
        }])],
    };
    let mut section = rect_wire(0., 0., 4., 2.);
    section.names = vec![11, 12, 13, 14];
    SolidOp::SweepTwoRails {
        profile: Profile {
            plane: xy_plane(),
            wires: vec![section],
        },
        first_rail: rail(0., [0., 12.]),
        second_rail: rail(4., end),
        op: BooleanOp::NewSolid,
    }
}

#[test]
fn a_two_rail_solid_scales_both_section_axes_and_keeps_the_rails_named() {
    use super::common::edge_names;
    use kernel_api::KernelQueries;
    let sweep = |end| {
        new_kernel()
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(
                    &[two_rail_solid(end)],
                    &TessellationSettings::default(),
                )
                .tags(&[173])
                .preview(Some(0..1)),
            )
            .unwrap()
    };
    let straight = sweep([4., 12.]);
    let wide = sweep([8., 12.]);
    // The section area grows as 8(1 + z/12)².
    for (built, want) in [(&straight, 96.), (&wide, 224.)] {
        let preview = built.preview.as_ref().unwrap();
        assert!(!preview.cuts && preview.shown.is_none());
        let (low, high) = preview.tool.bounds().unwrap();
        assert_eq!((low[2], high[2]), (0., 12.));
        assert!(is_sound(&built.brep_blob));
        assert_eq!(
            count_shapes(&built.brep_blob, ogeom::topo::ShapeType::Solid),
            1
        );
        assert!((volume(&built.brep_blob) - want).abs() < 1e-4);
        let names = built
            .mesh
            .face_names
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(names.len(), 6);
        assert!(!names.contains(&0));
    }
    for z in [3., 6., 9.] {
        let runs = kernel_ogeom::QUERIES
            .section(&wide.brep_blob, &plane_at_z(z), None)
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert!(runs[0].closed);
        for axis in 0..2 {
            let size = runs[0]
                .curves
                .iter()
                .flat_map(|c| &c.points)
                .map(|p| p[axis])
                .fold(f64::NEG_INFINITY, f64::max);
            let expected = [4., 2.][axis] * (1. + z / 12.);
            assert!(
                (size - expected).abs() < 1e-5,
                "section at {z}: {size} vs {expected}"
            );
        }
    }
    // Track the two rails and the cap boundaries after the second rail moves.
    for i in 0..4 {
        let names = |mesh: &kernel_api::TriMesh, slope: f32| {
            let mut pair = edge_names(mesh, |[x, y, z]| {
                y.abs() < 1e-5
                    && match i {
                        0 => x.abs() < 1e-5,
                        1 => (x - 4. - slope * z).abs() < 1e-5,
                        2 => z.abs() < 1e-5,
                        _ => (z - 12.).abs() < 1e-5,
                    }
            });
            pair.sort_unstable();
            pair
        };
        let pair = names(&straight.mesh, 0.);
        assert!(!pair.contains(&0) && pair[0] != pair[1]);
        assert_eq!(pair, names(&wide.mesh, 1. / 3.));
    }
}

#[test]
fn a_two_rail_solid_refuses_crossing_rails_and_incompatible_heights() {
    for (end, reason) in [([-4., 12.], "width"), ([8., 11.], "plane")] {
        let error = try_chain(&[two_rail_solid(end)]).unwrap_err();
        assert!(error.message.contains(reason), "{}", error.message);
    }
}

fn pipe_along(profile: ProfileWire, spine: Vec<ProfileSegment>) -> SolidOp {
    SolidOp::Pipe {
        certification: None,
        twist: Default::default(),
        profile: Profile {
            plane: xy_plane(),
            wires: vec![profile],
        },
        spine: Profile {
            plane: xz_plane(),
            wires: vec![ProfileWire {
                names: Vec::new(),
                segments: spine,
            }],
        },
        frame: kernel_api::PipeFrame::RotationMinimizing,
        corner: kernel_api::PipeCorner::Transformed,
        sections: Vec::new(),
        op: BooleanOp::NewSolid,
    }
}

fn scalene_section() -> ProfileWire {
    let corners = [[-2., -1.], [4., -1.], [-2., 2.]];
    ProfileWire::new(
        (0..3)
            .map(|i| ProfileSegment::Line {
                start: corners[i],
                end: corners[(i + 1) % 3],
            })
            .collect(),
    )
}

fn supported_pipe(frame: kernel_api::PipeFrame, segment: ProfileSegment, z: f64) -> SolidOp {
    // On a bend starting along Y the long side runs radially, the short
    // side down the axis.
    SolidOp::Pipe {
        profile: Profile {
            plane: xy_plane(),
            wires: vec![scalene_section()],
        },
        spine: Profile {
            plane: plane_at_z(z),
            wires: vec![ProfileWire::new(vec![segment])],
        },
        frame,
        certification: Some(0.001),
        twist: Default::default(),
        corner: kernel_api::PipeCorner::Transformed,
        sections: Vec::new(),
        op: BooleanOp::Fuse,
    }
}

#[test]
fn a_certified_pipe_keeps_the_section_against_a_moved_cylinder() {
    use kernel_api::{KernelQueries, PipeFrame};
    let drum = SolidOp::Primitive {
        kind: PrimitiveKind::Cylinder {
            radius: 20.,
            height: 10.,
            angle_deg: 360.,
        },
        placement: Placement {
            origin: [30., 0., 0.],
            ..Placement::default()
        },
        op: BooleanOp::NewSolid,
    };
    let support = FaceProbe {
        point: [30., 20., 5.],
        normal: [0., 1., 0.],
        name: 0,
    };
    let r = 20. * std::f64::consts::FRAC_1_SQRT_2;
    for frame in [
        PipeFrame::SurfaceNormal { support },
        PipeFrame::FaceNormal { support },
    ] {
        let bend = ProfileSegment::Arc {
            start: [50., 0.],
            mid: [30. + r, r],
            end: [30., 20.],
        };
        let ops = [drum.clone(), supported_pipe(frame, bend, 5.)];
        let preview = new_kernel()
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(&ops, &TessellationSettings::default())
                    .preview(Some(1..2)),
            )
            .unwrap();
        let result = chain(&ops);
        assert_eq!(preview.pipe_errors, result.pipe_errors);
        assert!(matches!(result.pipe_errors.as_slice(), [(1, e)] if (0.0..=0.001).contains(e)));
        assert_eq!(preview.mesh.bounds(), result.mesh.bounds());
        let tool = preview.preview.unwrap().tool;
        let (lo, hi) = tool.bounds().unwrap();
        assert_eq!((lo[2], hi[2]), (3., 6.));
        for angle in [15_f64, 45., 75.] {
            let (s, c) = angle.to_radians().sin_cos();
            let plane = ProfilePlane {
                origin: [30., 0., 0.],
                x_axis: [c, s, 0.],
                y_axis: [0., 0., 1.],
                normal: [s, -c, 0.],
            };
            let cuts = kernel_ogeom::QUERIES
                .section(&result.brep_blob, &plane, None)
                .unwrap();
            assert_eq!(cuts.len(), 1);
            // Only the part outside the drum remains visible. The sloping
            // edge from (24, 6) to (18, 3) meets the wall at (20, 4).
            for (radius, z) in [(20., 6.), (24., 6.), (20., 4.)] {
                assert!(
                    cuts[0]
                        .curves
                        .iter()
                        .flat_map(|curve| &curve.points)
                        .any(|p| {
                            (p[0] - 30. - radius * c)
                                .hypot(p[1] - radius * s)
                                .hypot(p[2] - z)
                                < 0.002
                        }),
                    "missing corner at {angle} degrees: {radius}, {z}"
                );
            }
        }
    }
}

#[test]
fn a_certified_pipe_distinguishes_a_plane_from_the_face_with_a_hole() {
    use kernel_api::PipeFrame;
    let block = box_of(30., 30., 10.);
    let bore = SolidOp::Primitive {
        kind: PrimitiveKind::Cylinder {
            radius: 3.,
            height: 12.,
            angle_deg: 360.,
        },
        placement: Placement {
            origin: [15., 15., -1.],
            ..Placement::default()
        },
        op: BooleanOp::Cut,
    };
    let support = FaceProbe {
        point: [5., 5., 10.],
        normal: [0., 0., 1.],
        name: 0,
    };
    let pipe = |frame, z| {
        supported_pipe(
            frame,
            ProfileSegment::Line {
                start: [15., 5.],
                end: [15., 25.],
            },
            z,
        )
    };
    let surface = PipeFrame::SurfaceNormal { support };
    let face = PipeFrame::FaceNormal { support };
    let on_face = chain(&[block.clone(), pipe(face.clone(), 10.)]);
    let on_surface = chain(&[block.clone(), bore.clone(), pipe(surface.clone(), 10.)]);
    // Above the plane the trapezoid is 1 high with sides 6 and 4.
    assert!((volume(&on_face.brep_blob) - 9100.).abs() < 1e-5);
    for built in [on_face, on_surface] {
        let (low, high) = built.mesh.bounds().unwrap();
        assert_eq!((low, high), ([0., 0., 0.], [30., 30., 11.]));
    }
    let trimmed = try_chain(&[block.clone(), bore, pipe(face.clone(), 10.)]).unwrap_err();
    assert!(trimmed.message.contains("support"), "{}", trimmed.message);
    // A straight spline that doubles back has zero speed in its interior.
    // Both ends have a tangent, but there is no frame across the cusp.
    let cusp = supported_pipe(
        surface.clone(),
        ProfileSegment::BSpline {
            control_points: vec![[15., 5.], [15., 25.], [15., 10.]],
            periodic: false,
        },
        10.,
    );
    let singular = try_chain(&[block.clone(), cusp]).unwrap_err();
    assert!(singular.message.contains("certif"), "{}", singular.message);
    let mut ordinary = pipe(face.clone(), 10.);
    let SolidOp::Pipe { certification, .. } = &mut ordinary else {
        unreachable!()
    };
    *certification = None;
    let incompatible = try_chain(&[block.clone(), ordinary]).unwrap_err();
    assert!(
        incompatible.message.contains("certif"),
        "{}",
        incompatible.message
    );
    let off = try_chain(&[block, pipe(surface, 10.1)]).unwrap_err();
    assert!(off.message.contains("support"), "{}", off.message);
    let mut no_base = pipe(face, 10.);
    let SolidOp::Pipe { op, .. } = &mut no_base else {
        unreachable!()
    };
    *op = BooleanOp::NewSolid;
    let missing = try_chain(&[no_base]).unwrap_err();
    assert!(missing.message.contains("support"), "{}", missing.message);
}

#[test]
fn pipe_twist_tracks_distance_not_spline_parameter() {
    use kernel_api::{KernelQueries, PipeTwist};
    // z(t) = 40t + 60t²: half the parameter reaches 35 mm, not 50 mm.
    // Keep the section small relative to the minimum spine speed so the
    // kernel can certify separation even at the slow end.
    let path = ProfileSegment::BSpline {
        control_points: vec![[0., 0.], [0., 20.], [0., 100.]],
        periodic: false,
    };
    let mut cache = kernel_ogeom::ChainCache::keeping_every_edit();
    for (law, middle, end) in [
        (PipeTwist::Linear(0.), 0., 0.),
        (PipeTwist::Linear(90.), 45., 90.),
        (PipeTwist::Linear(-90.), -45., -90.),
        (PipeTwist::Through(vec![(0.5, 30.), (1., -15.)]), 30., -15.),
    ] {
        let mut op = pipe_along(scalene_section(), vec![path.clone()]);
        let SolidOp::Pipe {
            certification,
            twist,
            ..
        } = &mut op
        else {
            unreachable!()
        };
        *certification = Some(0.001);
        *twist = law;
        let built = new_kernel()
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(&[op], &TessellationSettings::default())
                    .cache(Some(&mut cache))
                    .preview(Some(0..1)),
            )
            .unwrap_or_else(|e| panic!("turns through {middle}° to {end}°: {e}"));
        assert!(matches!(built.pipe_errors.as_slice(), [(0, e)] if (0.0..=0.001).contains(e)));
        let preview = built.preview.unwrap();
        let mid = kernel_ogeom::QUERIES
            .section(&built.brep_blob, &plane_at_z(50.), None)
            .unwrap();
        for (z, degrees) in [(0., 0_f64), (50., middle), (100., end)] {
            let (s, c) = degrees.to_radians().sin_cos();
            for (x, y) in [(-2., -1.), (4., -1.), (-2., 2.)] {
                let (u, v) = (x * c - y * s, x * s + y * c);
                // Allow the 0.001 mm fit plus another 0.001 for the section cut.
                let near = |[a, b, h]: [f64; 3]| (a - u).hypot(b - v).hypot(h - z) < 0.002;
                if z == 50. {
                    assert!(
                        mid.iter()
                            .flat_map(|run| &run.curves)
                            .flat_map(|curve| &curve.points)
                            .any(|&p| near(p)),
                        "missing ({u}, {v}) at {degrees} degrees"
                    );
                } else {
                    for mesh in [&built.mesh, &preview.tool] {
                        assert!(
                            mesh.positions.iter().any(|p| near(p.map(f64::from))),
                            "missing ({u}, {v}, {z}) at {degrees} degrees"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_pipe_turns_relative_to_its_support_normal() {
    let mut op = supported_pipe(
        kernel_api::PipeFrame::FaceNormal {
            support: FaceProbe {
                point: [5., 5., 10.],
                normal: [0., 0., 1.],
                name: 0,
            },
        },
        ProfileSegment::Line {
            start: [15., 5.],
            end: [15., 25.],
        },
        10.,
    );
    let SolidOp::Pipe { twist, .. } = &mut op else {
        unreachable!()
    };
    *twist = kernel_api::PipeTwist::Linear(-30.);
    let built = chain(&[box_of(30., 30., 10.), op]);
    // The corner (4, -1) starts at X+4, Z+1. Turning about +Y by -30°
    // lifts it clear of the support. Check the tip within the requested fit.
    let (s, c) = (-30_f64).to_radians().sin_cos();
    let (x, z) = (15. + 4. * c + s, 10. + c - 4. * s);
    assert!(built.mesh.positions.iter().any(|p| {
        let [a, b, h] = p.map(f64::from);
        (a - x).hypot(b - 25.).hypot(h - z) < 0.001
    }));
}

#[test]
fn a_pipe_refuses_invalid_twist_instead_of_sweeping_straight() {
    use kernel_api::PipeTwist::{Linear, Through};
    let fit = Some(0.001);
    for (law, request, expected) in [
        (Through(vec![]), fit, "station"),
        (Through(vec![(0., 10.), (1., 20.)]), fit, "increase"),
        (
            Through(vec![(0.5, 10.), (0.5, 15.), (1., 20.)]),
            fit,
            "increase",
        ),
        (
            Through(vec![(0.7, 10.), (0.4, 15.), (1., 20.)]),
            fit,
            "increase",
        ),
        (Through(vec![(0.9, 20.)]), fit, "station"),
        (Through(vec![(f64::NAN, 0.), (1., 0.)]), fit, "increase"),
        (Through(vec![(1., f64::INFINITY)]), fit, "finite"),
        (Linear(f64::NAN), fit, "finite"),
        (Linear(45.), None, "certif"),
    ] {
        let mut op = pipe_along(
            scalene_section(),
            vec![ProfileSegment::Line {
                start: [0., 0.],
                end: [0., 20.],
            }],
        );
        let SolidOp::Pipe {
            twist,
            certification,
            ..
        } = &mut op
        else {
            unreachable!()
        };
        *certification = request;
        *twist = law;
        let error = try_chain(&[op]).unwrap_err();
        assert!(error.message.contains(expected), "{error}");
    }
}

#[test]
fn certified_pipe_reports_the_bound_for_the_current_sweep_only() {
    let mut cache = kernel_ogeom::ChainCache::keeping_every_edit();
    let detail = TessellationSettings::default();
    let mut section = rect_wire(-2., -1., 2., 1.);
    section.names = vec![21, 22, 23, 24];
    let mut build = |length, request| {
        let mut op = pipe_along(
            section.clone(),
            vec![ProfileSegment::Line {
                start: [0., 0.],
                end: [0., length],
            }],
        );
        let SolidOp::Pipe { certification, .. } = &mut op else {
            unreachable!()
        };
        *certification = request;
        new_kernel()
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(&[op], &detail)
                    .tags(&[137])
                    .cache(Some(&mut cache))
                    .preview(Some(0..1)),
            )
            .unwrap()
    };
    let first = build(20., Some(0.001));
    for (length, tolerance) in [(20., 0.001), (15., 0.0001)] {
        let built = build(length, Some(tolerance));
        let [(0, bound)] = built.pipe_errors.as_slice() else {
            panic!("{:?}", built.pipe_errors)
        };
        assert!((0.0..=tolerance).contains(bound));
        assert!((volume(&built.brep_blob) - 8. * length).abs() < 1e-5);
        let preview = built.preview.unwrap();
        let (lo, hi) = preview.tool.bounds().unwrap();
        assert_eq!(lo, [-2., -1., 0.]);
        assert_eq!(hi, [2., 1., length as f32]);
        assert_eq!(built.mesh.face_names, first.mesh.face_names);
        assert_eq!(
            built
                .mesh
                .face_names
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            6
        );
    }
    assert!(build(15., None).pipe_errors.is_empty());
}

#[test]
fn a_certified_pipe_never_falls_back_to_an_ordinary_sweep() {
    let straight = ProfileSegment::Line {
        start: [0., 0.],
        end: [0., 20.],
    };
    let square = rect_wire(-1., -1., 1., 1.);
    let ellipse = ProfileWire::new(vec![ProfileSegment::Ellipse {
        center: [0., 0.],
        major: [2., 0.],
        ratio: 0.5,
    }]);
    let mut gap = square.clone();
    let ProfileSegment::Line { start, .. } = &mut gap.segments[1] else {
        unreachable!()
    };
    start[0] += 1e-5;
    for (profile, spine, tolerance, turn) in [
        (
            square,
            vec![
                straight.clone(),
                ProfileSegment::Line {
                    start: [0., 20.],
                    end: [10., 20.],
                },
            ],
            0.01,
            0.,
        ),
        (ellipse, vec![straight.clone()], 0.01, 0.),
        (gap.clone(), vec![straight.clone()], 1e-9, 0.),
        (gap, vec![straight], 1e-9, 30.),
    ] {
        let mut op = pipe_along(profile, spine);
        let SolidOp::Pipe {
            certification,
            twist,
            ..
        } = &mut op
        else {
            unreachable!()
        };
        *certification = Some(tolerance);
        *twist = kernel_api::PipeTwist::Linear(turn);
        let error = try_chain(&[op]).unwrap_err();
        assert!(error.message.contains("certif"), "{}", error.message);
    }
}

fn smooth_loft(a: ProfileWire, b: ProfileWire) -> SolidOp {
    SolidOp::Loft {
        sections: vec![
            Profile {
                plane: xy_plane(),
                wires: vec![a],
            },
            Profile {
                plane: plane_at_z(15.0),
                wires: vec![b],
            },
        ],
        ruled: false,
        closed: false,
        op: BooleanOp::NewSolid,
    }
}

/// A 2 x 2 square 10 to 12 mm from the sketch's Y axis, swept 20 mm up
/// it at pitch 5: four turns of a profile whose centroid runs 11 mm out.
fn helix_of(profile: ProfileWire, cone_angle_deg: f64, pitch: f64, height: f64) -> SolidOp {
    SolidOp::Sweep {
        profile: Profile {
            plane: xy_plane(),
            wires: vec![profile],
        },
        kind: SweepKind::Helix {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            pitch,
            height,
            left_handed: false,
            cone_angle_deg,
            reversed: false,
            turns: None,
            growth: None,
            through_all: false,
        },
        op: BooleanOp::NewSolid,
    }
}

/// Smooth lofts between equal sections and pipes measure what Pappus
/// says: a square or a circle lofted, a square piped up a line either way
/// round, a circle piped into a cylinder, and a square along a quarter arc
/// square to its start (its area times the length its centroid runs). A
/// conical helix builds.
#[test]
fn lofts_and_pipes_measure_what_their_sections_sweep() {
    use std::f64::consts::{FRAC_PI_2, PI};
    let square = rect_wire(-2.0, -2.0, 2.0, 2.0);
    let rise = || {
        vec![ProfileSegment::Line {
            start: [0.0, 0.0],
            end: [0.0, 20.0],
        }]
    };
    // A quarter circle rising from the origin, its centre 10 mm along X.
    let arc = vec![ProfileSegment::Arc {
        start: [0.0, 0.0],
        mid: [10.0 - 50f64.sqrt(), 50f64.sqrt()],
        end: [10.0, 10.0],
    }];
    let (wide, disc) = (rect_wire(-5.0, -5.0, 5.0, 5.0), circle_wire(0.0, 0.0, 5.0));
    let cases = [
        ("lofted squares", smooth_loft(wide.clone(), wide), 1500.0),
        (
            "lofted circles",
            smooth_loft(disc.clone(), disc),
            PI * 25.0 * 15.0,
        ),
        ("ccw pipe", pipe_along(square.clone(), rise()), 320.0),
        ("cw pipe", pipe_along(walked_back(&square), rise()), 320.0),
        (
            "cylinder",
            pipe_along(circle_wire(0.0, 0.0, 2.0), rise()),
            PI * 4.0 * 20.0,
        ),
        ("arc pipe", pipe_along(square, arc), 16.0 * 10.0 * FRAC_PI_2),
    ];
    for (what, op, want) in cases {
        assert_volume(&[op], want, what);
    }
    volume_of(&[helix_of(rect_wire(10.0, 0.0, 12.0, 2.0), 10.0, 5.0, 10.0)])
        .expect("a conical helix");
}

/// A helical sweep reaches exactly as far as its profile does and is as
/// big as Pappus says, measured at the default deflection as the app
/// measures; a clockwise profile coils as a counter-clockwise one does.
/// Part turns and more than a turn, close-pitched, measure in
/// `scripted_design::a_helix_of_part_turns_measures_exactly`.
#[test]
fn a_helical_sweep_reaches_its_profile_and_is_as_big_as_pappus_says() {
    let coil = rect_wire(10.0, 0.0, 12.0, 2.0);
    let turn = 4.0 * 2.0 * std::f64::consts::PI * 11.0;
    let built = chain(&[helix_of(coil.clone(), 0.0, 5.0, 5.0)]);
    let (min, max) = built.bounds_mm.unwrap();
    assert_close(max[0], 12.0, 1e-3, "outer radius");
    assert_close(min[1], 0.0, 1e-3, "starts on the profile");
    assert_close(max[1], 7.0, 1e-3, "height plus the profile");
    let ccw = volume(&built.brep_blob);
    assert!((ccw - turn).abs() <= turn * 1e-4, "1 turn: {ccw}");
    let cw = volume_of(&[helix_of(walked_back(&coil), 0.0, 5.0, 5.0)]).unwrap();
    assert!((ccw - cw).abs() < 1e-6, "{ccw} vs {cw}");
}

/// A through-all helix climbs as far as the solid it joins reaches along
/// its axis, then its height beyond: the coil fused to a 3 mm slab of
/// the axis runs 3 + 5 up, its profile 2 more.
#[test]
fn a_through_all_helix_runs_as_far_as_the_solid_reaches() {
    let coil = |boolean| {
        let mut coil = helix_of(rect_wire(10.0, 0.0, 12.0, 2.0), 0.0, 5.0, 5.0);
        if let SolidOp::Sweep {
            kind: SweepKind::Helix { through_all, .. },
            op,
            ..
        } = &mut coil
        {
            *through_all = true;
            *op = boolean;
        }
        coil
    };
    let built = chain(&[box_of(30.0, 3.0, 30.0), coil(BooleanOp::Fuse)]);
    let (_, max) = built.bounds_mm.unwrap();
    assert_close(
        max[1],
        10.0,
        1e-3,
        "the slab's reach, the height, the profile",
    );
    let alone = try_chain(&[coil(BooleanOp::NewSolid)]);
    assert!(alone.is_err(), "with no solid to run through it refuses");
}

/// Part turns and cut primitives measure what their angles keep: a
/// profile on its axis and a cylinder turned 270°, a sphere band turned
/// 270°; a sphere cut flat at its latitudes, a hemisphere from the equator
/// to either pole and a band between two parallels; an ellipsoid cut as a
/// sphere is, its upper half and a quarter turn of that, or whole; and a
/// hexagonal prism, upright or leaning without losing volume.
#[test]
fn part_turns_and_cut_primitives_measure_what_they_keep() {
    use kernel_api::PrimitiveKind::{Cylinder, Ellipsoid, Prism, Sphere};
    use std::f64::consts::PI;
    let prim = |kind| vec![primitive(kind)];
    let turn = |angle_deg: f64| {
        vec![SolidOp::Sweep {
            profile: Profile {
                plane: xy_plane(),
                wires: vec![rect_wire(0.0, 0.0, 5.0, 10.0)],
            },
            kind: SweepKind::Revolve {
                axis_origin: [0.0, 0.0],
                axis_dir: [0.0, 1.0],
                angle_deg,
                second_angle_deg: None,
                midplane: false,
                reversed: false,
                termination: Default::default(),
            },
            op: BooleanOp::NewSolid,
        }]
    };
    let sphere = |angle1_deg, angle2_deg, angle3_deg| {
        prim(Sphere {
            radius: 5.0,
            angle1_deg,
            angle2_deg,
            angle3_deg,
        })
    };
    let ellipsoid = |angle1_deg, angle3_deg| {
        prim(Ellipsoid {
            radius1: 8.0,
            radius2: 5.0,
            radius3: 3.0,
            angle1_deg,
            angle2_deg: 90.0,
            angle3_deg,
        })
    };
    let prism = |skew_x_deg| {
        prim(Prism {
            sides: 6,
            circumradius: 5.0,
            height: 7.0,
            skew_x_deg,
            skew_y_deg: 0.0,
        })
    };
    let cylinder = PI * 25.0 * 10.0;
    let hemisphere = 2.0 / 3.0 * PI * 125.0;
    // A zone of height 2h about the equator: pi (2h r^2 - (2/3) h^3).
    let h = 5.0 * 45f64.to_radians().sin();
    let band = PI * (2.0 * h * 25.0 - 2.0 / 3.0 * h.powi(3));
    let ellipsoid_whole = 4.0 / 3.0 * PI * 8.0 * 5.0 * 3.0;
    let hexagonal = 1.5 * 3f64.sqrt() * 25.0 * 7.0;
    let cases = [
        (
            "a profile on its axis turned 270°",
            turn(270.0),
            cylinder * 0.75,
            1e-4,
        ),
        (
            "a cylinder turned 270°",
            prim(Cylinder {
                radius: 5.0,
                height: 10.0,
                angle_deg: 270.0,
            }),
            cylinder * 0.75,
            1e-4,
        ),
        (
            "a sphere band turned 270°",
            sphere(-45.0, 45.0, 270.0),
            band * 0.75,
            1e-4,
        ),
        (
            "the upper hemisphere",
            sphere(0.0, 90.0, 360.0),
            hemisphere,
            1e-4,
        ),
        (
            "the lower hemisphere",
            sphere(-90.0, 0.0, 360.0),
            hemisphere,
            1e-4,
        ),
        ("the band", sphere(-45.0, 45.0, 360.0), band, 1e-4),
        (
            "an ellipsoid's upper half",
            ellipsoid(0.0, 360.0),
            ellipsoid_whole / 2.0,
            2e-3,
        ),
        (
            "a quarter turn of it",
            ellipsoid(0.0, 90.0),
            ellipsoid_whole / 8.0,
            8e-3,
        ),
        (
            "a whole ellipsoid",
            ellipsoid(-90.0, 360.0),
            ellipsoid_whole,
            1e-3,
        ),
        ("an upright prism", prism(0.0), hexagonal, 1e-4),
        ("a prism leaning 30°", prism(30.0), hexagonal, 1e-4),
    ];
    let mut measured = Vec::new();
    for (what, ops, want, tolerance) in cases {
        let built = try_chain(&ops).unwrap_or_else(|e| panic!("{what}: {e}"));
        let got = volume(&built.brep_blob);
        assert!(
            (got - want).abs() <= tolerance * want,
            "{what}: volume {got}, want {want}"
        );
        measured.push((got, built.bounds_mm.expect("bounds")));
    }
    // The ellipsoid's upper half stands on z = 0, as tall as its radius.
    let (lo, hi) = measured[6].1;
    assert!(
        lo[2].abs() < 1e-3 && (hi[2] - 3.0).abs() < 1e-3,
        "{lo:?}..{hi:?}"
    );
    // Leaning, the prism keeps its volume and widens by its shift.
    let (upright, (leaning, (lo, hi))) = (measured[9].0, measured[10]);
    assert!((leaning - upright).abs() < 1e-6 * upright);
    let shift = 7.0 * 30f32.to_radians().tan();
    assert!(
        (hi[0] - lo[0] - (10.0 + shift)).abs() < 1e-3,
        "{lo:?}..{hi:?}"
    );
}

#[test]
fn a_scaled_copy_standing_apart_is_whole() {
    let apart: [[f64; 4]; 4] = [
        [1.5, 0.0, 0.0, 10.0],
        [0.0, 1.5, 0.0, 0.0],
        [0.0, 0.0, 1.5, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert_volume(
        &[
            blind_pad(
                vec![rect_wire(0.0, 0.0, 4.0, 4.0)],
                4.0,
                BooleanOp::NewSolid,
            ),
            SolidOp::Transform {
                transforms: vec![apart],
                originals: vec![0],
            },
        ],
        64.0 + 216.0,
        "cube and its copy",
    );
}

#[test]
fn a_refined_solid_measures_exactly() {
    let ops = [
        block(),
        SolidOp::Sweep {
            profile: Profile {
                plane: plane_at_z(10.0),
                wires: vec![rect_wire(0.0, 0.0, 5.0, 5.0)],
            },
            kind: SweepKind::Extrude {
                termination: ExtrudeTermination::Blind { distance: 5.0 },
                second_side: None,
                symmetric: false,
                reversed: false,
                taper_deg: 0.0,
                direction: None,
            },
            op: BooleanOp::Fuse,
        },
        SolidOp::Refine,
    ];
    let mut kernel = new_kernel();
    let built = chain(&ops);
    let props = kernel.physical_properties(&built.brep_blob).unwrap();
    assert!(
        !props.approximate,
        "a box and a box on it have closed forms"
    );
    assert!((props.volume_mm3.unwrap() - 4125.0).abs() < 1e-6);
}

/// A pocket two lengths deep from a sketch lying on the solid's top face:
/// the tool reaching both ways from the face cuts like any other.
#[test]
fn a_two_sided_pocket_from_the_top_face_cuts() {
    let ops = [
        block(),
        SolidOp::Sweep {
            profile: Profile {
                plane: plane_at_z(10.0),
                wires: vec![rect_wire(5.0, 5.0, 15.0, 15.0)],
            },
            kind: SweepKind::Extrude {
                termination: ExtrudeTermination::Blind { distance: 4.0 },
                second_side: Some(ExtrudeTermination::Blind { distance: 2.0 }),
                symmetric: false,
                reversed: true,
                taper_deg: 0.0,
                direction: None,
            },
            op: BooleanOp::Cut,
        },
    ];
    assert_volume(&ops, 4000.0 - 100.0 * 4.0, "pocketed box");
}

/// A turned body's bounds reach its full radius on every side, not the
/// corners of the mesh that draws it.
#[test]
fn a_revolved_body_measures_its_full_radius() {
    let result = chain(&[SolidOp::Sweep {
        profile: Profile {
            plane: xy_plane(),
            wires: vec![rect_wire(4.0, 0.0, 6.0, 10.0)],
        },
        kind: SweepKind::Revolve {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            angle_deg: 360.0,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination: Default::default(),
        },
        op: BooleanOp::NewSolid,
    }]);
    let (lo, hi) = result.bounds_mm.expect("bounds");
    for axis in [0, 2] {
        assert!((hi[axis] - 6.0).abs() < 1e-5, "{hi:?}");
        assert!((lo[axis] + 6.0).abs() < 1e-5, "{lo:?}");
    }
    assert!(
        (hi[1] - 10.0).abs() < 1e-5 && lo[1].abs() < 1e-5,
        "{lo:?} {hi:?}"
    );
}

/// A drafted solid measures: its tilted face is a plane like any other.
#[test]
fn a_drafted_solid_measures() {
    let mut kernel = new_kernel();
    let result = chain(&[
        block(),
        SolidOp::Draft {
            both_ways: false,
            face_names: Vec::new(),
            angle_deg: 1.5,
            neutral_point: [10.0, 10.0, 0.0],
            neutral_normal: [0.0, 0.0, -1.0],
            pull_dir: None,
            faces: vec![[0.0, 10.0, 5.0]],
        },
    ]);
    let props = kernel
        .physical_properties(&result.brep_blob)
        .expect("the drafted box measures");
    // One wall leans in by tan(1.5°) over its 10 mm: a wedge of that
    // section comes off (or goes on) along the 20 mm wall.
    let wedge = 0.5 * 10.0 * 10.0 * 1.5f64.to_radians().tan() * 20.0;
    let volume = props.volume_mm3.expect("a volume");
    assert!(
        (volume - (4000.0 - wedge)).abs() < 1e-3 || (volume - (4000.0 + wedge)).abs() < 1e-3,
        "{volume}"
    );
}

/// A square swept along straight legs has flat sides, which measure
/// exactly.
#[test]
fn a_square_piped_along_straight_legs_has_flat_sides() {
    let mut kernel = new_kernel();
    let result = chain(&[pipe_along(
        rect_wire(-2.0, -2.0, 2.0, 2.0),
        vec![
            ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [0.0, 20.0],
            },
            ProfileSegment::Line {
                start: [0.0, 20.0],
                end: [20.0, 20.0],
            },
        ],
    )]);
    assert!(
        result
            .mesh
            .face_surfaces
            .iter()
            .all(|s| matches!(s, kernel_api::FaceSurface::Plane { .. })),
        "{:?}",
        result.mesh.face_surfaces
    );
    let props = kernel.physical_properties(&result.brep_blob).unwrap();
    assert!(!props.approximate);
    assert!((props.volume_mm3.unwrap() - 640.0).abs() < 1e-6);
}

/// Asked for, a build carries what the edited feature does: an adding
/// feature beside the body before it, a cutting one beside the body after
/// it, each with its own tool.
#[test]
fn a_build_previews_the_feature_it_is_asked_for() {
    let mut kernel = new_kernel();
    let detail = TessellationSettings::default();
    let base = block();
    let on_top = |op| SolidOp::Sweep {
        profile: Profile {
            plane: plane_at_z(10.0),
            wires: vec![rect_wire(5.0, 5.0, 15.0, 15.0)],
        },
        kind: SweepKind::Extrude {
            termination: ExtrudeTermination::Blind { distance: 4.0 },
            second_side: None,
            symmetric: false,
            reversed: op == BooleanOp::Cut,
            taper_deg: 0.0,
            direction: None,
        },
        op,
    };
    let z_range = |mesh: &kernel_api::TriMesh| {
        let (lo, hi) = mesh.bounds().unwrap();
        (lo[2], hi[2])
    };

    let pad = kernel
        .execute_solid_chain(
            kernel_ogeom::ChainRequest::new(&[base.clone(), on_top(BooleanOp::Fuse)], &detail)
                .preview(Some(1..2)),
        )
        .expect("a boss");
    let preview = pad.preview.expect("a preview");
    assert!(!preview.cuts);
    assert_eq!(z_range(&preview.tool), (10.0, 14.0), "the boss alone");
    let shown = preview.shown.expect("the body before it");
    assert_eq!(z_range(&shown.mesh), (0.0, 10.0));
    assert_eq!(z_range(&pad.mesh), (0.0, 14.0), "the build itself is whole");

    let pocket = kernel
        .execute_solid_chain(
            kernel_ogeom::ChainRequest::new(&[base.clone(), on_top(BooleanOp::Cut)], &detail)
                .preview(Some(1..2)),
        )
        .expect("a pocket");
    let preview = pocket.preview.expect("a preview");
    assert!(preview.cuts);
    assert_eq!(z_range(&preview.tool), (6.0, 10.0), "the cut alone");
    let shown = preview.shown.expect("the body after it");
    let volume = volume(&shown.brep_blob);
    assert!((volume - (4000.0 - 400.0)).abs() < 1e-6, "{volume}");

    let first = kernel
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(&[base], &detail).preview(Some(0..1)))
        .expect("a box");
    assert!(
        first.preview.expect("a preview").shown.is_none(),
        "nothing before it"
    );
}

/// A round or bevel has no tool of its own: its preview draws what it
/// takes off over the body after it, as a pocket's does, or, where it
/// only adds (an inside round), what it adds over the body before it.
#[test]
fn a_dress_up_previews_what_it_takes_off_or_adds() {
    let preview_of = |ops: &[SolidOp], at: std::ops::Range<usize>| {
        let built = new_kernel()
            .execute_solid_chain(
                kernel_ogeom::ChainRequest::new(ops, &TessellationSettings::default())
                    .preview(Some(at)),
            )
            .expect("it builds");
        let preview = built.preview.expect("a preview");
        let whole = volume(&built.brep_blob);
        (preview, whole)
    };

    let bevelled = [
        block(),
        SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: 1.0 },
            flip: false,
            edges: EdgeSelection::All,
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
        },
    ];
    let (preview, whole) = preview_of(&bevelled, 1..2);
    assert!(preview.cuts, "a bevel takes material off");
    let shown = preview.shown.expect("the body after it");
    assert!((volume(&shown.brep_blob) - whole).abs() < 1e-6);
    let taken = mesh_volume(&preview.tool);
    assert!((taken - (4000.0 - whole)).abs() < 0.05, "{taken}");

    let mut inside = three_step_pads();
    let rounded_at = inside.len();
    inside.push(SolidOp::Fillet {
        radius: 1.0,
        edges: EdgeSelection::Near(vec![[0.0, 0.0, 7.0]]),
        follow_tangent: false,
        corner: Default::default(),
        distances: None,
        auto: false,
        variable: None,
        overflow: Default::default(),
    });
    let (preview, whole) = preview_of(&inside, rounded_at..rounded_at + 1);
    assert!(!preview.cuts, "an inside round only adds");
    let shown = preview.shown.expect("the body before it");
    // The round's (1 - pi/4) r^2 along 14 mm, its mesh's chords a few
    // percent off the curve.
    let added = mesh_volume(&preview.tool);
    let exact = whole - volume(&shown.brep_blob);
    assert!((exact - (1.0 - std::f64::consts::FRAC_PI_4) * 14.0).abs() < 1e-6);
    assert!((added - exact).abs() < 0.05 * exact, "{added} for {exact}");
}

/// A sweep of `wires` on `plane`, extruded as `termination` says.
fn extrude_on(
    plane: ProfilePlane,
    wires: Vec<ProfileWire>,
    termination: ExtrudeTermination,
    reversed: bool,
    op: BooleanOp,
) -> SolidOp {
    SolidOp::Sweep {
        profile: Profile { plane, wires },
        kind: SweepKind::Extrude {
            termination,
            second_side: None,
            symmetric: false,
            reversed,
            taper_deg: 0.0,
            direction: None,
        },
        op,
    }
}

fn probe(point: [f64; 3], normal: [f64; 3]) -> FaceProbe {
    FaceProbe {
        name: 0,
        point,
        normal,
    }
}

/// A 20 × 20 × 10 block with a 10 × 20 step, 5 high, over its x < 10 half.
fn stepped_block() -> Vec<SolidOp> {
    vec![
        block(),
        extrude_on(
            plane_at_z(10.0),
            vec![rect_wire(0.0, 0.0, 10.0, 20.0)],
            ExtrudeTermination::Blind { distance: 5.0 },
            false,
            BooleanOp::Fuse,
        ),
    ]
}

/// Up to shape: every line of a pad run down over the step's edge ends on
/// the first picked face it meets, the step's top over the step and the
/// block's top beside it.
#[test]
fn an_up_to_shape_pad_stops_on_the_first_picked_face_each_line_meets() {
    let mut ops = stepped_block();
    ops.push(extrude_on(
        plane_at_z(20.0),
        vec![rect_wire(4.0, 5.0, 16.0, 15.0)],
        ExtrudeTermination::UpToShape {
            faces: vec![
                probe([5.0, 10.0, 15.0], [0.0, 0.0, 1.0]),
                probe([15.0, 10.0, 10.0], [0.0, 0.0, 1.0]),
            ],
            offset: 0.0,
        },
        true,
        BooleanOp::Fuse,
    ));
    // Block and step, then 6 × 10 down 5 onto the step and 6 × 10 down 10
    // onto the block.
    assert_volume(&ops, 4000.0 + 1000.0 + 300.0 + 600.0, "up to shape");
}

/// Up to shape over faces that leave part of the profile with nothing to
/// meet: refused, rather than run on through the solid.
#[test]
fn an_up_to_shape_pad_whose_lines_miss_every_picked_face_is_refused() {
    let mut ops = stepped_block();
    ops.push(extrude_on(
        plane_at_z(20.0),
        vec![rect_wire(4.0, 5.0, 16.0, 15.0)],
        ExtrudeTermination::UpToShape {
            faces: vec![probe([5.0, 10.0, 15.0], [0.0, 0.0, 1.0])],
            offset: 0.0,
        },
        true,
        BooleanOp::Fuse,
    ));
    let err = try_chain(&ops).expect_err("lines past the step meet no picked face");
    assert!(err.to_string().contains("meet"), "{err}");
}

/// An up-to-shape offset moves the stop along the sweep: a pocket down to
/// the block's floor, 2 short of it.
#[test]
fn an_up_to_shape_offset_moves_the_stop_along_the_sweep() {
    let ops = [
        block(),
        extrude_on(
            plane_at_z(10.0),
            vec![rect_wire(5.0, 5.0, 15.0, 15.0)],
            ExtrudeTermination::UpToShape {
                faces: vec![probe([10.0, 10.0, 0.0], [0.0, 0.0, -1.0])],
                offset: -2.0,
            },
            true,
            BooleanOp::Cut,
        ),
    ];
    assert_volume(&ops, 4000.0 - 800.0, "a pocket 8 deep");
}

/// A tapered up-to-shape pocket draws its walls in as it digs and ends on
/// the picked face, its offset short of it: a frustum down to 2 above the
/// block's floor.
#[test]
fn a_tapered_up_to_shape_pocket_draws_in_down_to_its_stop() {
    let mut pocket = extrude_on(
        plane_at_z(10.0),
        vec![rect_wire(5.0, 5.0, 15.0, 15.0)],
        ExtrudeTermination::UpToShape {
            faces: vec![probe([10.0, 10.0, 0.0], [0.0, 0.0, -1.0])],
            offset: -2.0,
        },
        true,
        BooleanOp::Cut,
    );
    if let SolidOp::Sweep {
        kind: SweepKind::Extrude { taper_deg, .. },
        ..
    } = &mut pocket
    {
        *taper_deg = -10.0;
    }
    // A 10 × 10 square drawn in by tan 10° a side over each of 8 deep.
    let (top, depth) = (10.0f64, 8.0f64);
    let bottom = top - 2.0 * depth * 10f64.to_radians().tan();
    let frustum = depth / 3.0 * (top * top + bottom * bottom + top * bottom);
    assert_volume(&[block(), pocket], 4000.0 - frustum, "a tapered pocket");
}

/// A flat face of the solid, hole and all, extruded as a profile: out of
/// the material as a pad, into it as a pocket.
#[test]
fn a_flat_face_of_the_solid_is_extruded_as_a_profile() {
    let base = [
        block(),
        extrude(
            vec![circle_wire(10.0, 10.0, 3.0)],
            ExtrudeTermination::ThroughAll,
            false,
            BooleanOp::Cut,
        ),
    ];
    let face = |distance: f64, reversed: bool, op: BooleanOp| SolidOp::SweepFace {
        face: probe([2.0, 2.0, 10.0], [0.0, 0.0, 1.0]),
        kind: SweepKind::Extrude {
            termination: ExtrudeTermination::Blind { distance },
            second_side: None,
            symmetric: false,
            reversed,
            taper_deg: 0.0,
            direction: None,
        },
        op,
    };
    let area = 400.0 - 9.0 * std::f64::consts::PI;
    let mut padded = base.to_vec();
    padded.push(face(5.0, false, BooleanOp::Fuse));
    assert_volume(&padded, area * 15.0, "the top face padded 5");
    let mut pocketed = base.to_vec();
    pocketed.push(face(3.0, true, BooleanOp::Cut));
    assert_volume(&pocketed, area * 7.0, "the top face pocketed 3");
}

/// The XZ plane, v up along world Z: a profile on it turns about world Z
/// taking the sketch's v axis.
fn xz_turn(termination: RevolveTermination, op: BooleanOp) -> SolidOp {
    SolidOp::Sweep {
        profile: Profile {
            plane: xz_plane(),
            wires: vec![rect_wire(5.0, 0.0, 10.0, 10.0)],
        },
        kind: SweepKind::Revolve {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            angle_deg: 360.0,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination,
        },
        op,
    }
}

/// A revolution about world Z from the +X side stops on a face whose plane
/// holds the axis: the wall's side at x = 0 a quarter turn on, adding
/// material up to it; its face at y = 0 half a turn on, a groove that far
/// cutting the quarter through the wall.
#[test]
fn a_revolution_stops_on_a_face_whose_plane_holds_its_axis() {
    // The wall: x in [-20, 0], y in [0, 20], 10 high.
    let wall = blind_pad(
        vec![rect_wire(-20.0, 0.0, 0.0, 20.0)],
        10.0,
        BooleanOp::NewSolid,
    );
    let ring = 75.0 * std::f64::consts::PI * 10.0;
    let cases = [
        ("to first", RevolveTermination::ToFirst, ring / 4.0),
        (
            "up to face",
            RevolveTermination::UpToFace(probe([0.0, 7.0, 5.0], [1.0, 0.0, 0.0])),
            ring / 4.0,
        ),
        ("to last, cut", RevolveTermination::ToLast, -ring / 4.0),
        (
            "up to the far face, cut",
            RevolveTermination::UpToFace(probe([-10.0, 0.0, 5.0], [0.0, -1.0, 0.0])),
            -ring / 4.0,
        ),
    ];
    for (name, termination, change) in cases {
        let op = if change < 0.0 {
            BooleanOp::Cut
        } else {
            BooleanOp::Fuse
        };
        assert_volume(
            &[wall.clone(), xz_turn(termination, op)],
            4000.0 + change,
            name,
        );
    }
}

/// A revolution up to a wall beside its axis: every point of the profile
/// turns until its circle meets the wall's plane, x = -2, at
/// acos(-2 / r).
#[test]
fn a_revolution_stops_on_a_wall_beside_its_axis() {
    let wall = blind_pad(
        vec![rect_wire(-20.0, 0.0, -2.0, 20.0)],
        10.0,
        BooleanOp::NewSolid,
    );
    // 10 × ∫ acos(-2 / r) r dr over r in [5, 10], by Simpson's rule.
    let n = 1000;
    let f = |r: f64| (-2.0 / r).acos() * r;
    let h = 5.0 / n as f64;
    let mut sum = f(5.0) + f(10.0);
    for i in 1..n {
        sum += f(5.0 + i as f64 * h) * if i % 2 == 1 { 4.0 } else { 2.0 };
    }
    let turned = 10.0 * sum * h / 3.0;
    assert_volume(
        &[
            wall,
            xz_turn(
                RevolveTermination::UpToFace(probe([-2.0, 5.0, 5.0], [1.0, 0.0, 0.0])),
                BooleanOp::Fuse,
            ),
        ],
        3600.0 + turned,
        "up to the wall",
    );
}

/// A pattern repeats a face swept off the solid as the tool it built there:
/// a boss, lengthened by padding its top face, repeated twice along x.
#[test]
fn a_pattern_repeats_a_face_swept_off_the_solid() {
    let ops = [
        blind_pad(
            vec![rect_wire(0.0, 0.0, 50.0, 20.0)],
            3.0,
            BooleanOp::NewSolid,
        ),
        extrude_on(
            plane_at_z(3.0),
            vec![rect_wire(7.0, 7.0, 13.0, 13.0)],
            ExtrudeTermination::Blind { distance: 5.0 },
            false,
            BooleanOp::Fuse,
        ),
        SolidOp::SweepFace {
            face: probe([10.0, 10.0, 8.0], [0.0, 0.0, 1.0]),
            kind: SweepKind::Extrude {
                termination: ExtrudeTermination::Blind { distance: 2.0 },
                second_side: None,
                symmetric: false,
                reversed: false,
                taper_deg: 0.0,
                direction: None,
            },
            op: BooleanOp::Fuse,
        },
        SolidOp::Transform {
            transforms: vec![translate(15.0, 0.0, 0.0), translate(30.0, 0.0, 0.0)],
            originals: vec![1, 2],
        },
    ];
    // The plate, and three bosses 6 × 6 × 7.
    assert_volume(&ops, 3000.0 + 3.0 * 36.0 * 7.0, "three whole bosses");
}

/// A thread groove cuts into a blind bore made by the cylinder primitive as
/// it does into the same bore extruded.
#[test]
fn a_thread_cuts_into_a_primitive_bore_as_into_an_extruded_one() {
    use kernel_api::{Placement, PrimitiveKind};
    let pitch = 1.0;
    let (inner, major, crest, root, start) = (2.4, 3.0, pitch / 16.0, 0.4, -pitch);
    let corners = [
        [inner, start - root],
        [major, start - crest],
        [major, start + crest],
        [inner, start + root],
    ];
    let groove = SolidOp::Sweep {
        profile: Profile {
            plane: ProfilePlane {
                origin: [10.0, 10.0, 10.0],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 0.0, -1.0],
                normal: [0.0, 1.0, 0.0],
            },
            wires: vec![ProfileWire {
                names: Vec::new(),
                segments: (0..4)
                    .map(|i| ProfileSegment::Line {
                        start: corners[i],
                        end: corners[(i + 1) % 4],
                    })
                    .collect(),
            }],
        },
        kind: SweepKind::Helix {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            pitch,
            height: 1.5 * pitch,
            left_handed: false,
            cone_angle_deg: 0.0,
            reversed: false,
            turns: None,
            growth: None,
            through_all: false,
        },
        op: BooleanOp::Cut,
    };
    let block = box_of(20.0, 20.0, 10.0);
    let primitive_bore = SolidOp::Primitive {
        kind: PrimitiveKind::Cylinder {
            radius: 2.5,
            height: 8.0,
            angle_deg: 360.0,
        },
        placement: Placement {
            origin: [10.0, 10.0, 2.0],
            ..Placement::default()
        },
        op: BooleanOp::Cut,
    };
    let extruded_bore = SolidOp::Sweep {
        profile: Profile {
            plane: plane_at_z(2.0),
            wires: vec![circle_wire(10.0, 10.0, 2.5)],
        },
        kind: SweepKind::Extrude {
            termination: ExtrudeTermination::Blind { distance: 8.0 },
            second_side: None,
            symmetric: false,
            reversed: false,
            taper_deg: 0.0,
            direction: None,
        },
        op: BooleanOp::Cut,
    };
    let want = volume_of(&[block.clone(), extruded_bore, groove.clone()])
        .expect("the extruded bore threads");
    let got = volume_of(&[block, primitive_bore, groove]).expect("the primitive's bore threads");
    assert!((got - want).abs() < want * 1e-4, "{got} against {want}");
}

/// A workbench measuring a solid gets its volume, centre and inertia, in
/// its own frame: a 10 x 20 x 30 box turns most easily about its long side.
#[test]
fn a_bench_measures_a_box() {
    use kernel_api::KernelQueries;
    let cube = [SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length: 10.0,
            width: 20.0,
            height: 30.0,
        },
        placement: Placement::default(),
        op: BooleanOp::NewSolid,
    }];
    let solid = chain(&cube);
    let measured = kernel_ogeom::QUERIES.measure(&solid.brep_blob).unwrap();
    let volume = measured.volume_mm3.expect("a closed solid");
    assert!((volume - 6000.0).abs() < 1e-6, "{volume}");
    let c = measured.centre_mm;
    assert!(
        (c[0] - 5.0).abs() < 1e-6 && (c[1] - 10.0).abs() < 1e-6 && (c[2] - 15.0).abs() < 1e-6,
        "{c:?}"
    );
    let inertia = measured.inertia.expect("a solid has an inertia");
    // m (b² + c²) / 12 about each axis through the centre.
    let expected = [(250_000.0, 2), (500_000.0, 1), (650_000.0, 0)];
    for ((moment, axis), (want, along)) in inertia.principal.iter().zip(expected) {
        assert!((moment - want).abs() < 1e-3, "{inertia:?}");
        assert!((axis[along].abs() - 1.0).abs() < 1e-9, "{inertia:?}");
    }
    assert!((inertia.about_centre[0][0] - 650_000.0).abs() < 1e-3);
    assert!(inertia.about_centre[0][1].abs() < 1e-6, "{inertia:?}");
}

/// Two boxes side by side, measured between whole solids alike, have a
/// combined inertia about their shared centre.
#[test]
fn two_solids_weigh_as_one() {
    use kernel_api::KernelQueries;
    let block = |x: f64| SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length: 10.0,
            width: 10.0,
            height: 10.0,
        },
        placement: Placement {
            origin: [x, 0.0, 0.0],
            ..Placement::default()
        },
        op: BooleanOp::Fuse,
    };
    let mut first = block(0.0);
    if let SolidOp::Primitive { op, .. } = &mut first {
        *op = BooleanOp::NewSolid;
    }
    let solid = chain(&[first, block(30.0)]);
    let measured = kernel_ogeom::QUERIES.measure(&solid.brep_blob).unwrap();
    assert!((measured.centre_mm[0] - 20.0).abs() < 1e-6, "{measured:?}");
    let inertia = measured.inertia.unwrap();
    // Each cube: 1000 * 200 / 12 about its own centre, plus 1000 * 15² off
    // the shared one about Y and Z.
    let own = 1000.0 * 200.0 / 12.0;
    assert!((inertia.about_centre[0][0] - 2.0 * own).abs() < 1e-3);
    assert!((inertia.about_centre[1][1] - 2.0 * (own + 225_000.0)).abs() < 1e-3);
    assert!(
        (inertia.principal[0].1[0].abs() - 1.0).abs() < 1e-9,
        "{inertia:?}"
    );
}

/// Two boxes 7 mm apart come 7 mm near, between their facing walls; two
/// that overlap come to nothing.
#[test]
fn two_solids_are_as_near_as_their_facing_walls() {
    use kernel_api::KernelQueries;
    let cube = [SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length: 10.0,
            width: 10.0,
            height: 10.0,
        },
        placement: Placement::default(),
        op: BooleanOp::NewSolid,
    }];
    let solid = chain(&cube);
    let blob = &solid.brep_blob;
    let gap = kernel_ogeom::QUERIES
        .gap(blob, blob, &translate(17.0, 0.0, 0.0))
        .unwrap();
    assert!((gap.distance_mm - 7.0).abs() < 1e-6, "{gap:?}");
    assert!((gap.on_a[0] - 10.0).abs() < 1e-6 && (gap.on_b[0] - 17.0).abs() < 1e-6);
    let crossing = kernel_ogeom::QUERIES
        .gap(blob, blob, &translate(5.0, 0.0, 0.0))
        .unwrap();
    assert!(crossing.distance_mm.abs() < 1e-6, "{crossing:?}");
}

/// An edge taken out of a solid measures against another edge or a face
/// as a face does: the boxes' nearest edges, and an edge to the facing wall.
#[test]
fn edges_are_as_near_as_their_closest_points() {
    use kernel_api::KernelQueries;
    let cube = [box_of(10.0, 10.0, 10.0)];
    let solid = chain(&cube);
    let blob = &solid.brep_blob;
    let shifted = translate(17.0, 0.0, 0.0);
    let queries = &kernel_ogeom::QUERIES;
    // The upright edge at x = 10, y = 0 and the top edge along y at x = 0
    // of the box moved 17 along x: nearest at their shared corner height.
    let upright = queries.edge_of(blob, [10.0, 0.0, 5.0]).unwrap();
    let top = queries.edge_of(blob, [0.0, 5.0, 10.0]).unwrap();
    let gap = queries.gap(&upright, &top, &shifted).unwrap();
    assert!((gap.distance_mm - 7.0).abs() < 1e-6, "{gap:?}");
    assert!(
        (gap.on_a[2] - 10.0).abs() < 1e-6 && gap.on_a[1].abs() < 1e-6,
        "{gap:?}"
    );
    let wall = queries.face_of(blob, [0.0, 5.0, 5.0]).unwrap();
    let to_wall = queries.gap(&upright, &wall, &shifted).unwrap();
    assert!((to_wall.distance_mm - 7.0).abs() < 1e-6, "{to_wall:?}");
    assert!(
        queries.edge_of(blob, [5.0, 5.0, 60.0]).is_err(),
        "no edge there"
    );
}

/// A cone's wall knows its half angle and a torus its two radii.
#[test]
fn a_cone_and_a_torus_carry_their_sizes() {
    use kernel_api::FaceSurface;
    let built = |kind| {
        let ops = [primitive(kind)];
        chain(&ops).mesh
    };
    let cone = built(PrimitiveKind::Cone {
        radius1: 10.0,
        radius2: 5.0,
        height: 10.0,
        angle_deg: 360.0,
    });
    let half_angle = cone
        .face_surfaces
        .iter()
        .find_map(|s| match s {
            FaceSurface::Cone { half_angle, .. } => Some(*half_angle),
            _ => None,
        })
        .expect("the side is a cone");
    assert!(
        (half_angle.to_degrees() - 0.5f32.atan().to_degrees()).abs() < 1e-3,
        "{half_angle}"
    );
    let torus = built(PrimitiveKind::Torus {
        radius1: 10.0,
        radius2: 2.0,
        angle1_deg: -180.0,
        angle2_deg: 180.0,
        angle3_deg: 360.0,
    });
    let radii = torus
        .face_surfaces
        .iter()
        .find_map(|s| match s {
            FaceSurface::Torus {
                major_radius,
                minor_radius,
                ..
            } => Some((*major_radius, *minor_radius)),
            _ => None,
        })
        .expect("a torus");
    assert_eq!(radii, (10.0, 2.0));
}

/// A solid mirrored across a plane keeps its volume and lands on the other
/// side of it.
#[test]
fn a_solid_mirrors_across_a_plane() {
    use kernel_api::KernelQueries;
    let query = &kernel_ogeom::QUERIES;
    let solid = chain(&[box_of(10.0, 20.0, 30.0)]);
    let original = &solid.brep_blob;
    let origin = [20.0, 0.0, 0.0];
    for (normal, centre) in [
        ([1.0, 0.0, 0.0], [35.0, 10.0, 15.0]),
        // Across x + y = 20, (x, y) maps to (20 - y, 20 - x).
        ([3.0, 3.0, 0.0], [10.0, 15.0, 15.0]),
    ] {
        let image = query.mirror(original, origin, normal).unwrap();
        let measured = query.measure(&image).unwrap();
        assert!((measured.volume_mm3.unwrap() - 6000.0).abs() < 1e-6);
        for (got, want) in measured.centre_mm.into_iter().zip(centre) {
            assert!((got - want).abs() < 1e-6, "{measured:?}");
        }
        let back = query.mirror(&image, origin, normal).unwrap();
        let common = query
            .overlap(original, &back, &translate(0.0, 0.0, 0.0))
            .unwrap()
            .unwrap();
        assert!((common.volume_mm3 - 6000.0).abs() < 1e-6);
    }
    assert!(query.mirror(original, origin, [0.0; 3]).is_err());
}

fn yz_plane() -> ProfilePlane {
    ProfilePlane {
        origin: [0.0; 3],
        x_axis: [0.0, 1.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
    }
}

fn revolve_on(plane: ProfilePlane, wire: ProfileWire, angle_deg: f64, op: BooleanOp) -> SolidOp {
    SolidOp::Sweep {
        profile: Profile {
            plane,
            wires: vec![wire],
        },
        kind: SweepKind::Revolve {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            angle_deg,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination: Default::default(),
        },
        op,
    }
}

/// A collar turned a whole turn, or just short of one, over the rim of a
/// whole turned cylinder, both sketched on the plane holding their axis,
/// fuses and cuts: on the base planes, and on one turned a radian about
/// the axis, where the seams lie together off every base plane.
#[test]
fn a_whole_collar_fuses_with_and_cuts_a_turned_cylinder() {
    let (sin, cos) = 1f64.sin_cos();
    let turned = ProfilePlane {
        origin: [0.0; 3],
        x_axis: [-sin, cos, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [cos, sin, 0.0],
    };
    for plane in [yz_plane(), xz_plane(), turned] {
        for op in [BooleanOp::Fuse, BooleanOp::Cut] {
            for angle in [360.0, 359.0] {
                let result = try_chain(&[
                    revolve_on(
                        plane,
                        rect_wire(0.0, 0.0, 10.0, 20.0),
                        360.0,
                        BooleanOp::NewSolid,
                    ),
                    revolve_on(plane, rect_wire(8.0, 18.0, 14.0, 24.0), angle, op),
                ]);
                assert!(
                    result.is_ok(),
                    "{:?} {op:?} {angle}: {:?}",
                    plane.normal,
                    result.err()
                );
            }
        }
    }
}

/// A loft from a square to a circle, smooth or ruled, builds: the ruled
/// one through the skinned loft, which through two sections is the ruled
/// surface.
#[test]
fn a_loft_from_a_square_to_a_circle_builds() {
    for ruled in [false, true] {
        let result = try_chain(&[SolidOp::Loft {
            sections: vec![
                Profile {
                    plane: xy_plane(),
                    wires: vec![rect_wire(-10.0, -10.0, 10.0, 10.0)],
                },
                Profile {
                    plane: plane_at_z(20.0),
                    wires: vec![circle_wire(0.0, 0.0, 8.0)],
                },
            ],
            ruled,
            closed: false,
            op: BooleanOp::NewSolid,
        }]);
        assert!(result.is_ok(), "ruled {ruled}: {:?}", result.err());
    }
}

fn cylinder(radius: f64, height: f64) -> SolidOp {
    blind_pad(
        vec![circle_wire(0.0, 0.0, radius)],
        height,
        BooleanOp::NewSolid,
    )
}

/// Every edge of a cylinder, or the edges of its top face, bevel: the
/// seam, where the side meets itself, is no edge to bevel and is left out.
#[test]
fn a_cylinder_bevels_every_edge_and_its_top_face_s_leaving_the_seam() {
    use kernel_api::{ChamferSpec, EdgeSelection, FaceProbe};
    let whole = std::f64::consts::PI * 100.0 * 20.0;
    for edges in [
        EdgeSelection::All,
        EdgeSelection::OfPickedFaces(vec![FaceProbe {
            point: [0.0, 0.0, 20.0],
            normal: [0.0, 0.0, 1.0],
            name: 0,
        }]),
    ] {
        let ops = [
            cylinder(10.0, 20.0),
            SolidOp::Chamfer {
                spec: ChamferSpec::EqualDistance { distance: 1.0 },
                flip: false,
                edges: edges.clone(),
                follow_tangent: false,
                corner: Default::default(),
                overflow: Default::default(),
            },
        ];
        let got = volume_of(&ops).unwrap_or_else(|e| panic!("{edges:?}: {e}"));
        assert!(got < whole - 1.0, "{edges:?}: {got}");
    }
}

/// A T of two equal drums: an upright and a rod into its side, small
/// since a round along a curve takes time by its length.
fn drum_tee() -> Vec<SolidOp> {
    let drum = |placement, op| SolidOp::Primitive {
        kind: PrimitiveKind::Cylinder {
            radius: 2.5,
            height: 10.0,
            angle_deg: 360.0,
        },
        placement,
        op,
    };
    vec![
        drum(Placement::default(), BooleanOp::NewSolid),
        drum(
            Placement {
                origin: [0.0, 0.0, 5.0],
                x_axis: [0.0, 1.0, 0.0],
                z_axis: [1.0, 0.0, 0.0],
            },
            BooleanOp::Fuse,
        ),
    ]
}

/// The seam of a T of equal drums is four creases meeting at its poles,
/// where the drums turn tangent and the creases fade (the pinched fillet).
/// A round following the tangent chain from one crease runs on through the
/// poles and takes the whole seam: four times what one crease's round
/// adds, the four being mirror images of each other.
#[test]
fn a_tangent_chain_runs_on_through_a_pinch() {
    let round = |points: Vec<[f64; 3]>, follow_tangent| {
        let mut ops = drum_tee();
        ops.push(SolidOp::Fillet {
            radius: 0.5,
            edges: EdgeSelection::Near(points),
            follow_tangent,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        });
        volume(&try_chain(&ops).expect("the seam rounds").brep_blob)
    };
    let quarter = [2.0, 1.5, 6.5];
    let tee = volume(&try_chain(&drum_tee()).unwrap().brep_blob);
    let one = round(vec![quarter], false);
    let followed = round(vec![quarter], true);
    let whole = tee + 4.0 * (one - tee);
    assert!(
        (followed - whole).abs() < whole * 1e-9 && one < followed,
        "one {one}, followed {followed}, four quarters {whole}"
    );
}

/// What needs a big model or a long build, compiled and run only with the
/// `heavy-tests` feature (`node scripts/test-budget.mjs --heavy`).
#[cfg(feature = "heavy-tests")]
mod heavy {
    use super::*;

    /// Two bands overlapping across a thin wall, each edge rounding alone:
    /// the kernel's refusal comes at the fillet's op and names one edge on
    /// each side of the wall, never an upright one, and the largest radius
    /// that fits is half the wall.
    #[test]
    fn a_dress_up_overlapping_across_a_wall_names_both_sides() {
        names_both_sides_of_a_wall(SolidOp::Fillet {
            radius: 1.5,
            edges: EdgeSelection::All,
            follow_tangent: false,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        });
    }

    #[test]
    fn a_refused_fillet_names_its_failing_edge() {
        names_its_failing_edge(
            &|size| SolidOp::Fillet {
                radius: size,
                edges: step_picks(),
                follow_tangent: false,
                corner: Default::default(),
                distances: None,
                auto: false,
                variable: None,
                overflow: Default::default(),
            },
            6.0,
        );
    }

    /// A round larger than the wall under its edge rolls over onto the
    /// face beyond: the step's 1 mm back edge takes 2 mm, sound, and
    /// takes more than a 1 mm round does.
    #[test]
    fn a_round_larger_than_its_wall_rolls_over_the_step() {
        let step = extrude_on(
            plane_at_z(10.0),
            vec![rect_wire(0.0, 0.0, 20.0, 5.0)],
            ExtrudeTermination::Blind { distance: 1.0 },
            false,
            BooleanOp::Fuse,
        );
        let rounded = |radius: f64| {
            let built = try_chain(&[
                block(),
                step.clone(),
                SolidOp::Fillet {
                    radius,
                    edges: step_picks(),
                    follow_tangent: false,
                    corner: Default::default(),
                    distances: None,
                    auto: false,
                    variable: None,
                    overflow: Default::default(),
                },
            ])
            .unwrap_or_else(|e| panic!("{radius} mm builds: {}", e.message));
            assert!(is_sound(&built.brep_blob), "{radius} mm");
            volume(&built.brep_blob)
        };
        assert!(rounded(2.0) < rounded(1.0) - 1.0);
    }

    /// A rolling-ball fillet holding the edges it reaches is refused
    /// naming its failing edge as the default fillet is.
    #[test]
    fn a_refused_fillet_under_overflow_names_its_failing_edge() {
        names_its_failing_edge(
            &|size| SolidOp::Fillet {
                radius: size,
                edges: step_picks(),
                follow_tangent: false,
                corner: kernel_api::FilletCorner::RollingBall,
                distances: None,
                auto: false,
                variable: None,
                overflow: kernel_api::Overflow {
                    hold_edge: true,
                    ..Default::default()
                },
            },
            2.0,
        );
    }

    /// A worm (a revolved core with a helical groove and a bore) and a 608
    /// ball bearing, as the hardware package makes them, the worm seven and a
    /// half turns of its groove shorter than the package's 60 mm (12.9 mm
    /// long): below where its groove starts, 7.3 mm up, just clear of the
    /// bearing's 7 mm, it is the package's own.
    fn worm_and_bearing() -> (Vec<u8>, Vec<u8>) {
        let text = include_str!("../data/worm_and_608.json");
        let parts: std::collections::HashMap<String, Vec<SolidOp>> =
            serde_json::from_str(text).expect("the fixture reads");
        let build = |name: &str| {
            try_chain(&parts[name])
                .unwrap_or_else(|e| panic!("{name} builds: {e}"))
                .brep_blob
        };
        (build("worm"), build("bearing_608"))
    }

    /// A worm passing through a bearing's bore shares the ring between the
    /// bore and the worm's outside with it: the kernel answers with that
    /// solid rather than failing, with both standing on one plane, where the
    /// groove runs out through the end faces they share.
    #[test]
    fn a_worm_through_a_bearing_shares_material_with_it() {
        use kernel_api::KernelQueries;
        let (worm, bearing) = worm_and_bearing();
        let shared = kernel_ogeom::QUERIES
            .overlap(&worm, &bearing, &translate(0.0, 0.0, 0.0))
            .unwrap_or_else(|e| panic!("{e}"))
            .expect("they share material");
        // At most the ring between the bore (4 mm) and the worm's outside
        // (8 mm), 7 mm tall.
        let ring = std::f64::consts::PI * (64.0 - 16.0) * 7.0;
        assert!(
            shared.volume_mm3 > 0.0 && shared.volume_mm3 < ring,
            "{}",
            shared.volume_mm3
        );
    }

    /// An arm as wide as the hub it runs into, its sides tangent to the hub's
    /// wall: the round of the arm's top side edge runs on tangentially into
    /// the round of the arm's top against the hub, convex into concave.
    #[test]
    fn an_arm_edges_round_runs_on_into_the_hubs_foot() {
        let ops = [
            blind_pad(
                vec![rect_wire(0.0, -6.0, 40.0, 6.0)],
                5.0,
                BooleanOp::NewSolid,
            ),
            blind_pad(vec![circle_wire(0.0, 0.0, 6.0)], 10.0, BooleanOp::Fuse),
            SolidOp::Fillet {
                radius: 1.0,
                edges: EdgeSelection::Picked(vec![kernel_api::EdgeProbe {
                    point: [20.0, 6.0, 5.0],
                    direction: [1.0, 0.0, 0.0],
                    faces: [0, 0],
                }]),
                follow_tangent: true,
                corner: Default::default(),
                distances: None,
                auto: false,
                variable: None,
                overflow: Default::default(),
            },
        ];
        let built = try_chain(&ops).expect("the arm's edges and the hub's foot round as one chain");
        assert!(crate::common::is_sound(&built.brep_blob));
    }

    /// A main pipe of radius 10 along Y (y in -60..0) with a branch of
    /// radius 5 rising from it along Z at y = -30, up to z = 25: the tee
    /// whose crease a round fills.
    fn tee() -> Vec<SolidOp> {
        vec![
            extrude_on(
                xz_plane(),
                vec![circle_wire(0.0, 0.0, 10.0)],
                ExtrudeTermination::Blind { distance: 60.0 },
                false,
                BooleanOp::NewSolid,
            ),
            extrude_on(
                xy_plane(),
                vec![circle_wire(0.0, -30.0, 5.0)],
                ExtrudeTermination::Blind { distance: 25.0 },
                false,
                BooleanOp::Fuse,
            ),
        ]
    }

    /// A round of 2 picked between the branch and the main pipe of a tee
    /// fills their crease all round, as a round of the crease's edge does,
    /// and builds in seconds, not the minutes a blend spends before it
    /// refuses.
    #[test]
    fn a_round_between_a_tee_branch_and_its_main_pipe_fills_the_crease() {
        let plain = volume_of(&tee()).unwrap();
        let mut blend = tee();
        blend.push(SolidOp::BlendFaces {
            radius: 2.0,
            faces: [
                probe([5.0, -30.0, 20.0], [1.0, 0.0, 0.0]),
                probe([0.0, -50.0, 10.0], [0.0, 0.0, 1.0]),
            ],
        });
        let started = std::time::Instant::now();
        let rounded = try_chain(&blend).unwrap_or_else(|e| panic!("the tee's blend: {e}"));
        let took = started.elapsed();
        assert!(is_sound(&rounded.brep_blob), "the blended tee is sound");
        // The crease rides over the main pipe at z = sqrt(100 - x^2).
        let z = 75f64.sqrt();
        let mut fillet = tee();
        fillet.push(SolidOp::Fillet {
            radius: 2.0,
            edges: EdgeSelection::Near(vec![[5.0, -30.0, z], [-5.0, -30.0, z]]),
            follow_tangent: true,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        });
        let filled = volume_of(&fillet).unwrap() - plain;
        let added = volume(&rounded.brep_blob) - plain;
        // Less than the ring a crease on a flat plate would take, the main
        // pipe falling away from the branch.
        let flat_ring = (1.0 - std::f64::consts::FRAC_PI_4) * 4.0 * std::f64::consts::TAU * 5.0;
        assert!(
            added > 0.2 * flat_ring && added < flat_ring,
            "the blend added {added}, a flat ring {flat_ring}"
        );
        assert!(
            (added - filled).abs() <= 1e-3 * filled,
            "the blend added {added}, the crease's round {filled}"
        );
        assert!(took.as_secs_f64() < 30.0, "the blend took {took:?}");
    }
}

/// A thickness on both sides of the block's faces, opened at its top: the
/// walls 1 mm each way, from a box 2 mm larger to one 2 mm smaller, and the
/// rim at the opening one face from the outer wall to the inner, so the
/// solid has five outer faces, five inner ones and the rim.
#[test]
fn a_thickness_on_both_sides_leaves_one_rim_at_its_opening() {
    let built = chain(&[
        block(),
        SolidOp::Thickness {
            value: 1.0,
            open_faces: vec![[10.0, 10.0, 10.0]],
            open_face_names: Vec::new(),
            inward: true,
            join: kernel_api::ThicknessJoin::Intersection,
            both_sides: true,
        },
    ]);
    let want = 22.0 * 22.0 * 11.0 - 18.0 * 18.0 * 9.0;
    let got = volume(&built.brep_blob);
    assert!((got - want).abs() < 1e-6 * want, "{got}, want {want}");
    assert_eq!(
        count_shapes(&built.brep_blob, ogeom::topo::ShapeType::Face),
        11
    );
    assert!(is_sound(&built.brep_blob));
}

/// A thickness that opens no face hollows the block into a sealed shell:
/// inward, the block less a box 2 mm smaller each way; outward, a box
/// 2 mm larger less the block, which becomes the cavity; both ways, the
/// larger box less the smaller. Each is one solid with a second shell, the
/// cavity's, inside it.
#[test]
fn a_thickness_opening_no_face_seals_a_hollow() {
    let shell = |inward: bool, both_sides: bool| SolidOp::Thickness {
        value: 1.0,
        open_faces: Vec::new(),
        open_face_names: Vec::new(),
        inward,
        join: kernel_api::ThicknessJoin::Intersection,
        both_sides,
    };
    let (block_v, inner, outer) = (4000.0, 18.0 * 18.0 * 8.0, 22.0 * 22.0 * 12.0);
    for (inward, both, want) in [
        (true, false, block_v - inner),
        (false, false, outer - block_v),
        (true, true, outer - inner),
    ] {
        let built = chain(&[block(), shell(inward, both)]);
        let what = format!("inward {inward}, both sides {both}");
        let got = volume(&built.brep_blob);
        assert!(
            (got - want).abs() < 1e-6 * want,
            "{what}: {got}, want {want}"
        );
        assert_eq!(
            count_shapes(&built.brep_blob, ogeom::topo::ShapeType::Shell),
            2,
            "{what}: an outer skin and the cavity's"
        );
        assert!(is_sound(&built.brep_blob), "{what}");
    }
}

/// The volume `make` builds from `wires` on `base`, and the volume their
/// regions build one at a time: base plus what each region adds alone.
/// The regions' sweeps never meet, so the two agree.
fn together_and_alone(
    base: &[SolidOp],
    wires: &[ProfileWire],
    make: impl Fn(Vec<ProfileWire>) -> SolidOp,
) -> (f64, f64) {
    let with = |wires: Vec<ProfileWire>| {
        let mut ops = base.to_vec();
        ops.push(make(wires));
        volume_of(&ops).unwrap_or_else(|e| panic!("builds: {e}"))
    };
    let base_volume = if base.is_empty() {
        0.0
    } else {
        volume_of(base).unwrap()
    };
    let alone = wires
        .iter()
        .map(|wire| with(vec![wire.clone()]) - base_volume)
        .sum::<f64>()
        + base_volume;
    (with(wires.to_vec()), alone)
}

fn assert_together_as_alone(what: &str, (together, alone): (f64, f64)) {
    assert!(
        (together - alone).abs() <= alone * 1e-4,
        "{what}: together {together}, alone {alone}"
    );
}

/// A profile of regions apart sweeps them all at once into what each
/// sweeps alone: a tapered pad, a pad up to a curved face, a pipe and a
/// helix.
#[test]
fn regions_apart_sweep_together_as_each_would_alone() {
    let tapered = |wires| SolidOp::Sweep {
        profile: Profile {
            plane: xy_plane(),
            wires,
        },
        kind: SweepKind::Extrude {
            termination: ExtrudeTermination::Blind { distance: 5.0 },
            second_side: None,
            symmetric: false,
            reversed: false,
            taper_deg: 5.0,
            direction: None,
        },
        op: BooleanOp::NewSolid,
    };
    let squares = [
        rect_wire(0.0, 0.0, 4.0, 4.0),
        rect_wire(10.0, 0.0, 14.0, 4.0),
    ];
    assert_together_as_alone("tapered pad", together_and_alone(&[], &squares, tapered));

    // Two rectangles on the plane x = 30, padded back to a rod's side.
    let rod = primitive(PrimitiveKind::Cylinder {
        radius: 10.0,
        height: 20.0,
        angle_deg: 360.0,
    });
    let beside = ProfilePlane {
        origin: [30.0, 0.0, 0.0],
        x_axis: [0.0, 1.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
    };
    let to_rod = |wires| {
        extrude_on(
            beside,
            wires,
            ExtrudeTermination::UpToFace {
                name: 0,
                point: [10.0, 0.0, 10.0],
                normal: [1.0, 0.0, 0.0],
                offset: 0.0,
            },
            true,
            BooleanOp::Fuse,
        )
    };
    let bars = [
        rect_wire(-2.0, 1.0, 2.0, 4.0),
        rect_wire(-2.0, 12.0, 2.0, 16.0),
    ];
    assert_together_as_alone(
        "pad up to a curved face",
        together_and_alone(std::slice::from_ref(&rod), &bars, to_rod),
    );

    // The crescents of two crossing circles of radius 3, centred 3 apart
    // at (0, 10) and (3, 10), meeting only where the circles cross.
    let h = 6.75f64.sqrt();
    let (top, bottom) = ([1.5, 10.0 + h], [1.5, 10.0 - h]);
    let arc = |start, mid, end| ProfileSegment::Arc { start, mid, end };
    let crescent = |segments| ProfileWire {
        names: Vec::new(),
        segments,
    };
    let crescents = [
        crescent(vec![
            arc(top, [-3.0, 10.0], bottom),
            arc(bottom, [0.0, 10.0], top),
        ]),
        crescent(vec![
            arc(bottom, [6.0, 10.0], top),
            arc(top, [3.0, 10.0], bottom),
        ]),
    ];
    assert_together_as_alone(
        "crescents up to a curved face",
        together_and_alone(&[rod], &crescents, to_rod),
    );

    let rise = vec![ProfileSegment::Line {
        start: [0.0, 0.0],
        end: [0.0, 20.0],
    }];
    let pipe = |wires: Vec<ProfileWire>| {
        let mut op = pipe_along(wires[0].clone(), rise.clone());
        if let SolidOp::Pipe { profile, .. } = &mut op {
            profile.wires = wires;
        }
        op
    };
    let pair = [
        rect_wire(-6.0, -2.0, -2.0, 2.0),
        rect_wire(2.0, -2.0, 6.0, 2.0),
    ];
    let (piped, alone) = together_and_alone(&[], &pair, pipe);
    assert_together_as_alone("pipe", (piped, alone));
    assert_together_as_alone("pipe, area times length", (piped, 2.0 * 16.0 * 20.0));

    let coils = [
        rect_wire(10.0, 0.0, 12.0, 2.0),
        rect_wire(16.0, 0.0, 18.0, 2.0),
    ];
    assert_together_as_alone("helix", together_and_alone(&[], &coils, helix_of_all));
}

/// `helix_of`'s coil at pitch 5 and two turns, of every wire given.
fn helix_of_all(wires: Vec<ProfileWire>) -> SolidOp {
    let mut op = helix_of(wires[0].clone(), 0.0, 5.0, 10.0);
    if let SolidOp::Sweep { profile, .. } = &mut op {
        profile.wires = wires;
    }
    op
}

/// Regions whose sweeps never meet build in one sweep as each would
/// alone: a helix of two coils at
/// different radii whose stack (6 mm) passes the pitch (5 mm), and a
/// revolution up to a plate's face of regions on both sides of the axis.
/// Regions on both sides of the axis turned a whole turn overlap, and
/// make the one ring they both sweep.
#[test]
fn regions_on_both_sides_or_stacked_past_the_pitch_sweep_together() {
    let stacked = [
        rect_wire(10.0, 0.0, 12.0, 2.0),
        rect_wire(20.0, 4.0, 22.0, 6.0),
    ];
    let (together, alone) = together_and_alone(&[], &stacked, helix_of_all);
    assert_together_as_alone("stacked helix", (together, alone));
    let pappus = 2.0 * 4.0 * std::f64::consts::TAU * (11.0 + 21.0);
    assert_together_as_alone("stacked helix, Pappus", (together, pappus));

    // A plate x in [-2, -1] beside world Z. Turning about Z, the region at
    // +X swings round to the plate's face x = -1 from the front, the region
    // at -X through the plate to the same face, each within half a turn.
    let plate = extrude_on(
        xy_plane(),
        vec![rect_wire(-2.0, -20.0, -1.0, 20.0)],
        ExtrudeTermination::Blind { distance: 10.0 },
        false,
        BooleanOp::NewSolid,
    );
    let turn = |wires| SolidOp::Sweep {
        profile: Profile {
            plane: xz_plane(),
            wires,
        },
        kind: SweepKind::Revolve {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            angle_deg: 360.0,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination: RevolveTermination::UpToFace(probe([-1.0, 10.0, 5.0], [1.0, 0.0, 0.0])),
        },
        op: BooleanOp::Fuse,
    };
    let sides = [
        rect_wire(5.0, 2.0, 10.0, 8.0),
        rect_wire(-8.0, 2.0, -5.0, 8.0),
    ];
    assert_together_as_alone(
        "revolve up to a face",
        together_and_alone(&[plate], &sides, turn),
    );
    // Rectangles x in 5..10 and -10..-5, z in 2..8, turned whole about Z:
    // both sweep the ring of radii 5 and 10, 6 high.
    let whole = |wires| SolidOp::Sweep {
        profile: Profile {
            plane: xz_plane(),
            wires,
        },
        kind: SweepKind::Revolve {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            angle_deg: 360.0,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination: RevolveTermination::Angle,
        },
        op: BooleanOp::NewSolid,
    };
    let mirrored = vec![
        rect_wire(5.0, 2.0, 10.0, 8.0),
        rect_wire(-10.0, 2.0, -5.0, 8.0),
    ];
    let ring = volume_of(&[whole(mirrored)]).unwrap_or_else(|e| panic!("builds: {e}"));
    let want = std::f64::consts::PI * (100.0 - 25.0) * 6.0;
    assert!(
        (ring - want).abs() <= want * 1e-3,
        "mirrored revolve: {ring}, want {want}"
    );
}

#[test]
fn removing_blends_restores_the_sharp_solid_or_names_an_incomplete_chain() {
    let round = |edges| SolidOp::Fillet {
        radius: 2.0,
        edges,
        follow_tangent: false,
        corner: Default::default(),
        distances: None,
        auto: false,
        variable: None,
        overflow: Default::default(),
    };
    let remove = |faces| SolidOp::RemoveFaces {
        faces,
        face_names: Vec::new(),
    };
    let recognized = SolidOp::Defeature {
        max_round_radius: Some(2.1),
        max_chamfer_width: Some(2.1),
        max_hole_diameter: None,
        max_slot_width: None,
    };
    let corner = round(EdgeSelection::Near(vec![
        [10., 20., 10.],
        [20., 10., 10.],
        [20., 20., 5.],
    ]));
    let bands = vec![[10., 19.4, 9.4], [19.4, 10., 9.4], [19.4, 19.4, 5.]];
    let err = try_chain(&[block(), corner.clone(), remove(bands.clone())])
        .expect_err("corner ball missing");
    assert_eq!(err.op_index, 2);
    assert!(err.message.contains("complete blend chain"), "{err}");
    let mut complete = bands;
    complete.push([19.15, 19.15, 9.15]);
    let bevel = SolidOp::Chamfer {
        spec: ChamferSpec::EqualDistance { distance: 1. },
        flip: false,
        edges: near_top_edge(),
        follow_tangent: false,
        corner: Default::default(),
        overflow: Default::default(),
    };
    for (base, detail, delete) in [
        (
            block(),
            bevel,
            remove(vec![[10., 0.5, 9.5], [12., 0.5, 9.5]]),
        ),
        (
            block(),
            round(near_top_edge()),
            remove(vec![[10., 0.6, 9.4]]),
        ),
        (block(), corner.clone(), remove(complete)),
        (block(), corner, recognized.clone()),
        (
            cylinder(10., 20.),
            round(EdgeSelection::Near(vec![[10., 0., 20.]])),
            recognized,
        ),
    ] {
        let sharp = chain(std::slice::from_ref(&base));
        let restored = chain(&[base, detail, delete]);
        assert!(is_sound(&restored.brep_blob));
        assert_eq!(face_count(&restored.mesh), face_count(&sharp.mesh));
        let (low, high) = restored.bounds_mm.unwrap();
        let (a, b) = sharp.bounds_mm.unwrap();
        for axis in 0..3 {
            assert!((a[axis] - low[axis]).abs() < 1e-4 && (b[axis] - high[axis]).abs() < 1e-4);
        }
        assert!((volume(&restored.brep_blob) - volume(&sharp.brep_blob)).abs() < 1e-4);
    }
}

/// Defeature finds what it removes on the solid where it stands: the block
/// with a 1 mm chamfer along one top edge, a 1 mm round along the opposite
/// one and a 2 mm through hole. With every limit above those sizes it
/// gives back the plain block; with the hole's alone, the chamfer's and
/// the round's material stays; with every limit below them, nothing
/// changes. A limit the kernel refuses fails at the op.
#[test]
fn defeature_removes_only_the_kinds_and_sizes_it_is_given() {
    use std::f64::consts::PI;
    let part = [
        block(),
        SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: 1.0 },
            flip: false,
            edges: near_top_edge(),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
        },
        SolidOp::Fillet {
            radius: 1.0,
            edges: EdgeSelection::Near(vec![[10.0, 20.0, 10.0]]),
            follow_tangent: false,
            corner: Default::default(),
            distances: None,
            auto: false,
            variable: None,
            overflow: Default::default(),
        },
        extrude_on(
            plane_at_z(-1.0),
            vec![circle_wire(10.0, 10.0, 1.0)],
            ExtrudeTermination::Blind { distance: 12.0 },
            false,
            BooleanOp::Cut,
        ),
    ];
    let defeatured = |round: Option<f64>, chamfer: Option<f64>, hole: Option<f64>| {
        let mut ops = part.to_vec();
        ops.push(SolidOp::Defeature {
            max_round_radius: round,
            max_chamfer_width: chamfer,
            max_hole_diameter: hole,
            max_slot_width: None,
        });
        try_chain(&ops)
    };
    let chamfer = 0.5 * 20.0;
    let round = (1.0 - PI / 4.0) * 20.0;
    let hole = PI * 10.0;
    let block_volume = 4000.0;

    let plain = defeatured(Some(2.0), Some(2.0), Some(3.0)).unwrap_or_else(|e| panic!("{e}"));
    let got = volume(&plain.brep_blob);
    assert!((got - block_volume).abs() < 1e-4, "{got}");
    assert_eq!(
        count_shapes(&plain.brep_blob, ogeom::topo::ShapeType::Face),
        6
    );
    assert!(is_sound(&plain.brep_blob));

    let holes_only = defeatured(None, None, Some(3.0)).unwrap_or_else(|e| panic!("{e}"));
    let want = block_volume - chamfer - round;
    let got = volume(&holes_only.brep_blob);
    assert!((got - want).abs() < 1e-4, "{got} against {want}");

    let below = defeatured(Some(0.5), Some(0.5), Some(1.5)).unwrap_or_else(|e| panic!("{e}"));
    let want = block_volume - chamfer - round - hole;
    let got = volume(&below.brep_blob);
    assert!((got - want).abs() < 1e-4, "{got} against {want}");

    let refused = defeatured(Some(-1.0), None, None).expect_err("a negative radius");
    assert_eq!(refused.op_index, 4);
    assert!(
        refused.to_string().contains("finding the rounds failed"),
        "{refused}"
    );
}

/// The block with a 5 × 5 square at its top's middle raised 3 mm (`op`
/// fuse) or sunk 3 mm (cut).
fn block_with_square(op: BooleanOp) -> Vec<SolidOp> {
    let square = vec![rect_wire(7.5, 7.5, 12.5, 12.5)];
    let at_top = extrude_on(
        plane_at_z(10.0),
        square,
        ExtrudeTermination::Blind { distance: 3.0 },
        op == BooleanOp::Cut,
        op,
    );
    vec![block(), at_top]
}

/// `volume` within a thousandth of a cubic millimetre of `want`.
fn near(volume: f64, want: f64, what: &str) {
    assert!(
        (volume - want).abs() < 1e-3,
        "{what}: {volume} mm³, not {want}"
    );
}

/// The volume of `ops` and then the faces at `point` offset by
/// `distance`.
fn offset_volume(mut ops: Vec<SolidOp>, point: [f64; 3], distance: f64) -> f64 {
    ops.push(SolidOp::OffsetFaces {
        faces: vec![point],
        face_names: Vec::new(),
        distance,
    });
    let built = try_chain(&ops).unwrap_or_else(|e| panic!("{distance} mm: {}", e.message));
    assert!(is_sound(&built.brep_blob), "{distance} mm");
    volume(&built.brep_blob)
}

/// A boss's top offset down past the face it stands on turns the boss
/// into a pocket, and down past the block's bottom into a hole through;
/// a pocket's floor offset up past the top turns it into a boss.
#[test]
fn a_face_offset_past_its_neighbours_turns_a_boss_into_a_pocket_and_back() {
    let boss = block_with_square(BooleanOp::Fuse);
    let pocket = block_with_square(BooleanOp::Cut);
    near(volume(&chain(&boss).brep_blob), 4075.0, "the boss");
    let boss_top = [10.0, 10.0, 13.0];
    near(
        offset_volume(boss.clone(), boss_top, -6.0),
        3925.0,
        "a pocket 3 deep",
    );
    near(
        offset_volume(boss, boss_top, -14.0),
        3750.0,
        "a hole through",
    );
    let floor = [10.0, 10.0, 7.0];
    near(offset_volume(pocket, floor, 6.0), 4075.0, "a boss 3 tall");
}

/// A boss's top moved down by a translation past the face it stands on
/// sinks into a pocket, as an offset does.
#[test]
fn a_face_moved_past_its_neighbours_turns_a_boss_into_a_pocket() {
    let mut ops = block_with_square(BooleanOp::Fuse);
    ops.push(SolidOp::MoveFaces {
        faces: vec![[10.0, 10.0, 13.0]],
        face_names: Vec::new(),
        transform: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, -6.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    });
    let built = try_chain(&ops).unwrap_or_else(|e| panic!("{}", e.message));
    assert!(is_sound(&built.brep_blob));
    near(volume(&built.brep_blob), 3925.0, "a pocket 3 deep");
}

/// A keyway 2 mm wide and 1 mm deep cut along the middle of a 5 mm
/// shaft, 20 long, and its five faces removed: the shaft closes over it,
/// round again and as full as before the cut.
#[test]
fn removing_a_keyways_faces_closes_the_shaft() {
    let shaft = blind_pad(vec![circle_wire(0.0, 0.0, 5.0)], 20.0, BooleanOp::NewSolid);
    let keyway = extrude_on(
        plane_at_z(5.0),
        vec![rect_wire(4.0, -1.0, 6.0, 1.0)],
        ExtrudeTermination::Blind { distance: 10.0 },
        false,
        BooleanOp::Cut,
    );
    let full = volume(&chain(std::slice::from_ref(&shaft)).brep_blob);
    let cut = volume(&chain(&[shaft.clone(), keyway.clone()]).brep_blob);
    assert!(full - cut > 10.0, "the keyway takes {} mm³", full - cut);
    let closed = try_chain(&[
        shaft,
        keyway,
        SolidOp::RemoveFaces {
            faces: vec![
                [4.0, 0.0, 10.0],
                [4.5, 1.0, 10.0],
                [4.5, -1.0, 10.0],
                [4.5, 0.0, 5.0],
                [4.5, 0.0, 15.0],
            ],
            face_names: Vec::new(),
        },
    ])
    .unwrap_or_else(|e| panic!("{}", e.message));
    assert!(is_sound(&closed.brep_blob));
    let back = volume(&closed.brep_blob);
    assert!((back - full).abs() < full * 1e-6, "{back} mm³, not {full}");
}

/// The block with two grooves across its top, 3 deep and open at both
/// ends, 2 and 6 mm wide, and a shaft with a closed keyway 2 mm wide:
/// Defeature takes off each slot up to its width, the 2 mm groove alone
/// at 3 mm and both at 7, and closes the keyway, the shaft full again.
#[test]
fn defeature_takes_off_slots_up_to_their_width() {
    let groove = |x0: f64, x1: f64| {
        extrude_on(
            plane_at_z(7.0),
            vec![rect_wire(x0, 0.0, x1, 20.0)],
            ExtrudeTermination::Blind { distance: 3.0 },
            false,
            BooleanOp::Cut,
        )
    };
    let slotted = |width: f64| {
        let built = try_chain(&[
            block(),
            groove(4.0, 6.0),
            groove(10.0, 16.0),
            SolidOp::Defeature {
                max_round_radius: None,
                max_chamfer_width: None,
                max_hole_diameter: None,
                max_slot_width: Some(width),
            },
        ])
        .unwrap_or_else(|e| panic!("{width} mm: {}", e.message));
        assert!(is_sound(&built.brep_blob), "{width} mm");
        volume(&built.brep_blob)
    };
    near(
        slotted(3.0),
        4000.0 - 6.0 * 20.0 * 3.0,
        "the narrow groove closed",
    );
    near(slotted(7.0), 4000.0, "both closed");

    let shaft = blind_pad(vec![circle_wire(0.0, 0.0, 5.0)], 20.0, BooleanOp::NewSolid);
    let keyway = extrude_on(
        plane_at_z(5.0),
        vec![rect_wire(4.0, -1.0, 6.0, 1.0)],
        ExtrudeTermination::Blind { distance: 10.0 },
        false,
        BooleanOp::Cut,
    );
    let full = volume(&chain(std::slice::from_ref(&shaft)).brep_blob);
    let closed = try_chain(&[
        shaft,
        keyway,
        SolidOp::Defeature {
            max_round_radius: None,
            max_chamfer_width: None,
            max_hole_diameter: None,
            max_slot_width: Some(3.0),
        },
    ])
    .unwrap_or_else(|e| panic!("{}", e.message));
    let back = volume(&closed.brep_blob);
    assert!((back - full).abs() < full * 1e-6, "{back} mm³, not {full}");
}

/// `base` with the faces at `faces` drafted 5° both ways from the plane
/// 5 mm up, pulled up the Z axis.
fn parted(base: SolidOp, faces: Vec<[f64; 3]>) -> Result<kernel_api::SolidBuildResult, String> {
    try_chain(&[
        base,
        SolidOp::Draft {
            angle_deg: 5.0,
            neutral_point: [0.0, 0.0, 5.0],
            neutral_normal: [0.0, 0.0, 1.0],
            pull_dir: None,
            faces,
            face_names: Vec::new(),
            both_ways: true,
        },
    ])
    .map_err(|e| e.message)
}

/// A frustum's volume, `height` tall between ends of areas `a` and `b`.
fn frustum(height: f64, a: f64, b: f64) -> f64 {
    height / 3.0 * (a + b + (a * b).sqrt())
}

/// The block's four sides drafted both ways from its middle narrow away
/// from it up and down: two square frustums 5 mm tall, 20 mm across at
/// the parting line; and the drum's side, split round its middle, two
/// round frustums.
#[test]
fn a_draft_both_ways_narrows_the_part_away_from_its_parting_line() {
    let lean = 5.0 * 5f64.to_radians().tan();
    let sides = vec![
        [10.0, 0.0, 2.0],
        [20.0, 10.0, 2.0],
        [10.0, 20.0, 2.0],
        [0.0, 10.0, 2.0],
    ];
    let block = parted(block(), sides).unwrap_or_else(|e| panic!("{e}"));
    assert!(is_sound(&block.brep_blob));
    let narrow = (20.0 - 2.0 * lean).powi(2);
    near(
        volume(&block.brep_blob),
        2.0 * frustum(5.0, 400.0, narrow),
        "two square frustums",
    );

    let drum = blind_pad(vec![circle_wire(0.0, 0.0, 5.0)], 10.0, BooleanOp::NewSolid);
    let drum = parted(drum, vec![[5.0, 0.0, 2.0]]).unwrap_or_else(|e| panic!("{e}"));
    assert!(is_sound(&drum.brep_blob));
    let round = |r: f64| std::f64::consts::PI * r * r;
    near(
        volume(&drum.brep_blob),
        2.0 * frustum(5.0, round(5.0), round(5.0 - lean)),
        "two round frustums",
    );
}

/// A face lying in the parting plane has no side to draft away from:
/// the draft is refused on the feature.
#[test]
fn a_face_in_the_parting_plane_is_refused() {
    let top = SolidOp::Draft {
        angle_deg: 5.0,
        neutral_point: [0.0, 0.0, 10.0],
        neutral_normal: [0.0, 0.0, 1.0],
        pull_dir: None,
        faces: vec![[10.0, 10.0, 10.0]],
        face_names: Vec::new(),
        both_ways: true,
    };
    let err = try_chain(&[block(), top]).expect_err("the top lies in the plane");
    assert_eq!(err.op_index, 1, "{}", err.message);
}

/// The block's top, with a 2 mm chamfer along its front edge, offset 3 mm
/// into the solid, past the whole of the chamfer: the block comes out
/// plain and 7 tall, the chamfer gone with the slab above.
#[test]
fn a_face_offset_in_past_a_chamfer_takes_the_chamfer_with_it() {
    let ops = vec![
        block(),
        SolidOp::Chamfer {
            spec: ChamferSpec::EqualDistance { distance: 2.0 },
            flip: false,
            edges: near_top_edge(),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
        },
    ];
    near(
        offset_volume(ops, [10.0, 10.0, 10.0], -3.0),
        20.0 * 20.0 * 7.0,
        "a plain block 7 tall",
    );
}

/// The block with a 2 mm bore through its middle under a counterbore 4
/// mm in radius and 3 deep. The bore's wall offset 1 mm into the solid
/// widens it under the counterbore; offset 3 mm, past the counterbore's
/// own wall, the counterbore's floor turns over into a ledge facing down,
/// the 5 mm bore undercutting the 4 mm counterbore above it.
#[test]
fn a_bore_widened_past_its_counterbore_undercuts_it() {
    let top = plane_at_z(10.0);
    let through = ExtrudeTermination::Blind { distance: 10.0 };
    let counterbore = ExtrudeTermination::Blind { distance: 3.0 };
    let ops = vec![
        block(),
        extrude_on(
            top,
            vec![circle_wire(10.0, 10.0, 2.0)],
            through,
            true,
            BooleanOp::Cut,
        ),
        extrude_on(
            top,
            vec![circle_wire(10.0, 10.0, 4.0)],
            counterbore,
            true,
            BooleanOp::Cut,
        ),
    ];
    let pi = std::f64::consts::PI;
    let bore_wall = [12.0, 10.0, 3.0];
    near(
        offset_volume(ops.clone(), bore_wall, -1.0),
        4000.0 - pi * (16.0 * 3.0 + 9.0 * 7.0),
        "a 3 mm bore under the counterbore",
    );
    near(
        offset_volume(ops, bore_wall, -3.0),
        4000.0 - pi * (16.0 * 3.0 + 25.0 * 7.0),
        "a 5 mm bore under the 4 mm counterbore",
    );
}
