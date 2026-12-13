//! A sketch wrapped onto a curved face, laid as a flat sheet through the
//! kernel's `SurfaceSheet`: its origin where the sketch's middle lands
//! along its plane's normal, its `+x` the sketch's x direction there.
//!
//! On a surface of revolution the sheet runs along the parallels: a line
//! of the sketch square to the axis goes round it at one height, lengths
//! along the middle's parallel and along every meridian are kept, and
//! another parallel stretches by its radius over the middle's. A line the
//! sketch leans keeps its lean to the parallels. On any other surface the
//! sheet is laid by geodesic polar coordinates: lengths along every line
//! through the middle are kept, and lengths across those lines stretch as
//! the surface's curvature makes them.
//!
//! Each curve is carried as a curve in the surface's chart composed with
//! the surface, so it lies on it exactly; the kernel fits the chart curve
//! and hangs it as the edge's pcurve on every face of the surface, so a
//! face split along it reads its trace there exactly.

use ogeom::algo::{SheetMethod, SheetPlacement, SurfaceSheet, approximate_within};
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

/// How a sheet is carried away from its origin on `surface`: along its
/// parallels where it is a surface of revolution (or a trimmed or offset
/// one), else by geodesic polar coordinates, whose radius on the sheet is
/// the distance along the surface from the origin.
fn sheet_method(surface: &SurfaceGeometry) -> SheetMethod {
    match surface {
        SurfaceGeometry::Cylinder(_)
        | SurfaceGeometry::Cone(_)
        | SurfaceGeometry::Sphere(_)
        | SurfaceGeometry::Torus(_)
        | SurfaceGeometry::Revolution(_) => SheetMethod::Parallels,
        SurfaceGeometry::Trimmed(t) => sheet_method(t.basis()),
        SurfaceGeometry::Offset(o) => sheet_method(o.basis()),
        _ => SheetMethod::Geodesic,
    }
}

/// The share of the sketch's own reach a sheet reaches past it.
const SHEET_MARGIN: f64 = 0.02;

/// A sketch laid as a flat sheet onto the surface of the picked faces.
pub(super) struct Development {
    sheet: SurfaceSheet,
    /// The face the sheet is laid on.
    face: Shape,
    /// The sketch's middle, and its plane's directions its own `x` and `y`
    /// run along.
    middle: Point,
    across: Vector,
    up: Vector,
    /// Where the sketch's `x` and `y` directions land on the sheet: its
    /// `+x` and `+y`, but turned where the sheet runs along parallels and
    /// the sketch's `x` leans off them.
    turn: [[f64; 2]; 2],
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
            method: sheet_method(&placed_surface(model, &face)?),
        };
        let sheet = SurfaceSheet::new(model, &face, &placement, reach, tol())
            .map_err(|e| format!("the sketch cannot be laid onto the face: {e}"))?;
        let turn = match placement.method {
            SheetMethod::Parallels => sketch_axes_on_parallels(&sheet, at, n, (across, up), reach)?,
            _ => [[1.0, 0.0], [0.0, 1.0]],
        };
        Ok(Self {
            sheet,
            face,
            middle,
            across,
            up,
            turn,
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

    /// Each of `wires`' edges laid onto the surface, wire by wire, each
    /// laid edge with the index of the wire's edge it was laid from: an
    /// edge comes back as one edge per smooth stretch, cut too where it
    /// runs through a pole of the surface's chart.
    pub(super) fn edges(
        &self,
        model: &mut Model,
        wires: &[&BuiltWire],
    ) -> Result<Vec<Vec<(Shape, usize)>>, String> {
        let mut out = Vec::with_capacity(wires.len());
        for wire in wires {
            let stretches = wire
                .edges
                .iter()
                .map(|edge| {
                    curve_of(model, edge).map(|(curve, range)| smooth_stretches(curve, range))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut laid = Vec::new();
            for (segment, stretches) in stretches.into_iter().enumerate() {
                for (curve, range) in stretches {
                    let (planar, range) = self.on_sheet(&curve, range)?;
                    let made = self
                        .sheet
                        .chart_edges(model, &planar, range, FIT_TOLERANCE)
                        .map_err(|e| {
                            format!("laying a curve of the sketch onto the face failed: {e}")
                        })?;
                    laid.extend(made.into_iter().map(|edge| (edge, segment)));
                }
            }
            out.push(laid);
        }
        Ok(out)
    }

    /// `curve` over `range`, a curve on the sketch's plane, as a curve on
    /// the sheet, with the range of its parameter that covers it: its exact
    /// B-spline with every control point mapped, the map from the plane to
    /// the sheet being a rigid motion (about the middle, by `turn`), or
    /// fitted through its mapped points where that spline is periodic.
    fn on_sheet(
        &self,
        curve: &Curve,
        range: (f64, f64),
    ) -> Result<(PlanarCurve, (f64, f64)), String> {
        let [ex, ey] = self.turn;
        let flat = |p: Point| {
            let d = p - self.middle;
            let (a, b) = (d.dot(self.across), d.dot(self.up));
            Point2::new(a * ex[0] + b * ey[0], a * ex[1] + b * ey[1])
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
}

/// The sketch's `x` and `y`, the plane directions `across` and `up` of a
/// plane whose normal is `n`, on a sheet laid along parallels from `at`:
/// each as its parts along the sheet's `+x` and `+y`. The sketch's line
/// square to the surface's axis is the one the parallel runs along, so a
/// sketch line square to the axis goes round it at one height wherever
/// the sketch's middle lands, and a line leaning off it keeps its lean.
fn sketch_axes_on_parallels(
    sheet: &SurfaceSheet,
    at: Point,
    n: Vector,
    (across, up): (Vector, Vector),
    reach: f64,
) -> Result<[[f64; 2]; 2], String> {
    let landed = |p: Point2| -> Result<Vector, String> {
        let chart = sheet
            .chart_point(p)
            .map_err(|e| format!("the sketch cannot be laid onto the face: {e}"))?;
        let q = sheet
            .surface()
            .point_at(chart.x, chart.y, tol())
            .map_err(|e| e.to_string())?;
        Ok(q - at)
    };
    // The origin's parallel is a circle about the axis: three of its
    // points give the axis's direction, square to its plane.
    let wide = reach / 4.0;
    let (behind, ahead) = (
        landed(Point2::new(-wide, 0.0))?,
        landed(Point2::new(wide, 0.0))?,
    );
    let axis = behind.cross(ahead);
    let axis = axis * (1.0 / axis.magnitude().max(f64::MIN_POSITIVE));
    let step = reach * 1e-4;
    let up_sheet = landed(Point2::new(0.0, step))? - landed(Point2::new(0.0, -step))?;
    let on_plane = |v: Vector| -> Result<(f64, f64), String> {
        let v = v - n * v.dot(n);
        let (a, b) = (v.dot(across), v.dot(up));
        let length = a.hypot(b);
        if length <= 1e-9 {
            return Err("the surface's axis stands along the sketch's normal".into());
        }
        Ok((a / length, b / length))
    };
    // The plane's direction square to the axis, the way the parallel
    // runs, and the one square to it the way the meridian runs.
    let mut x = on_plane(n.cross(axis))?;
    if x.0 * (ahead - behind).dot(across) + x.1 * (ahead - behind).dot(up) < 0.0 {
        x = (-x.0, -x.1);
    }
    let mut y = (-x.1, x.0);
    if y.0 * up_sheet.dot(across) + y.1 * up_sheet.dot(up) < 0.0 {
        y = (-y.0, -y.1);
    }
    // A sketch point (a, b) lands at ((a, b)·x, (a, b)·y) on the sheet:
    // each column below is where one sketch axis lands.
    Ok([[x.0, y.0], [x.1, y.1]])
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
