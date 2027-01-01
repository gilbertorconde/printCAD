//! A solved freedom example, drawn without changing the edited sketch.

use super::*;
use core_document::MarkKind;
use sketch_model::solver::motions::{Motion, Preview};

/// Draw over the original sketch, using the projector for its placed plane.
/// Only geometry displaced by the solved example receives a dashed ghost.
pub(crate) fn show(
    out: &mut Overlays,
    proj: &SketchProjector,
    original: &Sketch,
    preview: &Preview,
    pal: &SketchPalette,
) {
    let scale = proj.ctx.pixels_per_point;
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let line_start = out.lines.len();
    let mark_start = out.marks.len();
    let centers = HashSet::new();
    let style = ElementStyle {
        color: pal.preview,
        thickness: 1.5 * scale,
        dash: Some((5.0 * scale, 4.0 * scale)),
    };
    for element in &preview.sketch.geometry {
        if changed(proj, original, &preview.sketch, element, scale) {
            push_element(
                out,
                proj,
                pal,
                &preview.sketch,
                element,
                style,
                &centers,
                false,
            );
        }
    }
    // Projection can fail at a plane's horizon or overflow at extreme zoom.
    out.lines
        .extract_if(line_start.., |line| {
            !finite_px(line.start)
                || !finite_px(line.end)
                || !line.dash_offset.is_finite()
                || distance_px(line.start, line.end) <= 1e-4
        })
        .for_each(drop);
    out.marks
        .extract_if(mark_start.., |mark| !finite_px(mark.pos))
        .for_each(drop);
    for line in &mut out.lines[line_start..] {
        line.alpha = 0.65;
    }
    for mark in &mut out.marks[mark_start..] {
        mark.alpha = 0.65;
        if let MarkKind::Dot { radius } = &mut mark.kind {
            *radius = 2.0 * scale;
        }
    }

    match preview.motion {
        Motion::Translate { from, to } => {
            path_arrow(out, proj, [from, to], pal.preview, scale);
        }
        Motion::Rotate { center, from, to } => {
            let a = (from - center).to_glam();
            let b = (to - center).to_glam();
            let (r0, r1) = (a.length(), b.length());
            if !r0.is_finite() || !r1.is_finite() || r0 <= 0.0 || r1 <= 0.0 {
                return;
            }
            let (a, b) = (a / r0, b / r1);
            let start = a.y.atan2(a.x);
            let sweep = a.perp_dot(b).atan2(a.dot(b));
            if !sweep.is_finite() || sweep.abs() <= 1e-9 {
                return;
            }
            let points = (0..=ARC_SEGMENTS).map(|i| {
                if i == 0 {
                    return from;
                }
                if i == ARC_SEGMENTS {
                    return to;
                }
                let t = i as f64 / ARC_SEGMENTS as f64;
                let angle = start + sweep * t;
                let radius = r0 + (r1 - r0) * t;
                center + Vec2D::new(radius * angle.cos(), radius * angle.sin())
            });
            path_arrow(out, proj, points, pal.preview, scale);
            if let Some(pos) = project(proj, center) {
                out.marks
                    .push(ScreenSpaceMark::crosshair(pos, 8.0 * scale, pal.preview));
            }
        }
        Motion::Radius { center, from, to } => {
            if !from.is_finite() || !to.is_finite() || from < 0.0 || to < 0.0 {
                return;
            }
            let radius = from.max(to);
            let Some(c) = project(proj, center) else {
                return;
            };
            // Choose the visible in-plane axis, not a world or screen axis.
            let reach = |direction: Vec2D| {
                project(proj, center + direction).map_or(0.0, |p| distance_px(c, p))
            };
            let along_x = reach(Vec2D::new(radius, 0.0)) >= reach(Vec2D::new(0.0, radius));
            let radial = |r| {
                center
                    + if along_x {
                        Vec2D::new(r, 0.0)
                    } else {
                        Vec2D::new(0.0, r)
                    }
            };
            let (from, to) = (radial(from), radial(to));
            if let Some(start) = project(proj, from)
                && distance_px(c, start) > 1e-4
            {
                let mut guide = ScreenSpaceOverlay::new(c, start, pal.preview, scale)
                    .dashed(3.0 * scale, 3.0 * scale);
                guide.alpha = 0.5;
                out.lines.push(guide);
            }
            path_arrow(out, proj, [from, to], pal.preview, scale);
        }
    }
}

fn finite_px(p: [f32; 2]) -> bool {
    p.into_iter().all(f32::is_finite)
}

fn project(proj: &SketchProjector, p: Vec2D) -> Option<[f32; 2]> {
    if !p.x.is_finite() || !p.y.is_finite() {
        return None;
    }
    proj.to_px(p).filter(|p| finite_px(*p))
}

fn distance_px(a: [f32; 2], b: [f32; 2]) -> f64 {
    (f64::from(b[0]) - f64::from(a[0])).hypot(f64::from(b[1]) - f64::from(a[1]))
}

fn changed(
    proj: &SketchProjector,
    original: &Sketch,
    solved: &Sketch,
    element: &GeometryElement,
    scale: f32,
) -> bool {
    let moved = |id| match (original.point_position(id), solved.point_position(id)) {
        (Some(a), Some(b)) => match (project(proj, a), project(proj, b)) {
            (Some(a), Some(b)) => distance_px(a, b) > f64::from(0.35 * scale),
            _ => a != b,
        },
        _ => false,
    };
    let Some(before) = original.get_geometry(element.id()) else {
        return true;
    };
    let different = |a: f64, b: f64| (a - b).abs() > 1e-8 * a.abs().max(b.abs()).max(1.0);
    match (element, before) {
        (GeometryElement::Point(p), _) => moved(p.id),
        (GeometryElement::Line(l), _) => moved(l.start) || moved(l.end),
        (GeometryElement::Arc(a), _) => moved(a.center) || moved(a.start) || moved(a.end),
        (GeometryElement::Circle(c), GeometryElement::Circle(b)) => {
            moved(c.center) || different(c.radius, b.radius)
        }
        (GeometryElement::Ellipse(e), GeometryElement::Ellipse(b)) => {
            moved(e.center)
                || e.arc.is_some_and(|a| moved(a.start) || moved(a.end))
                || different(e.major.x, b.major.x)
                || different(e.major.y, b.major.y)
                || different(e.ratio, b.ratio)
        }
        (GeometryElement::Conic(c), GeometryElement::Conic(b)) => {
            moved(c.center)
                || moved(c.start)
                || moved(c.end)
                || different(c.axis.x, b.axis.x)
                || different(c.axis.y, b.axis.y)
                || different(c.minor, b.minor)
        }
        (GeometryElement::BSpline(b), _) => {
            b.control_points.iter().any(|id| moved(*id)) || element != before
        }
        _ => element != before,
    }
}

/// Keep the motion's actual endpoints; only the head has a screen-space size.
fn path_arrow(
    out: &mut Overlays,
    proj: &SketchProjector,
    points: impl IntoIterator<Item = Vec2D>,
    color: [f32; 3],
    scale: f32,
) {
    let mut previous = None;
    let mut last_segment = None;
    let mut length = 0.0;
    for point in points {
        let next = project(proj, point);
        if let (Some(a), Some(b)) = (previous, next) {
            let segment_length = distance_px(a, b);
            if segment_length > 1e-4 {
                push_segment_px(&mut out.lines, a, b, color, 2.0 * scale, None);
                length += segment_length;
                last_segment = Some((a, b));
            }
        } else {
            last_segment = None;
            length = 0.0;
        }
        previous = next;
    }
    let Some((a, b)) = last_segment else {
        return;
    };
    let distance = distance_px(a, b);
    let head_length = (9.0 * f64::from(scale)).min(length * 0.7) as f32;
    if head_length < scale {
        return;
    }
    out.marks.push(ScreenSpaceMark {
        pos: b,
        color,
        alpha: 1.0,
        kind: MarkKind::Arrowhead {
            way: [
                ((f64::from(b[0]) - f64::from(a[0])) / distance) as f32,
                ((f64::from(b[1]) - f64::from(a[1])) / distance) as f32,
            ],
            length: head_length,
            width: head_length * 0.8,
        },
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{Circle, Line, Point};
    use core_document::Document;

    #[test]
    fn translated_ghost_excludes_fixed_geometry_and_keeps_solved_endpoints() {
        let mut sketch = Sketch::new("freedom");
        let a = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(0.0, 0.0))));
        let b = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(0.2, 0.0))));
        sketch.add_geometry(GeometryElement::Line(Line::new(a, b)));
        sketch.add_geometry(GeometryElement::Circle(Circle::new(a, 0.1)));
        let mut solved = sketch.clone();
        let GeometryElement::Point(point) = solved.get_geometry_mut(b).unwrap() else {
            unreachable!();
        };
        point.position.y = 0.2;
        let preview = Preview {
            motion: Motion::Translate {
                from: Vec2D::new(0.2, 0.0),
                to: point.position,
            },
            sketch: solved,
        };
        let mut doc = Document::new("freedom");
        let mut ctx = WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.view_proj = Some(glam::Mat4::IDENTITY.to_cols_array_2d());
        ctx.pixels_per_point = 2.0;
        let plane = SketchPlane::from_frame([0.0; 3], [0.0, 0.6, 0.8], [1.0, 0.0, 0.0]);
        let proj = SketchProjector::new(&ctx, plane);
        let mut out = Overlays::default();
        show(
            &mut out,
            &proj,
            &sketch,
            &preview,
            &SketchPalette::default(),
        );
        let ghost: Vec<_> = out
            .lines
            .iter()
            .filter(|line| line.dash.is_some())
            .collect();
        assert_eq!(ghost.len(), 1, "only the moved line has a ghost");
        let arrow = out.lines.last().unwrap();
        // Identity clip projection: x maps to 400 + 400*x; this tilted
        // plane maps sketch y to 300 + 300*0.8*y.
        assert_eq!(arrow.start, proj.to_px(Vec2D::new(0.2, 0.0)).unwrap());
        assert_eq!(arrow.end, proj.to_px(Vec2D::new(0.2, 0.2)).unwrap());
        assert!(distance_px(arrow.end, [480.0, 348.0]) < 1e-3);
        let head = out.marks.iter().find_map(|m| match m.kind {
            MarkKind::Arrowhead { length, .. } => Some(length),
            _ => None,
        });
        assert_eq!(head, Some(18.0));
    }

    #[test]
    fn clockwise_rotation_and_edge_on_radius_have_finite_directed_heads() {
        let sketch = Sketch::new("freedom");
        let mut doc = Document::new("freedom");
        let mut ctx = WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.view_proj = Some(glam::Mat4::IDENTITY.to_cols_array_2d());
        for (plane, motion, expected_tip) in [
            (
                SketchPlane::xy(),
                Motion::Rotate {
                    center: Vec2D::new(0.0, 0.0),
                    from: Vec2D::new(0.2, 0.0),
                    to: Vec2D::new(0.0, -0.2),
                },
                [400.0, 240.0],
            ),
            (
                SketchPlane::from_frame([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
                Motion::Radius {
                    center: Vec2D::new(0.0, 0.0),
                    from: 0.2,
                    to: 0.4,
                },
                [400.0, 420.0],
            ),
        ] {
            let proj = SketchProjector::new(&ctx, plane);
            let mut out = Overlays::default();
            show(
                &mut out,
                &proj,
                &sketch,
                &Preview {
                    motion,
                    sketch: sketch.clone(),
                },
                &SketchPalette::default(),
            );
            let head = out
                .marks
                .iter()
                .find(|m| matches!(m.kind, MarkKind::Arrowhead { .. }))
                .unwrap();
            assert!((head.pos[0] - expected_tip[0]).abs() < 1e-3);
            assert!((head.pos[1] - expected_tip[1]).abs() < 1e-3);
            let MarkKind::Arrowhead { way, .. } = head.kind else {
                unreachable!();
            };
            if matches!(motion, Motion::Rotate { .. }) {
                assert!(way[0] < 0.0 && way[1] < 0.0);
                assert!(
                    out.lines.iter().all(|line| {
                        line.start[0] >= line.end[0] && line.start[1] >= line.end[1]
                    }),
                    "the arc follows the clockwise quarter turn, not the long way round"
                );
            } else {
                assert!(way[0].abs() < 1e-6 && way[1] > 0.99);
            }
            assert!(
                out.lines
                    .iter()
                    .all(|line| finite_px(line.start) && finite_px(line.end))
            );
        }
        let proj = SketchProjector::new(&ctx, SketchPlane::xy());
        for to in [Vec2D::new(0.0, 0.0), Vec2D::new(f64::NAN, 0.0)] {
            let mut out = Overlays::default();
            show(
                &mut out,
                &proj,
                &sketch,
                &Preview {
                    motion: Motion::Translate {
                        from: Vec2D::new(0.0, 0.0),
                        to,
                    },
                    sketch: sketch.clone(),
                },
                &SketchPalette::default(),
            );
            assert!(out.lines.is_empty() && out.marks.is_empty());
        }
    }
}
