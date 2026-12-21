//! Editable SVG outlines. The XML and path readers emit curves in sketch
//! millimetres; only after sizing the whole drawing do we join nearby ends.

mod path;
#[cfg(test)]
mod tests;
mod xml;

use std::f64::consts::{PI, TAU};

use glam::{DAffine2, DVec2};
use kurbo::Shape as _;
use uuid::Uuid;

use crate::imported::{Added, MERGE_MM, Points};
use crate::sketch::{
    Arc, BSpline, Circle, ConstraintKind, Ellipse, GeometryElement, Line, Point, Sketch, Vec2D,
};

#[derive(Default, serde::Serialize)]
pub(crate) struct Skipped {
    pub text: usize,
    pub images: usize,
    pub other: usize,
    pub uses: usize,
    pub degenerate: usize,
}

#[derive(Default)]
pub(crate) struct SvgDrawing {
    pub curves: Vec<Curve>,
    pub scale: f64,
    pub skipped: Skipped,
    pub warnings: Vec<String>,
}

pub(crate) struct Curve {
    shape: Shape,
    construction: bool,
}

enum Shape {
    Line([DVec2; 2]),
    Quadratic([DVec2; 3]),
    Cubic([DVec2; 4]),
    /// The minor axis is `major.perp() * ratio`. Ends run counter-clockwise.
    Oval {
        centre: DVec2,
        major: DVec2,
        ratio: f64,
        ends: Option<[DVec2; 2]>,
    },
}

pub(crate) fn read(text: &str, given_scale: Option<f64>) -> Result<SvgDrawing, String> {
    xml::read(text, given_scale)
}

#[derive(Clone, Copy)]
struct Pen {
    map: DAffine2,
    construction: bool,
}

impl Pen {
    fn point(self, p: DVec2) -> DVec2 {
        self.map.transform_point2(p)
    }

    fn push(self, drawing: &mut SvgDrawing, shape: Shape) {
        if shape.points().iter().all(|p| p.is_finite()) {
            drawing.curves.push(Curve {
                shape,
                construction: self.construction,
            });
        } else {
            drawing.skipped.degenerate += 1;
        }
    }

    fn line(self, drawing: &mut SvgDrawing, a: DVec2, b: DVec2) {
        self.push(drawing, Shape::Line([self.point(a), self.point(b)]));
    }

    fn ellipse(
        self,
        drawing: &mut SvgDrawing,
        centre: DVec2,
        radii: DVec2,
        rotation: f64,
        ends: Option<(DVec2, DVec2, bool)>,
    ) {
        let axis = DVec2::from_angle(rotation);
        let u = self.map.transform_vector2(axis * radii.x);
        let v = self.map.transform_vector2(axis.perp() * radii.y);
        let centre = self.point(centre);
        // Principal axes of [u v]: the larger eigenpair of M Mᵀ gives
        // the major axis; the determinant gives the other without subtracting
        // nearly equal eigenvalues on a long, narrow ellipse.
        let x = DVec2::new(u.x, v.x);
        let y = DVec2::new(u.y, v.y);
        let delta = x.length_squared() - y.length_squared();
        let cross = 2.0 * x.dot(y);
        let square = (u.length_squared() + v.length_squared() + delta.hypot(cross)) * 0.5;
        let det = u.perp_dot(v);
        let ratio = det.abs() / square;
        if !centre.is_finite() || !ratio.is_finite() || ratio <= f64::EPSILON {
            drawing.skipped.degenerate += 1;
            return;
        }
        let (major, ratio) = if ratio > 1.0 - 1e-9 {
            (DVec2::X * square.sqrt(), 1.0)
        } else {
            (
                DVec2::from_angle(0.5 * cross.atan2(delta)) * square.sqrt(),
                ratio,
            )
        };
        let ends = ends.map(|(a, b, sweep)| {
            let mut points = [self.point(a), self.point(b)];
            if sweep != (det > 0.0) {
                points.swap(0, 1);
            }
            points
        });
        self.push(
            drawing,
            Shape::Oval {
                centre,
                major,
                ratio,
                ends,
            },
        );
    }
}

impl Shape {
    fn points(&self) -> &[DVec2] {
        match self {
            Self::Line(p) => p,
            Self::Quadratic(p) => p,
            Self::Cubic(p) => p,
            Self::Oval { ends, .. } => ends.as_slice().as_flattened(),
        }
    }

    fn bounds(&self) -> (DVec2, DVec2) {
        let rect = match *self {
            Self::Line([a, b]) => return (a.min(b), a.max(b)),
            Self::Quadratic(p) => {
                let [a, b, c] = p.map(|v| (v.x, v.y));
                kurbo::QuadBez::new(a, b, c).bounding_box()
            }
            Self::Cubic(p) => {
                let [a, b, c, d] = p.map(|v| (v.x, v.y));
                kurbo::CubicBez::new(a, b, c, d).bounding_box()
            }
            Self::Oval {
                centre,
                major,
                ratio,
                ends,
            } => {
                let minor = major.perp() * ratio;
                let Some([a, b]) = ends else {
                    let radius = DVec2::new(major.x.hypot(minor.x), major.y.hypot(minor.y));
                    return (centre - radius, centre + radius);
                };
                let param = |p: DVec2| {
                    let v = p - centre;
                    (major.perp_dot(v) / ratio).atan2(major.dot(v))
                };
                let start = param(a);
                let sweep = (param(b) - start).rem_euclid(TAU);
                let (mut low, mut high) = (a.min(b), a.max(b));
                // Each coordinate has two stationary points half a turn apart.
                for i in 0..2 {
                    let peak = minor[i].atan2(major[i]);
                    let radius = major[i].hypot(minor[i]);
                    if (peak - start).rem_euclid(TAU) <= sweep {
                        high[i] = centre[i] + radius;
                    }
                    if (peak + PI - start).rem_euclid(TAU) <= sweep {
                        low[i] = centre[i] - radius;
                    }
                }
                return (low, high);
            }
        };
        (DVec2::new(rect.x0, rect.y0), DVec2::new(rect.x1, rect.y1))
    }

    fn place(&mut self, factor: f64, shift: DVec2) {
        let place = |p| p * factor + shift;
        match self {
            Self::Line(p) => *p = p.map(place),
            Self::Quadratic(p) => *p = p.map(place),
            Self::Cubic(p) => *p = p.map(place),
            Self::Oval {
                centre,
                major,
                ends,
                ..
            } => {
                *centre = place(*centre);
                *major *= factor;
                *ends = ends.map(|p| p.map(place));
            }
        }
    }
}

impl SvgDrawing {
    pub(crate) fn place(
        &mut self,
        width: Option<f64>,
        center: bool,
        offset: [f64; 2],
    ) -> Result<[f64; 2], String> {
        if self.curves.is_empty() {
            return Ok([0.0; 2]);
        }
        let (mut low, mut high) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for curve in &self.curves {
            let (a, b) = curve.shape.bounds();
            low = low.min(a);
            high = high.max(b);
        }
        let size = high - low;
        if width.is_some() && size.x == 0.0 {
            return Err("the drawing has no width to scale".into());
        }
        let factor = width.map_or(1.0, |w| w / size.x);
        let mut shift = DVec2::from_array(offset);
        if center {
            shift -= (low + high) * (0.5 * factor);
        }
        self.scale *= factor;
        if !self.scale.is_finite() || !(size * factor).is_finite() || !shift.is_finite() {
            return Err("the drawing is too large to place".into());
        }
        if factor != 1.0 || shift != DVec2::ZERO {
            for curve in &mut self.curves {
                curve.shape.place(factor, shift);
            }
        }
        Ok((size * factor).to_array())
    }
}

pub(crate) fn add_to_sketch(sketch: &mut Sketch, drawing: &SvgDrawing) -> Added {
    let mut points = Points::seeded(sketch);
    let mut added = Added::default();
    for curve in &drawing.curves {
        let id = match curve.shape {
            Shape::Oval {
                centre,
                major,
                ratio,
                ends,
            } => {
                let ends = ends.map(|pair| pair.map(|p| points.at(sketch, p.to_array())));
                if matches!(ends, Some([a, b]) if a == b) {
                    continue;
                }
                let centre = points.at(sketch, centre.to_array());
                if ratio == 1.0 {
                    let radius = major.length();
                    if let Some([a, b]) = ends {
                        added.arcs += 1;
                        sketch.add_geometry(GeometryElement::Arc(Arc::new(centre, a, b, radius)))
                    } else {
                        added.circles += 1;
                        sketch.add_geometry(GeometryElement::Circle(Circle::new(centre, radius)))
                    }
                } else {
                    added.ellipses += 1;
                    let major = Vec2D::from_glam(major);
                    let ellipse = match ends {
                        Some([a, b]) => Ellipse::new_arc(centre, major, ratio, a, b),
                        None => Ellipse::new(centre, major, ratio),
                    };
                    let ellipse = sketch.add_geometry(GeometryElement::Ellipse(ellipse));
                    if let Some(pair) = ends {
                        for point in pair {
                            sketch
                                .add_constraint(ConstraintKind::PointOnEllipse { point, ellipse });
                        }
                    }
                    ellipse
                }
            }
            _ => {
                let p = curve.shape.points();
                let (a, b) = (p[0], p[p.len() - 1]);
                let start = points.at(sketch, a.to_array());
                let end = points.at(sketch, b.to_array());
                let chord = b - a;
                let handles = &p[1..p.len() - 1];
                if handles.iter().all(|&h| {
                    let along = (h - a).dot(chord);
                    (0.0..=chord.length_squared()).contains(&along)
                        && (h - a).perp_dot(chord).abs() <= MERGE_MM * chord.length()
                        && (a != b || h.distance(a) <= MERGE_MM)
                }) {
                    if start == end {
                        continue;
                    }
                    added.lines += 1;
                    sketch.add_geometry(GeometryElement::Line(Line::new(start, end)))
                } else {
                    let mut ids: Vec<Uuid> = Vec::with_capacity(p.len());
                    ids.push(start);
                    for &h in handles {
                        ids.push(
                            sketch.add_geometry(GeometryElement::Point(Point::new(
                                Vec2D::from_glam(h),
                            ))),
                        );
                    }
                    ids.push(end);
                    added.beziers += 1;
                    sketch.add_geometry(GeometryElement::BSpline(BSpline {
                        degree: (p.len() - 1) as u32,
                        ..BSpline::new(ids, false)
                    }))
                }
            }
        };
        if curve.construction {
            sketch.set_construction(id, true);
            added.construction += 1;
        }
    }
    points.drop_unused(sketch);
    added
}
