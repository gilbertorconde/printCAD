use super::*;
use crate::sketch::{Arc, BSpline, Circle, Ellipse, ExternalSource, Line, Point};

fn point(sketch: &mut Sketch, x: f64, y: f64) -> Uuid {
    sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, y))))
}

fn line(sketch: &mut Sketch, a: Uuid, b: Uuid) -> Uuid {
    sketch.add_geometry(GeometryElement::Line(Line::new(a, b)))
}

fn segment(sketch: &mut Sketch, a: [f64; 2], b: [f64; 2]) -> Uuid {
    let a = point(sketch, a[0], a[1]);
    let b = point(sketch, b[0], b[1]);
    line(sketch, a, b)
}

fn open_rectangle(sketch: &mut Sketch, gap: f64) -> [Uuid; 2] {
    let ends = [
        point(sketch, 0.0, 0.0),
        point(sketch, 10.0, 0.0),
        point(sketch, 10.0, 10.0),
        point(sketch, 0.0, 10.0),
        point(sketch, 0.0, gap),
    ];
    for pair in ends.windows(2) {
        line(sketch, pair[0], pair[1]);
    }
    [ends[0], ends[4]]
}

#[test]
fn canonical_profile_survives_strays_and_both_kinds_of_guides() {
    let mut sketch = Sketch::new("Guided circle");
    let center = point(&mut sketch, 0.0, 0.0);
    sketch.add_geometry(GeometryElement::Circle(Circle::new(center, 2.0)));
    let stray = segment(&mut sketch, [5.0, 0.0], [6.0, 0.0]);
    let construction = segment(&mut sketch, [0.0, 5.0], [1.0, 5.0]);
    sketch.set_construction(construction, true);
    let external = segment(&mut sketch, [0.0, -5.0], [1.0, -5.0]);
    sketch.external.insert(
        external,
        ExternalSource {
            body: Uuid::nil(),
            point: [0.0; 3],
            direction: [1.0, 0.0, 0.0],
            section: false,
            defining: false,
            reference: None,
            faces: [0; 2],
        },
    );
    let report = inspect(&sketch, 0.01);
    assert_eq!(report.profile, Ok(1));
    for id in [stray, construction, external] {
        let ends: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.label.starts_with("Open") && f.elements.contains(&id))
            .collect();
        assert_eq!(ends.len(), 2, "each isolated line has two open endpoints");
        for finding in ends {
            assert_eq!(finding.guide, id != stray);
            assert!(finding.fix.is_none());
            if id == stray {
                assert!(finding.label.contains("remains usable"));
            }
        }
    }
}

#[test]
fn construction_closure_is_only_a_guide_and_large_gaps_are_still_measured() {
    let mut sketch = Sketch::new("Guide gap");
    let [a, b] = open_rectangle(&mut sketch, 0.02);
    sketch
        .construction
        .extend(sketch.geometry.iter().map(GeometryElement::id));
    let report = inspect(&sketch, 0.05);
    assert_eq!(
        report.profile,
        Err("sketch contains no closed profile".into())
    );
    let gap = report
        .findings
        .iter()
        .find(|f| matches!(f.fix, Some(Fix::Join { .. })))
        .unwrap();
    assert!(gap.guide);
    assert!(gap.elements.contains(&a) && gap.elements.contains(&b));
    let beyond = inspect(&sketch, 0.001);
    let gap = beyond
        .findings
        .iter()
        .find(|f| f.label == "Endpoint gap: 0.0200 mm")
        .unwrap();
    assert!(gap.guide);
    assert_eq!(gap.fix, None);
}

#[test]
fn measured_gap_offers_only_one_local_join_and_never_joins_a_guide_to_a_profile() {
    let mut sketch = Sketch::new("Gap");
    let [first, last] = open_rectangle(&mut sketch, 0.02);
    let guide = segment(&mut sketch, [0.0, 0.01], [-5.0, 0.01]);
    sketch.set_construction(guide, true);
    let report = inspect(&sketch, 0.05);
    assert_eq!(
        report.profile,
        Err("profile is not closed (open endpoint)".into())
    );
    let gaps: Vec<_> = report
        .findings
        .iter()
        .filter(|f| matches!(f.fix, Some(Fix::Join { .. })))
        .collect();
    assert_eq!(gaps.len(), 1);
    let gap = gaps[0];
    assert!(gap.elements.contains(&first) && gap.elements.contains(&last));
    assert!(!gap.elements.contains(&guide));
    assert_eq!(gap.label, "Endpoint gap: 0.0200 mm");
    assert_eq!(gap.at, Vec2D::new(0.0, 0.01));
    assert!(!gap.guide);
}

#[test]
fn a_polyline_gap_can_close_without_losing_automatic_alignment() {
    let mut sketch = Sketch::new("Aligned outline");
    let [keep, remove] = open_rectangle(&mut sketch, 0.06);
    let lines: Vec<_> = sketch
        .geometry
        .iter()
        .filter(|e| matches!(e, GeometryElement::Line(_)))
        .map(GeometryElement::id)
        .collect();
    for (index, element) in lines.into_iter().enumerate() {
        sketch.add_constraint(if index % 2 == 0 {
            ConstraintKind::Horizontal { element }
        } else {
            ConstraintKind::Vertical { element }
        });
    }
    let report = inspect(&sketch, 0.1);
    assert!(report.profile.is_err());
    let join = report
        .findings
        .iter()
        .find_map(|item| item.fix)
        .expect("join the open corner");
    assert_eq!(join, Fix::Join { keep, remove });
    let proposed = preview(&sketch, join).unwrap();
    assert_eq!(proposed.constraints, sketch.constraints);
    assert_eq!(inspect(&proposed, 0.1).profile, Ok(1));
}

#[test]
fn ambiguous_endpoint_clusters_and_protected_geometry_have_no_join_fix() {
    let mut sketch = Sketch::new("Ambiguous gap");
    open_rectangle(&mut sketch, 0.02);
    segment(&mut sketch, [0.01, 0.01], [-5.0, -5.0]);
    let report = inspect(&sketch, 0.05);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.label.starts_with("Endpoint gap:"))
    );
    assert!(
        report
            .findings
            .iter()
            .all(|f| !matches!(f.fix, Some(Fix::Join { .. })))
    );

    let mut protected = Sketch::new("Derived gap");
    let [a, b] = open_rectangle(&mut protected, 0.02);
    protected.derived.extend([a, b]);
    assert!(
        inspect(&protected, 0.05)
            .findings
            .iter()
            .all(|f| !matches!(f.fix, Some(Fix::Join { .. })))
    );
}

#[test]
fn active_coincidence_controls_topological_end_findings() {
    let mut sketch = Sketch::new("Coincident closure");
    let [a, b] = open_rectangle(&mut sketch, 0.0);
    sketch.add_constraint(ConstraintKind::Coincident {
        point1: a,
        point2: b,
    });
    let report = inspect(&sketch, 0.01);
    assert_eq!(report.profile, Ok(1));
    assert!(report.findings.iter().all(|f| !f.label.starts_with("Open")));
    sketch.constraints[0].active = false;
    assert_eq!(
        inspect(&sketch, 0.01)
            .findings
            .iter()
            .filter(|f| f.label.starts_with("Open"))
            .count(),
        2
    );
}

#[test]
fn only_exact_zero_size_and_exact_duplicates_can_be_removed() {
    let mut sketch = Sketch::new("Exact defects");
    let zero = segment(&mut sketch, [20.0, 0.0], [20.0, 0.0]);
    let short = segment(&mut sketch, [30.0, 0.0], [30.001, 0.0]);
    let first = segment(&mut sketch, [0.0, 0.0], [10.0, 0.0]);
    let copy = segment(&mut sketch, [10.0, 0.0], [0.0, 0.0]);
    let nearby = segment(&mut sketch, [0.0, 0.00001], [10.0, 0.00001]);
    let report = inspect(&sketch, 0.1);
    let removed: Vec<_> = report
        .findings
        .iter()
        .filter_map(|f| match f.fix {
            Some(Fix::Remove { curve }) => Some(curve),
            _ => None,
        })
        .collect();
    assert_eq!(removed.len(), 2);
    assert!(removed.contains(&zero));
    assert!(removed.contains(&first) || removed.contains(&copy));
    assert!(!removed.contains(&short) && !removed.contains(&nearby));
    let duplicate = report
        .findings
        .iter()
        .find(|f| f.label == "Exact duplicate curves")
        .unwrap();
    assert!(duplicate.elements.contains(&first) && duplicate.elements.contains(&copy));
}

#[test]
fn a_guide_copy_does_not_offer_to_delete_a_profile_curve() {
    let mut sketch = Sketch::new("Intentional guide copy");
    let original = segment(&mut sketch, [0.0, 0.0], [10.0, 0.0]);
    let copy = segment(&mut sketch, [0.0, 0.0], [10.0, 0.0]);
    sketch.set_construction(copy, true);
    let report = inspect(&sketch, 0.01);
    let finding = report
        .findings
        .iter()
        .find(|f| f.label == "Exact duplicate curves")
        .unwrap();
    assert!(finding.guide);
    assert!(finding.elements.contains(&original) && finding.elements.contains(&copy));
    assert_eq!(finding.fix, None);
}

#[test]
fn partial_overlap_and_crossings_never_offer_deletion() {
    let mut sketch = Sketch::new("Intersections");
    let a = segment(&mut sketch, [0.0, 0.0], [10.0, 0.0]);
    let b = segment(&mut sketch, [5.0, 0.0], [15.0, 0.0]);
    let c = segment(&mut sketch, [2.0, -2.0], [2.0, 2.0]);
    let report = inspect(&sketch, 0.01);
    let overlap = report
        .findings
        .iter()
        .find(|f| f.label.starts_with("Partly overlapping"))
        .unwrap();
    assert_eq!(overlap.label, "Partly overlapping curves: 5.0000 mm shared");
    assert_eq!(overlap.at, Vec2D::new(7.5, 0.0));
    assert!(overlap.elements.contains(&a) && overlap.elements.contains(&b));
    assert_eq!(overlap.fix, None);
    let crossing = report
        .findings
        .iter()
        .find(|f| f.label.starts_with("Crossing"))
        .unwrap();
    assert!(crossing.elements.contains(&a) && crossing.elements.contains(&c));
    // The two analytical lines intersect exactly at (2, 0).
    assert!((crossing.at.to_glam() - DVec2::new(2.0, 0.0)).length() < 1e-12);
    assert_eq!(crossing.fix, None);
}

#[test]
fn overlapping_arcs_and_ellipses_are_diagnostic_only() {
    for ellipse in [false, true] {
        let mut sketch = Sketch::new("Curved overlap");
        let center = point(&mut sketch, 0.0, 0.0);
        let p0 = point(&mut sketch, 2.0, 0.0);
        let p1 = point(&mut sketch, 0.0, 1.0);
        let p2 = point(&mut sketch, -2.0, 0.0);
        let p3 = point(&mut sketch, 0.0, -1.0);
        let make = |start, end| {
            if ellipse {
                GeometryElement::Ellipse(Ellipse::new_arc(
                    center,
                    Vec2D::new(2.0, 0.0),
                    0.5,
                    start,
                    end,
                ))
            } else {
                GeometryElement::Arc(Arc::new(center, start, end, 2.0))
            }
        };
        // For the circular case all rim points must have radius 2 mm.
        if !ellipse {
            if let Some(GeometryElement::Point(p)) = sketch.get_geometry_mut(p1) {
                p.position.y = 2.0;
            }
            if let Some(GeometryElement::Point(p)) = sketch.get_geometry_mut(p3) {
                p.position.y = -2.0;
            }
        }
        let a = sketch.add_geometry(make(p0, p2));
        let b = sketch.add_geometry(make(p1, p3));
        let report = inspect(&sketch, 0.01);
        let overlap = report
            .findings
            .iter()
            .find(|f| f.label.starts_with("Partly overlapping"))
            .unwrap();
        assert!(overlap.elements.contains(&a) && overlap.elements.contains(&b));
        assert_eq!(overlap.fix, None);
    }
}

#[test]
fn short_arcs_are_not_mistaken_for_near_full_rings_or_zero_length() {
    for (angle, closes) in [(0.001f64, false), (-0.001f64, true)] {
        let mut sketch = Sketch::new("Arc sweep");
        let center = point(&mut sketch, 0.0, 0.0);
        let start = point(&mut sketch, 1.0, 0.0);
        let end = point(&mut sketch, angle.cos(), angle.sin());
        let arc = sketch.add_geometry(GeometryElement::Arc(Arc::new(center, start, end, 1.0)));
        let report = inspect(&sketch, 0.01);
        assert_eq!(
            report
                .findings
                .iter()
                .any(|f| f.fix == Some(Fix::CloseRing { arc })),
            closes
        );
        assert!(
            report
                .findings
                .iter()
                .all(|f| f.fix != Some(Fix::Remove { curve: arc }))
        );
        assert!(
            report
                .findings
                .iter()
                .all(|f| !matches!(f.fix, Some(Fix::Join { .. })))
        );
    }
}

#[test]
fn tiny_closed_regions_have_measured_area_location_and_boundary_ids() {
    let mut sketch = Sketch::new("Tiny island");
    let center = point(&mut sketch, 3.0, 4.0);
    let circle = sketch.add_geometry(GeometryElement::Circle(Circle::new(center, 0.005)));
    let report = inspect(&sketch, 0.02);
    assert_eq!(report.profile, Ok(1));
    let tiny = report
        .findings
        .iter()
        .find(|f| f.label.starts_with("Tiny region:"))
        .unwrap();
    assert!(tiny.label.ends_with("mm²"));
    assert_eq!(tiny.elements, vec![circle]);
    // An interior point of the analytical 0.005 mm circle lies within its radius.
    assert!(tiny.at.to_glam().distance(DVec2::new(3.0, 4.0)) <= 0.005);
    assert_eq!(tiny.fix, None);
    assert!(!tiny.guide);
}

#[test]
fn self_intersecting_splines_report_the_curve_without_a_destructive_fix() {
    let mut sketch = Sketch::new("Crossed spline");
    let control = [[-2.0, -2.0], [2.0, 2.0], [-2.0, 2.0], [2.0, -2.0]]
        .map(|p| point(&mut sketch, p[0], p[1]))
        .to_vec();
    let mut spline = BSpline::new(control, false);
    spline.degree = 1;
    let id = sketch.add_geometry(GeometryElement::BSpline(spline));
    let report = inspect(&sketch, 0.01);
    let crossing = report
        .findings
        .iter()
        .find(|f| f.label.starts_with("Self-intersection"))
        .unwrap();
    assert_eq!(crossing.elements, vec![id]);
    // The degree-one spline is the control polygon, whose diagonals meet at the origin.
    assert!(crossing.at.to_glam().length() < 1e-6);
    assert_eq!(crossing.fix, None);
}

#[test]
fn reinspection_uses_current_positions_and_invalid_tolerance_does_not_create_near_joins() {
    let mut sketch = Sketch::new("Live geometry");
    let [_, end] = open_rectangle(&mut sketch, 0.02);
    assert!(
        inspect(&sketch, 0.05)
            .findings
            .iter()
            .any(|f| matches!(f.fix, Some(Fix::Join { .. })))
    );
    for tolerance in [f64::NAN, f64::INFINITY, -0.1] {
        assert!(
            inspect(&sketch, tolerance)
                .findings
                .iter()
                .all(|f| !matches!(f.fix, Some(Fix::Join { .. })))
        );
    }
    if let Some(GeometryElement::Point(p)) = sketch.get_geometry_mut(end) {
        p.position.y = 1.0;
    }
    let report = inspect(&sketch, 0.05);
    assert!(
        report
            .findings
            .iter()
            .all(|f| !matches!(f.fix, Some(Fix::Join { .. })))
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.elements.contains(&end) && f.at.y == 1.0)
    );
}

#[test]
fn an_interior_spline_span_overlap_is_reported_without_deleting_either_curve() {
    let mut sketch = Sketch::new("Shared spline span");
    let control = [[0.0, -1.0], [0.0, 0.0], [2.0, 0.0], [2.0, 1.0]]
        .map(|p| point(&mut sketch, p[0], p[1]))
        .to_vec();
    let mut spline = BSpline::new(control, false);
    spline.degree = 1;
    let spline = sketch.add_geometry(GeometryElement::BSpline(spline));
    let line = segment(&mut sketch, [-1.0, 0.0], [3.0, 0.0]);
    let report = inspect(&sketch, 0.01);
    let overlap = report
        .findings
        .iter()
        .find(|f| f.label.starts_with("Partly overlapping"))
        .unwrap();
    assert!(overlap.elements.contains(&spline) && overlap.elements.contains(&line));
    // Only the middle, horizontal knot span is shared: 2 mm at y = 0.
    assert!((overlap.at.y).abs() < 1e-9);
    assert!(overlap.at.x > 0.0 && overlap.at.x < 2.0);
    assert!(overlap.label.contains("2.0000 mm shared"));
    assert_eq!(overlap.fix, None);
}
