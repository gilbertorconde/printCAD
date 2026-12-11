//! A loft's start and end conditions, held to the frustum the free loft
//! between two circles is: a condition square to the first circle keeps the
//! wall upright as it leaves it, where the frustum's leans in, and the
//! conditions the kernel refuses come back as the loft's own error.

use std::f64::consts::PI;

use kernel_api::{BooleanOp, LoftEnd, LoftSection, Profile, SolidOp};

use super::common::{chain, circle_wire, plane_at_z, try_chain, volume, xy_plane};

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
