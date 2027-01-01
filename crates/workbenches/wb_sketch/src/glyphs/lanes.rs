//! Parallel dimensions share an outside baseline until their measured spans
//! or label boxes intersect. A longer overlapping span takes the next lane.
use super::*;
use glam::Vec2;

struct Span {
    glyph: usize,
    low: f32,
    high: f32,
    along: f32,
}

struct Group {
    normal: Vec2,
    outer: f32,
    half: f32,
    spans: Vec<Span>,
}

pub(super) fn align(glyphs: &mut [Glyph], shapes: &Shapes, proj: &SketchProjector, size: f32) {
    let sketch = shapes.sketch;
    let mut groups: HashMap<(usize, i32, i32), Group> = HashMap::new();

    let mut constraints = sketch.constraints.iter();
    for (index, g) in glyphs.iter().enumerate().filter(|(_, g)| g.dimensional) {
        // Each dimension emits a single pill in constraint order.
        let Some(c) = constraints.find(|c| c.id == g.constraint) else {
            break;
        };
        if c.label_offset.is_some() {
            continue;
        }
        let seed = match c.kind {
            ConstraintKind::Length { line, .. } => match sketch.get_geometry(line) {
                Some(GeometryElement::Line(l)) => l.start,
                _ => continue,
            },
            ConstraintKind::Distance { point1, .. } => point1,
            ConstraintKind::DistanceX { a, .. } | ConstraintKind::DistanceY { a, .. } => a,
            _ => continue,
        };
        let Some(&(a, b)) = g.lines.first() else {
            continue;
        };
        let (a, b) = (Vec2::from_array(a), Vec2::from_array(b));
        let Some(axis) = (b - a).try_normalize() else {
            continue;
        };
        let mut normal = axis.perp();
        let pos = Vec2::from_array(g.pos);
        if normal.dot(pos - Vec2::from_array(g.anchor)) < 0. {
            normal = -normal;
        }
        if !normal.is_finite() || !pos.is_finite() {
            continue;
        }
        let shape = shapes.shape_of.get(&seed).copied().unwrap_or(usize::MAX);
        let key = (
            shape,
            (normal.x * 1000.).round() as i32,
            (normal.y * 1000.).round() as i32,
        );
        let group = groups.entry(key).or_insert_with(|| Group {
            normal,
            outer: f32::NEG_INFINITY,
            half: 0.,
            spans: Vec::new(),
        });
        let across = group.normal.perp();
        let (w, h) = pill_half_extents(size, g.text().chars().count());
        let half = Vec2::new(w, h);
        group.half = group.half.max(half.dot(group.normal.abs()));
        let x = pos.dot(across);
        let width = half.dot(across.abs()) + LABEL_CLEARANCE_PX;
        let (start, end) = (a.dot(across), b.dot(across));
        group.outer = group.outer.max(pos.dot(group.normal));
        group.spans.push(Span {
            glyph: index,
            low: start.min(end).min(x - width),
            high: start.max(end).max(x + width),
            along: x,
        });
    }
    if groups.is_empty() {
        return;
    }
    let mut points = vec![Vec::new(); shapes.sums.len()];
    for g in &sketch.geometry {
        let GeometryElement::Point(p) = g else {
            continue;
        };
        if let Some(&shape) = shapes.shape_of.get(&p.id)
            && let Some(px) = proj.to_px(p.position)
        {
            points[shape].push(Vec2::from_array(px));
        }
    }
    let view = proj.viewport_size();
    for ((shape, _, _), mut group) in groups {
        let normal = group.normal;
        let gap = group.half + LABEL_CLEARANCE_PX;
        if let Some(profile) = points.get(shape) {
            for p in profile {
                group.outer = group.outer.max(p.dot(normal) + gap);
            }
        }
        group
            .spans
            .sort_by(|a, b| (a.high - a.low).total_cmp(&(b.high - b.low)));
        let mut lanes: Vec<Vec<(f32, f32)>> = Vec::new();
        for span in group.spans {
            let row = lanes
                .iter()
                .position(|ranges| {
                    ranges
                        .iter()
                        .all(|&(start, end)| end <= span.low || start >= span.high)
                })
                .unwrap_or(lanes.len());
            let g = &mut glyphs[span.glyph];
            let pos = normal * (group.outer + row as f32 * 2. * gap) + normal.perp() * span.along;
            let (w, h) = pill_half_extents(size, g.text().chars().count());
            let half = Vec2::new(w, h);
            if !pos.cmpge(half).all() || !(pos + half).cmple(view).all() {
                continue;
            }
            if row == lanes.len() {
                lanes.push(Vec::new());
            }
            lanes[row].push((span.low, span.high));
            let delta = pos - Vec2::from_array(g.pos);
            if delta.length_squared() < 0.01 {
                continue;
            }
            g.pos = pos.to_array();
            // A linear dimension's first segment is the span, the other two
            // start on the geometry and end just past the span.
            for (i, (a, b)) in g.lines.iter_mut().enumerate() {
                if i == 0 {
                    *a = (Vec2::from_array(*a) + delta).to_array();
                }
                *b = (Vec2::from_array(*b) + delta).to_array();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{Line, Point, SketchPlane};
    use core_document::{Document, WorkbenchRuntimeContext};

    #[test]
    fn adjacent_spans_align_outside_the_profile_and_the_total_gets_its_own_row() {
        let mut s = Sketch::new("step");
        let p = [
            (-0.8, -0.5),
            (0., -0.5),
            (0., -0.3),
            (0.8, -0.3),
            (0.8, 0.6),
            (-0.8, 0.6),
        ]
        .map(|(x, y)| s.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, y)))));
        for i in 0..6 {
            s.add_geometry(GeometryElement::Line(Line::new(p[i], p[(i + 1) % 6])));
        }
        for (a, b) in [(0, 1), (2, 3), (0, 3), (4, 5)] {
            s.add_constraint(ConstraintKind::DistanceX {
                a: p[a],
                b: Some(p[b]),
                value: 1.,
            });
        }
        s.constraints[3].label_offset = Some(Vec2D::new(0., -0.15));
        let mut doc = Document::new("test");
        let mut ctx =
            WorkbenchRuntimeContext::new(&mut doc, [0., 0., 3.], [0.; 3], (0, 0, 800, 600));
        ctx.view_proj = Some(glam::Mat4::IDENTITY.to_cols_array_2d());
        let proj = SketchProjector::new(&ctx, SketchPlane::xy());
        let draw = |align| {
            build(
                &s,
                &proj,
                &HashSet::new(),
                &HashSet::new(),
                &SketchPalette::default(),
                false,
                DimensionLabels::Value,
                12.,
                align,
                None,
                &mut Arrangement::default(),
            )
        };
        let raw = draw(false);
        let placed = draw(true);
        assert_eq!(placed[3].pos, raw[3].pos);
        assert_eq!(placed[0].pos[1], placed[1].pos[1]);
        assert!(placed[1].pos[1] < 150.);
        assert!(placed[2].pos[1] + 2. * pill_half_extents(12., 1).1 < placed[0].pos[1]);
        for g in &placed[..3] {
            assert_eq!(
                hit_test(&placed, g.pos, 12.).unwrap().constraint,
                g.constraint
            );
            assert!((g.lines[0].0[1] - g.pos[1]).abs() < 1e-3);
        }
    }
}
