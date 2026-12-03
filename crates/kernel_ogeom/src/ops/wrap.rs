//! A sketch wrapped onto a curved face, laid as a flat sheet through the
//! kernel's `SurfaceSheet` by geodesic polar coordinates: its origin where
//! the sketch's middle lands along its plane's normal, its `+x` the
//! sketch's x direction there. Lengths along every line through the middle
//! are kept, and lengths across those lines stretch as the surface's
//! curvature makes them; a cylinder and a cone, which unroll flat, keep
//! every length. A point on the surface is carried back to the sketch by
//! the sheet's inverse.
//!
//! Each curve is carried as a curve in the surface's chart composed with
//! the surface, so it lies on it exactly; the kernel fits the chart curve
//! and hangs it as the edge's pcurve on every face of the surface, so a
//! face split along it reads its trace there exactly.

use ogeom::algo::{
    Containment, SheetMethod, SheetPlacement, SurfaceSheet, approximate_within, classify_on_face,
};
use ogeom::geom::{
    BSpline2d, Curve, Curve3d as _, PlanarCurve, Surface as _, SurfaceGeometry, Transformable as _,
    project_on_surface,
};
use ogeom::math::{Direction, Point, Point2, Vector, Weighted};
use ogeom::mesh::{Deflection, triangulate_face};
use ogeom::topo::{EdgeRepr, Model, NodeData, Orientation, Shape};

use super::tol;
use crate::convert::{array, point};
use crate::profile::BuiltWire;

/// How far the fitted chart curves may stand off the mapped points, mm.
const FIT_TOLERANCE: f64 = 1e-4;

/// How a sheet is carried away from its origin: by geodesic polar
/// coordinates, whose radius on the sheet is the distance along the
/// surface from the origin, a development where the surface unrolls.
const SHEET_METHOD: SheetMethod = SheetMethod::Geodesic;

/// The share of the sketch's own reach a sheet reaches past it.
const SHEET_MARGIN: f64 = 0.02;

/// A sketch laid as a flat sheet onto the surface of the picked faces.
pub(super) struct Development {
    sheet: SurfaceSheet,
    /// The face the sheet is laid on.
    face: Shape,
    /// The sketch's middle, and its plane's directions the sheet's `+x` and
    /// `+y` stand for.
    middle: Point,
    across: Vector,
    up: Vector,
}

impl Development {
    /// The laying of `wires`, drawn on a plane whose normal is `along`
    /// and whose x direction is `x_axis`, onto the surface the face its
    /// middle lands on lies on.
    pub(super) fn of(
        model: &Model,
        faces: &[Shape],
        wires: &[&BuiltWire],
        along: Direction,
        x_axis: Vector,
    ) -> Result<Self, String> {
        let first = faces
            .first()
            .ok_or("pick the faces to wrap the sketch onto")?;
        if let SurfaceGeometry::Plane(_) = placed_surface(model, first)? {
            return Err(
                "wrapping needs faces on a curved surface; a flat face takes the \
                 sketch projected without wrapping"
                    .into(),
            );
        }
        let (middle, size) = middle_of(model, wires)?;
        let n = along.vector();
        let (face, at, normal) = landing(model, faces, middle, along)?;
        let across = x_axis - n * x_axis.dot(n);
        if across.magnitude() < 1e-9 {
            return Err("the sketch's x direction stands along its plane's normal".into());
        }
        let across = across * (1.0 / across.magnitude());
        let x = across - normal * across.dot(normal);
        if x.magnitude() < 1e-6 {
            return Err(
                "the sketch's x direction stands square to the face where its middle lands".into(),
            );
        }
        let x = x * (1.0 / x.magnitude());
        let y = normal.cross(x);
        let mut up = n.cross(across);
        if up.dot(y) < 0.0 {
            up = -up;
        }
        // Every point of the sketch lies within half the box's diagonal of
        // its middle.
        let reach = (size / 2.0).max(tol().confusion()) * (1.0 + SHEET_MARGIN);
        let placement = SheetPlacement {
            at,
            x_direction: Direction::new(across, tol()).map_err(|e| e.to_string())?,
            method: SHEET_METHOD,
        };
        let sheet = SurfaceSheet::new(model, &face, &placement, reach, tol())
            .map_err(|e| format!("the sketch cannot be laid onto the face: {e}"))?;
        Ok(Self {
            sheet,
            face,
            middle,
            across,
            up,
        })
    }

    /// Whether `face` lies on the surface the sheet is laid on: the same
    /// surface, or points of it on the sheet's.
    pub(super) fn holds(&self, model: &Model, face: &Shape) -> bool {
        let surface_id = |f: &Shape| match model.node(f).map(|n| n.data()) {
            Some(NodeData::Face(data)) => Some(data.surface),
            _ => None,
        };
        if face.node() == self.face.node()
            || (face.location() == self.face.location()
                && surface_id(face).is_some()
                && surface_id(face) == surface_id(&self.face))
        {
            return true;
        }
        let Ok(drawn) = triangulate_face(model, face, Deflection::default(), tol()) else {
            return false;
        };
        let step = (drawn.positions.len() / 24).max(1);
        drawn.positions.iter().step_by(step).all(|&p| {
            project_on_surface(self.sheet.surface(), p, 24, tol())
                .is_ok_and(|found| found.distance < 1e-6)
        })
    }

    /// `wires`' edges laid onto the surface, each with points along it: an
    /// edge comes back as one edge per smooth stretch, cut too where it runs
    /// through a pole of the surface's chart.
    pub(super) fn edges(
        &self,
        model: &mut Model,
        wires: &[&BuiltWire],
    ) -> Result<Vec<(Shape, Vec<Point>)>, String> {
        let stretches = wires
            .iter()
            .flat_map(|w| w.edges.iter())
            .map(|edge| curve_of(model, edge).map(|(curve, range)| smooth_stretches(curve, range)))
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for (curve, range) in stretches.into_iter().flatten() {
            let (planar, range) = self.on_sheet(&curve, range)?;
            let made = self
                .sheet
                .chart_edges(model, &planar, range, FIT_TOLERANCE)
                .map_err(|e| format!("laying a curve of the sketch onto the face failed: {e}"))?;
            for edge in made {
                let samples = samples_of(model, &edge)?;
                out.push((edge, samples));
            }
        }
        Ok(out)
    }

    /// `curve` over `range`, a curve on the sketch's plane, as a curve on
    /// the sheet, with the range of its parameter that covers it: its exact
    /// B-spline with every control point mapped, the map from the plane to
    /// the sheet being a rigid motion, or fitted through its mapped points
    /// where that spline is periodic.
    fn on_sheet(
        &self,
        curve: &Curve,
        range: (f64, f64),
    ) -> Result<(PlanarCurve, (f64, f64)), String> {
        let flat = |p: Point| {
            let d = p - self.middle;
            Point2::new(d.dot(self.across), d.dot(self.up))
        };
        if let Ok(spline) = curve.to_bspline_over(range, tol())
            && !spline.is_periodic()
        {
            let control = spline
                .control_points()
                .iter()
                .map(|w| Weighted::new(flat(w.point()), w.weight, tol()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            if let Ok(mapped) = BSpline2d::rational(spline.knots().clone(), control) {
                let domain = spline.knots().domain();
                return Ok((PlanarCurve::BSpline(mapped), domain));
            }
        }
        let count = 512;
        let mut points = Vec::with_capacity(count + 1);
        for k in 0..=count {
            let t = (range.1 - range.0).mul_add(k as f64 / count as f64, range.0);
            let p = flat(curve.point_at(t, tol()).map_err(|e| e.to_string())?);
            points.push(Point::new(p.x, p.y, 0.0));
        }
        let fitted = approximate_within(&points, FIT_TOLERANCE / 4.0, tol())
            .map_err(|e| format!("fitting a curve of the sketch failed: {e}"))?;
        let control = fitted
            .curve
            .control_points()
            .iter()
            .map(|w| {
                let p = w.point();
                Weighted::new(Point2::new(p.x, p.y), w.weight, tol())
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let domain = fitted.curve.knots().domain();
        let chart = BSpline2d::rational(fitted.curve.knots().clone(), control)
            .map_err(|e| format!("fitting a curve of the sketch failed: {e}"))?;
        Ok((PlanarCurve::BSpline(chart), domain))
    }

    /// Whether any of `points` lies on `face`.
    pub(super) fn lands(model: &Model, face: &Shape, points: &[Point]) -> bool {
        points.iter().any(|&p| {
            classify_on_face(model, face, p, Deflection::default(), tol())
                .is_ok_and(|c| c != Containment::Out)
        })
    }

    /// Whether one of `regions`, faces on the sketch's plane, holds
    /// `piece`, a face of the surface: whether the middle of its largest
    /// drawn triangle, carried back onto the sketch's plane, lies in one.
    /// A piece past the sheet's reach lies in none.
    pub(super) fn covers(
        &self,
        model: &Model,
        piece: &Shape,
        regions: &[Shape],
    ) -> Result<bool, String> {
        let Ok(drawn) = triangulate_face(model, piece, Deflection::default(), tol()) else {
            return Ok(false);
        };
        let largest = drawn
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| drawn.positions[i as usize]);
                let middle = Point::new(
                    (a.x + b.x + c.x) / 3.0,
                    (a.y + b.y + c.y) / 3.0,
                    (a.z + b.z + c.z) / 3.0,
                );
                (middle, (b - a).cross(c - a).magnitude())
            })
            .max_by(|x, y| x.1.total_cmp(&y.1));
        let Some((inside, _)) = largest else {
            return Ok(false);
        };
        let Some(on_plane) = self.unwrap(inside)? else {
            return Ok(false);
        };
        Ok(regions.iter().any(|region| {
            classify_on_face(model, region, on_plane, Deflection::default(), tol())
                .is_ok_and(|c| c == Containment::In)
        }))
    }

    /// `p`, a point near the surface, carried back onto the sketch's plane:
    /// the sheet point landing where `p` meets the surface. `None` where `p`
    /// lies past the sheet's reach.
    fn unwrap(&self, p: Point) -> Result<Option<Point>, String> {
        let found = self.sheet.sheet_point(p).map_err(|e| {
            format!("a point of the face cannot be carried back onto the sketch's plane: {e}")
        })?;
        Ok(found.map(|q| self.middle + self.across * q.x + self.up * q.y))
    }
}

/// Which of `faces` the line through `middle` along `along` meets nearest
/// `middle`, the point it meets the face's surface at, and the face's
/// outward normal there.
fn landing(
    model: &Model,
    faces: &[Shape],
    middle: Point,
    along: Direction,
) -> Result<(Shape, Point, Vector), String> {
    let mut best: Option<(f64, &Shape)> = None;
    for face in faces {
        let Ok(drawn) = triangulate_face(model, face, Deflection::default(), tol()) else {
            continue;
        };
        for t in &drawn.triangles {
            let [a, b, c] = t.map(|i| drawn.positions[i as usize]);
            if let Some(hit) = super::sweep::ray_triangle(middle, along, a, b, c)
                && best.is_none_or(|(d, _)| hit.abs() < d.abs())
            {
                best = Some((hit, face));
            }
        }
    }
    let Some((hit, face)) = best else {
        return Err(
            "the middle of the sketch does not land on the picked faces along its plane's normal"
                .into(),
        );
    };
    let surface = placed_surface(model, face)?;
    let n = along.vector();
    // From the drawn hit, onto the surface: the line met with the tangent
    // plane at the surface's nearest point, until it settles.
    let mut q = middle + n * hit;
    let mut normal = n;
    for _ in 0..32 {
        let found = project_on_surface(&surface, q, 24, tol()).map_err(|e| e.to_string())?;
        let (u, v) = found.parameters;
        let (su, sv) = surface.d1_at(u, v, tol()).map_err(|e| e.to_string())?;
        let cross = su.cross(sv);
        if cross.magnitude() <= 0.0 {
            return Err("the middle of the sketch lands on a pole of the face's surface".into());
        }
        normal = cross * (1.0 / cross.magnitude());
        let facing = n.dot(normal);
        if facing.abs() < 1e-6 {
            return Err(
                "the sketch's plane stands square to the face where its middle lands".into(),
            );
        }
        let next = middle + n * ((found.point - middle).dot(normal) / facing);
        let moved = next.distance(q);
        q = next;
        if moved <= tol().confusion() {
            break;
        }
    }
    let found = project_on_surface(&surface, q, 24, tol()).map_err(|e| e.to_string())?;
    if face.orientation() == Orientation::Reversed {
        normal = -normal;
    }
    Ok((face.clone(), found.point, normal))
}

/// Points along `edge`, one every quarter millimetre or so, so a narrow
/// face it crosses is found.
fn samples_of(model: &Model, edge: &Shape) -> Result<Vec<Point>, String> {
    let (curve, range) = curve_of(model, edge)?;
    let at = |share: f64| {
        curve
            .point_at((range.1 - range.0).mul_add(share, range.0), tol())
            .map_err(|e| format!("a wrapped curve does not evaluate: {e}"))
    };
    let coarse = (0..=16)
        .map(|k| at(f64::from(k) / 16.0))
        .collect::<Result<Vec<_>, _>>()?;
    let length: f64 = coarse.windows(2).map(|w| w[0].distance(w[1])).sum();
    let count = ((length / 0.25).ceil() as usize).clamp(16, 2000);
    (0..=count).map(|k| at(k as f64 / count as f64)).collect()
}

/// The surface `face` lies on, placed as the face is.
fn placed_surface(model: &Model, face: &Shape) -> Result<SurfaceGeometry, String> {
    let Some(NodeData::Face(data)) = model.node(face).map(|n| n.data()) else {
        return Err("a picked face holds no face data".into());
    };
    let placement = face.transform(model.datums()).map_err(|e| e.to_string())?;
    model
        .geometry()
        .surface(data.surface)
        .ok_or("a picked face's surface is missing")?
        .transformed(&placement, tol())
        .map_err(|e| e.to_string())
}

/// The middle of the box around `wires`' curves, and its diagonal.
fn middle_of(model: &Model, wires: &[&BuiltWire]) -> Result<(Point, f64), String> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for wire in wires {
        for edge in &wire.edges {
            let line = ogeom::mesh::polyline_of_edge(model, edge, Deflection::default(), tol())
                .map_err(|e| e.to_string())?;
            for p in line {
                for (k, c) in array(p).into_iter().enumerate() {
                    low[k] = low[k].min(c);
                    high[k] = high[k].max(c);
                }
            }
        }
    }
    if !low[0].is_finite() {
        return Err("the sketch has no curves to wrap".into());
    }
    let middle = Point::new(
        (low[0] + high[0]) / 2.0,
        (low[1] + high[1]) / 2.0,
        (low[2] + high[2]) / 2.0,
    );
    Ok((middle, point(low).distance(point(high))))
}

/// `curve` over `range` cut where its B-spline's derivative jumps: at a
/// corner, or where the pace along it changes at once. A carried curve's
/// offset, which a raised region's walls are built from, is fitted at the
/// curve's own parameter, and no smooth fit follows such a jump.
fn smooth_stretches(curve: Curve, range: (f64, f64)) -> Vec<(Curve, (f64, f64))> {
    let Ok(spline) = curve.to_bspline_over(range, tol()) else {
        return vec![(curve, range)];
    };
    let (lo, hi) = spline.knots().domain();
    let degree = spline.degree();
    let step = (hi - lo) * 1e-7;
    let jumps = |at: f64| match (
        spline.d1_at(at - step, tol()),
        spline.d1_at(at + step, tol()),
    ) {
        (Ok(a), Ok(b)) => (a - b).magnitude() > 1e-4 * a.magnitude().max(b.magnitude()),
        _ => false,
    };
    let mut cuts = vec![lo];
    cuts.extend(
        spline
            .knots()
            .distinct()
            .into_iter()
            .filter(|&(at, count)| at > lo + step && at < hi - step && count >= degree)
            .map(|(at, _)| at)
            .filter(|&at| jumps(at)),
    );
    cuts.push(hi);
    if cuts.len() == 2 {
        return vec![(curve, range)];
    }
    let spline = Curve::BSpline(spline);
    cuts.windows(2)
        .map(|w| (spline.clone(), (w[0], w[1])))
        .collect()
}

/// `edge`'s curve, placed, and the range of it the edge covers.
fn curve_of(model: &Model, edge: &Shape) -> Result<(Curve, (f64, f64)), String> {
    let Some(NodeData::Edge(data)) = model.node(edge).map(|n| n.data()) else {
        return Err("a sketch edge holds no edge data".into());
    };
    let Some(EdgeRepr::Curve3d { curve, range, .. }) = data.curve3d() else {
        return Err("a sketch edge has no curve".into());
    };
    let range = *range;
    let placement = edge.transform(model.datums()).map_err(|e| e.to_string())?;
    let curve = model
        .geometry()
        .curve(*curve)
        .ok_or("a sketch edge's curve is missing")?
        .transformed(&placement, tol())
        .map_err(|e| e.to_string())?;
    Ok((curve, range))
}
