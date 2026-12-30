//! Topology shared by drawing imports. A closed profile needs shared
//! point ids, not just matching coordinates.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::sketch::{GeometryElement, Point, Sketch, Vec2D};

/// Use the same join tolerance as the sketch's regions.
pub(crate) const MERGE_MM: f64 = crate::curves::END_SLACK;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Added {
    pub lines: usize,
    pub arcs: usize,
    pub circles: usize,
    pub ellipses: usize,
    /// Fit points joined by lines, already counted in `lines`.
    pub fit_splines: usize,
    /// Editable B-splines, including Bézier segments.
    pub splines: usize,
    pub construction: usize,
}

impl Added {
    pub(crate) fn curves(&self) -> usize {
        self.lines + self.arcs + self.circles + self.ellipses + self.splines
    }
}

type Placed = (Uuid, [f64; 2]);

#[derive(Default)]
pub(crate) struct Points {
    cells: HashMap<(i64, i64), Vec<Placed>>,
    made: Vec<Uuid>,
}

impl Points {
    /// Only ends of stored, editable curves may tie an import to the sketch.
    pub(crate) fn seeded(sketch: &Sketch) -> Self {
        let mut points = Self::default();
        let mut seen = sketch.external_ids();
        for id in sketch
            .geometry
            .iter()
            .filter_map(Sketch::curve_ends)
            .flatten()
        {
            if !sketch.derived.contains(&id)
                && seen.insert(id)
                && let Some(v) = sketch.point_position(id)
            {
                let p = [v.x, v.y];
                points.cells.entry(Self::cell(p)).or_default().push((id, p));
            }
        }
        points
    }

    fn cell(p: [f64; 2]) -> (i64, i64) {
        let [x, y] = p.map(|v| (v / MERGE_MM).floor() as i64);
        (x, y)
    }

    pub(crate) fn at(&mut self, sketch: &mut Sketch, p: [f64; 2]) -> Uuid {
        let (x, y) = Self::cell(p);
        for i in x.saturating_sub(1)..=x.saturating_add(1) {
            for j in y.saturating_sub(1)..=y.saturating_add(1) {
                if let Some(found) = self.cells.get(&(i, j)).and_then(|points| {
                    points
                        .iter()
                        .find(|(_, q)| (q[0] - p[0]).hypot(q[1] - p[1]) <= MERGE_MM)
                }) {
                    return found.0;
                }
            }
        }
        let id = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(p[0], p[1]))));
        self.cells.entry((x, y)).or_default().push((id, p));
        self.made.push(id);
        id
    }

    /// Drop only new points left by collapsed curves, never seeded ends.
    pub(crate) fn drop_unused(mut self, sketch: &mut Sketch) {
        let used: HashSet<Uuid> = sketch
            .geometry
            .iter()
            .flat_map(Sketch::curve_point_ids)
            .collect();
        self.made.retain(|id| !used.contains(id));
        if !self.made.is_empty() {
            sketch.remove_geometry_cascade(&self.made);
        }
    }
}
