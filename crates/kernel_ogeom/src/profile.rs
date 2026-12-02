//! `kernel_api::Profile` → ogeom wires and faces.
//!
//! Segments become edges on exact curves; the kernel nests the closed wires
//! (even depth = outer boundary, odd = hole of the innermost wire around
//! it) and makes each outer wire with its holes one planar face, so a
//! multi-region sketch yields several faces. Wires that cross are refused.

use kernel_api::{Profile, ProfilePlane, ProfileSegment, ProfileWire, ThreePointArc};
use ogeom::algo::{
    faces_from_planar_wires, make_edge, make_edge_between, make_wire, surface_properties,
};
use ogeom::core::OgeomResult;
use ogeom::geom::{BSplineCurve, CircleCurve, Curve, Curve3d, EllipseCurve, LineCurve};
use ogeom::math::{Circle, Direction, Ellipse, Frame, KnotVector, Point, Vector, Weighted};
use ogeom::mesh::Deflection;
use ogeom::topo::{Model, Shape, VertexData};

use crate::convert::vector;
use crate::tess;

const TAU: f64 = std::f64::consts::TAU;

/// A profile lifted into the model: one face per outer wire, with the wires
/// kept around for taper lofts and spine reuse.
pub struct BuiltProfile {
    /// One planar face per region (outer wire + its holes).
    pub faces: Vec<Shape>,
    /// The wire groups behind those faces, same order.
    pub groups: Vec<WireGroup>,
}

pub struct WireGroup {
    pub outer: BuiltWire,
    pub holes: Vec<BuiltWire>,
    /// Indices into the source profile's wire list (outer first).
    pub wire_indices: Vec<usize>,
}

/// A wire plus the edges it was assembled from (face construction attaches
/// pcurves per edge, so the edges stay useful after the wire exists).
#[derive(Clone)]
pub struct BuiltWire {
    pub wire: Shape,
    pub edges: Vec<Shape>,
}

pub fn world_point(plane: &ProfilePlane, u: f64, v: f64) -> Point {
    Point::new(
        plane.origin[0] + u * plane.x_axis[0] + v * plane.y_axis[0],
        plane.origin[1] + u * plane.x_axis[1] + v * plane.y_axis[1],
        plane.origin[2] + u * plane.x_axis[2] + v * plane.y_axis[2],
    )
}

pub fn world_vector(plane: &ProfilePlane, u: f64, v: f64) -> Vector {
    Vector::new(
        u * plane.x_axis[0] + v * plane.y_axis[0],
        u * plane.x_axis[1] + v * plane.y_axis[1],
        u * plane.x_axis[2] + v * plane.y_axis[2],
    )
}

pub fn plane_normal(plane: &ProfilePlane) -> OgeomResult<Direction> {
    Direction::new(vector(plane.normal), tess::tolerances())
}

pub(crate) use crate::convert::plane_of;

fn seg_err(what: &str) -> String {
    format!("profile segment: {what}")
}

/// The curve and parameter range for one segment, directed start → end.
fn segment_curve(
    plane: &ProfilePlane,
    normal: Direction,
    x_axis: Direction,
    seg: &ProfileSegment,
) -> Result<(Curve, (f64, f64)), String> {
    let tol = tess::tolerances();
    match seg {
        ProfileSegment::Line { start, end } => {
            let p1 = world_point(plane, start[0], start[1]);
            let p2 = world_point(plane, end[0], end[1]);
            let curve =
                LineCurve::segment(p1, p2, tol).map_err(|e| seg_err(&format!("line: {e}")))?;
            let range = curve.domain();
            Ok((Curve::Line(curve), range))
        }
        ProfileSegment::Arc { start, mid, end } => {
            let p1 = world_point(plane, start[0], start[1]);
            let pm = world_point(plane, mid[0], mid[1]);
            let p2 = world_point(plane, end[0], end[1]);
            // The kernel's circle takes some triples whose arc then misses
            // its ends; every reader of a profile refuses those by one rule.
            if ThreePointArc::through(*start, *mid, *end).is_none() {
                return Err(seg_err(&format!(
                    "arc: its three points are collinear, or its radius passes {} mm",
                    kernel_api::arc::MAX_RADIUS
                )));
            }
            let circle =
                Circle::through(p1, pm, p2, tol).map_err(|e| seg_err(&format!("arc: {e}")))?;
            let center = circle.frame().origin();
            let radius = circle.radius();
            // Re-frame the circle so the arc runs counter-clockwise from the
            // start point: z = ±plane normal picked by which way the arc
            // actually turns (mid must come before end going ccw).
            let x_dir = Direction::new(p1 - center, tol)
                .map_err(|e| seg_err(&format!("arc frame: {e}")))?;
            let angle_about = |z: Direction, p: Point| -> f64 {
                let y = Direction::new(z.cross_vector(x_dir), tol).expect("perpendicular axes");
                let d = p - center;
                let a = d.dot(y.vector()).atan2(d.dot(x_dir.vector()));
                if a <= 0.0 { a + TAU } else { a }
            };
            let n = plane_normal(plane).map_err(|e| seg_err(&format!("arc normal: {e}")))?;
            let (frame_z, sweep) = {
                let am = angle_about(n, pm);
                let ae = angle_about(n, p2);
                if am < ae {
                    (n, ae)
                } else {
                    let flipped = n.reversed();
                    (flipped, angle_about(flipped, p2))
                }
            };
            let frame = Frame::new(center, frame_z, x_dir, tol)
                .map_err(|e| seg_err(&format!("arc frame: {e}")))?;
            let circle = Circle::new(frame, radius, tol)
                .map_err(|e| seg_err(&format!("arc circle: {e}")))?;
            Ok((Curve::Circle(CircleCurve::new(circle)), (0.0, sweep)))
        }
        ProfileSegment::Circle { center, radius } => {
            if *radius <= 0.0 {
                return Err(seg_err("circle radius must be positive"));
            }
            let c = world_point(plane, center[0], center[1]);
            let frame = Frame::new(c, normal, x_axis, tol)
                .map_err(|e| seg_err(&format!("circle frame: {e}")))?;
            let circle =
                Circle::new(frame, *radius, tol).map_err(|e| seg_err(&format!("circle: {e}")))?;
            Ok((Curve::Circle(CircleCurve::new(circle)), (0.0, TAU)))
        }
        ProfileSegment::Ellipse {
            center,
            major,
            ratio,
        }
        | ProfileSegment::EllipseArc {
            center,
            major,
            ratio,
            ..
        } => {
            let major_len = major[0].hypot(major[1]);
            if major_len <= 0.0 || *ratio <= 0.0 || *ratio > 1.0 {
                return Err(seg_err(
                    "ellipse needs a positive major axis and ratio in (0, 1]",
                ));
            }
            let c = world_point(plane, center[0], center[1]);
            let major_dir = Direction::new(world_vector(plane, major[0], major[1]), tol)
                .map_err(|e| seg_err(&format!("ellipse major axis: {e}")))?;
            let frame = Frame::new(c, normal, major_dir, tol)
                .map_err(|e| seg_err(&format!("ellipse frame: {e}")))?;
            let ellipse = Ellipse::new(frame, major_len, major_len * ratio, tol)
                .map_err(|e| seg_err(&format!("ellipse: {e}")))?;
            let range = match seg {
                ProfileSegment::EllipseArc {
                    start_param,
                    end_param,
                    ..
                } => {
                    let start = *start_param;
                    let mut end = *end_param;
                    while end <= start {
                        end += TAU;
                    }
                    (start, end)
                }
                _ => (0.0, TAU),
            };
            Ok((Curve::Ellipse(EllipseCurve::new(ellipse)), range))
        }
        ProfileSegment::BSpline {
            control_points,
            periodic,
        } => {
            let n = control_points.len();
            if n < 2 || (*periodic && n < 3) {
                return Err(seg_err(
                    "B-spline needs at least 2 control points (3 when periodic)",
                ));
            }
            let poles: Vec<Point> = control_points
                .iter()
                .map(|p| world_point(plane, p[0], p[1]))
                .collect();
            let (curve, range) = if *periodic {
                // A cubic ring (lower through fewer points), over the whole
                // of its domain.
                let degree = 3usize.min(n - 1).max(1);
                let curve = BSplineCurve::periodic(&poles, degree, tol)
                    .map_err(|e| seg_err(&format!("periodic B-spline: {e}")))?;
                let range = curve.knots().domain();
                (curve, range)
            } else {
                let degree = 3usize.min(n - 1);
                let kv = KnotVector::clamped_uniform(degree, n)
                    .map_err(|e| seg_err(&format!("B-spline knots: {e}")))?;
                let range = kv.domain();
                let curve = BSplineCurve::new(kv, poles, tol)
                    .map_err(|e| seg_err(&format!("B-spline: {e}")))?;
                (curve, range)
            };
            Ok((Curve::BSpline(curve), range))
        }
        ProfileSegment::Nurbs {
            degree,
            knots,
            control_points,
            weights,
            periodic,
        } => {
            let n = control_points.len();
            let degree = *degree as usize;
            if degree == 0 || n <= degree {
                return Err(seg_err(
                    "a spline needs more control points than its degree",
                ));
            }
            if !weights.is_empty() && (weights.len() != n || *periodic) {
                return Err(seg_err(
                    "a rational spline needs one weight per control point, and is not periodic",
                ));
            }
            let poles: Vec<Point> = control_points
                .iter()
                .map(|p| world_point(plane, p[0], p[1]))
                .collect();
            if *periodic {
                // A uniform ring of the stated degree; its knots are the
                // ring's own.
                let curve = BSplineCurve::periodic(&poles, degree, tol)
                    .map_err(|e| seg_err(&format!("periodic spline: {e}")))?;
                let range = curve.knots().domain();
                return Ok((Curve::BSpline(curve), range));
            }
            let kv = KnotVector::new(knots.clone(), degree)
                .map_err(|e| seg_err(&format!("spline knots: {e}")))?;
            let range = kv.domain();
            let curve = if weights.is_empty() {
                BSplineCurve::new(kv, poles, tol)
            } else {
                let weighted = poles
                    .into_iter()
                    .zip(weights)
                    .map(|(p, w)| Weighted::new(p, *w, tol))
                    .collect::<OgeomResult<Vec<_>>>()
                    .map_err(|e| seg_err(&format!("spline weights: {e}")))?;
                BSplineCurve::rational(kv, weighted)
            }
            .map_err(|e| seg_err(&format!("spline: {e}")))?;
            Ok((Curve::BSpline(curve), range))
        }
    }
}

/// A segment's 2D endpoints (start, end), None when the segment closes on
/// itself (full circle/ellipse, periodic spline).
fn segment_endpoints(seg: &ProfileSegment) -> Option<([f64; 2], [f64; 2])> {
    match seg {
        ProfileSegment::Line { start, end } | ProfileSegment::Arc { start, end, .. } => {
            Some((*start, *end))
        }
        ProfileSegment::Circle { .. } | ProfileSegment::Ellipse { .. } => None,
        ProfileSegment::EllipseArc {
            center,
            major,
            ratio,
            start_param,
            end_param,
        } => {
            let at = |t: f64| {
                let (c, s) = (t.cos(), t.sin());
                let minor = [-major[1] * ratio, major[0] * ratio];
                [
                    center[0] + major[0] * c + minor[0] * s,
                    center[1] + major[1] * c + minor[1] * s,
                ]
            };
            Some((at(*start_param), at(*end_param)))
        }
        ProfileSegment::BSpline {
            control_points,
            periodic,
        }
        | ProfileSegment::Nurbs {
            control_points,
            periodic,
            ..
        } => {
            if *periodic {
                None
            } else {
                Some((*control_points.first()?, *control_points.last()?))
            }
        }
    }
}

/// One wire from a profile wire description. `require_closed` is relaxed for
/// spine paths.
///
/// Consecutive segments share endpoint *vertices*: ogeom wires connect by
/// shared topology, not coincident positions, the same invariant printCAD's
/// sketch endpoint snapping maintains.
pub fn build_wire(
    model: &mut Model,
    plane: &ProfilePlane,
    wire: &ProfileWire,
    require_closed: bool,
) -> Result<Shape, String> {
    build_wire_edges(model, plane, wire, require_closed).map(|b| b.wire)
}

/// As [`build_wire`], also returning the edge list.
pub fn build_wire_edges(
    model: &mut Model,
    plane: &ProfilePlane,
    wire: &ProfileWire,
    require_closed: bool,
) -> Result<BuiltWire, String> {
    let tol = tess::tolerances();
    if wire.segments.is_empty() {
        return Err("profile wire has no segments".into());
    }
    let normal = plane_normal(plane).map_err(|e| format!("profile plane: {e}"))?;
    let x_axis = Direction::new(vector(plane.x_axis), tol)
        .map_err(|e| format!("profile plane x-axis: {e}"))?;

    // A single self-closing segment (circle, ellipse, periodic spline) makes
    // its own wire; make_edge names one vertex twice for a closed curve.
    if wire.segments.len() == 1 && segment_endpoints(&wire.segments[0]).is_none() {
        let (curve, range) = segment_curve(plane, normal, x_axis, &wire.segments[0])?;
        let edge = make_edge(model, curve, range, tol)
            .map(|b| b.shape)
            .map_err(|e| seg_err(&format!("closed segment edge: {e}")))?;
        return make_wire(model, std::slice::from_ref(&edge), tol)
            .map(|b| BuiltWire {
                wire: b.shape,
                edges: vec![edge],
            })
            .map_err(|e| format!("profile wire construction failed: {e}"));
    }

    let endpoints: Vec<([f64; 2], [f64; 2])> = wire
        .segments
        .iter()
        .map(|seg| {
            segment_endpoints(seg).ok_or_else(|| {
                "a self-closing segment must be the only one in its wire".to_string()
            })
        })
        .collect::<Result<_, _>>()?;

    // Consecutive segments meet where one ends and the next starts: a
    // segment whose ends follow from its parameters (an elliptical arc)
    // lands near the point its neighbour names exactly, and a profile
    // read off a solid's edges meets within the solid's tolerance, so ends
    // within the contract's join are one vertex, widened to hold both.
    use kernel_api::JOIN_MM;
    let miss = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let close = |a: [f64; 2], b: [f64; 2]| miss(a, b) < JOIN_MM;
    let vertex_at = |model: &mut Model, uv: [f64; 2], miss: f64| {
        let point = world_point(plane, uv[0], uv[1]);
        let data = if miss > tol.confusion() {
            VertexData::with_tolerance(point, miss * 1.01)
                .unwrap_or_else(|_| VertexData::new(point))
        } else {
            VertexData::new(point)
        };
        model.add_vertex(data)
    };
    let n = wire.segments.len();
    let first_start = endpoints[0].0;
    let loops_back = close(endpoints[n - 1].1, first_start);
    if require_closed && !loops_back {
        return Err("profile wire is not closed".into());
    }

    let closing_miss = if loops_back {
        miss(endpoints[n - 1].1, first_start)
    } else {
        0.0
    };
    let first_vertex = vertex_at(model, first_start, closing_miss);
    let mut edges = Vec::with_capacity(n);
    let mut start_vertex = first_vertex.clone();
    for (i, seg) in wire.segments.iter().enumerate() {
        if i > 0 && !close(endpoints[i].0, endpoints[i - 1].1) {
            return Err("profile segments do not form a connected wire".into());
        }
        let end_uv = endpoints[i].1;
        let end_vertex = if i == n - 1 && loops_back {
            first_vertex.clone()
        } else {
            let next_miss = endpoints
                .get(i + 1)
                .map_or(0.0, |next| miss(end_uv, next.0));
            vertex_at(model, end_uv, next_miss)
        };
        let (curve, range) = segment_curve(plane, normal, x_axis, seg)?;
        let edge = make_edge_between(model, curve, range, &start_vertex, &end_vertex, tol)
            .map(|b| b.shape)
            .map_err(|e| seg_err(&format!("edge {i}: {e}")))?;
        edges.push(edge);
        start_vertex = end_vertex;
    }

    make_wire(model, &edges, tol)
        .map(|b| BuiltWire {
            wire: b.shape,
            edges,
        })
        .map_err(|e| format!("profile segments do not form a connected wire: {e}"))
}

/// The edges of several sketches' wires, built on one set of vertices:
/// curve ends from any of them within the contract's join
/// ([`kernel_api::JOIN_MM`]) are one vertex, widened to hold every end
/// it stands for, so curves drawn in separate sketches that meet end to
/// end chain into one wire as one sketch's do. An end lying on one of
/// `meet`'s vertices (other curves' ends, within that vertex's own
/// tolerance) takes that vertex. A self-closing segment keeps a vertex of
/// its own. One list of edges per wire, in its order.
pub fn build_joined_edges(
    model: &mut Model,
    wires: &[(&ProfilePlane, &ProfileWire)],
    meet: &[Shape],
) -> Result<Vec<Vec<Shape>>, String> {
    use kernel_api::JOIN_MM;
    let tol = tess::tolerances();
    // Every segment's curve and its ends in model space.
    let mut segments = Vec::with_capacity(wires.len());
    for (plane, wire) in wires {
        if wire.segments.is_empty() {
            return Err("profile wire has no segments".into());
        }
        let curves = wire_curves(plane, wire)?;
        let ends: Vec<Option<[Point; 2]>> = wire
            .segments
            .iter()
            .map(|seg| {
                segment_endpoints(seg).map(|(a, b)| {
                    [
                        world_point(plane, a[0], a[1]),
                        world_point(plane, b[0], b[1]),
                    ]
                })
            })
            .collect();
        segments.push((curves, ends));
    }
    // The vertices to meet, each with how far from it an end may lie.
    let mut kept = Vec::with_capacity(meet.len());
    for vertex in meet {
        let Some(data) = model.node(vertex).and_then(|n| n.data().as_vertex()) else {
            continue;
        };
        let reach = data.tolerance.get().max(tol.confusion());
        let at = vertex
            .transform(model.datums())
            .map_err(|e| format!("placing a curve's end failed: {e}"))?
            .apply(data.point);
        kept.push((at, reach, vertex.clone()));
    }
    // Ends grouped greedily around the first end of each group, each group
    // remembering how far its furthest member lies from that first end; an
    // end on a vertex to meet is that vertex's.
    enum Group {
        Kept(usize),
        Own(usize),
    }
    let mut groups: Vec<(Point, f64)> = Vec::new();
    let mut group_of = |at: Point| -> Group {
        if let Some(k) = kept
            .iter()
            .position(|(point, reach, _)| point.distance(at) <= *reach)
        {
            return Group::Kept(k);
        }
        if let Some(i) = groups
            .iter()
            .position(|(first, _)| first.distance(at) < JOIN_MM)
        {
            let miss = groups[i].0.distance(at);
            groups[i].1 = groups[i].1.max(miss);
            Group::Own(i)
        } else {
            groups.push((at, 0.0));
            Group::Own(groups.len() - 1)
        }
    };
    let ids: Vec<Vec<Option<[Group; 2]>>> = segments
        .iter()
        .map(|(_, ends)| {
            ends.iter()
                .map(|e| e.map(|[a, b]| [group_of(a), group_of(b)]))
                .collect()
        })
        .collect();
    let vertices: Vec<Shape> = groups
        .iter()
        .map(|&(point, miss)| {
            let data = if miss > tol.confusion() {
                VertexData::with_tolerance(point, miss * 1.01)
                    .unwrap_or_else(|_| VertexData::new(point))
            } else {
                VertexData::new(point)
            };
            model.add_vertex(data)
        })
        .collect();
    let mut out = Vec::with_capacity(segments.len());
    for ((curves, _), ids) in segments.into_iter().zip(ids) {
        let mut edges = Vec::with_capacity(curves.len());
        for (i, ((curve, range), ends)) in curves.into_iter().zip(ids).enumerate() {
            let vertex = |group: Group| match group {
                Group::Kept(k) => kept[k].2.clone(),
                Group::Own(i) => vertices[i].clone(),
            };
            let built = match ends {
                Some([a, b]) => {
                    let (a, b) = (vertex(a), vertex(b));
                    make_edge_between(model, curve, range, &a, &b, tol)
                }
                None => make_edge(model, curve, range, tol),
            };
            edges.push(
                built
                    .map(|b| b.shape)
                    .map_err(|e| seg_err(&format!("edge {i}: {e}")))?,
            );
        }
        out.push(edges);
    }
    Ok(out)
}

/// A curve and the parameter range of it a segment covers.
pub(crate) type SegmentCurve = (Curve, (f64, f64));

/// The curve and parameter range of each of `wire`'s segments on
/// `plane`, in order, each directed the way the wire runs.
pub(crate) fn wire_curves(
    plane: &ProfilePlane,
    wire: &ProfileWire,
) -> Result<Vec<SegmentCurve>, String> {
    let tol = tess::tolerances();
    let normal = plane_normal(plane).map_err(|e| format!("profile plane: {e}"))?;
    let x_axis = Direction::new(vector(plane.x_axis), tol)
        .map_err(|e| format!("profile plane x-axis: {e}"))?;
    wire.segments
        .iter()
        .map(|seg| segment_curve(plane, normal, x_axis, seg))
        .collect()
}

/// Lift a whole profile: wires, then faces by the kernel's nesting of
/// closed planar wires (even depth an outer boundary, odd a hole of the
/// innermost wire around it), each face's outer ring counter-clockwise
/// about the plane normal and its holes the other way, whichever way the
/// sketch was drawn.
pub fn build_profile(model: &mut Model, profile: &Profile) -> Result<BuiltProfile, String> {
    let tol = tess::tolerances();
    if profile.wires.is_empty() {
        return Err("profile has no wires".into());
    }
    let plane = plane_of(&profile.plane).map_err(|e| format!("profile plane: {e}"))?;

    let mut wires = Vec::with_capacity(profile.wires.len());
    for w in &profile.wires {
        wires.push(build_wire_edges(model, &profile.plane, w, true)?);
    }
    let shapes: Vec<Shape> = wires.iter().map(|w| w.wire.clone()).collect();
    let arranged = faces_from_planar_wires(model, plane, &shapes, tol)
        .map_err(|e| format!("profile faces: {e}"))?;
    let groups = arranged
        .wire_of
        .into_iter()
        .map(|indices| {
            let (&outer, holes) = indices
                .split_first()
                .expect("a face has its outer wire first");
            WireGroup {
                outer: wires[outer].clone(),
                holes: holes.iter().map(|&i| wires[i].clone()).collect(),
                wire_indices: indices,
            }
        })
        .collect();
    Ok(BuiltProfile {
        faces: arranged.faces,
        groups,
    })
}

/// The area centroid of a built profile (all regions together), used as the
/// ray origin for termination queries.
pub fn profile_centroid(model: &Model, built: &BuiltProfile) -> Result<Point, String> {
    let tol = tess::tolerances();
    let mut weighted = Vector::new(0.0, 0.0, 0.0);
    let mut total = 0.0;
    for face in &built.faces {
        let props = surface_properties(model, face, Deflection::default(), tol)
            .map_err(|e| format!("profile centroid: {e}"))?;
        weighted += (props.centre - Point::new(0.0, 0.0, 0.0)) * props.mass;
        total += props.mass;
    }
    if total <= 0.0 {
        return Err("profile encloses no area".into());
    }
    Ok(Point::new(
        weighted.x / total,
        weighted.y / total,
        weighted.z / total,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_wire_chains_and_closes() {
        let mut model = Model::with_tolerances(tess::tolerances());
        let plane = ProfilePlane {
            origin: [0.0, 0.0, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
        };
        let wire = ProfileWire {
            names: Vec::new(),
            segments: vec![
                ProfileSegment::Line {
                    start: [0.0, 0.0],
                    end: [10.0, 0.0],
                },
                ProfileSegment::Line {
                    start: [10.0, 0.0],
                    end: [10.0, 5.0],
                },
                ProfileSegment::Line {
                    start: [10.0, 5.0],
                    end: [0.0, 5.0],
                },
                ProfileSegment::Line {
                    start: [0.0, 5.0],
                    end: [0.0, 0.0],
                },
            ],
        };
        let shape = build_wire(&mut model, &plane, &wire, true).expect("rectangle wire");
        assert!(ogeom::algo::is_wire_closed(&model, &shape, tess::tolerances()).unwrap());
    }

    /// A nearly flat arc over a box `chord` wide, at flatness on both
    /// sides of the collinear and the radius limits: the kernel builds the
    /// profile exactly when the shared three-point rule makes an arc, which
    /// is what the sketcher's regions close (`sketch_model`'s
    /// `regions::tests::a_nearly_flat_arc_closes_a_region_when_it_is_an_arc`).
    fn builds_exactly_when_an_arc(chord: f64) {
        for sine in [2e-13, 2e-12, 1e-11, 1e-9, 1e-7, 1e-6, 1e-4, 1e-2] {
            let (start, mid, end) = ([0.0, 0.0], [chord / 2.0, sine * chord / 2.0], [chord, 0.0]);
            let depth = -chord / 2.0;
            let wire = ProfileWire::new(vec![
                ProfileSegment::Arc { start, mid, end },
                ProfileSegment::Line {
                    start: end,
                    end: [chord, depth],
                },
                ProfileSegment::Line {
                    start: [chord, depth],
                    end: [0.0, depth],
                },
                ProfileSegment::Line {
                    start: [0.0, depth],
                    end: start,
                },
            ]);
            let profile = Profile {
                plane: ProfilePlane::default(),
                wires: vec![wire],
            };
            let mut model = Model::with_tolerances(tess::tolerances());
            let built = build_profile(&mut model, &profile);
            assert_eq!(
                built.is_ok(),
                ThreePointArc::through(start, mid, end).is_some(),
                "chord {chord}, sine {sine}: {:?}",
                built.err()
            );
        }
    }

    /// [`builds_exactly_when_an_arc`] at chords from a micrometre to a metre.
    #[test]
    fn the_kernel_builds_a_nearly_flat_arc_when_the_shared_rule_does() {
        for chord in [1e-3, 1.0, 10.0, 1000.0] {
            builds_exactly_when_an_arc(chord);
        }
    }

    /// [`builds_exactly_when_an_arc`] at a chord of 10 nm.
    #[test]
    #[ignore = "kernel: faces_from_planar_wires refuses an arc of a few 1e-11 rad as an empty trim range (ogeom-rs#1422)"]
    fn the_kernel_builds_a_nearly_flat_arc_ten_nanometres_wide() {
        builds_exactly_when_an_arc(1e-5);
    }
}
