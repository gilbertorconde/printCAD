//! Surface steps: sheets made from curves and added to the body beside what
//! is there, and the body's faces sewn, trimmed, split, extended, offset,
//! thickened, rounded (along an edge, or between two faces) or mirrored.
//!
//! A body built from surface steps holds a compound of its sheets (and of
//! the solids sewing or thickening makes). Curves come from sketches (open
//! chains as well as loops), from edges of the body's own shape, or from
//! edges of another body's, carried to where that body sits. Every
//! sheet a step makes is bounded by edges, so the steps after it can pick
//! them and a sew can join it to its neighbours; a fill is bounded by the
//! very edges it was given.

use kernel_api::{Continuity, CurveSource, EdgeProbe, FaceProbe, PipeFrame, SurfaceOp};
use ogeom::algo::build::trimmed_where_bare;
use ogeom::algo::{
    Extension, copied, extend_face, find_plane, make_face, make_prism, make_revolution, make_shell,
    make_solid, make_wire, sew, sew_within, transformed,
};
use ogeom::geom::{PlaneSurface, SurfaceGeometry};
use ogeom::math::{Axis, Direction, Point, Transform, Vector};
use ogeom::offset::{
    FillBoundary, PipeCorners, PipeLaw, make_filling_n, make_guided_loft_surface_with_rails,
    make_loft_surface, make_loft_surface_with_contacts, make_pipe_shell_with, make_ruled,
    make_sweep_surface, make_sweep_surface_with_contacts, make_sweep_two_rails, make_thick_sheet,
    offset_sheet,
};
use ogeom::topo::{Model, Shape, ShapeType, explore_unique};

use super::tol;
use crate::convert::{array, point, vector};
use crate::profile;

/// What a surface step made: the body's shape after it, and the sheet it
/// added, when it added one.
pub struct Made {
    pub shape: Shape,
    pub sheet: Option<Shape>,
}

pub fn apply(model: &mut Model, base: Option<&Shape>, op: &SurfaceOp) -> Result<Made, String> {
    if !op.constructs() {
        let base = base.ok_or("there is no surface in the body to work on yet")?;
        let shape = match op {
            SurfaceOp::Sew { gap } => sew_all(model, base, *gap)?,
            SurfaceOp::Mirror { origin, normal } => mirror(model, base, *origin, *normal)?,
            SurfaceOp::Thicken {
                thickness,
                both_sides,
            } => thicken(model, base, *thickness, *both_sides)?,
            SurfaceOp::TrimByPlane { origin, normal } => trim(model, base, *origin, *normal)?,
            SurfaceOp::TrimByScan {
                scan,
                triangles,
                tolerance,
                share,
            } => {
                let scan = kernel_api::TriMesh {
                    positions: scan.clone(),
                    indices: triangles.clone(),
                    ..kernel_api::TriMesh::default()
                };
                trim_by_scan(model, base, &scan, *tolerance, *share)?
            }
            SurfaceOp::Split { faces, curves } => split(model, base, faces, curves)?,
            SurfaceOp::Extend {
                edges,
                length,
                continuity,
            } => extend(model, base, edges, *length, *continuity)?,
            SurfaceOp::Fillet { edges, radius } => fillet(model, base, edges, *radius)?,
            SurfaceOp::FilletFaces {
                first,
                second,
                radius,
                flip,
            } => fillet_between(model, base, first, second, *radius, *flip)?,
            _ => unreachable!("constructive steps are handled below"),
        };
        return Ok(Made { shape, sheet: None });
    }
    let sheet = match op {
        SurfaceOp::FitScattered { points, tolerance } => fit_scattered(model, points, *tolerance)?,
        SurfaceOp::FitNetwork {
            curves,
            polylines,
            patches,
            chained,
            corrections,
            points,
            tolerance,
            smoothing,
            creases,
        } => fit_network(
            model,
            base,
            &Network {
                curves,
                polylines,
                patches,
                chained,
                corrections: *corrections,
                points,
                tolerance: *tolerance,
                smoothing: *smoothing,
                creases,
            },
        )?,
        SurfaceOp::Extrude {
            curves,
            direction,
            length,
            symmetric,
        } => extrude(model, base, curves, *direction, *length, *symmetric)?,
        SurfaceOp::Revolve {
            curves,
            origin,
            axis,
            angle_deg,
        } => revolve(model, base, curves, *origin, *axis, *angle_deg)?,
        SurfaceOp::PlanarFill { curves } => planar_fill(model, base, curves)?,
        SurfaceOp::Fill {
            boundary,
            continuity,
        } => fill(model, base, boundary, *continuity)?,
        SurfaceOp::Ruled { first, second } => {
            let a = one_curve(model, base, first, "first")?;
            let b = one_curve(model, base, second, "second")?;
            make_ruled(model, &a, &b, tol())
                .map(traced)
                .map_err(|e| format!("the ruled surface failed: {e}"))?
        }
        SurfaceOp::Loft { sections, closed } => loft(model, base, sections, *closed)?,
        SurfaceOp::LoftWithEnds {
            sections,
            start,
            end,
        } => loft_with_ends(model, base, sections, *start, *end)?,
        SurfaceOp::GuidedLoft {
            sections,
            guides,
            start,
            end,
            first_guide,
            last_guide,
        } => guided_loft(
            model,
            base,
            sections,
            guides,
            (*start, *end),
            [*first_guide, *last_guide],
        )?,
        SurfaceOp::SweepTwoRails {
            profile,
            first_rail,
            second_rail,
        } => sweep_two_rails(model, base, profile, first_rail, second_rail)?,
        SurfaceOp::Sweep {
            profile,
            path,
            frame,
            start,
            end,
        } => sweep(model, base, profile, path, frame, (*start, *end))?,
        SurfaceOp::Offset { faces, distance } => offset(model, base, faces, *distance)?,
        SurfaceOp::Blend {
            first,
            second,
            continuity,
        } => blend(model, base, first, second, *continuity)?,
        _ => unreachable!("only constructive steps reach here"),
    };
    let shape = beside(model, base, sheet.clone())?;
    Ok(Made {
        shape,
        sheet: Some(sheet),
    })
}

/// `sheet` added to the body's shape: the pieces of both in one compound.
fn beside(model: &mut Model, base: Option<&Shape>, sheet: Shape) -> Result<Shape, String> {
    let mut pieces = match base {
        Some(base) => pieces_of(model, base),
        None => Vec::new(),
    };
    pieces.extend(pieces_of(model, &sheet));
    one_or_compound(model, pieces)
}

/// A compound's members, or the shape itself.
fn pieces_of(model: &Model, shape: &Shape) -> Vec<Shape> {
    if model.kind_of(shape) == Ok(ShapeType::Compound)
        && let Ok(children) = model.children_of(shape)
    {
        return children;
    }
    vec![shape.clone()]
}

fn one_or_compound(model: &mut Model, mut pieces: Vec<Shape>) -> Result<Shape, String> {
    match pieces.len() {
        0 => Err("the step made nothing".into()),
        1 => Ok(pieces.remove(0)),
        _ => model
            .add_compound(&pieces)
            .map_err(|e| format!("gathering the sheets failed: {e}")),
    }
}

fn direction(v: [f64; 3], what: &str) -> Result<Direction, String> {
    Direction::new(vector(v), tol()).map_err(|_| format!("{what} has no direction"))
}

/// `built`'s shape, what the kernel said it did kept for the sheet it
/// builds (`naming::record_tool`).
fn traced(built: ogeom::algo::Built) -> Shape {
    crate::naming::record_tool(&built.history);
    built.shape
}

/// Each source as a kernel shape: a sketch chain as a wire (open or
/// closed), a picked edge as the edge of the body it names. A sketch's
/// segments and a picked edge are kept for the names of the sheet swept
/// from them (`naming::record_curve`).
fn shapes_of(
    model: &mut Model,
    base: Option<&Shape>,
    curves: &[CurveSource],
) -> Result<Vec<Shape>, String> {
    if curves.is_empty() {
        return Err("the step has no curves to build from".into());
    }
    curves
        .iter()
        .map(|curve| match curve {
            CurveSource::Sketch { plane, wire } => {
                let built = profile::build_wire_edges(model, plane, wire, false)?;
                crate::naming::record_curve(&built.edges, crate::naming::wire_names(plane, wire));
                Ok(built.wire)
            }
            CurveSource::Edge(probe) => {
                let base = base.ok_or("a picked edge needs a surface in the body to be on")?;
                let edge = super::dressup::picked_edges(model, base, std::slice::from_ref(probe))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| "a picked edge is no longer in the body".to_string())?;
                let edges = std::slice::from_ref(&edge);
                crate::naming::record_curve(edges, crate::naming::edge_names(model, edges));
                Ok(edge)
            }
            CurveSource::BodyEdge {
                brep,
                edge,
                transform,
            } => {
                let other = crate::chain::absorb_shape(model, brep)?;
                let found = super::dressup::picked_edges_elsewhere(
                    model,
                    &other,
                    std::slice::from_ref(edge),
                )?
                .into_iter()
                .next()
                .ok_or_else(|| {
                    "a picked edge is no longer in the body it was picked on".to_string()
                })?;
                match transform {
                    Some(matrix) => super::pattern::moved(model, &found, matrix),
                    None => Ok(found),
                }
            }
        })
        .collect()
}

/// The edges of the sources, in their order: a wire's in its own order.
/// The sketches' curves share their vertices where their ends meet
/// ([`profile::build_joined_edges`]), so curves from separate sketches
/// chain as one sketch's do.
fn edges_of(
    model: &mut Model,
    base: Option<&Shape>,
    curves: &[CurveSource],
) -> Result<Vec<Shape>, String> {
    if curves.is_empty() {
        return Err("the step has no curves to build from".into());
    }
    let sketched: Vec<_> = curves
        .iter()
        .filter_map(|c| match c {
            CurveSource::Sketch { plane, wire } => Some((plane, wire)),
            CurveSource::Edge(_) | CurveSource::BodyEdge { .. } => None,
        })
        .collect();
    // The picked edges first, so the sketches' curves can end on their
    // corners.
    let mut picked = Vec::with_capacity(curves.len());
    for curve in curves {
        let mut edges = Vec::new();
        if !matches!(curve, CurveSource::Sketch { .. }) {
            for shape in shapes_of(model, base, std::slice::from_ref(curve))? {
                match model.kind_of(&shape) {
                    Ok(ShapeType::Edge) => edges.push(shape),
                    _ => edges.extend(
                        explore_unique(model, &shape, ShapeType::Edge)
                            .map_err(|e| format!("reading a curve's edges failed: {e}"))?,
                    ),
                }
            }
        }
        picked.push(edges);
    }
    let mut corners = Vec::new();
    for edge in picked.iter().flatten() {
        if let Ok(Some((a, b))) = ogeom::algo::edge_vertices(model, edge) {
            corners.extend([a, b]);
        }
    }
    let mut joined = profile::build_joined_edges(model, &sketched, &corners)?.into_iter();
    let mut edges = Vec::new();
    for (curve, picked) in curves.iter().zip(picked) {
        if matches!(curve, CurveSource::Sketch { .. }) {
            edges.extend(joined.next().unwrap_or_default());
        } else {
            edges.extend(picked);
        }
    }
    Ok(edges)
}

/// Where a chain of `edges` misses joining up: the narrowest gap between
/// two ends that meet no other end, said as its width and place, or
/// nothing when no more than a chain's own two ends are free (or the
/// edges have no ends).
fn chain_gap(model: &Model, edges: &[Shape]) -> Option<String> {
    let mut ends = Vec::new();
    for edge in edges {
        let (a, b) = ogeom::algo::edge_vertices(model, edge).ok()??;
        for v in [a, b] {
            let point = model.node(&v)?.data().as_vertex()?.point;
            ends.push(v.transform(model.datums()).ok()?.apply(point));
        }
    }
    let near = kernel_api::JOIN_MM;
    let free: Vec<Point> = ends
        .iter()
        .enumerate()
        .filter(|&(i, p)| {
            !ends
                .iter()
                .enumerate()
                .any(|(j, q)| j / 2 != i / 2 && (*p - *q).magnitude() < near)
        })
        .map(|(_, p)| *p)
        .collect();
    if free.len() <= 2 {
        return None;
    }
    let mut best: Option<(f64, Point, Point)> = None;
    for (i, a) in free.iter().enumerate() {
        for b in &free[i + 1..] {
            let d = (*a - *b).magnitude();
            if best.is_none_or(|(w, ..)| d < w) {
                best = Some((d, *a, *b));
            }
        }
    }
    let (width, a, b) = best?;
    let at = |p: Point| {
        let [x, y, z] = array(p);
        format!("({x:.4}, {y:.4}, {z:.4})")
    };
    Some(format!(
        "a gap of {width:.4} mm between the ends at {} and {}",
        at(a),
        at(b)
    ))
}

/// `message` with the chain's gap named, when it has one.
fn with_gap(model: &Model, edges: &[Shape], message: String) -> String {
    match chain_gap(model, edges) {
        Some(gap) => format!("{message} ({gap})"),
        None => message,
    }
}

fn extrude(
    model: &mut Model,
    base: Option<&Shape>,
    curves: &[CurveSource],
    along: [f64; 3],
    length: f64,
    symmetric: bool,
) -> Result<Shape, String> {
    if !(length.is_finite() && length > 0.0) {
        return Err("an extrusion needs a length above zero".into());
    }
    let dir = direction(along, "the extrusion")?;
    let vector = Vector::from(dir) * length;
    let mut sheets = Vec::new();
    for curve in shapes_of(model, base, curves)? {
        let start = if symmetric {
            let fresh = copied(model, &curve)
                .map(traced)
                .map_err(|e| format!("copying a curve failed: {e}"))?;
            transformed(model, &fresh, Transform::translation(vector * -0.5))
                .map(traced)
                .map_err(|e| format!("moving a curve failed: {e}"))?
        } else {
            curve
        };
        let built = make_prism(model, &start, vector, tol())
            .map_err(|e| format!("extruding a curve failed: {e}"))?;
        crate::naming::record_tool(&built.history);
        // A curve extruded along itself (a line along its own direction)
        // sweeps no surface at all.
        let area = ogeom::algo::surface_properties(
            model,
            &built.shape,
            ogeom::mesh::Deflection::default(),
            tol(),
        )
        .map_err(|e| format!("measuring the extruded surface failed: {e}"))?
        .mass;
        if area <= tol().confusion() * length {
            return Err(
                "a curve runs along the extrusion's direction, so it sweeps out no surface; \
                 extrude it another way"
                    .into(),
            );
        }
        sheets.push(built.shape);
    }
    one_or_compound(model, sheets)
}

fn revolve(
    model: &mut Model,
    base: Option<&Shape>,
    curves: &[CurveSource],
    origin: [f64; 3],
    axis: [f64; 3],
    angle_deg: f64,
) -> Result<Shape, String> {
    if !(angle_deg.is_finite() && angle_deg > 0.0 && angle_deg <= 360.0) {
        return Err("a revolution turns by more than 0° and at most 360°".into());
    }
    let axis = Axis::new(point(origin), direction(axis, "the axis")?);
    let mut sheets = Vec::new();
    for curve in shapes_of(model, base, curves)? {
        let sheet = make_revolution(model, &curve, axis, angle_deg.to_radians(), tol())
            .map(traced)
            .map_err(|e| format!("revolving a curve failed: {e}"))?;
        sheets.push(sheet);
    }
    one_or_compound(model, sheets)
}

/// Closed sketch loops become faces as a profile's do, a loop inside
/// another a hole in it. Picked edges closing a planar loop become the face
/// on its plane.
fn planar_fill(
    model: &mut Model,
    base: Option<&Shape>,
    curves: &[CurveSource],
) -> Result<Shape, String> {
    let sketched: Vec<_> = curves
        .iter()
        .filter_map(|c| match c {
            CurveSource::Sketch { plane, wire } => Some((plane, wire)),
            CurveSource::Edge(_) | CurveSource::BodyEdge { .. } => None,
        })
        .collect();
    if sketched.len() == curves.len()
        && let Some((plane, _)) = sketched.first()
    {
        let profile = kernel_api::Profile {
            plane: **plane,
            wires: sketched.iter().map(|(_, wire)| (*wire).clone()).collect(),
        };
        let built = profile::build_profile(model, &profile)?;
        return one_or_compound(model, built.faces);
    }
    let edges = edges_of(model, base, curves)?;
    let wire = welded(model, &edges)
        .map_err(|e| with_gap(model, &edges, format!("the edges do not close a loop: {e}")))?;
    let plane = find_plane(model, &wire, tol())
        .map_err(|e| format!("finding the loop's plane failed: {e}"))?
        .ok_or("the loop does not lie in one plane")?;
    // The face's own bounds are its wire; the surface only needs to span it.
    let surface = PlaneSurface::over(plane, (-1.0e6, 1.0e6), (-1.0e6, 1.0e6))
        .map_err(|e| format!("the loop's plane: {e}"))?;
    let face = make_face(model, SurfaceGeometry::Plane(surface), &[wire], tol())
        .map_err(|e| format!("filling the loop failed: {e}"))?
        .shape;
    trimmed_where_bare(model, &face, tol()).map_err(|e| format!("filling the loop failed: {e}"))?;
    Ok(face)
}

/// The kernel's continuity for a side asking `continuity`.
fn kernel_continuity(continuity: Continuity) -> ogeom::geom::Continuity {
    match continuity {
        Continuity::G0 => ogeom::geom::Continuity::C0,
        Continuity::G1 => ogeom::geom::Continuity::G1,
        Continuity::G2 => ogeom::geom::Continuity::G2,
    }
}

/// The face of `base` an edge of it belongs to: the one a step meets across
/// the edge. `None` for an edge no face holds (a sketch's).
fn face_holding(model: &Model, base: Option<&Shape>, edge: &Shape) -> Option<Shape> {
    let base = base?;
    explore_unique(model, base, ShapeType::Face)
        .ok()?
        .into_iter()
        .find(|face| {
            explore_unique(model, face, ShapeType::Edge)
                .is_ok_and(|edges| edges.iter().any(|e| e.is_same(edge)))
        })
}

/// The hole the boundary curves close, filled: a side that is an edge of
/// the body meets the face it belongs to with `continuity`, a sketch's
/// curve is touched. The face is bounded by the given edges themselves, so
/// it sews to the faces around it.
fn fill(
    model: &mut Model,
    base: Option<&Shape>,
    boundary: &[CurveSource],
    continuity: Continuity,
) -> Result<Shape, String> {
    let sides: Vec<FillBoundary> = edges_of(model, base, boundary)?
        .into_iter()
        .map(|edge| {
            let support = face_holding(model, base, &edge);
            let continuity = if support.is_some() {
                kernel_continuity(continuity)
            } else {
                ogeom::geom::Continuity::C0
            };
            FillBoundary {
                edge,
                support,
                continuity,
            }
        })
        .collect();
    make_filling_n(model, &sides, &[], FILL_TOLERANCE, tol())
        .map(|filled| filled.built.shape)
        .map_err(|e| format!("filling the boundary failed: {e}"))
}

/// How near a fill meets its sides: a distance (mm) for a gap, an angle
/// (radians) for a tangent side, a curvature (1/mm) for a curvature
/// continuous one.
const FILL_TOLERANCE: f64 = 1e-3;

/// One source as a single curve: a sketch's one chain, or a picked edge.
fn one_curve(
    model: &mut Model,
    base: Option<&Shape>,
    curve: &CurveSource,
    which: &str,
) -> Result<Shape, String> {
    let mut shapes = shapes_of(model, base, std::slice::from_ref(curve))?;
    match shapes.len() {
        1 => Ok(shapes.remove(0)),
        n => Err(format!("the {which} curve must be one chain; it has {n}")),
    }
}

fn loft(
    model: &mut Model,
    base: Option<&Shape>,
    sections: &[CurveSource],
    closed: bool,
) -> Result<Shape, String> {
    let shapes = shapes_of(model, base, sections)?;
    make_loft_surface(model, &shapes, closed, &[], false, tol())
        .map(traced)
        .map_err(|e| format!("the loft failed: {e}"))
}

/// A smooth, open surface through the sections, leaving the first as
/// `start` says and arriving at the last as `end` says.
fn loft_with_ends(
    model: &mut Model,
    base: Option<&Shape>,
    sections: &[CurveSource],
    start: kernel_api::LoftEnd,
    end: kernel_api::LoftEnd,
) -> Result<Shape, String> {
    let start = super::loft_pipe::kernel_contact(model, base, start, "start")?;
    let end = super::loft_pipe::kernel_contact(model, base, end, "end")?;
    let shapes = shapes_of(model, base, sections)?;
    make_loft_surface_with_contacts(model, &shapes, &start, &end, tol())
        .map(traced)
        .map_err(|e| format!("the loft failed: {e}"))
}

/// A surface through the sections that follows the guides, one face,
/// meeting its first and last sections as `start` and `end` say.
fn guided_loft(
    model: &mut Model,
    base: Option<&Shape>,
    sections: &[CurveSource],
    guides: &[CurveSource],
    (start, end): (kernel_api::LoftEnd, kernel_api::LoftEnd),
    rails: [kernel_api::GuideCondition; 2],
) -> Result<Shape, String> {
    let start = super::loft_pipe::kernel_contact(model, base, start, "start")?;
    let end = super::loft_pipe::kernel_contact(model, base, end, "end")?;
    let first = rail_contact(model, base, rails[0], "first guide")?;
    let last = rail_contact(model, base, rails[1], "last guide")?;
    let sections = shapes_of(model, base, sections)?;
    let guides = shapes_of(model, base, guides)?;
    make_guided_loft_surface_with_rails(
        model,
        &sections,
        &guides,
        &start,
        &end,
        [&first, &last],
        tol(),
    )
    .map(traced)
    .map_err(|e| format!("the guided loft failed: {e}"))
}

/// The kernel's condition along a guided loft's side guide.
fn rail_contact(
    model: &mut Model,
    base: Option<&Shape>,
    condition: kernel_api::GuideCondition,
    which: &str,
) -> Result<ogeom::offset::RailContact, String> {
    use kernel_api::GuideCondition;
    use ogeom::offset::RailContact;
    let face = |model: &mut Model, face: Option<FaceProbe>| -> Result<Shape, String> {
        let face = face.ok_or_else(|| format!("pick the face the {which} is to carry on"))?;
        let base =
            base.ok_or_else(|| format!("the {which}'s face needs a shape to take it from"))?;
        crate::probe::face_for(model, base, &face, crate::probe::Reach::Pick)
            .map_err(|e| format!("the {which}'s face: {e}"))
    };
    Ok(match condition {
        GuideCondition::Free => RailContact::Free,
        GuideCondition::Tangent { face: f } => RailContact::Tangent(face(model, f)?),
        GuideCondition::Curvature { face: f } => RailContact::Curvature(face(model, f)?),
    })
}

/// The curves as one chain, end to end: a path, a rail or a profile.
fn chain(
    model: &mut Model,
    base: Option<&Shape>,
    curves: &[CurveSource],
    what: &str,
) -> Result<Shape, String> {
    let edges = edges_of(model, base, curves)?;
    if edges.len() == 1 {
        return Ok(edges[0].clone());
    }
    welded(model, &edges)
        .map_err(|e| with_gap(model, &edges, format!("the {what} is not one chain: {e}")))
}

/// `edges` walked end to end into one wire, ends that are different
/// vertices within the contract's join (a body's edge and a sketch's line,
/// or lines of separate sketches) joined at one vertex.
fn welded(model: &mut Model, edges: &[Shape]) -> ogeom::core::OgeomResult<Shape> {
    ogeom::algo::make_wire_welded(model, edges, kernel_api::JOIN_MM, tol()).map(|b| b.shape)
}

/// A profile swept between two rails, its ends riding them.
fn sweep_two_rails(
    model: &mut Model,
    base: Option<&Shape>,
    profile: &[CurveSource],
    first_rail: &[CurveSource],
    second_rail: &[CurveSource],
) -> Result<Shape, String> {
    let profile = chain(model, base, profile, "profile")?;
    let first = chain(model, base, first_rail, "first rail")?;
    let second = chain(model, base, second_rail, "second rail")?;
    make_sweep_two_rails(model, &profile, &first, &second, tol())
        .map(traced)
        .map_err(|e| format!("the two-rail sweep failed: {e}"))
}

/// A round of `radius` between two faces of the body that need share no
/// edge, each cut back to where the round meets it: the two faces and the
/// round are one sheet after it, sewn to what their sheets held besides.
fn fillet_between(
    model: &mut Model,
    base: &Shape,
    first: &FaceProbe,
    second: &FaceProbe,
    radius: f64,
    flip: [bool; 2],
) -> Result<Shape, String> {
    let a = picked_face(model, base, first)?;
    let b = picked_face(model, base, second)?;
    if a.is_same(&b) {
        return Err("pick two different faces to round between".into());
    }
    let side = |face: &Shape, flip: bool| if flip { face.reversed() } else { face.clone() };
    let built = ogeom::fillet::fillet_faces(
        model,
        &side(&a, flip[0]),
        &side(&b, flip[1]),
        radius,
        true,
        tol(),
    )
    .map_err(|e| format!("rounding between the faces failed: {e}"))?;
    crate::naming::record(&built.history);
    let rounded = explore_unique(model, &built.shape, ShapeType::Face)
        .map_err(|e| format!("reading the round's faces failed: {e}"))?;
    // The sheets holding the two faces give up those faces; what is left of
    // them is sewn to the rounded sheet.
    let mut pieces = Vec::new();
    let mut joined = rounded;
    for sheet in sheets_of(model, base) {
        let faces = explore_unique(model, &sheet, ShapeType::Face)
            .map_err(|e| format!("reading a sheet's faces failed: {e}"))?;
        if !faces.iter().any(|f| f.is_same(&a) || f.is_same(&b)) {
            pieces.push(sheet);
            continue;
        }
        joined.extend(
            faces
                .into_iter()
                .filter(|f| !f.is_same(&a) && !f.is_same(&b)),
        );
    }
    let sewn = sew(model, &joined, tol()).map_err(|e| format!("joining the round failed: {e}"))?;
    crate::naming::record(&sewn.history);
    pieces.extend(sewn.shells);
    for piece in pieces_of(model, base) {
        if !matches!(
            model.kind_of(&piece),
            Ok(ShapeType::Face | ShapeType::Shell | ShapeType::Compound)
        ) {
            pieces.push(piece);
        }
    }
    one_or_compound(model, pieces)
}

/// Each profile curve swept along the path, turning about it as `frame`
/// says. An open path runs from the end nearer the profile, wherever the
/// path was drawn from. A path the smooth sweep refuses (one that closes
/// or turns a sharp corner) is swept as a pipe shell of the open profile,
/// its corners mitred, unless `start` or `end` sets a condition: the skin
/// then leaves the profile, or arrives at its far copy, as the condition
/// says, and the smooth sweep's refusal stands.
fn sweep(
    model: &mut Model,
    base: Option<&Shape>,
    profile: &[CurveSource],
    path: &[CurveSource],
    frame: &PipeFrame,
    (start, end): (kernel_api::LoftEnd, kernel_api::LoftEnd),
) -> Result<Shape, String> {
    let start = super::loft_pipe::kernel_contact(model, base, start, "start")?;
    let end = super::loft_pipe::kernel_contact(model, base, end, "end")?;
    let free = ogeom::offset::LoftContact::End(ogeom::offset::LoftEnd::Free);
    let conditioned = start != free || end != free;
    let profiles = shapes_of(model, base, profile)?;
    let path_edges = edges_of(model, base, path)?;
    let joined = welded(model, &path_edges).map_err(|e| {
        with_gap(
            model,
            &path_edges,
            format!("the path is not one chain: {e}"),
        )
    })?;
    let walked = model
        .ordered_children_of(&joined)
        .map_err(|e| format!("reading the path's edges failed: {e}"))?;
    let spine = match from_end_nearest(model, walked.clone(), &profiles)? {
        turned if turned.first() == walked.first() => joined,
        turned => {
            make_wire(model, &turned, tol())
                .map_err(|e| format!("turning the path round failed: {e}"))?
                .shape
        }
    };
    let law = match frame {
        PipeFrame::Frenet => PipeLaw::Frenet,
        PipeFrame::Fixed => PipeLaw::Fixed,
        PipeFrame::Binormal { direction } => PipeLaw::Binormal(
            Direction::new(vector(direction), tol())
                .map_err(|_| "the sweep's binormal has no direction".to_string())?,
        ),
        PipeFrame::RotationMinimizing | PipeFrame::Auxiliary { .. } => PipeLaw::RotationMinimizing,
    };
    let mut sheets = Vec::new();
    for curve in profiles {
        // End conditions shape the smooth sweep alone: its refusal stands.
        if conditioned {
            let built =
                make_sweep_surface_with_contacts(model, &curve, &spine, &law, &start, &end, tol())
                    .map_err(|e| format!("the sweep failed: {e}"))?;
            sheets.push(traced(built));
            continue;
        }
        let built = match make_sweep_surface(model, &curve, &spine, &law, tol()) {
            Ok(built) => built,
            Err(smooth) => {
                let wire = as_wire(model, &curve)?;
                make_pipe_shell_with(
                    model,
                    &wire,
                    &spine,
                    &law,
                    PipeCorners::Mitre,
                    PIPE_SKIN_TOLERANCE,
                    tol(),
                )
                .map_err(|e| format!("sweeping the profile failed: {smooth}; as a pipe: {e}"))?
            }
        };
        sheets.push(traced(built));
    }
    one_or_compound(model, sheets)
}

/// The skin tolerance a pipe shell sweeping an open profile is fitted to.
const PIPE_SKIN_TOLERANCE: f64 = 1e-3;

/// A profile as the wire a pipe shell sweeps: an edge made one.
fn as_wire(model: &mut Model, curve: &Shape) -> Result<Shape, String> {
    if model.kind_of(curve) == Ok(ShapeType::Wire) {
        return Ok(curve.clone());
    }
    make_wire(model, std::slice::from_ref(curve), tol())
        .map(|b| b.shape)
        .map_err(|e| format!("the profile is not one chain: {e}"))
}

/// A chain of edges walked end to end, turned round when its last end is
/// nearer the profiles than its first: the sweep starts where the profile
/// sits. A closed chain is kept as it is.
fn from_end_nearest(
    model: &Model,
    edges: Vec<Shape>,
    profiles: &[Shape],
) -> Result<Vec<Shape>, String> {
    let ends = |edge: &Shape| {
        ogeom::algo::edge_vertices(model, edge)
            .map_err(|e| format!("reading the path's ends failed: {e}"))
    };
    let (Some(first), Some(last)) = (edges.first(), edges.last()) else {
        return Ok(edges);
    };
    let (Some((start, _)), Some((_, end))) = (ends(first)?, ends(last)?) else {
        return Ok(edges);
    };
    if start.is_same(&end) {
        return Ok(edges);
    }
    let nearest = |vertex: &Shape| {
        profiles
            .iter()
            .filter_map(|p| {
                ogeom::algo::distance_between_shapes(
                    model,
                    vertex,
                    p,
                    ogeom::intersect::ExtremaOptions::default(),
                    tol(),
                )
                .ok()
                .map(|d| d.distance)
            })
            .fold(f64::INFINITY, f64::min)
    };
    if nearest(&end) < nearest(&start) {
        Ok(edges.into_iter().rev().map(|e| e.reversed()).collect())
    } else {
        Ok(edges)
    }
}

/// The face of `base` a pick names: by name, else the nearest, ties going
/// to the face facing the pick's way.
pub(crate) fn picked_face(
    model: &mut Model,
    base: &Shape,
    pick: &FaceProbe,
) -> Result<Shape, String> {
    crate::probe::face_for(model, base, pick, crate::probe::Reach::Pick)
        .map_err(|e| format!("a picked face is no longer in the body: {e}"))
}

/// The picked faces (or every sheet of the body, with none picked) copied
/// out along their normals by `distance`.
fn offset(
    model: &mut Model,
    base: Option<&Shape>,
    faces: &[FaceProbe],
    distance: f64,
) -> Result<Shape, String> {
    let base = base.ok_or("there is no surface in the body to offset yet")?;
    let mut picked = Vec::with_capacity(faces.len());
    for pick in faces {
        picked.push(picked_face(model, base, pick)?);
    }
    let sheet = match picked.len() {
        0 => return Err("pick the faces to offset".into()),
        1 => picked.remove(0),
        _ => {
            make_shell(model, &picked)
                .map_err(|e| format!("the picked faces do not make one sheet: {e}"))?
                .shape
        }
    };
    offset_sheet(model, &sheet, distance, tol())
        .map(|built| built.shape)
        .map_err(|e| format!("offsetting failed: {e}"))
}

/// A surface bridging two picked edges, meeting each edge's face with
/// `continuity`.
fn blend(
    model: &mut Model,
    base: Option<&Shape>,
    first: &EdgeProbe,
    second: &EdgeProbe,
    continuity: Continuity,
) -> Result<Shape, String> {
    let base = base.ok_or("there are no surfaces in the body to blend yet")?;
    let side = |model: &mut Model, probe: &EdgeProbe| -> Result<(Shape, Shape), String> {
        let edge = super::dressup::picked_edges(model, base, std::slice::from_ref(probe))?
            .into_iter()
            .next()
            .ok_or_else(|| "a picked edge is no longer in the body".to_string())?;
        let face = face_holding(model, Some(base), &edge)
            .ok_or_else(|| "a picked edge belongs to no face".to_string())?;
        Ok((edge, face))
    };
    let (a, fa) = side(model, first)?;
    let (b, fb) = side(model, second)?;
    let continuity = kernel_continuity(continuity);
    ogeom::fillet::make_blend_surface(model, (&a, &fa), (&b, &fb), (continuity, continuity), tol())
        .map(|built| built.shape)
        .map_err(|e| format!("blending the edges failed: {e}"))
}

/// Each sheet of the body given `thickness`: a solid apiece.
fn thicken(
    model: &mut Model,
    base: &Shape,
    thickness: f64,
    both_sides: bool,
) -> Result<Shape, String> {
    let mut solids = Vec::new();
    for piece in sheets_of(model, base) {
        let built = make_thick_sheet(model, &piece, thickness, both_sides, tol())
            .map_err(|e| format!("thickening failed: {e}"))?;
        crate::naming::record(&built.history);
        solids.push(built.shape);
    }
    if solids.is_empty() {
        return Err("the body has no sheet to thicken".into());
    }
    one_or_compound(model, solids)
}

/// The body's sheets one by one: each shell, and each face no shell holds.
fn sheets_of(model: &Model, base: &Shape) -> Vec<Shape> {
    let mut out = Vec::new();
    for piece in pieces_of(model, base) {
        match model.kind_of(&piece) {
            Ok(ShapeType::Face | ShapeType::Shell) => out.push(piece),
            Ok(ShapeType::Compound) => out.extend(sheets_of(model, &piece)),
            _ => {}
        }
    }
    out
}

/// What of the body lies on the side of the plane its normal points to.
fn trim(
    model: &mut Model,
    base: &Shape,
    origin: [f64; 3],
    normal: [f64; 3],
) -> Result<Shape, String> {
    let n = direction(normal, "the trimming plane")?;
    let at = point(origin);
    let keep = at + Vector::from(n);
    let kept = super::sweep::cut_by_plane(model, base, at, n, keep)
        .map_err(|e| e.replace("cutting by the plane", "trimming the body"))?;
    let left = explore_unique(model, &kept, ShapeType::Face).map_or(0, |f| f.len());
    if left == 0 {
        return Err(
            "the plane leaves nothing of the body on the side kept; flip it or move it".into(),
        );
    }
    Ok(kept)
}

/// Picked faces split along curves projected onto them along their normals.
fn split(
    model: &mut Model,
    base: &Shape,
    faces: &[FaceProbe],
    curves: &[CurveSource],
) -> Result<Shape, String> {
    if faces.is_empty() {
        return Err("pick the faces to split".into());
    }
    let cuts = edges_of(model, Some(base), curves)?;
    // Sketches drawn on one plane land on the face as seen square to it,
    // as a drawing projected onto it; anything else goes to the nearest
    // point of the face.
    let normals: Vec<[f64; 3]> = curves
        .iter()
        .filter_map(|c| match c {
            CurveSource::Sketch { plane, .. } => Some(plane.normal),
            CurveSource::Edge(_) | CurveSource::BodyEdge { .. } => None,
        })
        .collect();
    let one_plane = normals.len() == curves.len()
        && normals.windows(2).all(|w| {
            let cross = [
                w[0][1] * w[1][2] - w[0][2] * w[1][1],
                w[0][2] * w[1][0] - w[0][0] * w[1][2],
                w[0][0] * w[1][1] - w[0][1] * w[1][0],
            ];
            cross.iter().all(|c| c.abs() < 1e-9)
        });
    let projection = match normals.first() {
        Some(normal) if one_plane => {
            ogeom::heal::Projection::Along(direction(*normal, "the sketch's plane")?)
        }
        _ => ogeom::heal::Projection::AlongNormals,
    };
    let mut shape = base.clone();
    for pick in faces {
        let face = picked_face(model, &shape, pick)?;
        let built = ogeom::heal::split_face(model, &shape, &face, &cuts, projection, tol())
            .map_err(|e| format!("splitting a face failed: {e}"))?;
        crate::naming::record(&built.history);
        shape = built.shape;
    }
    Ok(shape)
}

/// Faces carried past picked edges by `length`: on their own surface for
/// G2 (the natural extension), straight on tangent for G1, straight on for
/// G0.
fn extend(
    model: &mut Model,
    base: &Shape,
    edges: &[EdgeProbe],
    length: f64,
    continuity: Continuity,
) -> Result<Shape, String> {
    if edges.is_empty() {
        return Err("pick the edges to extend past".into());
    }
    let mode = match continuity {
        Continuity::G2 => Extension::Natural,
        other => Extension::Linear {
            continuity: kernel_continuity(other),
        },
    };
    // The body's sheets, each as its faces: a picked edge's face is
    // extended on its own (the kernel extends a face) and its sheet sewn
    // back together once every edge is done.
    let mut sheets: Vec<(Shape, Vec<Shape>, bool)> = Vec::new();
    for sheet in sheets_of(model, base) {
        let faces = explore_unique(model, &sheet, ShapeType::Face)
            .map_err(|e| format!("reading a sheet's faces failed: {e}"))?;
        sheets.push((sheet, faces, false));
    }
    for probe in edges {
        let current: Vec<Shape> = sheets.iter().flat_map(|(_, f, _)| f.clone()).collect();
        let all = model
            .add_compound(&current)
            .map_err(|e| format!("gathering the faces failed: {e}"))?;
        let edge = super::dressup::picked_edges(model, &all, std::slice::from_ref(probe))?
            .into_iter()
            .next()
            .ok_or_else(|| "a picked edge is no longer in the body".to_string())?;
        let holding = |model: &Model, face: &Shape| {
            explore_unique(model, face, ShapeType::Edge)
                .is_ok_and(|edges| edges.iter().any(|e| e.is_same(&edge)))
        };
        let (sheet, at) = sheets
            .iter()
            .enumerate()
            .find_map(|(s, (_, faces, _))| {
                faces
                    .iter()
                    .position(|f| holding(model, f))
                    .map(|at| (s, at))
            })
            .ok_or("the picked edge is on a solid; Extend works on surfaces")?;
        let face = sheets[sheet].1[at].clone();
        let built = extend_face(model, &face, &edge, length, mode, tol())
            .map_err(|e| format!("extending a face failed: {e}"))?;
        crate::naming::record(&built.history);
        sheets[sheet].1[at] = built.shape;
        sheets[sheet].2 = true;
    }
    let mut pieces = Vec::new();
    for (sheet, faces, changed) in sheets {
        if !changed {
            pieces.push(sheet);
        } else if faces.len() == 1 {
            pieces.extend(faces);
        } else {
            let sewn = sew(model, &faces, tol())
                .map_err(|e| format!("joining the extended faces failed: {e}"))?;
            crate::naming::record(&sewn.history);
            pieces.extend(sewn.shells);
        }
    }
    for piece in pieces_of(model, base) {
        if !matches!(
            model.kind_of(&piece),
            Ok(ShapeType::Face | ShapeType::Shell | ShapeType::Compound)
        ) {
            pieces.push(piece);
        }
    }
    one_or_compound(model, pieces)
}

/// A round of `radius` along picked edges where two faces of a sheet meet.
fn fillet(
    model: &mut Model,
    base: &Shape,
    edges: &[EdgeProbe],
    radius: f64,
) -> Result<Shape, String> {
    let picked = super::dressup::picked_edges(model, base, edges)?;
    if picked.is_empty() {
        return Err("pick the edges to round".into());
    }
    // Each sheet holding a picked edge is rounded on its own.
    let mut pieces = Vec::new();
    for sheet in sheets_of(model, base) {
        let own: Vec<Shape> = explore_unique(model, &sheet, ShapeType::Edge)
            .map_err(|e| format!("reading a sheet's edges failed: {e}"))?
            .into_iter()
            .filter(|e| picked.iter().any(|p| p.is_same(e)))
            .collect();
        if own.is_empty() {
            pieces.push(sheet);
            continue;
        }
        let built =
            ogeom::fillet::fillet_sheet_edges(model, &sheet, &own, radius, tol()).map_err(|e| {
                let e = e.to_string();
                // A round needs a face of the sheet on each side; an edge
                // with one is where separate surfaces meet, or a free edge.
                if e.contains("one face of the sheet only") || e.contains("got a Face") {
                    "the edge has a face on one side only; where two surfaces meet there, Sew \
                     them first so they share it"
                        .to_string()
                } else {
                    format!("rounding the edges failed: {e}")
                }
            })?;
        crate::naming::record(&built.history);
        pieces.push(built.shape);
    }
    for piece in pieces_of(model, base) {
        if !matches!(
            model.kind_of(&piece),
            Ok(ShapeType::Face | ShapeType::Shell | ShapeType::Compound)
        ) {
            pieces.push(piece);
        }
    }
    one_or_compound(model, pieces)
}

/// Every face of the body joined where their edges meet, or come within
/// `gap`; a shell that closes is made a solid.
fn sew_all(model: &mut Model, base: &Shape, gap: f64) -> Result<Shape, String> {
    let faces = explore_unique(model, base, ShapeType::Face)
        .map_err(|e| format!("reading the body's faces failed: {e}"))?;
    sew_faces(model, &faces, gap)
}

/// `faces` sewn where their edges meet or come within `gap`, a closed
/// shell made a solid.
fn sew_faces(model: &mut Model, faces: &[Shape], gap: f64) -> Result<Shape, String> {
    let faces = faces.to_vec();
    let sewn = if gap > 0.0 {
        sew_within(model, &faces, gap, tol())
    } else {
        sew(model, &faces, tol())
    }
    .map_err(|e| format!("sewing failed: {e}"))?;
    crate::naming::record(&sewn.history);
    let mut pieces = Vec::with_capacity(sewn.shells.len());
    for shell in sewn.shells {
        let closed = ogeom::algo::is_shell_closed(model, &shell).unwrap_or(false);
        pieces.push(if closed {
            make_solid(model, std::slice::from_ref(&shell))
                .map(|b| b.shape)
                .map_err(|e| format!("making the closed shell a solid failed: {e}"))?
        } else {
            shell
        });
    }
    one_or_compound(model, pieces)
}

/// A free-form sheet fitted to scattered `points` within `tolerance`:
/// seeded on the plane or cylinder they lie nearest (a cylinder when it
/// fits them under half the plane's scatter), refined where the fit
/// misses, and bounded by its own parameter square.
fn fit_scattered(model: &mut Model, points: &[[f64; 3]], tolerance: f64) -> Result<Shape, String> {
    use ogeom::algo::fit::{FitOptions, cylinder, plane};
    use ogeom::geom::fit::{ScatteredOptions, Target, fit_surface_scattered_over};
    use ogeom::geom::{CylinderSurface, PlaneSurface};
    if tolerance.is_nan() || tolerance <= 0.0 {
        return Err("the tolerance is a distance above zero".into());
    }
    let pts: Vec<Point> = points.iter().map(|p| point(*p)).collect();
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let reach = (0..3)
        .map(|k| (hi[k] - lo[k]).powi(2))
        .sum::<f64>()
        .sqrt()
        .max(1.0);
    let flat = plane(&pts, &FitOptions::default(), tol())
        .map_err(|e| format!("the points do not lie near any surface: {e}"))?;
    let round = cylinder(&pts, &FitOptions::default(), tol()).ok();
    let seed = match round.filter(|c| c.sigma < 0.5 * flat.sigma) {
        Some(c) => SurfaceGeometry::Cylinder(
            CylinderSurface::new(c.shape, (-reach, reach))
                .map_err(|e| format!("seeding the fit failed: {e}"))?,
        ),
        None => SurfaceGeometry::Plane(
            PlaneSurface::over(flat.shape, (-reach, reach), (-reach, reach))
                .map_err(|e| format!("seeding the fit failed: {e}"))?,
        ),
    };
    let fitted = fit_surface_scattered_over(
        &pts,
        &seed,
        &ScatteredOptions {
            degree: 3,
            spans: (2, 2),
            most: (24, 24),
            fairing: 1e-8,
            target: Target::Tolerance(tolerance),
        },
        tol(),
    )
    .map_err(|e| format!("fitting the surface failed: {e}"))?;
    ogeom::algo::build::make_natural_face(model, SurfaceGeometry::BSpline(fitted.surface))
        .map(|b| b.shape)
        .map_err(|e| format!("making the fitted face failed: {e}"))
}

/// What a patch network is fitted from.
struct Network<'a> {
    curves: &'a [CurveSource],
    polylines: &'a [Vec<[f64; 3]>],
    patches: &'a [[i32; 4]],
    chained: &'a [[Vec<i32>; 4]],
    corrections: u32,
    points: &'a [[f64; 3]],
    tolerance: f64,
    smoothing: f64,
    creases: &'a [u32],
}

/// A network's points are those within this share of the curves' box's
/// diagonal of it.
const NETWORK_MARGIN: f64 = 0.05;

/// The patch network fitted to its points: the shell of its faces.
fn fit_network(model: &mut Model, base: Option<&Shape>, net: &Network) -> Result<Shape, String> {
    use ogeom::algo::{ChainedPatch, CurveDef, NetworkOptions, PatchDef, PatchSide};
    // Each curve's points, for the box the scan's points are taken from,
    // and the curve the fit holds to: a curve of one edge exactly, one of
    // several as the polyline through its edges' points.
    let mut lines = Vec::new();
    let mut curves = Vec::new();
    if !net.curves.is_empty() {
        for (i, shape) in shapes_of(model, base, net.curves)?.into_iter().enumerate() {
            let (line, exact) =
                network_curve(model, &shape).map_err(|why| format!("curve {}: {why}", i + 1))?;
            curves.push(exact.unwrap_or_else(|| CurveDef::Polyline(line.clone())));
            lines.push(line);
        }
    }
    for line in net.polylines {
        let line: Vec<Point> = line.iter().map(|p| point(*p)).collect();
        curves.push(CurveDef::Polyline(line.clone()));
        lines.push(line);
    }
    if lines.is_empty() {
        return Err("the network has no curves".into());
    }
    let count = lines.len();
    let side = |n: i32| -> Result<Option<PatchSide>, String> {
        if n == 0 {
            return Ok(None);
        }
        let curve = n.unsigned_abs() as usize;
        if curve > count {
            return Err(format!("a patch names curve {curve}; there are {count}"));
        }
        Ok(Some(PatchSide {
            curve: curve - 1,
            reversed: n < 0,
        }))
    };
    let mut patches = net
        .patches
        .iter()
        .map(|p| {
            Ok(ChainedPatch::from(PatchDef {
                sides: [side(p[0])?, side(p[1])?, side(p[2])?, side(p[3])?],
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    for patch in net.chained {
        let mut sides = std::array::from_fn(|_| Vec::new());
        for (chain, out) in patch.iter().zip(&mut sides) {
            for &n in chain {
                out.push(
                    side(n)?
                        .ok_or("a chained side contains 0; use an empty list for a missing side")?,
                );
            }
        }
        patches.push(ChainedPatch { sides });
    }
    let creases = net
        .creases
        .iter()
        .map(|c| match *c as usize {
            n @ 1.. if n <= count => Ok(n - 1),
            n => Err(format!("crease {n} names no curve; there are {count}")),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in lines.iter().flatten() {
        for (k, v) in array(p).into_iter().enumerate() {
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
    }
    let margin = NETWORK_MARGIN * (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt();
    let inside: Vec<Point> = net
        .points
        .iter()
        .filter(|p| (0..3).all(|k| p[k] >= lo[k] - margin && p[k] <= hi[k] + margin))
        .map(|p| point(*p))
        .collect();
    let index = ogeom::mesh::PointIndex::build(&inside)
        .map_err(|e| format!("indexing the scan's points failed: {e}"))?;
    let options = NetworkOptions {
        tolerance: net.tolerance,
        smoothing: net.smoothing,
        creases,
        spans: 2,
        most: 32,
        held: Vec::new(),
        across: Vec::new(),
    };
    ogeom::algo::fit_network_chained(
        model,
        &patches,
        &curves,
        &index,
        &options,
        net.corrections as usize,
        tol(),
    )
    .map(|fitted| fitted.shell)
    .map_err(|e| format!("fitting the patch network failed: {e}"))
}

/// The points along a curve's edges, joined end to end in one run, and
/// where the curve is one edge, that edge's curve over its range, placed
/// and running the way the edge does.
fn network_curve(
    model: &Model,
    shape: &Shape,
) -> Result<(Vec<Point>, Option<ogeom::algo::CurveDef>), String> {
    let edges = match model.kind_of(shape) {
        Ok(ShapeType::Edge) => vec![shape.clone()],
        _ => explore_unique(model, shape, ShapeType::Edge)
            .map_err(|e| format!("reading its edges failed: {e}"))?,
    };
    let line = chain_points(model, &edges)?;
    let [edge] = edges.as_slice() else {
        return Ok((line, None));
    };
    let Some((curve, range)) =
        ogeom::algo::placed_edge_curve(model, edge, tol()).map_err(|e| e.to_string())?
    else {
        return Ok((line, None));
    };
    let (curve, range) = if edge.orientation() == ogeom::topo::Orientation::Reversed {
        use ogeom::geom::{Curve3d as _, Reversible as _};
        let (a, b) = curve.domain();
        (curve.reversed(), (a + b - range.1, a + b - range.0))
    } else {
        (curve, range)
    };
    Ok((line, Some(ogeom::algo::CurveDef::Curve { curve, range })))
}

/// The points along `edges`, joined end to end in one run.
fn chain_points(model: &Model, edges: &[Shape]) -> Result<Vec<Point>, String> {
    let mut runs = Vec::with_capacity(edges.len());
    for edge in edges {
        let run =
            crate::queries::edge_points(model, edge, ogeom::mesh::Deflection::default(), tol())
                .map_err(|e| e.to_string())?;
        runs.push(run.into_iter().map(point).collect::<Vec<_>>());
    }
    let mut runs = runs.into_iter().filter(|r| !r.is_empty());
    let mut line = runs.next().ok_or("it has no edges")?;
    for mut run in runs {
        let end = *line.last().unwrap_or(&line[0]);
        let start = line[0];
        let d = |a: Point, b: Point| (a - b).magnitude();
        let (head, tail) = (run[0], *run.last().unwrap_or(&run[0]));
        let best = [d(end, head), d(end, tail), d(start, head), d(start, tail)];
        let pick = (0..4)
            .min_by(|a, b| best[*a].total_cmp(&best[*b]))
            .unwrap_or(0);
        if pick == 1 || pick == 3 {
            run.reverse();
        }
        if pick >= 2 {
            line.reverse();
        }
        line.extend(run.into_iter().skip(1));
    }
    Ok(line)
}

/// The most samples a face is read at against the scan.
const FACE_SAMPLES: f64 = 2000.0;

/// The body's sheets cut where they cross each other, the faces lying on
/// `scan` kept and sewn.
fn trim_by_scan(
    model: &mut Model,
    base: &Shape,
    scan: &kernel_api::TriMesh,
    tolerance: f64,
    share: f64,
) -> Result<Shape, String> {
    if tolerance.is_nan() || tolerance <= 0.0 {
        return Err("the tolerance is a distance above zero".into());
    }
    let scan =
        crate::mesh_intake::welded(scan).map_err(|e| format!("reading the scan failed: {e}"))?;
    let index =
        ogeom::mesh::Bvh::build(&scan).map_err(|e| format!("reading the scan failed: {e}"))?;
    let sheets = pieces_of(model, base);
    let mut faces = Vec::new();
    for (i, sheet) in sheets.iter().enumerate() {
        let others: Vec<Shape> = sheets
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, s)| s.clone())
            .collect();
        let cut = if others.is_empty() {
            sheet.clone()
        } else {
            let by = one_or_compound(model, others)?;
            ogeom::boolean::split_sheet(model, sheet, &by, tol())
                .map_err(|e| format!("cutting the sheets by each other failed: {e}"))?
                .shape
        };
        faces.extend(
            explore_unique(model, &cut, ShapeType::Face)
                .map_err(|e| format!("reading the cut sheets failed: {e}"))?,
        );
    }
    let options = ogeom::algo::distance::DistanceOptions {
        max: tolerance,
        facing_limit: None,
        signed: false,
    };
    let mut kept = Vec::new();
    for face in faces {
        let samples = face_samples(model, &face)?;
        if samples.is_empty() {
            continue;
        }
        let near = ogeom::algo::distance::to_mesh(&index, &samples, None, &options)
            .map_err(|e| format!("measuring a face to the scan failed: {e}"))?;
        let on = near.iter().filter(|c| c.is_some()).count();
        if on as f64 >= share * samples.len() as f64 {
            kept.push(face);
        }
    }
    if kept.is_empty() {
        return Err(format!(
            "no face lies on the scan within {tolerance} mm; fit the faces again or widen the tolerance"
        ));
    }
    sew_faces(model, &kept, tolerance.min(0.01))
}

/// Points spread evenly over `face`, about one per equal share of its
/// area, up to `FACE_SAMPLES`.
fn face_samples(model: &Model, face: &Shape) -> Result<Vec<Point>, String> {
    let mesh =
        ogeom::mesh::triangulate_face(model, face, ogeom::mesh::Deflection::default(), tol())
            .map_err(|e| format!("meshing a face failed: {e}"))?;
    let tris: Vec<[Point; 3]> = mesh
        .triangles
        .iter()
        .map(|t| t.map(|i| mesh.positions[i as usize]))
        .collect();
    let area: f64 = tris
        .iter()
        .map(|[a, b, c]| (*b - *a).cross(*c - *a).magnitude() / 2.0)
        .sum();
    if area <= 0.0 {
        return Ok(Vec::new());
    }
    let spacing = (area / FACE_SAMPLES).sqrt();
    let mut out = Vec::new();
    for [a, b, c] in tris {
        let longest = [
            (b - a).magnitude(),
            (c - b).magnitude(),
            (a - c).magnitude(),
        ]
        .into_iter()
        .fold(0.0, f64::max);
        let k = (longest / spacing).ceil().clamp(1.0, 40.0) as u32;
        for i in 0..k {
            for j in 0..(k - i) {
                // The middle of each small triangle of the subdivision.
                let (s, t) = (
                    (f64::from(i) + 1.0 / 3.0) / f64::from(k),
                    (f64::from(j) + 1.0 / 3.0) / f64::from(k),
                );
                out.push(a + (b - a) * s + (c - a) * t);
            }
        }
    }
    Ok(out)
}

/// The body's shape with its reflection in the plane beside it.
fn mirror(
    model: &mut Model,
    base: &Shape,
    origin: [f64; 3],
    normal: [f64; 3],
) -> Result<Shape, String> {
    let n = direction(normal, "the mirror plane")?;
    let n = Vector::from(n);
    let o = vector(origin);
    // x' = x - 2 n (n·(x - o))
    let d = 2.0 * n.dot(o);
    let mut m = [[0.0; 4]; 4];
    let nn = array(n);
    for (i, row) in m.iter_mut().enumerate().take(3) {
        for (j, cell) in row.iter_mut().enumerate().take(3) {
            *cell = f64::from(u8::from(i == j)) - 2.0 * nn[i] * nn[j];
        }
        row[3] = d * nn[i];
    }
    m[3][3] = 1.0;
    let image = super::pattern::mirrored(model, base, &m)?;
    let mut pieces = pieces_of(model, base);
    pieces.extend(pieces_of(model, &image));
    one_or_compound(model, pieces)
}
