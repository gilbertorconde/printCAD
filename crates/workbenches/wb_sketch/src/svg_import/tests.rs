use super::{SvgDrawing, add_to_sketch, read};
use crate::profile;
use crate::sketch::{Arc, BSpline, ConstraintKind, GeometryElement, Line, Sketch, Vec2D};
use std::collections::HashSet;
use uuid::Uuid;

// Exact fixtures allow 1e-9 absolute roundoff in their stated units.
const EPS: f64 = 1e-9;

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < EPS,
        "expected {expected}, got {actual}"
    );
}

fn xy(actual: Vec2D, expected: [f64; 2]) {
    near(actual.x, expected[0]);
    near(actual.y, expected[1]);
}

fn point(sketch: &Sketch, id: Uuid, expected: [f64; 2]) {
    xy(sketch.point_position(id).expect("stored point"), expected);
}

fn document(attributes: &str, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" {attributes}>{body}</svg>"#
    )
}

fn drawing(body: &str) -> SvgDrawing {
    read(
        &document(
            r#"width="100mm" height="100mm" viewBox="0 0 100 100""#,
            body,
        ),
        None,
    )
    .expect("valid drawing")
}

fn sketch_of(drawing: &SvgDrawing) -> Sketch {
    let mut sketch = Sketch::new("SVG");
    add_to_sketch(&mut sketch, drawing);
    sketch
}

fn import(body: &str) -> Sketch {
    sketch_of(&drawing(body))
}

fn curves(sketch: &Sketch) -> Vec<&GeometryElement> {
    sketch
        .geometry
        .iter()
        .filter(|g| !matches!(g, GeometryElement::Point(_)))
        .collect()
}

fn lines(sketch: &Sketch) -> Vec<&Line> {
    sketch
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::Line(line) => Some(line),
            _ => None,
        })
        .collect()
}

fn splines(sketch: &Sketch) -> Vec<&BSpline> {
    sketch
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::BSpline(spline) => Some(spline),
            _ => None,
        })
        .collect()
}

fn line_is(sketch: &Sketch, line: &Line, start: [f64; 2], end: [f64; 2]) {
    point(sketch, line.start, start);
    point(sketch, line.end, end);
}

fn one_arc(sketch: &Sketch) -> &Arc {
    let curves = curves(sketch);
    assert_eq!(curves.len(), 1);
    let GeometryElement::Arc(arc) = curves[0] else {
        panic!("expected an arc, got {:?}", curves[0]);
    };
    arc
}

#[test]
fn units_map_user_coordinates_and_absolute_geometry_lengths_to_mm() {
    for (attributes, body, scale, length) in [
        (
            r#"width="100mm" height="50mm" viewBox="0 0 200 100""#,
            r#"<line x2="200"/>"#,
            0.5,
            100.0,
        ),
        ("", r#"<line x2="96"/>"#, 25.4 / 96.0, 25.4),
        (
            r#"width="1in" height="1in" viewBox="0 0 72 72""#,
            r#"<line x2="72"/>"#,
            25.4 / 72.0,
            25.4,
        ),
        (
            r#"width="100mm" viewBox="0 0 200 100""#,
            r#"<line x2="200"/>"#,
            0.5,
            100.0,
        ),
    ] {
        let drawing = read(&document(attributes, body), None).unwrap();
        near(drawing.scale, scale);
        let sketch = sketch_of(&drawing);
        assert_eq!(curves(&sketch).len(), 1);
        line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [length, 0.0]);
    }
    let drawing = read(&document("", r#"<circle r="1in"/>"#), None).unwrap();
    let sketch = sketch_of(&drawing);
    let elements = curves(&sketch);
    assert_eq!(elements.len(), 1);
    let GeometryElement::Circle(circle) = elements[0] else {
        panic!("an absolute radius stays a circle");
    };
    near(circle.radius, 25.4);
    point(&sketch, circle.center, [0.0, 0.0]);
}

#[test]
fn root_aspect_ratio_and_scale_override_do_not_move_the_user_origin() {
    for (aspect, given_scale, expected) in [
        ("", None, [50.0, -100.0]),
        (
            r#"preserveAspectRatio="xMidYMid slice""#,
            None,
            [100.0, -200.0],
        ),
        (r#"preserveAspectRatio="none""#, None, [100.0, -100.0]),
        (r#"preserveAspectRatio="none""#, Some(2.0), [20.0, -40.0]),
    ] {
        let text = document(
            &format!(r#"width="100mm" height="100mm" viewBox="7 9 10 20" {aspect}"#),
            r#"<path d="M0,0 L10,0 M0,0 L0,20"/>"#,
        );
        let sketch = sketch_of(&read(&text, given_scale).unwrap());
        let lines = lines(&sketch);
        assert_eq!(lines.len(), 2);
        line_is(&sketch, lines[0], [0.0, 0.0], [expected[0], 0.0]);
        line_is(&sketch, lines[1], [0.0, 0.0], [0.0, expected[1]]);
    }
}

#[test]
fn user_y_is_flipped_into_sketch_y() {
    let sketch = import(r#"<line x1="1" y1="2" x2="3" y2="4"/>"#);
    line_is(&sketch, lines(&sketch)[0], [1.0, -2.0], [3.0, -4.0]);
}

#[test]
fn nested_transforms_compose_parent_before_child() {
    let sketch = import(
        r#"<g transform="translate(10,0)"><g transform="rotate(90)"><line x2="5"/></g></g>"#,
    );
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [10.0, 0.0], [10.0, -5.0]);
}

#[test]
fn nested_viewports_align_percentage_lengths_and_transform_relative_paths() {
    let drawing = drawing(
        r#"<svg x="5" y="5" width="40" height="20" viewBox="5 5 10 10">
        <switch><a><line x1="50%" y1="50%" x2="100%" y2="100%"/></a><circle r="3"/></switch>
        <path d="m5 5 h5 v5 z"/>
        <g transform="scale(0,1)"><line x2="10"/></g>
    </svg>"#,
    );
    assert_eq!(drawing.skipped.degenerate, 1);
    let sketch = sketch_of(&drawing);
    let edges = lines(&sketch);
    assert_eq!(curves(&sketch).len(), 4);
    line_is(&sketch, edges[0], [15.0, -5.0], [25.0, -15.0]);
    line_is(&sketch, edges[1], [15.0, -5.0], [25.0, -5.0]);
    line_is(&sketch, edges[2], [25.0, -5.0], [25.0, -15.0]);
    line_is(&sketch, edges[3], [25.0, -15.0], [15.0, -5.0]);
}

#[test]
fn rectangles_have_shared_corners_and_rounded_rectangles_close() {
    let sketch = import(r#"<rect width="20" height="10"/>"#);
    assert_eq!(lines(&sketch).len(), 4);
    assert_eq!(sketch.geometry.len(), 8, "four lines on four points");
    let corners: HashSet<_> = lines(&sketch)
        .iter()
        .flat_map(|line| [line.start, line.end])
        .collect();
    assert_eq!(corners.len(), 4);
    for expected in [[0.0, 0.0], [20.0, 0.0], [20.0, -10.0], [0.0, -10.0]] {
        assert!(corners.iter().any(|id| {
            let p = sketch.point_position(*id).unwrap();
            (p.x - expected[0]).abs() < EPS && (p.y - expected[1]).abs() < EPS
        }));
    }
    let wires = profile::extract_wires(&sketch).unwrap();
    assert_eq!(wires.len(), 1);
    assert_eq!(wires[0].segments.len(), 4);

    for radius in [r#"rx="2""#, r#"ry="2""#] {
        let sketch = import(&format!(r#"<rect width="20" height="10" {radius}/>"#));
        assert_eq!(lines(&sketch).len(), 4);
        let arcs: Vec<_> = curves(&sketch)
            .into_iter()
            .filter_map(|g| match g {
                GeometryElement::Arc(arc) => Some(arc),
                _ => None,
            })
            .collect();
        assert_eq!(arcs.len(), 4);
        for arc in arcs {
            near(arc.radius, 2.0);
        }
        let wires = profile::extract_wires(&sketch).unwrap();
        assert_eq!(wires.len(), 1);
        assert_eq!(wires[0].segments.len(), 8);
    }
}

#[test]
fn affine_circles_keep_exact_circle_or_ellipse_axes() {
    let sketch = import(r#"<circle r="3" transform="scale(2)"/>"#);
    let elements = curves(&sketch);
    assert_eq!(elements.len(), 1);
    let GeometryElement::Circle(circle) = elements[0] else {
        panic!("uniform scale preserves a circle");
    };
    near(circle.radius, 6.0);

    let golden = (1.0 + 5.0_f64.sqrt()) / 2.0;
    for (body, major, ratio) in [
        (r#"<circle r="3" transform="scale(2,1)"/>"#, 6.0, 0.5),
        (
            r#"<circle r="1" transform="skewX(45)"/>"#,
            golden,
            (3.0 - 5.0_f64.sqrt()) / 2.0,
        ),
    ] {
        let sketch = import(body);
        let elements = curves(&sketch);
        assert_eq!(elements.len(), 1);
        let GeometryElement::Ellipse(ellipse) = elements[0] else {
            panic!("nonuniform affine mapping makes an ellipse");
        };
        point(&sketch, ellipse.center, [0.0, 0.0]);
        near(ellipse.major.x.hypot(ellipse.major.y), major);
        near(ellipse.ratio, ratio);
        assert!(ellipse.arc.is_none());
    }
}

#[test]
fn cubic_bezier_is_exact_and_encloses_its_analytic_area() {
    let sketch = import(r#"<path d="M0,0 C0,10 10,10 10,0 Z"/>"#);
    assert_eq!(curves(&sketch).len(), 2);
    assert_eq!(lines(&sketch).len(), 1);
    let splines = splines(&sketch);
    assert_eq!(splines.len(), 1);
    let spline = splines[0];
    assert_eq!(spline.degree, 3);
    assert!(spline.knots.is_empty());
    assert!(!spline.periodic);
    assert_eq!(spline.control_points.len(), 4);
    for (&id, expected) in
        spline
            .control_points
            .iter()
            .zip([[0.0, 0.0], [0.0, -10.0], [10.0, -10.0], [10.0, 0.0]])
    {
        point(&sketch, id, expected);
    }
    xy(spline.points(&sketch, 2).unwrap()[1], [5.0, -7.5]);
    let regions = profile::regions(&sketch).unwrap();
    assert_eq!(regions.len(), 1);
    near(regions[0].area, 60.0);
}

#[test]
fn quadratic_bezier_keeps_degree_and_analytic_area() {
    let sketch = import(r#"<path d="M0,0 Q5,10 10,0 Z"/>"#);
    assert_eq!(curves(&sketch).len(), 2);
    assert_eq!(lines(&sketch).len(), 1);
    let splines = splines(&sketch);
    assert_eq!(splines.len(), 1);
    let spline = splines[0];
    assert_eq!(spline.degree, 2);
    assert_eq!(spline.control_points.len(), 3);
    assert!(spline.knots.is_empty());
    for (&id, expected) in spline
        .control_points
        .iter()
        .zip([[0.0, 0.0], [5.0, -10.0], [10.0, 0.0]])
    {
        point(&sketch, id, expected);
    }
    let regions = profile::regions(&sketch).unwrap();
    assert_eq!(regions.len(), 1);
    near(regions[0].area, 100.0 / 3.0);
}

#[test]
fn smooth_cubic_and_quadratic_reflect_only_the_matching_previous_handle() {
    for (path, degree, reflected) in [
        ("M0,0 C0,10 10,10 10,0 S20,-10 20,0", 3, [10.0, 10.0]),
        ("M0,0 Q5,10 10,0 T20,0", 2, [15.0, 10.0]),
    ] {
        let sketch = import(&format!(r#"<path d="{path}"/>"#));
        let splines = splines(&sketch);
        assert_eq!(splines.len(), 2);
        assert_eq!(splines[1].degree, degree);
        point(&sketch, splines[1].control_points[1], reflected);
        assert_eq!(
            splines[0].control_points.last(),
            splines[1].control_points.first()
        );
    }
    let sketch = import(r#"<path d="M0,0 C0,10 10,10 10,0 L15,0 S20,10 25,0"/>"#);
    let splines = splines(&sketch);
    point(&sketch, splines[1].control_points[1], [15.0, 0.0]);
}

#[test]
fn clockwise_svg_arc_swaps_ends_after_the_root_flip() {
    let sketch = import(r#"<path d="M10,0 A10,10 0 0 1 -10,0"/>"#);
    let arc = one_arc(&sketch);
    point(&sketch, arc.center, [0.0, 0.0]);
    point(&sketch, arc.start, [-10.0, 0.0]);
    point(&sketch, arc.end, [10.0, 0.0]);
    near(arc.radius, 10.0);
    let wires = profile::extract_chains(&sketch).unwrap();
    let kernel_api::ProfileSegment::Arc { mid, .. } = &wires[0].segments[0] else {
        panic!("arc profile segment");
    };
    assert!(mid[1] < 0.0, "the arc sweeps below the X axis");
    near(mid[1], -10.0);
}

#[test]
fn rotated_elliptical_arc_keeps_axes_exact_endpoints_and_constraints() {
    let sketch = import(r#"<path d="M17.320508,10 A20,10 30 0 1 -5,8.660254"/>"#);
    let elements = curves(&sketch);
    assert_eq!(elements.len(), 1);
    let GeometryElement::Ellipse(ellipse) = elements[0] else {
        panic!("ellipse arc");
    };
    let center = sketch.point_position(ellipse.center).unwrap();
    // The fixture's endpoints are rounded to six decimal places.
    assert!(center.x.abs() < 1e-5 && center.y.abs() < 1e-5);
    near(ellipse.major.x.hypot(ellipse.major.y), 20.0);
    near(ellipse.ratio, 0.5);
    let angle = ellipse.major.y.atan2(ellipse.major.x);
    near((angle + std::f64::consts::PI / 6.0).sin(), 0.0);
    let ends = ellipse.arc.expect("partial ellipse");
    point(&sketch, ends.start, [-5.0, -8.660254]);
    point(&sketch, ends.end, [17.320508, -10.0]);
    let constrained: HashSet<_> = sketch
        .constraints
        .iter()
        .filter_map(|c| match c.kind {
            ConstraintKind::PointOnEllipse { point, ellipse: id } if id == ellipse.id => {
                Some(point)
            }
            _ => None,
        })
        .collect();
    assert_eq!(sketch.constraints.len(), 2);
    assert_eq!(constrained, HashSet::from([ends.start, ends.end]));
}

#[test]
fn endpoint_arcs_correct_small_radii_and_drop_zero_length() {
    let sketch = import(r#"<path d="M0,0 A1,1 0 0 1 10,0"/>"#);
    let arc = one_arc(&sketch);
    near(arc.radius, 5.0);
    point(&sketch, arc.center, [5.0, 0.0]);

    let sketch = import(r#"<path d="M0,0 A0,5 0 0 1 10,0"/>"#);
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [10.0, 0.0]);

    let sketch = import(r#"<path d="M0,0 A5,5 0 0 1 0,0"/>"#);
    assert!(sketch.geometry.is_empty(), "no unused points remain");
}

#[test]
fn separate_paths_share_endpoint_ids_and_close_a_wire() {
    let sketch = import(r#"<path d="M0,0 L10,0"/><path d="M10,0 L10,10 L0,0"/>"#);
    assert_eq!(curves(&sketch).len(), 3);
    assert_eq!(sketch.geometry.len(), 6, "three lines on three points");
    let lines = lines(&sketch);
    assert_eq!(lines[0].end, lines[1].start);
    assert_eq!(lines[1].end, lines[2].start);
    assert_eq!(lines[2].end, lines[0].start);
    let wires = profile::extract_wires(&sketch).unwrap();
    assert_eq!(wires.len(), 1);
    assert_eq!(wires[0].segments.len(), 3);
}

#[test]
fn nested_two_arc_circles_make_a_default_ring_not_a_filled_disc() {
    let sketch = import(
        r#"<path d="M10,0 A10,10 0 0 1 -10,0 A10,10 0 0 1 10,0 Z M5,0 A5,5 0 0 1 -5,0 A5,5 0 0 1 5,0 Z"/>"#,
    );
    assert_eq!(curves(&sketch).len(), 4);
    assert_eq!(profile::extract_wires(&sketch).unwrap().len(), 2);
    let regions = profile::regions(&sketch).unwrap();
    assert_eq!(regions.len(), 2);
    let defaults: Vec<_> = regions.iter().filter(|region| region.default).collect();
    assert_eq!(defaults.len(), 1);
    assert_eq!(defaults[0].outline.len(), 2, "outer boundary and hole");
    assert!(
        sketch_model::regions::region_at(&regions, [7.0, 1.0])
            .unwrap()
            .default
    );
    assert!(
        !sketch_model::regions::region_at(&regions, [0.0, 0.0])
            .unwrap()
            .default
    );
}

#[test]
fn bezier_handles_never_merge_but_endpoints_join_following_lines() {
    let sketch = import(r#"<path d="M0,0 C0,0 10,10 10,0 L10,-5"/>"#);
    let splines = splines(&sketch);
    assert_eq!(splines.len(), 1);
    let spline = splines[0];
    assert_eq!(spline.control_points.len(), 4);
    assert_eq!(
        spline.control_points.iter().collect::<HashSet<_>>().len(),
        4
    );
    point(&sketch, spline.control_points[0], [0.0, 0.0]);
    point(&sketch, spline.control_points[1], [0.0, 0.0]);
    let lines = lines(&sketch);
    assert_eq!(lines.len(), 1);
    assert_eq!(Some(&lines[0].start), spline.control_points.last());
    point(&sketch, lines[0].end, [10.0, 5.0]);
}

#[test]
fn straight_beziers_simplify_only_when_handles_stay_between_the_ends() {
    let sketch = import(r#"<path d="M0,0 C3,0 6,0 10,0"/>"#);
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [10.0, 0.0]);
    let sketch = import(r#"<path d="M0,0 C-3,0 13,0 10,0"/>"#);
    assert_eq!(
        splines(&sketch).len(),
        1,
        "overshooting handles retain the spline"
    );
}

#[test]
fn hidden_and_dashed_styles_inherit_with_inline_declarations_winning() {
    let sketch = import(
        r#"<g style="display:none"><line x2="10"/></g>
        <line y1="1" x2="10" y2="1" stroke-dasharray="2,1"/>
        <line y1="2" x2="10" y2="2" style="stroke-dasharray: 2 1"/>
        <g visibility="hidden"><line y1="3" x2="10" y2="3"/></g>
        <line y1="4" x2="10" y2="4" stroke-dasharray="none"/>
        <line y1="5" x2="10" y2="5" stroke-dasharray="2,1" style="stroke-dasharray:none"/>
        <g visibility="collapse"><line y1="6" x2="10" y2="6"/></g>
        <line y1="7" x2="10" y2="7" display="none" style="display:inline"/>
        <g stroke-dasharray="2 1"><line y1="8" x2="10" y2="8"/></g>"#,
    );
    let lines = lines(&sketch);
    assert_eq!(lines.len(), 9);
    for (line, construction) in lines
        .iter()
        .zip([true, true, true, true, false, false, true, false, true])
    {
        assert_eq!(sketch.construction.contains(&line.id), construction);
    }
}

#[test]
fn local_uses_expand_definitions_once_per_instance_and_size_symbols() {
    let sketch = import(
        r##"<defs><path id="p" d="M0,0 L10,0"/></defs><use href="#p" x="5" y="5"/><use xlink:href="#p" y="20"/>"##,
    );
    let imported_lines = lines(&sketch);
    assert_eq!(imported_lines.len(), 2);
    line_is(&sketch, imported_lines[0], [5.0, -5.0], [15.0, -5.0]);
    line_is(&sketch, imported_lines[1], [0.0, -20.0], [10.0, -20.0]);

    let sketch = import(
        r##"<symbol id="s" viewBox="0 0 10 10"><line x2="10"/></symbol><use href="#s" width="20" height="20"/>"##,
    );
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [20.0, 0.0]);
}

#[test]
fn cyclic_missing_and_external_use_references_are_counted_not_followed() {
    let cyclic = drawing(r##"<g id="a"><line x2="1"/><use href="#a"/></g>"##);
    let sketch = sketch_of(&cyclic);
    assert_eq!(lines(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [1.0, 0.0]);
    assert!(cyclic.skipped.uses >= 1);

    let drawing = drawing(r##"<line x2="2"/><use href="#missing"/><use href="other.svg#shape"/>"##);
    assert_eq!(drawing.skipped.uses, 2);
    let sketch = sketch_of(&drawing);
    assert_eq!(lines(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [2.0, 0.0]);
}

#[test]
fn unsupported_visible_content_is_counted_without_importing_ignored_subtrees() {
    let drawing = drawing(
        r#"<text>Hi</text><image href="x.png"/><foreignObject><line x2="99"/></foreignObject>
        <metadata><line x2="88"/></metadata><editor:shape xmlns:editor="urn:editor"><line x2="77"/></editor:shape>
        <line x2="10"/>"#,
    );
    assert_eq!(drawing.skipped.text, 1);
    assert_eq!(drawing.skipped.images, 1);
    assert_eq!(drawing.skipped.other, 1);
    let sketch = sketch_of(&drawing);
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [10.0, 0.0]);
}

#[test]
fn malformed_path_keeps_its_valid_prefix_and_names_the_element_in_a_warning() {
    let drawing = drawing(r#"<path id="broken-outline" d="M0,0 L10,0 L10,x L0,10"/>"#);
    assert_eq!(drawing.warnings.len(), 1);
    assert!(drawing.warnings[0].contains("broken-outline"));
    let sketch = sketch_of(&drawing);
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [10.0, 0.0]);
}

#[test]
fn external_doctype_is_accepted_without_resolving_it() {
    let text = format!(
        r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">{}"#,
        document(
            r#"width="10mm" height="10mm" viewBox="0 0 10 10""#,
            r#"<line x2="10"/>"#,
        )
    );
    let sketch = sketch_of(&read(&text, None).unwrap());
    assert_eq!(curves(&sketch).len(), 1);
    line_is(&sketch, lines(&sketch)[0], [0.0, 0.0], [10.0, 0.0]);
}

#[test]
fn width_and_center_use_curve_extrema_not_bezier_handles_or_arc_centers() {
    for (width, center, offset, expected_size, expected_middle) in [
        (None, false, [0.0, 0.0], [27.5, 10.0], [8.75, -5.0]),
        (
            Some(50.0),
            true,
            [0.0, 0.0],
            [50.0, 200.0 / 11.0],
            [0.0, 0.0],
        ),
        (
            Some(50.0),
            true,
            [7.0, -3.0],
            [50.0, 200.0 / 11.0],
            [7.0, -3.0],
        ),
    ] {
        let mut drawing = drawing(r#"<path d="M0,0 C30,0 30,10 0,10 M-5,0 A5,5 0 0 1 0,5"/>"#);
        let size = drawing.place(width, center, offset).unwrap();
        near(size[0], expected_size[0]);
        near(size[1], expected_size[1]);
        near(
            drawing.scale,
            if width.is_some() { 20.0 / 11.0 } else { 1.0 },
        );
        let sketch = sketch_of(&drawing);
        assert_eq!(curves(&sketch).len(), 2);
        // This cubic's only interior x extremum is t=1/2; y is monotonic.
        let mut extrema = splines(&sketch)[0].points(&sketch, 2).unwrap();
        let arc = curves(&sketch)
            .into_iter()
            .find_map(|g| match g {
                GeometryElement::Arc(arc) => Some(arc),
                _ => None,
            })
            .unwrap();
        // This quarter arc's extrema are both endpoints.
        extrema.extend([arc.start, arc.end].map(|id| sketch.point_position(id).unwrap()));
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for p in extrema {
            for (axis, value) in [p.x, p.y].into_iter().enumerate() {
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
        for axis in 0..2 {
            near(max[axis] - min[axis], expected_size[axis]);
            near((max[axis] + min[axis]) / 2.0, expected_middle[axis]);
        }
    }
}
