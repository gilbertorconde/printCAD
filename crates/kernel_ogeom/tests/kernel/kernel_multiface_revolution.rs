//! Revolutions of a profile whose regions lie on both sides of the axis: a
//! whole turn's regions overlap, and the result is the ring they sweep
//! together; regions turned up to a limit each stop on it on their own.

use ogeom::algo::{make_compound, make_face, make_polygon, make_revolution, volume_properties};
use ogeom::core::Tolerances;
use ogeom::geom::PlaneSurface;
use ogeom::math::{Axis, Direction, Plane, Point};
use ogeom::mesh::Deflection;
use ogeom::offset::make_revolution_until;
use ogeom::topo::{Model, Shape};

/// The rectangle `x0..x1` by `0..3` on the XY plane.
fn rect(model: &mut Model, x0: f64, x1: f64, t: Tolerances) -> Shape {
    let corners = [(x0, 0.0), (x1, 0.0), (x1, 3.0), (x0, 3.0)].map(|(x, y)| Point::new(x, y, 0.0));
    let wire = make_polygon(model, &corners, true, t).unwrap().shape;
    make_face(model, PlaneSurface::new(Plane::XY).into(), &[wire], t)
        .unwrap()
        .shape
}

/// Two rectangles mirrored about the Y axis, `2..4` and `-4..-2`, turned
/// a whole turn about Y in one call: both sweep the same ring of radii 2
/// and 4 and height 3, volume `pi (16 - 4) 3`.
#[test]
#[ignore = "kernel: make_revolution refuses a profile of faces on both sides of the axis (ogeom-rs#1456)"]
fn regions_mirrored_about_the_axis_turn_into_one_ring() {
    let t = Tolerances::millimetres();
    let mut model = Model::new();
    let right = rect(&mut model, 2.0, 4.0, t);
    let left = rect(&mut model, -4.0, -2.0, t);
    let profile = make_compound(&mut model, &[right, left]).unwrap().shape;
    let axis = Axis::new(Point::new(0.0, 0.0, 0.0), Direction::Y);
    let ring = make_revolution(&mut model, &profile, axis, std::f64::consts::TAU, t)
        .unwrap()
        .shape;
    let got = volume_properties(&model, &ring, Deflection::default(), t)
        .unwrap()
        .mass
        .abs();
    let want = std::f64::consts::PI * 12.0 * 3.0;
    assert!(
        (got - want).abs() <= 1e-4 * want,
        "volume {got}, want {want}"
    );
}

/// The volume `shape` encloses.
fn volume(model: &Model, shape: &Shape, t: Tolerances) -> f64 {
    volume_properties(model, shape, Deflection::default(), t)
        .unwrap()
        .mass
        .abs()
}

/// Rectangles `2..4` and `-4..-2` turned about Y up to the plane x = -1
/// beside the axis: each stops on it within half a turn, short of the
/// other's sweep, so together they make what each makes alone.
#[test]
#[ignore = "kernel: make_revolution_until refuses a profile of faces on both sides of the axis (ogeom-rs#1466)"]
fn regions_on_both_sides_turn_up_to_a_plane_beside_the_axis() {
    let t = Tolerances::millimetres();
    let mut model = Model::new();
    let right = rect(&mut model, 2.0, 4.0, t);
    let left = rect(&mut model, -4.0, -2.0, t);
    let corners = [(-10.0, -10.0), (10.0, -10.0), (10.0, 10.0), (-10.0, 10.0)]
        .map(|(y, z)| Point::new(-1.0, y, z));
    let wire = make_polygon(&mut model, &corners, true, t).unwrap().shape;
    let plane = Plane::through(Point::new(-1.0, 0.0, 0.0), Direction::X);
    let limit = make_face(&mut model, PlaneSurface::new(plane).into(), &[wire], t)
        .unwrap()
        .shape;
    let axis = Axis::new(Point::new(0.0, 0.0, 0.0), Direction::Y);
    let mut want = 0.0;
    for face in [&right, &left] {
        let alone = make_revolution_until(&mut model, face, axis, &limit, t)
            .unwrap()
            .shape;
        want += volume(&model, &alone, t);
    }
    let profile = make_compound(&mut model, &[right, left]).unwrap().shape;
    let both = make_revolution_until(&mut model, &profile, axis, &limit, t)
        .unwrap()
        .shape;
    let got = volume(&model, &both, t);
    assert!(
        (got - want).abs() <= 1e-4 * want,
        "volume {got}, the faces alone {want}"
    );
}
