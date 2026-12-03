//! A helical sweep of a profile whose regions, at different radii, stack
//! past the pitch along the axis: no region's turn meets another's, so
//! together they coil as each coils alone.

use ogeom::algo::{make_compound, make_face, make_polygon, volume_properties};
use ogeom::core::Tolerances;
use ogeom::geom::PlaneSurface;
use ogeom::math::{Axis, Direction, Plane, Point};
use ogeom::mesh::Deflection;
use ogeom::offset::make_helical_sweep;
use ogeom::topo::{Model, Shape};

/// The unit square `x0..x0 + 1` by `z0..z0 + 1` on the XZ plane.
fn square(model: &mut Model, x0: f64, z0: f64, t: Tolerances) -> Shape {
    let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
        .map(|(dx, dz)| Point::new(x0 + dx, 0.0, z0 + dz));
    let wire = make_polygon(model, &corners, true, t).unwrap().shape;
    let plane = Plane::through(Point::new(0.0, 0.0, 0.0), Direction::Y);
    make_face(model, PlaneSurface::new(plane).into(), &[wire], t)
        .unwrap()
        .shape
}

/// Squares at x 5..6, z 0..1 and x 10..11, z 2..3 coiled two turns about Z
/// at pitch 2.5: the profile spans 3 along the axis, each square 1, and
/// the two coils stay 4 apart radially. Pappus: two turns of each square
/// about its centroid's radius.
#[test]
#[ignore = "kernel: make_helical_sweep refuses faces stacked past the pitch though their turns never meet (ogeom-rs#1465)"]
fn coils_at_different_radii_stacked_past_the_pitch_sweep_apart() {
    let t = Tolerances::millimetres();
    let mut model = Model::new();
    let inner = square(&mut model, 5.0, 0.0, t);
    let outer = square(&mut model, 10.0, 2.0, t);
    let profile = make_compound(&mut model, &[inner, outer]).unwrap().shape;
    let axis = Axis::new(Point::new(0.0, 0.0, 0.0), Direction::Z);
    let coils = make_helical_sweep(&mut model, &profile, axis, 2.5, 2.0, false, 0.0, t)
        .unwrap()
        .shape;
    let got = volume_properties(&model, &coils, Deflection::default(), t)
        .unwrap()
        .mass
        .abs();
    let want = 2.0 * std::f64::consts::TAU * (5.5 + 10.5);
    assert!(
        (got - want).abs() <= 1e-4 * want,
        "volume {got}, want {want}"
    );
}
