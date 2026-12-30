//! Fillet, chamfer, draft, thickness and face edits (offset, move, remove)
//! on the running solid, with geometric (point-based) edge and face
//! selection.
//!
//! A fillet or a chamfer goes to the kernel as one chain, every selected
//! edge at once, resolved on the solid as it stands, so blends and bevels
//! that meet at a vertex close their corner between them.

use kernel_api::{
    ChamferCorner, ChamferSpec, EdgeSelection, FilletCorner, Overflow, RoundDistances,
    RoundProfile, ThicknessJoin,
};
use ogeom::fillet::{
    BlendRequest, BlendSection, ChainRules, Chamfer, LawStation, TANGENT_CHAIN_ANGLE, Vary,
    tangent_chain_with,
};
use ogeom::geom::Curve3d as _;
use ogeom::math::{Direction, Plane, Point, Vector};
use ogeom::offset::{
    DraftOptions, Join, Walls, apply_draft_with, apply_parting_draft, make_thick_solid_sided,
    move_faces, offset_faces, offset_shape,
};
use ogeom::topo::{EdgeRepr, Model, NodeData, Shape, ShapeType, ancestors_of, explore_unique};

use super::tol;
use crate::convert::{array, point, vector};

/// The sub-shape of `root` nearest to `probe`, of the wanted type.
pub fn nearest_of(
    model: &mut Model,
    root: &Shape,
    want: ShapeType,
    probe: Point,
) -> Result<Shape, String> {
    crate::probe::by_distance(model, root, want, probe)?
        .into_iter()
        .next()
        .map(|(_, shape)| shape)
        .ok_or_else(|| format!("no {want:?} found near the selection point"))
}

/// The face of `root` named `name`, else the one nearest `point`.
fn face_named_or_nearest(
    model: &mut Model,
    root: &Shape,
    name: Option<kernel_api::TopoName>,
    point: [f64; 3],
) -> Result<Shape, String> {
    let probe = crate::probe::at_point(crate::convert::point(point), name.unwrap_or(0));
    crate::probe::face_for(model, root, &probe, crate::probe::Reach::Pick)
}

/// What names an edge: the names of the faces it runs between, when the
/// pick kept them; else the edge nearest `point`, and, when `along` is
/// set, running that way there.
struct Probe {
    point: Point,
    along: Option<Vector>,
    faces: [kernel_api::TopoName; 2],
}

impl Probe {
    fn at(point: Point) -> Self {
        Self {
            point,
            along: None,
            faces: [0, 0],
        }
    }
}

/// The edges a selection names on `solid`, each once. Every edge, or the
/// edges of picked faces, are taken as they are, seams left out; edges
/// picked one by one are found from their picks.
fn selected_edges(
    model: &mut Model,
    solid: &Shape,
    edges: &EdgeSelection,
) -> Result<Vec<Shape>, String> {
    let picks: Vec<([f64; 3], Option<kernel_api::TopoName>)> = match edges {
        EdgeSelection::All => {
            let seams = seam_edges(model, solid)?;
            return Ok(explore_unique(model, solid, ShapeType::Edge)
                .map_err(|e| format!("exploring edges failed: {e}"))?
                .into_iter()
                .filter(|e| !seams.iter().any(|s| s.is_same(e)))
                .collect());
        }
        EdgeSelection::OfPickedFaces(probes) => {
            probes.iter().map(|p| (p.point, Some(p.name))).collect()
        }
        EdgeSelection::OfFaces(points) => points.iter().map(|p| (*p, None)).collect(),
        EdgeSelection::Picked(_) | EdgeSelection::Near(_) => {
            let probes = selection_probes(edges)?;
            return chain_of(model, solid, probes);
        }
    };
    // A seam is where a closed face meets itself, not an edge to round.
    let seams = seam_edges(model, solid)?;
    let mut chain: Vec<Shape> = Vec::new();
    for (p, name) in picks {
        let face = face_named_or_nearest(model, solid, name, p)?;
        let face_edges = explore_unique(model, &face, ShapeType::Edge)
            .map_err(|e| format!("exploring face edges failed: {e}"))?;
        for edge in face_edges {
            if !seams.iter().any(|s| s.is_same(&edge)) && !chain.iter().any(|s| s.is_same(&edge)) {
                chain.push(edge);
            }
        }
    }
    Ok(chain)
}

/// Probes for the edges a selection picks one by one, which must lie
/// within reach of their edge.
fn selection_probes(edges: &EdgeSelection) -> Result<(Vec<Probe>, bool), String> {
    let probes = match edges {
        EdgeSelection::Near(points) => {
            return Ok((points.iter().map(|p| Probe::at(point(*p))).collect(), true));
        }
        EdgeSelection::Picked(picks) => {
            let probes = picks
                .iter()
                .map(|pick| {
                    let [x, y, z] = pick.direction;
                    let length = (x * x + y * y + z * z).sqrt();
                    Probe {
                        point: point(pick.point),
                        along: (length > 1e-9)
                            .then(|| Vector::new(x / length, y / length, z / length)),
                        faces: pick.faces,
                    }
                })
                .collect();
            return Ok((probes, true));
        }
        EdgeSelection::All | EdgeSelection::OfFaces(_) | EdgeSelection::OfPickedFaces(_) => {
            Vec::new()
        }
    };
    Ok((probes, false))
}

/// The edges of `solid` that border one face only: a closed face's seam,
/// where the face meets itself (a cylinder's, a sphere's). No blend
/// rounds them; a selection of every edge, or of a face's, leaves them out.
fn seam_edges(model: &Model, solid: &Shape) -> Result<Vec<Shape>, String> {
    let faces = explore_unique(model, solid, ShapeType::Face)
        .map_err(|e| format!("exploring faces failed: {e}"))?;
    let mut counted: Vec<(Shape, usize)> = Vec::new();
    for face in &faces {
        let edges = explore_unique(model, face, ShapeType::Edge)
            .map_err(|e| format!("exploring face edges failed: {e}"))?;
        for edge in edges {
            match counted.iter_mut().find(|(e, _)| e.is_same(&edge)) {
                Some((_, n)) => *n += 1,
                None => counted.push((edge, 1)),
            }
        }
    }
    Ok(counted
        .into_iter()
        .filter(|(_, n)| *n == 1)
        .map(|(e, _)| e)
        .collect())
}

/// How far `point` is from `shape`.
fn distance_to(model: &Model, point: Point, shape: &Shape) -> Option<f64> {
    ogeom::algo::PointDistance::of(model, shape, tol())
        .and_then(|d| d.nearest(point, tol()))
        .ok()
        .map(|(d, _)| d)
}

/// Whether `edge`, `distance` from `point`, runs along `along` where it
/// passes the point: a step that way, forward or back, leaves the
/// distance to it nearly as it was (within 15 degrees), where a step
/// across it changes the distance by most of the step. The step is long
/// next to the distance, so a step past the edge's side does not pass for
/// one along it.
fn runs_along(model: &mut Model, edge: &Shape, point: Point, along: Vector, distance: f64) -> bool {
    let step = (distance * 4.0).max(0.05);
    let level = step * 15f64.to_radians().sin();
    [1.0, -1.0].into_iter().any(|sign| {
        distance_to(model, point + along * (step * sign), edge)
            .is_some_and(|d| (d - distance).abs() <= level)
    })
}

/// The edges of `solid` picked one by one, each found as a fillet's
/// picks are.
pub(crate) fn picked_edges(
    model: &mut Model,
    solid: &Shape,
    picks: &[kernel_api::EdgeProbe],
) -> Result<Vec<Shape>, String> {
    let probes = selection_probes(&EdgeSelection::Picked(picks.to_vec()))?;
    chain_of(model, solid, probes)
}

/// The edges of another body's `shape` the picks name. The names the
/// chain knows are its own body's, so they are found by where they were
/// picked, as edges whose names were never kept are.
pub(crate) fn picked_edges_elsewhere(
    model: &mut Model,
    shape: &Shape,
    picks: &[kernel_api::EdgeProbe],
) -> Result<Vec<Shape>, String> {
    let picks: Vec<kernel_api::EdgeProbe> = picks
        .iter()
        .map(|p| kernel_api::EdgeProbe {
            faces: [0, 0],
            ..*p
        })
        .collect();
    picked_edges(model, shape, &picks)
}

/// A fillet or chamfer the kernel refused: its message, and the edges
/// the kernel's checked build names.
#[derive(Debug, Default)]
pub struct Refusal {
    pub message: String,
    pub edges: kernel_api::EdgeRefusal,
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self {
            message,
            edges: Default::default(),
        }
    }
}

/// The most edges a refusal reads the size that fits the whole request for.
const SIZED_EDGES: usize = 64;

#[allow(clippy::too_many_arguments, reason = "the fillet op's own fields")]
pub fn fillet(
    model: &mut Model,
    solid: &Shape,
    radius: f64,
    edges: &EdgeSelection,
    follow_tangent: bool,
    corner: FilletCorner,
    distances: Option<RoundDistances>,
    auto: bool,
    overflow: Overflow,
) -> Result<Shape, Refusal> {
    if let Some(distances) = distances {
        let chain = edge_chain(model, solid, edges, follow_tangent, "fillet")?;
        let faces = reference_faces(model, solid, &chain, distances.flip)?;
        let rounds =
            chain
                .into_iter()
                .zip(faces)
                .fold(BlendRequest::new(), |request, (edge, face)| {
                    let round = BlendSection::RoundDistances {
                        face,
                        on_face: radius,
                        on_other: distances.other,
                        profile: profile(distances.profile),
                    };
                    request.edge(edge, round)
                });
        let built = rounds
            .overflow(kernel_overflow(overflow))
            .build(model, solid, tol())
            .map_err(|e| format!("fillet with two distances failed: {e}"))?;
        crate::naming::record(&built.history);
        return Ok(built.shape);
    }
    let corner = kernel_corner(corner);
    let chain = edge_chain(model, solid, edges, follow_tangent, "fillet")?;
    let pick =
        |picked: &[usize]| -> Vec<Shape> { picked.iter().map(|&i| chain[i].clone()).collect() };
    // The checked build names the edges a refusal concerns.
    let asked = rounds(&chain, radius, corner, overflow).build_checked(model, solid, tol());
    match asked {
        Ok(built) => {
            crate::naming::record(&built.history);
            Ok(built.shape)
        }
        // An automatic round refused for running off a face stops its
        // contact there; one that fits both faces is the round built.
        Err(_)
            if auto
                && let Some(shape) =
                    auto_round(model, solid, radius, edges, follow_tangent, overflow)? =>
        {
            Ok(shape)
        }
        Err(refused) => Err(refusal(
            "fillet",
            radius,
            model,
            &chain,
            refused.culprits,
            refused.error,
            |m, picked| {
                fillet_reading(m, solid, &pick(picked), corner, overflow, radius)
                    .map(|read| read.map(|r| r / radius))
            },
            |m, picked, share| {
                round(m, solid, &pick(picked), radius * share, corner, overflow).map(|_| ())
            },
        )?),
    }
}

/// A round whose radius runs along the selected edges, taken as one run
/// end to end: `start` at the run's start, `variable.end` at its end and
/// the radii between at their shares of its length. The run starts at the
/// free end of the first edge found at one (the first edge on a loop), or
/// at the other end with `variable.reversed`.
pub fn variable_fillet(
    model: &mut Model,
    solid: &Shape,
    start: f64,
    variable: &kernel_api::VariableRadius,
    edges: &EdgeSelection,
    follow_tangent: bool,
    overflow: Overflow,
) -> Result<Shape, String> {
    let run = variable_run(model, solid, variable, edges, follow_tangent)?;
    let law = radius_law(start, variable);
    let request = BlendRequest::new()
        .chain(run, BlendSection::RoundLaw(law))
        .overflow(kernel_overflow(overflow));
    match request.build(model, solid, tol()) {
        Ok(built) => {
            crate::naming::record(&built.history);
            Ok(built.shape)
        }
        Err(ogeom::core::OgeomError::Cancelled) => Err("variable fillet failed: cancelled".into()),
        Err(e) => {
            let mut message = format!("variable fillet failed: {e}");
            // The largest scale of every radius that builds, read by the
            // kernel's own builds of the law under its overflow options.
            let scale = request.largest(model, solid, Vary::Scale, 1.0, tol());
            if let Ok(Some(scale)) = scale
                && scale < 1.0
            {
                let percent = (scale * 1000.0).floor() / 10.0;
                message.push_str(&format!("; its radii fit at {percent} % of their size"));
            }
            Err(message)
        }
    }
}

/// A variable fillet's edges as the run its law goes along.
fn variable_run(
    model: &mut Model,
    solid: &Shape,
    variable: &kernel_api::VariableRadius,
    edges: &EdgeSelection,
    follow_tangent: bool,
) -> Result<Vec<Shape>, String> {
    let chain = edge_chain(model, solid, edges, follow_tangent, "fillet")?;
    let run = edge_run(model, &chain)?;
    Ok(if variable.reversed {
        run.iter().rev().map(Shape::reversed).collect()
    } else {
        run
    })
}

/// The kernel's law for a variable fillet starting at `start`: its points
/// the start, the radii between in the order of their places, the end.
fn radius_law(start: f64, variable: &kernel_api::VariableRadius) -> ogeom::fillet::RadiusLaw {
    if variable.between.is_empty() {
        ogeom::fillet::RadiusLaw::Linear {
            start,
            end: variable.end,
        }
    } else {
        let mut points = vec![(0.0, start)];
        points.extend(variable.between.iter().map(|[at, radius]| (*at, *radius)));
        points.push((1.0, variable.end));
        ogeom::fillet::RadiusLaw::Points(points)
    }
}

/// The largest value the radius `at` of a variable fillet `op` builds at
/// on `solid`, the others held, counted as [`kernel_api::SolidOp::law_radii`]
/// counts them: the kernel's reading, confirmed by its builds of the whole
/// law under the op's overflow options. `None` where every value short of
/// the solid's diagonal builds, where none does, or for any other op.
pub fn law_limit(model: &Model, solid: &Shape, op: &kernel_api::SolidOp, at: usize) -> Option<f64> {
    let kernel_api::SolidOp::Fillet {
        radius,
        edges,
        follow_tangent,
        variable: Some(variable),
        overflow,
        ..
    } = op
    else {
        return None;
    };
    let span =
        crate::tess::guaranteed_bounds(model, solid).map(|(lo, hi)| (hi - lo).magnitude())?;
    let run = variable_run(&mut model.clone(), solid, variable, edges, *follow_tangent).ok()?;
    let law = radius_law(*radius, variable);
    let limit = BlendRequest::new()
        .chain(run, BlendSection::RoundLaw(law))
        .overflow(kernel_overflow(*overflow))
        .limit(model, solid, Vary::Law(LawStation::Point(at)), span, tol())
        .ok()?;
    // A bound that builds leaves the radius free.
    limit.refused?;
    limit.size
}

/// `chain`'s edges as one run end to end, each the way the run goes, as
/// the kernel orders them: an open run starting at the end the first of
/// `chain` to stand at one lies at, a loop from the first edge. Refused
/// where the edges branch or make more than one run.
fn edge_run(model: &Model, chain: &[Shape]) -> Result<Vec<Shape>, String> {
    let run = ogeom::algo::order_edges(model, chain, tol())
        .map_err(|e| format!("a variable fillet takes one run of edges end to end: {e}"))?;
    let (Some(head), Some(tail)) = (run.first(), run.last()) else {
        return Ok(run);
    };
    let ends = |e: &Shape| ogeom::algo::edge_vertices(model, e).ok().flatten();
    let open = match (ends(head), ends(tail)) {
        (Some((start, _)), Some((_, finish))) => !start.is_same(&finish),
        _ => true,
    };
    let starts_at_tail = open
        && run.len() > 1
        && chain
            .iter()
            .find(|e| e.is_same(head) || e.is_same(tail))
            .is_some_and(|e| e.is_same(tail));
    Ok(if starts_at_tail {
        run.iter().rev().map(Shape::reversed).collect()
    } else {
        run
    })
}

/// The kernel's spelling of how a fillet closes its corners.
fn kernel_corner(corner: FilletCorner) -> ogeom::fillet::FilletCorner {
    match corner {
        FilletCorner::Setback => ogeom::fillet::FilletCorner::Setback,
        FilletCorner::RollingBall => ogeom::fillet::FilletCorner::Rolling,
    }
}

/// The kernel's spelling of what a blend does where it reaches other
/// geometry.
fn kernel_overflow(overflow: Overflow) -> ogeom::fillet::Overflow {
    let mut kernel = ogeom::fillet::Overflow::default();
    kernel.blend_into_round = overflow.blend_into_round;
    kernel.hold_edge = overflow.hold_edge;
    kernel.hold_edge_at_end = overflow.hold_edge_at_end;
    kernel.trim_through = overflow.trim_through;
    kernel.narrow_blend_made = overflow.narrow_blend_made;
    kernel.narrow_whole_face = overflow.narrow_whole_face;
    kernel.narrow_partial_face = overflow.narrow_partial_face;
    kernel
}

/// The rounds of `edges` at `radius`, closed as `corner` says, reaching
/// other geometry as `overflow` says.
fn rounds(
    edges: &[Shape],
    radius: f64,
    corner: ogeom::fillet::FilletCorner,
    overflow: Overflow,
) -> BlendRequest {
    BlendRequest::new()
        .round(edges.iter().cloned(), radius)
        .round_corner(corner)
        .overflow(kernel_overflow(overflow))
}

/// The rounds of `edges` at `radius` built on `solid`.
fn round(
    model: &mut Model,
    solid: &Shape,
    edges: &[Shape],
    radius: f64,
    corner: ogeom::fillet::FilletCorner,
    overflow: Overflow,
) -> ogeom::core::OgeomResult<ogeom::algo::Built> {
    rounds(edges, radius, corner, overflow).build(model, solid, tol())
}

/// The bevels `specs`, a vertex of three or more closed as `corner`
/// says, reaching other geometry as `overflow` says.
fn bevels(
    specs: &[(Shape, Chamfer)],
    corner: ogeom::fillet::ChamferCorner,
    overflow: Overflow,
) -> BlendRequest {
    specs
        .iter()
        .fold(BlendRequest::new(), |request, (edge, spec)| {
            request.edge(edge.clone(), spec.clone())
        })
        .chamfer_corner(corner)
        .overflow(kernel_overflow(overflow))
}

/// The bevels `specs` built on `solid`.
fn bevel(
    model: &mut Model,
    solid: &Shape,
    specs: &[(Shape, Chamfer)],
    corner: ogeom::fillet::ChamferCorner,
    overflow: Overflow,
) -> ogeom::core::OgeomResult<ogeom::algo::Built> {
    bevels(specs, corner, overflow).build(model, solid, tol())
}

/// An automatic round of one edge too wide for a face beside it: each
/// contact `radius` from the edge, or as far as its face goes, the round
/// elliptical between them. `None` where the round fits both faces or
/// takes more than one edge, for the round of one radius to build.
fn auto_round(
    model: &mut Model,
    solid: &Shape,
    radius: f64,
    edges: &EdgeSelection,
    follow_tangent: bool,
    overflow: Overflow,
) -> Result<Option<Shape>, String> {
    let chain = edge_chain(model, solid, edges, follow_tangent, "fillet")?;
    let [edge] = chain.as_slice() else {
        return Ok(None);
    };
    let face = adjacent_face(model, solid, edge, false)?;
    let [on_face, on_other] =
        side_limits(model, solid, edge, &face).map(|most| radius.min(most.unwrap_or(radius)));
    if on_face >= radius && on_other >= radius {
        return Ok(None);
    }
    let round = BlendSection::RoundDistances {
        face,
        on_face,
        on_other,
        profile: ogeom::fillet::RoundProfile::Elliptical,
    };
    let built = BlendRequest::new()
        .edge(edge.clone(), round)
        .overflow(kernel_overflow(overflow))
        .build(model, solid, tol())
        .map_err(|e| format!("fillet failed: {e}"))?;
    crate::naming::record(&built.history);
    Ok(Some(built.shape))
}

/// How far a round's contact goes on `face`, then on the edge's other
/// face, before running off it.
fn side_limits(model: &Model, solid: &Shape, edge: &Shape, face: &Shape) -> [Option<f64>; 2] {
    let round = |on_face, on_other| {
        let section = BlendSection::RoundDistances {
            face: face.clone(),
            on_face,
            on_other,
            profile: ogeom::fillet::RoundProfile::Elliptical,
        };
        BlendRequest::new().edge(edge.clone(), section)
    };
    sides_reach(model, solid, [round(1.0, SLIVER), round(SLIVER, 1.0)])
}

/// How far a bevel's leg goes on `face`, then on the edge's other face,
/// before running off it.
fn chamfer_side_limits(
    model: &Model,
    solid: &Shape,
    edge: &Shape,
    face: &Shape,
) -> [Option<f64>; 2] {
    let legs = |on_face, on_other| Chamfer::Distances {
        face: face.clone(),
        on_face,
        on_other,
    };
    let legs = [legs(1.0, SLIVER), legs(SLIVER, 1.0)];
    sides_reach(
        model,
        solid,
        legs.map(|spec| BlendRequest::new().edge(edge.clone(), spec)),
    )
}

/// The other face's distance while one face's own reach is read.
const SLIVER: f64 = 1e-5;

/// Each face's own reach, the scale of two distances at which a contact
/// first leaves its face (the seat the kernel's limit reading starts
/// from, not the size that builds: a bevel past its face rolls over as a
/// notch and builds), `sizings` the two read with the other face's
/// distance kept at a sliver, so only its own face stops it. Read from the
/// seats alone, building nothing. `None` where it runs on past the solid's
/// size or the kernel cannot read it.
fn sides_reach(model: &Model, solid: &Shape, sizings: [BlendRequest; 2]) -> [Option<f64>; 2] {
    let Some(span) =
        crate::tess::guaranteed_bounds(model, solid).map(|(lo, hi)| (hi - lo).magnitude())
    else {
        return [None, None];
    };
    sizings.map(|sizing| {
        sizing
            .seat_reading(model, solid, Vary::Scale, span, tol())
            .ok()
            .flatten()
            .filter(|scale| *scale < span * (1.0 - 1e-9))
    })
}

/// The faces beside a round's edges as its drag handles read them, at
/// its first edge: where on the edge, which way each face runs from it,
/// and how far each contact goes, the least over the round's edges.
/// `flip` puts the edge's other face first, as the round's first distance
/// does. An automatic round reads one edge, the only one it takes, and is
/// `None` for more.
fn round_sides(
    model: &mut Model,
    solid: &Shape,
    edges: &EdgeSelection,
    follow_tangent: bool,
    flip: bool,
    auto: bool,
) -> Option<kernel_api::RoundSides> {
    let chain = edge_chain(model, solid, edges, follow_tangent, "fillet").ok()?;
    if auto && chain.len() != 1 {
        return None;
    }
    let faces = reference_faces(model, solid, &chain, flip).ok()?;
    let limits: Vec<[Option<f64>; 2]> = chain
        .iter()
        .zip(&faces)
        .map(|(edge, face)| side_limits(model, solid, edge, face))
        .collect();
    let least = |i: usize| limits.iter().filter_map(|l| l[i]).reduce(f64::min);
    edge_sides(
        model,
        solid,
        chain.first()?,
        faces.first()?,
        [least(0), least(1)],
    )
}

/// The faces beside `edge`, `face` first, as drag handles read them: a
/// point on the edge, the way each face runs from it, and `limits`.
fn edge_sides(
    model: &mut Model,
    solid: &Shape,
    edge: &Shape,
    face: &Shape,
    limits: [Option<f64>; 2],
) -> Option<kernel_api::RoundSides> {
    let other = faces_of_edge(model, solid, edge)
        .ok()?
        .into_iter()
        .find(|f| !f.is_same(face))?;
    let probe = failing_edge(model, edge, [0, 0], 0, 1, String::new()).probe;
    let (at, along) = (point(probe.point), vector(probe.direction));
    let mut sides = Vec::with_capacity(2);
    for (side, largest) in [(face, limits[0]), (&other, limits[1])] {
        let (_, normal) = crate::probe::outward_at(model, side, at).ok()?;
        let across = normal.cross(along);
        let length = across.magnitude();
        if length < 1e-9 {
            return None;
        }
        let across = across * (1.0 / length);
        // Of the two ways square to the edge, the one staying on the face.
        let off = |sign: f64| {
            distance_to(model, at + across * (0.01 * sign), side).unwrap_or(f64::INFINITY)
        };
        let direction = if off(1.0) <= off(-1.0) {
            across
        } else {
            -across
        };
        sides.push(kernel_api::RoundSide {
            direction: array(direction),
            largest,
        });
    }
    Some(kernel_api::RoundSides {
        at: array(at),
        sides: [sides[0], sides[1]],
    })
}

/// A chamfer's sides, for two distances or an automatic size: each face's
/// limit the least over the chamfer's edges, the faces read at its first
/// edge; and its first size at the limit: two distances' first face's,
/// an automatic size's where every face of every edge has run out
/// (`None` where one never does).
fn chamfer_sides(
    model: &mut Model,
    solid: &Shape,
    spec: &ChamferSpec,
    flip: bool,
    edges: &EdgeSelection,
    follow_tangent: bool,
    overflow: Overflow,
) -> Option<(Option<f64>, Option<kernel_api::RoundSides>)> {
    let chain = edge_chain(model, solid, edges, follow_tangent, "chamfer").ok()?;
    let faces = match spec {
        ChamferSpec::Auto { .. } => chain
            .iter()
            .map(|edge| adjacent_face(model, solid, edge, false))
            .collect::<Result<Vec<_>, _>>()
            .ok()?,
        _ => reference_faces(model, solid, &chain, flip).ok()?,
    };
    let limits: Vec<[Option<f64>; 2]> = chain
        .iter()
        .zip(&faces)
        .map(|(edge, face)| chamfer_side_limits(model, solid, edge, face))
        .collect();
    let least = |i: usize| limits.iter().filter_map(|l| l[i]).reduce(f64::min);
    let (first, second) = (least(0), least(1));
    let largest = match spec {
        ChamferSpec::Auto { .. } => {
            let every: Vec<Option<f64>> = limits.iter().flatten().copied().collect();
            if every.iter().all(Option::is_none) {
                largest_size(
                    model,
                    solid,
                    &auto_as_equal(spec, flip, edges, follow_tangent, overflow),
                )
            } else if every.iter().any(Option::is_none) {
                None
            } else {
                every.into_iter().flatten().reduce(f64::max)
            }
        }
        _ => first,
    };
    let sides = edge_sides(model, solid, &chain[0], &faces[0], [first, second]);
    Some((largest, sides))
}

/// An automatic chamfer read as the equal-distance one it is while no
/// face runs out.
fn auto_as_equal(
    spec: &ChamferSpec,
    flip: bool,
    edges: &EdgeSelection,
    follow_tangent: bool,
    overflow: Overflow,
) -> kernel_api::SolidOp {
    let distance = match spec {
        ChamferSpec::Auto { distance } => *distance,
        _ => 0.0,
    };
    kernel_api::SolidOp::Chamfer {
        spec: ChamferSpec::EqualDistance { distance },
        flip,
        edges: edges.clone(),
        follow_tangent,
        corner: Default::default(),
        overflow,
    }
}

/// The kernel's section for `profile`.
fn profile(profile: RoundProfile) -> ogeom::fillet::RoundProfile {
    match profile {
        RoundProfile::Elliptical => ogeom::fillet::RoundProfile::Elliptical,
        RoundProfile::Conic { rho } => ogeom::fillet::RoundProfile::Conic(rho),
    }
}

/// The refusal of an op over `chain` the kernel refused with `error`,
/// naming the edges that fail: `blamed`, the culprits the kernel's checked
/// build names (the edges its error describes, by index into `chain`),
/// each with the request's reason (a request of one edge names it). Then the largest
/// share of the size at which the whole request builds, and each edge
/// failing alone on its own: the share `largest` reads from the kernel,
/// confirmed by its own builds of the request, and not told where the
/// kernel cannot read it. The whole request's is the least of its failing
/// edges' (alone, or together where more than one is named) where it
/// builds there (`build`, the edges by index at a share of the asked
/// size), and is read for the whole request only where it does not.
/// Every try runs on its own copy of `model`. A long chain is not sized,
/// and a cancelled try cancels.
#[allow(clippy::too_many_arguments)]
fn refusal(
    what: &str,
    size: f64,
    model: &Model,
    chain: &[Shape],
    blamed: Vec<usize>,
    error: ogeom::core::OgeomError,
    largest: impl Fn(&Model, &[usize]) -> Option<Option<f64>>,
    build: impl Fn(&mut Model, &[usize], f64) -> ogeom::core::OgeomResult<()>,
) -> Result<Refusal, String> {
    if matches!(error, ogeom::core::OgeomError::Cancelled) {
        return Err(format!("{what} failed: {error}"));
    }
    let sized_whole = chain.len() <= SIZED_EDGES;
    let attempt = |picked: &[usize], share: f64| -> Result<bool, String> {
        crate::progress::checkpoint()?;
        let mut scratch = model.clone();
        match build(&mut scratch, picked, share) {
            Ok(()) => Ok(true),
            Err(ogeom::core::OgeomError::Cancelled) => Err("cancelled".into()),
            Err(_) => Ok(false),
        }
    };
    let mut blamed: Vec<usize> = blamed.into_iter().filter(|&i| i < chain.len()).collect();
    if blamed.is_empty() && chain.len() == 1 {
        blamed.push(0);
    }
    blamed.sort_unstable();
    blamed.dedup();
    let failing: Vec<(usize, String)> = blamed.iter().map(|&i| (i, error.to_string())).collect();
    let alone = match blamed[..] {
        [only] => Some(only),
        _ => None,
    };
    let sized = |picked: &[usize]| -> Result<Option<f64>, String> {
        match largest(model, picked) {
            Some(Some(share)) if share < 1.0 => Ok(Some(share)),
            // None fits, the kernel cannot read it, or it reads that the
            // asked size builds, which it did not.
            _ => Ok(None),
        }
    };
    let every: Vec<usize> = (0..chain.len()).collect();
    let mut fits_alone: Vec<(usize, f64)> = Vec::new();
    if chain.len() > 1
        && let Some(i) = alone
        && let Some(share) = sized(&[i])?
    {
        fits_alone.push((i, share));
    }
    // The whole request takes no more than the one edge named does, or
    // the edges named together where there are more: where it builds
    // at the least of theirs, one build answers what a reading of the
    // whole request would.
    let failing_edges: Vec<usize> = failing.iter().map(|(i, _)| *i).collect();
    let least_alone = match fits_alone.iter().map(|(_, share)| *share).reduce(f64::min) {
        None if sized_whole && !failing_edges.is_empty() && failing_edges.len() < chain.len() => {
            sized(&failing_edges)?
        }
        least => least,
    };
    let fits = match least_alone {
        _ if !sized_whole => None,
        Some(share) if attempt(&every, share)? => Some(share),
        _ => sized(&every)?,
    };
    if chain.len() == 1
        && let Some(share) = fits
    {
        fits_alone.push((0, share));
    }
    let of = chain.len();
    let names = crate::naming::current_edge_faces(model, chain);
    let edges: Vec<kernel_api::FailingEdge> = chain
        .iter()
        .zip(&names)
        .enumerate()
        .map(|(index, (edge, faces))| failing_edge(model, edge, *faces, index, of, String::new()))
        .collect();
    let request: Vec<kernel_api::EdgeProbe> = edges.iter().map(|e| e.probe).collect();
    let failing: Vec<kernel_api::FailingEdge> = failing
        .into_iter()
        .map(|(index, reason)| kernel_api::FailingEdge {
            reason,
            fits: fits_alone
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, share)| *share),
            ..edges[index].clone()
        })
        .collect();
    let mut message = if failing.is_empty() {
        format!("{what} failed: {error}")
    } else {
        format!("{what} failed: {}", failing_list(&failing))
    };
    if let Some(share) = fits {
        message.push_str(&format!("; {:.2} mm fits every edge", size * share));
    }
    Ok(Refusal {
        message,
        edges: kernel_api::EdgeRefusal {
            request,
            failing,
            fits,
        },
    })
}

/// "edge 3 of 12: why", the edges one reason refuses listed together:
/// "edges 1, 2 of 12: why".
fn failing_list(failing: &[kernel_api::FailingEdge]) -> String {
    let mut reasons: Vec<(&str, Vec<usize>, usize)> = Vec::new();
    for f in failing {
        match reasons.iter_mut().find(|(r, _, _)| *r == f.reason) {
            Some((_, edges, _)) => edges.push(f.index + 1),
            None => reasons.push((&f.reason, vec![f.index + 1], f.of)),
        }
    }
    reasons
        .into_iter()
        .map(|(reason, edges, of)| {
            let listed: Vec<String> = edges.iter().map(usize::to_string).collect();
            let noun = if edges.len() == 1 { "edge" } else { "edges" };
            format!("{noun} {} of {of}: {reason}", listed.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The point halfway along a polyline by length, and the way it runs there.
fn halfway(points: &[[f64; 3]]) -> Option<([f64; 3], [f64; 3])> {
    let span = |a: [f64; 3], b: [f64; 3]| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let length = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let total: f64 = points.windows(2).map(|w| length(span(w[0], w[1]))).sum();
    let mut left = total / 2.0;
    for w in points.windows(2) {
        let d = span(w[0], w[1]);
        let l = length(d);
        if l > 0.0 && left <= l {
            let t = left / l;
            let point = [w[0][0] + d[0] * t, w[0][1] + d[1] * t, w[0][2] + d[2] * t];
            return Some((point, d));
        }
        left -= l;
    }
    None
}

/// A failing edge as the app is told of it: where it lies, a pick that
/// names it, and the kernel's reason.
fn failing_edge(
    model: &Model,
    edge: &Shape,
    faces: [kernel_api::TopoName; 2],
    index: usize,
    of: usize,
    reason: String,
) -> kernel_api::FailingEdge {
    let points: Vec<[f64; 3]> = ogeom::mesh::Deflection::with_chord(0.01)
        .ok()
        .and_then(|d| ogeom::mesh::polyline_of_edge(model, edge, d, tol()).ok())
        .unwrap_or_default()
        .into_iter()
        .map(array)
        .collect();
    let probe = halfway(&points)
        .map(|(point, direction)| kernel_api::EdgeProbe {
            point,
            direction,
            faces,
        })
        .unwrap_or_default();
    kernel_api::FailingEdge {
        index,
        of,
        probe,
        points,
        reason,
        fits: None,
    }
}

/// The largest radius up to `up_to` at which a round of `edges` closed as
/// `corner` says and reaching other geometry as `overflow` says builds:
/// the kernel's reading, confirmed by its own builds of the request, the
/// inner `None` where none builds. `None` where the kernel cannot read it.
fn fillet_reading(
    model: &Model,
    solid: &Shape,
    edges: &[Shape],
    corner: ogeom::fillet::FilletCorner,
    overflow: Overflow,
    up_to: f64,
) -> Option<Option<f64>> {
    // At a radius of one the reading's scale is the radius.
    rounds(edges, 1.0, corner, overflow)
        .largest(model, solid, Vary::Scale, up_to, tol())
        .ok()
}

/// The largest share up to `up_to` of the bevels `specs` asks, each taken
/// that share of the way, at which they build together closed as `corner`
/// says and reaching other geometry as `overflow` says: the kernel's
/// reading, confirmed by its builds of the whole request, the inner `None`
/// where none builds. `None` where the kernel cannot read it.
fn chamfer_reading(
    model: &Model,
    solid: &Shape,
    specs: &[(Shape, Chamfer)],
    corner: ogeom::fillet::ChamferCorner,
    overflow: Overflow,
    up_to: f64,
) -> Option<Option<f64>> {
    let specs = one_measure(model, solid, specs)?;
    bevels(&specs, corner, overflow)
        .largest(model, solid, Vary::Scale, up_to, tol())
        .ok()
}

/// `specs` spelled so that one measure scales them all, as the kernel
/// reads several bevels. Bevels of
/// one spelling share it (the distance, or the scale of two distances);
/// an automatic chamfer mixing equal bevels with bevels of two distances
/// takes each equal one as two equal distances. `None` where the
/// spellings cannot share one (an angle among others).
fn one_measure(
    model: &Model,
    solid: &Shape,
    specs: &[(Shape, Chamfer)],
) -> Option<Vec<(Shape, Chamfer)>> {
    let measure = |spec: &Chamfer| match spec {
        Chamfer::Symmetric(d) => *d,
        Chamfer::Distances { .. } => 1.0,
        Chamfer::Angle { distance, .. } => *distance,
    };
    let (_, first) = specs.first()?;
    let per = measure(first);
    let same_kind = |spec: &Chamfer| std::mem::discriminant(spec) == std::mem::discriminant(first);
    if specs
        .iter()
        .all(|(_, spec)| same_kind(spec) && (measure(spec) - per).abs() <= per * 1e-12)
    {
        return Some(specs.to_vec());
    }
    specs
        .iter()
        .map(|(edge, spec)| {
            let spec = match spec {
                Chamfer::Symmetric(d) => Chamfer::Distances {
                    face: adjacent_face(model, solid, edge, false).ok()?,
                    on_face: *d,
                    on_other: *d,
                },
                Chamfer::Distances { .. } => spec.clone(),
                Chamfer::Angle { .. } => return None,
            };
            Some((edge.clone(), spec))
        })
        .collect::<Option<Vec<_>>>()
}

/// The kernel's spelling of how a chamfer closes its corners.
fn kernel_chamfer_corner(corner: ChamferCorner) -> ogeom::fillet::ChamferCorner {
    match corner {
        ChamferCorner::Point => ogeom::fillet::ChamferCorner::Point,
        ChamferCorner::Facet => ogeom::fillet::ChamferCorner::Facet,
    }
}
/// `chamfer` with its distances taken `share` of the way.
fn scaled(chamfer: &Chamfer, share: f64) -> Chamfer {
    match chamfer {
        Chamfer::Symmetric(d) => Chamfer::Symmetric(d * share),
        Chamfer::Distances {
            face,
            on_face,
            on_other,
        } => Chamfer::Distances {
            face: face.clone(),
            on_face: on_face * share,
            on_other: on_other * share,
        },
        Chamfer::Angle {
            face,
            distance,
            angle,
        } => Chamfer::Angle {
            face: face.clone(),
            distance: distance * share,
            angle: *angle,
        },
    }
}

/// Round between the two faces of `solid` the probes name, which need
/// share no edge.
pub fn blend(
    model: &mut Model,
    solid: &Shape,
    radius: f64,
    faces: &[kernel_api::FaceProbe; 2],
) -> Result<Shape, String> {
    let [a, b] = faces;
    let first = face_named_or_nearest(model, solid, Some(a.name).filter(|n| *n != 0), a.point)?;
    let second = face_named_or_nearest(model, solid, Some(b.name).filter(|n| *n != 0), b.point)?;
    if first.is_same(&second) {
        return Err("a fillet between faces needs two different faces".into());
    }
    ogeom::fillet::blend_faces(model, solid, &first, &second, radius, tol())
        .map(|built| {
            crate::naming::record(&built.history);
            built.shape
        })
        .map_err(|e| format!("fillet between faces failed: {e}"))
}

/// The edges of `solid` the probes name, each once. A pick names the
/// nearest edge within reach that runs its way; one with none fails the
/// selection.
fn chain_of(
    model: &mut Model,
    solid: &Shape,
    (probes, picked): (Vec<Probe>, bool),
) -> Result<Vec<Shape>, String> {
    let reach = if picked {
        crate::probe::Reach::Pick
    } else {
        crate::probe::Reach::Any
    };
    let edges = explore_unique(model, solid, ShapeType::Edge)
        .map_err(|e| format!("exploring the solid failed: {e}"))?;
    let mut chain: Vec<Shape> = Vec::with_capacity(probes.len());
    for probe in probes {
        if let Some(edge) = crate::naming::find_edge(model, solid, probe.faces, probe.point) {
            if !chain.iter().any(|e| e.is_same(&edge)) {
                chain.push(edge);
            }
            continue;
        }
        let mut near: Vec<(f64, Shape)> = edges
            .iter()
            .filter_map(|e| distance_to(model, probe.point, e).map(|d| (d, e.clone())))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let p = probe.point;
        let Some(&(nearest, _)) = near.first() else {
            return Err("the solid has no edges".into());
        };
        let lost = crate::probe::names_lost(!probe.faces.contains(&0));
        let reach = crate::probe::position_reach(model, solid, reach, lost);
        if nearest > reach {
            return Err(if lost {
                crate::probe::lost_too_far("edge", p, nearest, reach)
            } else {
                format!(
                    "no edge near the pick at ({:.3}, {:.3}, {:.3}): the nearest is {nearest:.3} mm away",
                    p.x, p.y, p.z
                )
            });
        }
        let found = near
            .into_iter()
            .take_while(|(d, _)| *d <= reach)
            .find(|(d, edge)| match probe.along {
                Some(along) => runs_along(model, edge, p, along, *d),
                None => true,
            });
        let Some((distance, edge)) = found else {
            let a = probe.along.unwrap_or(Vector::new(0.0, 0.0, 0.0));
            return Err(format!(
                "no edge near the pick at ({:.3}, {:.3}, {:.3}) runs along ({:.3}, {:.3}, {:.3})",
                p.x, p.y, p.z, a.x, a.y, a.z
            ));
        };
        if lost {
            crate::probe::note_found_by_position("edge", p, distance);
        }
        if !chain.iter().any(|e| e.is_same(&edge)) {
            chain.push(edge);
        }
    }
    Ok(chain)
}

/// An end of an edge, placed: the way the edge's curve runs there and
/// the vertex it stands at.
struct EdgeEnd {
    along: Vector,
    vertex: Option<Shape>,
}

impl EdgeEnd {
    /// Whether this end and `other` stand at one vertex.
    fn meets(&self, other: &EdgeEnd) -> bool {
        matches!((&self.vertex, &other.vertex), (Some(v), Some(w)) if v.is_same(w))
    }
}

/// An edge's two ends, placed, each at the nearer of the edge's vertices.
/// A degenerate edge, or one with no curve, has none.
fn edge_ends(model: &Model, edge: &Shape) -> Option<[EdgeEnd; 2]> {
    let placed = edge_samples(model, edge, &[0.0, 1.0])?;
    let vertices: Vec<(Shape, Point)> = ogeom::algo::edge_vertices(model, edge)
        .ok()
        .flatten()
        .map(|(first, last)| vec![first, last])
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            let Some(NodeData::Vertex(data)) = model.node(&v).map(|n| n.data()) else {
                return None;
            };
            let point = v.transform(model.datums()).ok()?.apply(data.point);
            Some((v, point))
        })
        .collect();
    let end = |(at, along): (Point, Vector)| EdgeEnd {
        along,
        vertex: vertices
            .iter()
            .min_by(|a, b| at.distance(a.1).total_cmp(&at.distance(b.1)))
            .map(|(v, _)| v.clone()),
    };
    Some([end(placed[0]), end(placed[1])])
}

/// Points of `edge` at each fraction of its curve's range (0 its start,
/// 1 its end), placed, each with the way the curve runs there. A
/// degenerate edge, or one with no curve, has none.
fn edge_samples(model: &Model, edge: &Shape, fractions: &[f64]) -> Option<Vec<(Point, Vector)>> {
    let Some(NodeData::Edge(data)) = model.node(edge).map(|n| n.data()) else {
        return None;
    };
    if data.degenerate {
        return None;
    }
    let Some(EdgeRepr::Curve3d {
        curve,
        location,
        range,
    }) = data.curve3d()
    else {
        return None;
    };
    let geometry = model.geometry().curve(*curve)?;
    let local = location.composed(model.datums()).ok()?;
    let placed = edge.transform(model.datums()).ok()?;
    fractions
        .iter()
        .map(|f| {
            let u = range.0 + (range.1 - range.0) * f;
            let point = geometry.point_at(u, tol()).ok()?;
            let along = geometry.d1_at(u, tol()).ok()?;
            Some((
                placed.apply(local.apply(point)),
                placed.apply_vector(local.apply_vector(along)),
            ))
        })
        .collect()
}

/// Whether two ways run along one line, either way round, within the
/// kernel's tangent chain angle.
fn parallel(a: Vector, b: Vector) -> bool {
    let (la, lb) = (a.magnitude(), b.magnitude());
    la > 1e-12 && lb > 1e-12 && a.cross(b).magnitude() <= TANGENT_CHAIN_ANGLE.sin() * la * lb
}

/// `chain` and every edge of `solid` reached from it through vertices
/// where two edges meet tangentially, the kernel's tangent chain: a picked
/// side of a rounded corner brings the round and the side past it, and
/// stops where the outline turns a corner. It runs on through a vertex
/// where two edges meet back to back, and through one where both edges'
/// creases fade (each one's two faces turning tangent there, as the seam
/// between two equal drums does at its poles), whatever the angle between
/// them. An edge with no crease anywhere (a round meeting a flat face
/// tangentially) never fades.
pub(crate) fn tangent_chain(
    model: &Model,
    solid: &Shape,
    chain: Vec<Shape>,
) -> Result<Vec<Shape>, String> {
    let rules = ChainRules {
        through_fading: true,
        through_cusps: true,
        ..ChainRules::new(TANGENT_CHAIN_ANGLE)
    };
    tangent_chain_with(model, solid, &chain, rules, tol())
        .map_err(|e| format!("following the tangent chain failed: {e}"))
}

#[allow(clippy::too_many_arguments, reason = "the chamfer op's own fields")]
pub fn chamfer(
    model: &mut Model,
    solid: &Shape,
    spec: &ChamferSpec,
    flip: bool,
    edges: &EdgeSelection,
    follow_tangent: bool,
    corner: ChamferCorner,
    overflow: Overflow,
) -> Result<Shape, Refusal> {
    let asked = match spec {
        ChamferSpec::EqualDistance { distance }
        | ChamferSpec::Auto { distance }
        | ChamferSpec::DistanceAngle { distance, .. } => *distance,
        ChamferSpec::TwoDistances { distance1, .. } => *distance1,
    };
    let chain = edge_chain(model, solid, edges, follow_tangent, "chamfer")?;
    let specs = chamfer_specs(model, solid, spec, flip, chain)?;
    let edges: Vec<Shape> = specs.iter().map(|(edge, _)| edge.clone()).collect();
    let kernel_corner = kernel_chamfer_corner(corner);
    let largest = |m: &Model, picked: &[usize]| {
        let picked: Vec<(Shape, Chamfer)> = picked.iter().map(|&i| specs[i].clone()).collect();
        chamfer_reading(m, solid, &picked, kernel_corner, overflow, 1.0)
    };
    let picked_at = |picked: &[usize], share: f64| -> Vec<(Shape, Chamfer)> {
        picked
            .iter()
            .map(|&i| (specs[i].0.clone(), scaled(&specs[i].1, share)))
            .collect()
    };
    let error = match bevel(model, solid, &specs, kernel_corner, overflow) {
        Ok(built) => {
            crate::naming::record(&built.history);
            return Ok(built.shape);
        }
        Err(error) => error,
    };
    // The checked build, on a copy, names the specs a refusal concerns.
    let blamed = match error {
        ogeom::core::OgeomError::Cancelled => Vec::new(),
        _ => bevels(&specs, kernel_corner, overflow)
            .build_checked(&mut model.clone(), solid, tol())
            .err()
            .map(|refused| refused.culprits)
            .unwrap_or_default(),
    };
    Err(refusal(
        "chamfer",
        asked,
        model,
        &edges,
        blamed,
        error,
        largest,
        |m, picked, share| {
            bevel(m, solid, &picked_at(picked, share), kernel_corner, overflow).map(|_| ())
        },
    )?)
}

/// The edges of `solid` a fillet or chamfer (`what`) takes: the selected
/// ones and, with `follow_tangent`, the edges running on from them
/// tangentially.
fn edge_chain(
    model: &mut Model,
    solid: &Shape,
    edges: &EdgeSelection,
    follow_tangent: bool,
    what: &str,
) -> Result<Vec<Shape>, String> {
    let chain = selected_edges(model, solid, edges)?;
    if chain.is_empty() {
        return Err(format!("{what} selection matches no edges"));
    }
    if follow_tangent {
        return tangent_chain(model, solid, chain);
    }
    Ok(chain)
}

/// Each edge of `chain` with the bevel `spec` asks of it, measured from
/// the face `flip` chooses.
fn chamfer_specs(
    model: &mut Model,
    solid: &Shape,
    spec: &ChamferSpec,
    flip: bool,
    chain: Vec<Shape>,
) -> Result<Vec<(Shape, Chamfer)>, String> {
    let faces = match spec {
        ChamferSpec::EqualDistance { .. } | ChamferSpec::Auto { .. } => Vec::new(),
        _ => reference_faces(model, solid, &chain, flip)?,
    };
    let mut specs = Vec::with_capacity(chain.len());
    for (i, edge) in chain.iter().cloned().enumerate() {
        let spec = match spec {
            ChamferSpec::EqualDistance { distance } => Chamfer::Symmetric(*distance),
            ChamferSpec::Auto { distance } => auto_bevel(model, solid, &edge, *distance)?,
            ChamferSpec::TwoDistances {
                distance1,
                distance2,
            } => Chamfer::Distances {
                face: faces[i].clone(),
                on_face: *distance1,
                on_other: *distance2,
            },
            ChamferSpec::DistanceAngle {
                distance,
                angle_deg,
            } => Chamfer::Angle {
                face: faces[i].clone(),
                distance: *distance,
                angle: angle_deg.to_radians(),
            },
        };
        specs.push((edge, spec));
    }
    Ok(specs)
}

/// An automatic bevel of `edge`: `distance` on each face, or as far as a
/// face too narrow for it goes.
fn auto_bevel(
    model: &Model,
    solid: &Shape,
    edge: &Shape,
    distance: f64,
) -> Result<Chamfer, String> {
    let face = adjacent_face(model, solid, edge, false)?;
    let [on_face, on_other] = chamfer_side_limits(model, solid, edge, &face)
        .map(|most| distance.min(most.unwrap_or(distance)));
    Ok(if on_face >= distance && on_other >= distance {
        Chamfer::Symmetric(distance)
    } else {
        Chamfer::Distances {
            face,
            on_face,
            on_other,
        }
    })
}

/// What [`size_limit`] reads: the op's first size at its limit, and the
/// faces beside a round or chamfer of distances at its first edge.
pub type Limits = (Option<f64>, Option<kernel_api::RoundSides>);

pub fn size_limit(model: &Model, solid: &Shape, op: &kernel_api::SolidOp) -> Limits {
    if let kernel_api::SolidOp::Fillet {
        edges,
        follow_tangent,
        distances,
        auto,
        ..
    } = op
        && (distances.is_some() || *auto)
    {
        let flip = distances.is_some_and(|d| d.flip);
        let auto = distances.is_none();
        let sides = round_sides(
            &mut model.clone(),
            solid,
            edges,
            *follow_tangent,
            flip,
            auto,
        );
        if let Some(sides) = sides {
            let [first, second] = sides.sides.map(|side| side.largest);
            // Two distances stop each at its own face; one size grows on
            // until both faces have run out.
            let largest = match (distances.is_some(), first, second) {
                (true, first, _) => first,
                // Neither face runs out: what stops the round is its own.
                (false, None, None) => largest_size(model, solid, op),
                (false, first, second) => first.zip(second).map(|(a, b)| a.max(b)),
            };
            return (largest, Some(sides));
        }
        if distances.is_some() {
            return (None, None);
        }
    }
    if let kernel_api::SolidOp::Chamfer {
        spec: spec @ (ChamferSpec::Auto { .. } | ChamferSpec::TwoDistances { .. }),
        flip,
        edges,
        follow_tangent,
        overflow,
        ..
    } = op
        && let Some(read) = chamfer_sides(
            &mut model.clone(),
            solid,
            spec,
            *flip,
            edges,
            *follow_tangent,
            *overflow,
        )
    {
        return read;
    }
    (largest_size(model, solid, op), None)
}

/// [`size_limit`]'s first size for an op of one size: the largest first
/// size `op`, a fillet or chamfer of one size, builds at on `solid` (a
/// fillet's radius, a chamfer's distance; with two distances, the first at
/// their common scale): the kernel's reading, confirmed by its own builds
/// of the request under its overflow options. `None` where every size
/// short of the solid's diagonal builds, where none does, or for any other
/// op.
fn largest_size(model: &Model, solid: &Shape, op: &kernel_api::SolidOp) -> Option<f64> {
    let span =
        crate::tess::guaranteed_bounds(model, solid).map(|(lo, hi)| (hi - lo).magnitude())?;
    let mut model = model.clone();
    let below_span = |size: f64| (size < span * (1.0 - 1e-9)).then_some(size);
    match op {
        kernel_api::SolidOp::Fillet {
            edges,
            follow_tangent,
            corner,
            variable: None,
            overflow,
            ..
        } => {
            let chain = edge_chain(&mut model, solid, edges, *follow_tangent, "fillet").ok()?;
            let corner = kernel_corner(*corner);
            below_span(fillet_reading(
                &model, solid, &chain, corner, *overflow, span,
            )??)
        }
        kernel_api::SolidOp::Chamfer {
            spec,
            flip,
            edges,
            follow_tangent,
            corner,
            overflow,
        } => {
            let chain = edge_chain(&mut model, solid, edges, *follow_tangent, "chamfer").ok()?;
            let specs = chamfer_specs(&mut model, solid, spec, *flip, chain).ok()?;
            let first = match spec {
                ChamferSpec::EqualDistance { distance }
                | ChamferSpec::Auto { distance }
                | ChamferSpec::DistanceAngle { distance, .. } => *distance,
                ChamferSpec::TwoDistances { distance1, .. } => *distance1,
            };
            if first <= 0.0 {
                return None;
            }
            let corner = kernel_chamfer_corner(*corner);
            let bound = span / first;
            let share = chamfer_reading(&model, solid, &specs, corner, *overflow, bound)??;
            below_span(share * first)
        }
        _ => None,
    }
}
/// One of the two faces sharing the edge; `flip` selects the other.
fn adjacent_face(model: &Model, solid: &Shape, edge: &Shape, flip: bool) -> Result<Shape, String> {
    let unique = faces_of_edge(model, solid, edge)?;
    let idx = usize::from(flip && unique.len() > 1);
    unique
        .into_iter()
        .nth(idx)
        .ok_or_else(|| "the edge borders no face of the solid".to_string())
}

/// The face each edge of `chain` measures its first distance on: the
/// picked edges' as `flip` says, and along a tangent run the face on the
/// same side as the edge it continues, so the distances keep to their
/// faces where the faces change from edge to edge.
fn reference_faces(
    model: &Model,
    solid: &Shape,
    chain: &[Shape],
    flip: bool,
) -> Result<Vec<Shape>, String> {
    let faces: Vec<Vec<Shape>> = chain
        .iter()
        .map(|edge| faces_of_edge(model, solid, edge))
        .collect::<Result<_, _>>()?;
    let ends: Vec<Option<[EdgeEnd; 2]>> = chain.iter().map(|edge| edge_ends(model, edge)).collect();
    let meets = |i: usize, j: usize| match (&ends[i], &ends[j]) {
        (Some(a), Some(b)) => a
            .iter()
            .any(|p| b.iter().any(|q| p.meets(q) && parallel(p.along, q.along))),
        _ => false,
    };
    let mut chosen: Vec<Option<Shape>> = vec![None; chain.len()];
    for seed in 0..chain.len() {
        if chosen[seed].is_some() {
            continue;
        }
        chosen[seed] = Some(adjacent_face(model, solid, &chain[seed], flip)?);
        let mut queue = vec![seed];
        while let Some(i) = queue.pop() {
            let mine = chosen[i].clone().expect("chosen before queued");
            let other = faces[i].iter().find(|f| !f.is_same(&mine)).cloned();
            for j in 0..chain.len() {
                if chosen[j].is_some() || !meets(i, j) {
                    continue;
                }
                let theirs = &faces[j];
                // The same face, or across from the same other face, or
                // the face that runs on from this one across an edge.
                let pick = theirs
                    .iter()
                    .find(|f| f.is_same(&mine))
                    .or_else(|| {
                        other.as_ref().and_then(|other| {
                            theirs
                                .iter()
                                .any(|f| f.is_same(other))
                                .then(|| theirs.iter().find(|f| !f.is_same(other)))
                                .flatten()
                        })
                    })
                    .or_else(|| theirs.iter().find(|f| share_an_edge(model, f, &mine)))
                    .cloned();
                let Some(pick) = pick else { continue };
                chosen[j] = Some(pick);
                queue.push(j);
            }
        }
    }
    chosen
        .into_iter()
        .zip(chain)
        .map(|(face, edge)| match face {
            Some(face) => Ok(face),
            None => adjacent_face(model, solid, edge, flip),
        })
        .collect()
}

/// The faces of `solid` the edge runs between, each once.
fn faces_of_edge(model: &Model, solid: &Shape, edge: &Shape) -> Result<Vec<Shape>, String> {
    let faces = ancestors_of(model, solid, edge, ShapeType::Face)
        .map_err(|e| format!("finding the edge's faces failed: {e}"))?;
    // ancestors_of yields per route; dedupe.
    let mut unique: Vec<Shape> = Vec::new();
    for f in faces {
        if !unique.iter().any(|u| u.is_same(&f)) {
            unique.push(f);
        }
    }
    Ok(unique)
}

/// Whether two faces meet along an edge.
fn share_an_edge(model: &Model, a: &Shape, b: &Shape) -> bool {
    let (Ok(ea), Ok(eb)) = (
        explore_unique(model, a, ShapeType::Edge),
        explore_unique(model, b, ShapeType::Edge),
    ) else {
        return false;
    };
    ea.iter().any(|x| eb.iter().any(|y| x.is_same(y)))
}

/// `solid` with the faces at `faces` (by name first) tilted `angle_deg`
/// about where they meet the neutral plane, pulled along `pull_dir` (the
/// plane's normal when none), the rounds tangent to them drafted with
/// them; with `both_ways`, away from the plane on both sides, the faces
/// below it against the pull and a face the plane crosses split along it.
#[allow(clippy::too_many_arguments)]
pub fn draft(
    model: &mut Model,
    solid: &Shape,
    both_ways: bool,
    angle_deg: f64,
    neutral_point: [f64; 3],
    neutral_normal: [f64; 3],
    pull_dir: Option<[f64; 3]>,
    faces: &[([f64; 3], kernel_api::TopoName)],
) -> Result<Shape, String> {
    if faces.is_empty() {
        return Err("draft has no selected faces".into());
    }
    let normal = Direction::new(vector(neutral_normal), tol())
        .map_err(|_| "draft neutral normal is (near) zero".to_string())?;
    let neutral = Plane::through(point(neutral_point), normal);
    let pull = match pull_dir {
        Some(d) => Direction::new(vector(d), tol())
            .map_err(|_| "draft pull direction is (near) zero".to_string())?,
        None => normal,
    };
    let mut found = Vec::with_capacity(faces.len());
    for (point, name) in faces {
        found.push(face_named_or_nearest(model, solid, Some(*name), *point)?);
    }
    if both_ways {
        return apply_parting_draft(
            model,
            solid,
            &found,
            neutral,
            pull,
            angle_deg.to_radians(),
            tol(),
        )
        .map(|b| {
            crate::naming::record(&b.history);
            b.shape
        })
        .map_err(|e| format!("draft failed: {e}"));
    }
    // The rounds meeting a drafted face tangent are drafted with it.
    apply_draft_with(
        model,
        solid,
        &found,
        neutral,
        pull,
        angle_deg.to_radians(),
        DraftOptions::default(),
        tol(),
    )
    .map(|b| {
        crate::naming::record(&b.history);
        b.shape
    })
    .map_err(|e| format!("draft failed: {e}"))
}

/// The faces at `points` of `solid`, by name first.
fn faces_at(
    model: &mut Model,
    solid: &Shape,
    points: &[[f64; 3]],
    names: &[kernel_api::TopoName],
    what: &str,
) -> Result<Vec<Shape>, String> {
    if points.is_empty() {
        return Err(format!("pick at least one face to {what}"));
    }
    let mut faces = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        faces.push(face_named_or_nearest(
            model,
            solid,
            names.get(i).copied(),
            *p,
        )?);
    }
    Ok(faces)
}

/// Offset the faces at `points` of `solid` along their outward normals,
/// their neighbours following.
pub fn offset_faces_of(
    model: &mut Model,
    solid: &Shape,
    points: &[[f64; 3]],
    names: &[kernel_api::TopoName],
    distance: f64,
) -> Result<Shape, String> {
    let faces = faces_at(model, solid, points, names, "offset")?;
    offset_faces(model, solid, &faces, distance, tol())
        .map(|b| {
            crate::naming::record(&b.history);
            b.shape
        })
        .map_err(|e| format!("offsetting the faces failed: {e}"))
}

/// Offset the whole of `solid` by `distance` along its faces' outward
/// normals: positive grows it, negative shrinks it.
pub fn offset_solid(model: &mut Model, solid: &Shape, distance: f64) -> Result<Shape, String> {
    offset_shape(model, solid, distance, tol())
        .map(|b| {
            crate::naming::record(&b.history);
            b.shape
        })
        .map_err(|e| format!("offsetting the solid failed: {e}"))
}

/// Move the faces at `points` of `solid` by the rigid row-major
/// `transform`, their neighbours following.
pub fn move_faces_of(
    model: &mut Model,
    solid: &Shape,
    points: &[[f64; 3]],
    names: &[kernel_api::TopoName],
    transform: &[[f64; 4]; 4],
) -> Result<Shape, String> {
    let faces = faces_at(model, solid, points, names, "move")?;
    let motion = crate::ops::pattern::rigid_of(transform)
        .ok_or("faces move by a translation or a rotation")?;
    move_faces(model, solid, &faces, &motion, tol())
        .map(|b| {
            crate::naming::record(&b.history);
            b.shape
        })
        .map_err(|e| format!("moving the faces failed: {e}"))
}

/// Remove the faces at `points` (by name first) from `solid` and close
/// the openings from the neighbours' own geometry.
pub fn remove_faces(
    model: &mut Model,
    solid: &Shape,
    points: &[[f64; 3]],
    names: &[kernel_api::TopoName],
) -> Result<Shape, String> {
    let mut faces = faces_at(model, solid, points, names, "delete")?;
    if faces.len() > 1 {
        let mut selected = std::collections::HashSet::with_capacity(faces.len());
        faces.retain(|face| selected.insert(ogeom::topo::SameKey(face.clone())));
    }
    let blends = picked_blends(model, solid, &faces)?;
    close_faces(model, solid, &faces, blends, "deleting the faces")
}

/// A picked round includes its whole tangent chain, including corner balls.
/// Only the kernel decides whether the surviving rails give a unique crease.
fn picked_blends(model: &Model, solid: &Shape, faces: &[Shape]) -> Result<bool, String> {
    if !single_shell(model, solid) {
        return Ok(false);
    }
    let mut rounds = false;
    let mut chamfers = false;
    for face in faces {
        match blend_kind(model, face) {
            Some(Blend::Round) => rounds = true,
            Some(Blend::Chamfer) => chamfers = true,
            None => return Ok(false),
        }
    }
    let mut found = Vec::new();
    if rounds {
        found = ogeom::heal::find_rounds(model, solid, f64::MAX, tol())
            .map_err(|e| format!("finding the rounds failed: {e}"))?;
    }
    if chamfers {
        found.extend(
            ogeom::heal::find_chamfers(model, solid, f64::MAX, tol())
                .map_err(|e| format!("finding the chamfers failed: {e}"))?,
        );
    }
    let mut covered = 0;
    let mut partial = false;
    for chain in found {
        let selected = chain
            .faces
            .iter()
            .filter(|f| faces.iter().any(|p| p.is_same(f)))
            .count();
        covered += selected;
        partial |= selected != 0 && selected != chain.faces.len();
    }
    if covered != faces.len() {
        return Ok(false);
    }
    if partial {
        return Err(
            "restoring sharp edges needs the complete blend chain, including its corner faces"
                .into(),
        );
    }
    Ok(true)
}

fn single_shell(model: &Model, solid: &Shape) -> bool {
    model
        .kind_of(solid)
        .is_ok_and(|kind| kind == ShapeType::Solid)
        && model
            .node(solid)
            .is_some_and(|node| node.children().len() == 1)
}

enum Blend {
    Round,
    Chamfer,
}

fn blend_kind(model: &Model, face: &Shape) -> Option<Blend> {
    use ogeom::geom::SurfaceGeometry as Surface;
    let NodeData::Face(data) = model.node(face)?.data() else {
        return None;
    };
    let mut surface = model.geometry().surface(data.surface)?;
    while let Surface::Trimmed(trim) = surface {
        surface = trim.basis();
    }
    match surface {
        Surface::Cylinder(_) | Surface::Torus(_) | Surface::Sphere(_) => Some(Blend::Round),
        Surface::Plane(_) | Surface::Cone(_) => Some(Blend::Chamfer),
        _ => None,
    }
}

fn close_faces(
    model: &mut Model,
    solid: &Shape,
    faces: &[Shape],
    blends: bool,
    what: &str,
) -> Result<Shape, String> {
    let built = if blends {
        ogeom::boolean::remove_blends(model, solid, faces, tol())
            .map_err(|e| format!("restoring sharp edges failed: {e}"))?
    } else {
        ogeom::boolean::remove_faces(model, solid, faces, tol())
            .map_err(|e| format!("{what} failed: {e}"))?
    };
    crate::naming::record(&built.history);
    Ok(built.shape)
}

/// The largest features [`defeature`] takes off, by kind; a kind whose
/// limit is `None` stays.
#[derive(Debug, Clone, Copy, Default)]
pub struct SmallFeatures {
    /// A round's radius (a torus's tube).
    pub round_radius: Option<f64>,
    /// A chamfer's width across its face.
    pub chamfer_width: Option<f64>,
    /// A hole's or a boss's diameter.
    pub hole_diameter: Option<f64>,
    /// A slot's or a keyway's width between its walls.
    pub slot_width: Option<f64>,
}

/// `solid` with its rounds, chamfers, holes, bosses and slots no larger than
/// `limits` found by the kernel's recognisers on the solid as it stands
/// and removed in one go, the faces around each closing the opening.
/// With nothing found the solid comes back as it is.
pub fn defeature(model: &mut Model, solid: &Shape, limits: SmallFeatures) -> Result<Shape, String> {
    use ogeom::heal::{find_chamfers, find_holes, find_rounds, find_slots};
    type Finder = fn(
        &Model,
        &Shape,
        f64,
        ogeom::core::Tolerances,
    ) -> ogeom::core::OgeomResult<Vec<ogeom::heal::FoundFeature>>;
    let kinds: [(Option<f64>, &str, Finder, bool); 4] = [
        (limits.round_radius, "rounds", find_rounds, true),
        (limits.chamfer_width, "chamfers", find_chamfers, true),
        (limits.hole_diameter, "holes", find_holes, false),
        (limits.slot_width, "slots", find_slots, false),
    ];
    if kinds.iter().all(|(limit, ..)| limit.is_none()) {
        return Err("choose at least one kind of feature to remove".into());
    }
    let mut faces: Vec<Shape> = Vec::new();
    let mut blends = single_shell(model, solid);
    for (limit, what, find, blend) in kinds {
        let Some(limit) = limit else {
            continue;
        };
        let found = find(model, solid, limit, tol())
            .map_err(|e| format!("finding the {what} failed: {e}"))?;
        for face in found.into_iter().flat_map(|f| f.faces) {
            blends = blends && blend && blend_kind(model, &face).is_some();
            if !faces.iter().any(|kept| kept.is_same(&face)) {
                faces.push(face);
            }
        }
    }
    if faces.is_empty() {
        return Ok(solid.clone());
    }
    close_faces(model, solid, &faces, blends, "removing the small features")
}

/// Hollow `solid` into walls `value` thick, opened at the faces named,
/// inward or outward (`side`), or both ways at once when `side` is `None`:
/// one wall `value` to each side of the solid's faces, the rim at each
/// opening one face from the outer wall to the inner.
pub fn thickness(
    model: &mut Model,
    solid: &Shape,
    value: f64,
    open_face_points: &[[f64; 3]],
    open_face_names: &[kernel_api::TopoName],
    side: Option<bool>,
    join: ThicknessJoin,
) -> Result<Shape, String> {
    let mut removed = Vec::with_capacity(open_face_points.len());
    for (i, p) in open_face_points.iter().enumerate() {
        removed.push(face_named_or_nearest(
            model,
            solid,
            open_face_names.get(i).copied(),
            *p,
        )?);
    }
    // Inward hollows behind the faces, outward walls the solid round, and
    // no side stands `value` each way.
    let walls = match side {
        Some(true) => Walls::behind(value),
        Some(false) => Walls::ahead(value),
        None => Walls::split(value, value),
    };
    let join = match join {
        ThicknessJoin::Arc => Join::Arc,
        ThicknessJoin::Intersection => Join::Intersection,
    };
    make_thick_solid_sided(model, solid, &removed, walls, join, tol())
        .map(|b| {
            crate::naming::record(&b.history);
            b.shape
        })
        .map_err(|e| format!("thickness failed: {e}"))
}
