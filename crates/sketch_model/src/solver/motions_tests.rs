use super::{Motion, Preview, previews};
use crate::sketch::{
    Arc, BSpline, Circle, ConstraintKind as C, GeometryElement as G, Line, Point, Sketch, Vec2D,
};
use uuid::Uuid;

fn point(sketch: &mut Sketch, x: f64, y: f64) -> Uuid {
    sketch.add_geometry(G::Point(Point::new(Vec2D::new(x, y))))
}

fn position(sketch: &Sketch, id: Uuid) -> glam::DVec2 {
    sketch.point_position(id).unwrap().to_glam()
}

fn radius(sketch: &Sketch, id: Uuid) -> f64 {
    match sketch.get_geometry(id).unwrap() {
        G::Circle(c) => c.radius,
        G::Arc(a) => a.radius,
        _ => panic!("expected circular geometry"),
    }
}

fn checked(sketch: &Sketch) -> Vec<Preview> {
    let original = sketch.clone();
    let examples = previews(sketch);
    assert_eq!(*sketch, original, "analysis must not change its input");
    assert!(examples.len() <= 8);
    for example in &examples {
        assert!(
            super::super::holds(&example.sketch),
            "every display copy must satisfy all constraints"
        );
        assert_eq!(example.sketch.constraints, sketch.constraints);
        assert_ne!(example.sketch.geometry, sketch.geometry);
        match example.motion {
            Motion::Translate { from, to } | Motion::Rotate { from, to, .. } => {
                assert!((to.to_glam() - from.to_glam()).length() > 1e-6);
                assert!(
                    sketch
                        .geometry
                        .iter()
                        .any(|g| matches!(g, G::Point(p) if p.position == from))
                );
                assert!(
                    example
                        .sketch
                        .geometry
                        .iter()
                        .any(|g| matches!(g, G::Point(p) if p.position == to))
                );
            }
            Motion::Radius { from, to, .. } => assert!((from - to).abs() > 1e-6),
        }
    }
    examples
}

#[test]
fn fixed_pivot_and_length_produce_solved_rotation_arcs() {
    let mut sketch = Sketch::new("pivot");
    let pivot = point(&mut sketch, 2.0, 3.0);
    let end = point(&mut sketch, 8.0, 11.0);
    let line = sketch.add_geometry(G::Line(Line::new(pivot, end)));
    sketch.add_constraint(C::FixedPoint {
        point: pivot,
        position: Vec2D::new(2.0, 3.0),
    });
    sketch.add_constraint(C::Length { line, length: 10.0 });
    let examples = checked(&sketch);
    assert!(!examples.is_empty());
    for example in examples {
        let Motion::Rotate { center, from, to } = example.motion else {
            panic!("a fixed-length arm about a fixed pivot must be shown as rotation");
        };
        assert!((center.to_glam() - position(&sketch, pivot)).length() < 1e-7);
        assert!((position(&example.sketch, pivot) - position(&sketch, pivot)).length() < 1e-7);
        assert!(((to.to_glam() - center.to_glam()).length() - 10.0).abs() < 1e-7);
        assert_eq!(from, sketch.point_position(end).unwrap());
        assert_eq!(to, example.sketch.point_position(end).unwrap());
    }
}

#[test]
fn sliders_follow_horizontal_vertical_and_oblique_constraints() {
    for (dx, dy) in [(1.0, 0.0), (0.0, 1.0), (3.0, 4.0)] {
        let mut sketch = Sketch::new("slider");
        let start = point(&mut sketch, 1.0, 2.0);
        let end = point(&mut sketch, 1.0 + 2.0 * dx, 2.0 + 2.0 * dy);
        let slider = point(&mut sketch, 1.0 + dx, 2.0 + dy);
        let guide = sketch.add_geometry(G::Line(Line::new(start, end)));
        sketch.add_constraint(C::Block { element: guide });
        sketch.add_constraint(C::PointOnLine {
            point: slider,
            line: guide,
        });
        let examples = checked(&sketch);
        assert!(!examples.is_empty(), "slider direction ({dx}, {dy})");
        for example in examples {
            let Motion::Translate { from, to } = example.motion else {
                panic!("a straight slider must use a translation arrow");
            };
            let delta = to.to_glam() - from.to_glam();
            assert!((delta.x * dy - delta.y * dx).abs() < 1e-7);
            assert!((position(&example.sketch, start) - position(&sketch, start)).length() < 1e-7);
            assert!((position(&example.sketch, end) - position(&sketch, end)).length() < 1e-7);
            assert_eq!(to, example.sketch.point_position(slider).unwrap());
        }
    }
}

#[test]
fn free_circle_has_distinct_translations_and_radius_changes() {
    let mut sketch = Sketch::new("free circle");
    let center = point(&mut sketch, 4.0, 7.0);
    let circle = sketch.add_geometry(G::Circle(Circle::new(center, 5.0)));
    let examples = checked(&sketch);
    let mut translations = Vec::new();
    let mut resized = false;
    for example in examples {
        match example.motion {
            Motion::Translate { from, to } => {
                assert_eq!(radius(&example.sketch, circle), 5.0);
                assert_eq!(to, example.sketch.point_position(center).unwrap());
                translations.push(to.to_glam() - from.to_glam());
            }
            Motion::Radius {
                center: anchor,
                from,
                to,
            } => {
                resized = true;
                assert_eq!(anchor, sketch.point_position(center).unwrap());
                assert_eq!(position(&example.sketch, center), position(&sketch, center));
                assert_eq!(from, 5.0);
                assert_eq!(to, radius(&example.sketch, circle));
                assert!(to > 0.0);
            }
            Motion::Rotate { .. } => panic!("a free circle has no radial pivot relation"),
        }
    }
    assert!(resized);
    assert!(translations.iter().enumerate().any(|(i, a)| {
        translations[i + 1..]
            .iter()
            .any(|b| a.perp_dot(*b).abs() > 1e-6)
    }));
}

#[test]
fn equal_radii_and_coincident_points_move_as_coupled_geometry() {
    let mut circles = Sketch::new("coupled radii");
    let a = point(&mut circles, 0.0, 0.0);
    let b = point(&mut circles, 20.0, 0.0);
    let c1 = circles.add_geometry(G::Circle(Circle::new(a, 5.0)));
    let c2 = circles.add_geometry(G::Circle(Circle::new(b, 5.0)));
    for id in [a, b] {
        circles.add_constraint(C::FixedPoint {
            point: id,
            position: circles.point_position(id).unwrap(),
        });
    }
    circles.add_constraint(C::EqualRadius {
        circle1: c1,
        circle2: c2,
    });
    let examples = checked(&circles);
    assert!(!examples.is_empty());
    for example in examples {
        assert!(matches!(example.motion, Motion::Radius { .. }));
        assert!((radius(&example.sketch, c1) - 5.0).abs() > 1e-6);
        assert!((radius(&example.sketch, c1) - radius(&example.sketch, c2)).abs() < 1e-7);
    }

    let mut points = Sketch::new("coincident pair");
    let a = point(&mut points, 3.0, 2.0);
    let b = point(&mut points, 3.0, 2.0);
    points.add_constraint(C::Coincident {
        point1: a,
        point2: b,
    });
    let examples = checked(&points);
    assert!(!examples.is_empty());
    for example in examples {
        assert!((position(&example.sketch, a) - position(&example.sketch, b)).length() < 1e-7);
        assert!((position(&example.sketch, a) - position(&points, a)).length() > 1e-6);
    }
}

#[test]
fn arc_previews_preserve_implicit_endpoint_radii() {
    let mut sketch = Sketch::new("arc");
    let center = point(&mut sketch, 0.0, 0.0);
    let start = point(&mut sketch, 5.0, 0.0);
    let end = point(&mut sketch, 0.0, 5.0);
    let arc = sketch.add_geometry(G::Arc(Arc::new(center, start, end, 5.0)));
    sketch.add_constraint(C::FixedPoint {
        point: center,
        position: Vec2D::new(0.0, 0.0),
    });
    let examples = checked(&sketch);
    assert!(
        examples
            .iter()
            .any(|p| matches!(p.motion, Motion::Radius { .. }))
    );
    for example in examples {
        for id in [start, end] {
            let distance =
                (position(&example.sketch, id) - position(&example.sketch, center)).length();
            assert!((distance - radius(&example.sketch, arc)).abs() < 1e-7);
        }
    }
}

#[test]
fn fixed_conflicting_invalid_and_oversized_inputs_have_no_examples() {
    let mut fixed = Sketch::new("blocked circle");
    let center = point(&mut fixed, 2.0, 3.0);
    let circle = fixed.add_geometry(G::Circle(Circle::new(center, 5.0)));
    fixed.add_constraint(C::Block { element: circle });
    assert!(checked(&fixed).is_empty());

    let mut conflict = fixed.clone();
    point(&mut conflict, 20.0, 20.0);
    conflict.add_constraint(C::Radius {
        circle,
        radius: 6.0,
    });
    assert!(
        checked(&conflict).is_empty(),
        "unrelated free points must not hide conflicts"
    );

    let mut invalid = Sketch::new("dangling constraint");
    let p = point(&mut invalid, 1.0, 2.0);
    invalid.add_constraint(C::Coincident {
        point1: p,
        point2: Uuid::new_v4(),
    });
    assert!(checked(&invalid).is_empty());

    let mut large = Sketch::new("bounded analysis");
    for i in 0..97 {
        point(&mut large, i as f64, 0.0);
    }
    assert!(checked(&large).is_empty());

    let mut nested = Sketch::new("bounded constraint payload");
    let p = point(&mut nested, 0.0, 0.0);
    nested.add_constraint(C::Pitch {
        points: vec![p; 1000],
        columns: 1,
        distance: 1.0,
        across: false,
        direction: None,
    });
    assert!(checked(&nested).is_empty());
}

#[test]
fn singular_zero_length_relation_does_not_create_trivial_motion_examples() {
    let mut sketch = Sketch::new("singular distance");
    let pivot = point(&mut sketch, 0.0, 0.0);
    let end = point(&mut sketch, 0.0, 0.0);
    sketch.add_constraint(C::FixedPoint {
        point: pivot,
        position: Vec2D::new(0.0, 0.0),
    });
    sketch.add_constraint(C::Distance {
        point1: pivot,
        point2: end,
        distance: 0.0,
    });
    assert!(checked(&sketch).is_empty());
    sketch.solver.max_iterations = 1;
    assert!(checked(&sketch).is_empty());
}

#[test]
fn unsupported_curves_do_not_generate_unvalidated_point_arrows() {
    let mut sketch = Sketch::new("unsupported spline");
    let controls = [(0.0, 0.0), (1.0, 2.0), (3.0, 2.0), (4.0, 0.0)]
        .into_iter()
        .map(|(x, y)| point(&mut sketch, x, y))
        .collect();
    sketch.add_geometry(G::BSpline(BSpline::new(controls, false)));
    assert!(checked(&sketch).is_empty());
}
