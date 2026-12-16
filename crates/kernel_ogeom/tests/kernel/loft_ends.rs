//! A loft's start and end conditions, held to the frustum the free loft
//! between two circles is: a condition square to the first circle keeps the
//! wall upright as it leaves it, where the frustum's leans in, and the
//! conditions the kernel refuses come back as the loft's own error. A loft
//! or a swept sheet tangent to a face carries the face on: its normal just
//! past the section is the face's.

use std::f64::consts::PI;

use kernel_api::{
    BooleanOp, CurveSource, EdgeProbe, FaceProbe, KernelQueries, LoftEnd, LoftSection,
    PrimitiveKind, ProbeAnswer, Profile, ProfilePlane, ProfileSegment, ProfileWire, ShapeProbe,
    SolidOp, SurfaceOp,
};

use super::common::{
    chain, circle_wire, is_sound, plane_at_z, primitive, try_chain, volume, xy_plane,
};

/// Circles of radius 10 at z 0 and 5 at z 20, about the Z axis.
fn circles() -> Vec<Profile> {
    vec![
        Profile {
            plane: xy_plane(),
            wires: vec![circle_wire(0.0, 0.0, 10.0)],
        },
        Profile {
            plane: plane_at_z(20.0),
            wires: vec![circle_wire(0.0, 0.0, 5.0)],
        },
    ]
}

fn free() -> SolidOp {
    SolidOp::Loft {
        sections: circles(),
        ruled: false,
        closed: false,
        op: BooleanOp::NewSolid,
    }
}

fn with_ends(start: LoftEnd, end: LoftEnd) -> SolidOp {
    SolidOp::LoftWithEnds {
        sections: circles().into_iter().map(LoftSection::Profile).collect(),
        start,
        end,
        op: BooleanOp::NewSolid,
    }
}

/// The volume of the loft `op` builds, and of its first millimetre (what
/// lies below z = 1).
fn volumes(op: SolidOp) -> (f64, f64) {
    let whole = volume(&chain(std::slice::from_ref(&op)).brep_blob);
    let first = volume(
        &chain(&[
            op,
            SolidOp::HalfSpace {
                origin: [0.0, 0.0, 1.0],
                normal: [0.0, 0.0, -1.0],
            },
        ])
        .brep_blob,
    );
    (whole, first)
}

/// The frustum between radii `r0` and `r1`, `h` apart.
fn frustum(r0: f64, r1: f64, h: f64) -> f64 {
    PI * h / 3.0 * (r0 * r0 + r0 * r1 + r1 * r1)
}

#[test]
fn a_loft_square_to_its_first_section_leaves_it_upright() {
    let (free_whole, free_first) = volumes(free());
    // The free loft is the frustum, its wall leaning in from the start.
    assert!(
        (free_whole - frustum(10.0, 5.0, 20.0)).abs() < 1e-3 * free_whole,
        "free loft {free_whole}"
    );
    assert!(
        (free_first - frustum(10.0, 9.75, 1.0)).abs() < 1e-3 * free_first,
        "free loft's first millimetre {free_first}"
    );
    let (whole, first) = volumes(with_ends(LoftEnd::Normal { strength: 1.0 }, LoftEnd::Free));
    // Square to the circle, the wall's radius holds at 10 to first order
    // over the first millimetre: the cylinder's volume there, not the
    // frustum's 2.4% less.
    let cylinder = PI * 100.0;
    assert!(
        (first - cylinder).abs() < 2e-3 * cylinder,
        "first millimetre {first}, upright {cylinder}, leaning {free_first}"
    );
    // Upright at the start, the wall bulges out past the frustum.
    assert!(
        whole > free_whole * 1.05,
        "with the condition {whole}, free {free_whole}"
    );
}

/// A direction along the section's plane would never leave it: the
/// kernel's refusal is the loft's error, on its op.
#[test]
fn a_direction_in_the_sections_plane_is_refused_on_the_loft() {
    let refused = try_chain(&[with_ends(
        LoftEnd::Free,
        LoftEnd::Direction {
            direction: [1.0, 0.0, 0.0],
            strength: 1.0,
        },
    )])
    .expect_err("a direction along the last circle's plane is refused");
    assert_eq!(refused.op_index, 0);
    assert!(
        refused.message.contains("lies in the section's plane"),
        "{}",
        refused.message
    );
}

/// The outward normal of the face of `blob` nearest `point`.
fn normal_near(blob: &[u8], point: [f64; 3]) -> [f64; 3] {
    let answer = kernel_ogeom::QUERIES
        .probe(
            blob,
            &ShapeProbe::Face {
                name: 0,
                point,
                normal: [0.0; 3],
            },
        )
        .expect("the probe is answered");
    let ProbeAnswer::Face { normal, .. } = answer else {
        panic!("{answer:?}");
    };
    normal
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A frustum from radius 15 at z 0 to 10 at z 10: its wall leans in at
/// a slope of one half, its outward normal `(2, 0, 1) / sqrt 5` at y 0.
fn frustum_base() -> SolidOp {
    primitive(PrimitiveKind::Cone {
        radius1: 15.0,
        radius2: 10.0,
        height: 10.0,
        angle_deg: 360.0,
    })
}

const WALL_NORMAL: [f64; 3] = [0.894_427_190_999_915_9, 0.0, 0.447_213_595_499_957_9];

fn frustum_wall() -> FaceProbe {
    FaceProbe {
        point: [12.5, 0.0, 5.0],
        normal: WALL_NORMAL,
        name: 0,
    }
}

/// A loft from the frustum's top circle to a circle of radius 5 at z 30,
/// leaving the first as `start` says, fused onto the frustum.
fn loft_off_the_frustum(first_radius: f64, start: LoftEnd) -> Vec<SolidOp> {
    vec![
        frustum_base(),
        SolidOp::LoftWithEnds {
            sections: vec![
                LoftSection::Profile(Profile {
                    plane: plane_at_z(10.0),
                    wires: vec![circle_wire(0.0, 0.0, first_radius)],
                }),
                LoftSection::Profile(Profile {
                    plane: plane_at_z(30.0),
                    wires: vec![circle_wire(0.0, 0.0, 5.0)],
                }),
            ],
            start,
            end: LoftEnd::Free,
            op: BooleanOp::Fuse,
        },
    ]
}

/// Tangent to the frustum's wall, the loft leans in as the wall does
/// where it leaves the top circle (the free loft leans in half as much),
/// and the fused solid is sound.
#[test]
fn a_loft_tangent_to_a_wall_carries_the_wall_on() {
    let tangent = chain(&loft_off_the_frustum(
        10.0,
        LoftEnd::Tangent {
            face: Some(frustum_wall()),
            strength: 1.0,
        },
    ));
    assert!(is_sound(&tangent.brep_blob));
    // A fiftieth of a millimetre up the wall's line past the top circle.
    let past = [
        10.0 - 0.02 * WALL_NORMAL[2],
        0.0,
        10.0 + 0.02 * WALL_NORMAL[0],
    ];
    let normal = normal_near(&tangent.brep_blob, past);
    assert!(
        dot(normal, WALL_NORMAL) > 0.9999,
        "the loft's normal {normal:?}, the wall's {WALL_NORMAL:?}"
    );
    let free = chain(&loft_off_the_frustum(10.0, LoftEnd::Free));
    let free_normal = normal_near(&free.brep_blob, past);
    assert!(
        dot(free_normal, WALL_NORMAL) < 0.99,
        "the free loft leans otherwise: {free_normal:?}"
    );
}

/// The join between the frustum's wall and a loft off its top circle:
/// its angle and the jump in curvature across it.
fn join_off_the_frustum(start: LoftEnd) -> (f64, f64) {
    let built = chain(&loft_off_the_frustum(10.0, start));
    assert!(is_sound(&built.brep_blob));
    let joins = kernel_ogeom::QUERIES.continuity(&built.brep_blob).unwrap();
    let join = joins
        .iter()
        .find(|j| (j.point[2] - 10.0).abs() < 1e-6)
        .unwrap_or_else(|| panic!("the loft meets the wall: {joins:?}"));
    (join.angle_deg, join.curvature.expect("read"))
}

/// Carrying the frustum's wall on with its curvature, the loft meets the
/// wall with no crease and no jump in curvature across the circle; merely
/// tangent, it meets it with no crease but bends away.
#[test]
fn a_loft_with_curvature_from_a_wall_bends_on_as_the_wall_does() {
    let (angle, jump) = join_off_the_frustum(LoftEnd::Curvature {
        face: Some(frustum_wall()),
        strength: 1.0,
    });
    assert!(angle < 0.01 && jump < 1e-6, "{angle} degrees, {jump} jump");
    let (angle, jump) = join_off_the_frustum(LoftEnd::Tangent {
        face: Some(frustum_wall()),
        strength: 1.0,
    });
    assert!(angle < 0.01, "{angle} degrees");
    assert!(jump > 1e-3, "a tangent loft bends away: {jump}");
}

/// A first circle inside the wall's top edge is off the face: the
/// kernel's refusal is the loft's error, on its op.
#[test]
fn a_section_off_its_tangent_face_is_refused_on_the_loft() {
    let refused = try_chain(&loft_off_the_frustum(
        8.0,
        LoftEnd::Tangent {
            face: Some(frustum_wall()),
            strength: 1.0,
        },
    ))
    .expect_err("a section the wall does not border is refused");
    assert_eq!(refused.op_index, 1);
    assert!(
        refused.message.contains("tangent to"),
        "{}",
        refused.message
    );
}

/// A sheet leaning at 45 degrees from the X axis up to its top edge at
/// x = z = 10, and that edge swept on along X by 20 starting tangent to
/// the sheet: the swept sheet leaves the edge still leaning at 45 degrees,
/// where the free sweep runs flat.
#[test]
fn a_sheet_swept_on_tangent_to_a_sheet_leaves_its_edge_along_it() {
    let xz = |origin: [f64; 3]| ProfilePlane {
        origin,
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [0.0, -1.0, 0.0],
    };
    let line = |start: [f64; 2], end: [f64; 2]| ProfileSegment::Line { start, end };
    let leaning = SurfaceOp::Extrude {
        curves: vec![CurveSource::Sketch {
            plane: xy_plane(),
            wire: ProfileWire::new(vec![line([0.0, 0.0], [0.0, 10.0])]),
        }],
        direction: [1.0, 0.0, 1.0],
        length: 10.0 * 2f64.sqrt(),
        symmetric: false,
    };
    let sweep = |start: LoftEnd| SurfaceOp::Sweep {
        profile: vec![CurveSource::Edge(EdgeProbe {
            point: [10.0, 5.0, 10.0],
            direction: [0.0, 1.0, 0.0],
            faces: [0, 0],
        })],
        path: vec![CurveSource::Sketch {
            plane: xz([10.0, 0.0, 10.0]),
            wire: ProfileWire::new(vec![line([0.0, 0.0], [20.0, 0.0])]),
        }],
        frame: Default::default(),
        start,
        end: LoftEnd::Free,
    };
    let lean = [-0.5f64.sqrt(), 0.0, 0.5f64.sqrt()];
    let built = |start| {
        chain(&[
            SolidOp::Surface(leaning.clone()),
            SolidOp::Surface(sweep(start)),
        ])
    };
    let tangent = built(LoftEnd::Tangent {
        face: Some(FaceProbe {
            point: [5.0, 5.0, 5.0],
            normal: lean,
            name: 0,
        }),
        strength: 0.25,
    });
    // A hundredth of a millimetre on along the leaning sheet's slope.
    let past = [10.007, 5.0, 10.007];
    let normal = normal_near(&tangent.brep_blob, past);
    assert!(
        dot(normal, lean).abs() > 0.9999,
        "the swept sheet's normal {normal:?}, the leaning sheet's {lean:?}"
    );
    let free = built(LoftEnd::Free);
    let free_normal = normal_near(&free.brep_blob, past);
    assert!(
        dot(free_normal, lean).abs() < 0.8,
        "the free sweep runs flat: {free_normal:?}"
    );
}
