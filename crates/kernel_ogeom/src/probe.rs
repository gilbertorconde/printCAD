//! Answers to [`ShapeProbe`]s: what a reference standing on a solid finds
//! on it, asked of the solid as it stands (a snapshot, or the running solid
//! part way through a chain).

use kernel_api::{FaceProbe, ProbeAnswer, ProbedCircle, ShapeProbe};
use ogeom::algo::{
    PointDistance, extent_along, project_on_curve, project_on_surface, volume_properties,
};
use ogeom::geom::{Curve, Curve3d as _, Surface as _, SurfaceGeometry};
use ogeom::math::{Axis, Point, Vector};
use ogeom::mesh::Deflection;
use ogeom::topo::{Model, NodeData, Orientation, Shape, ShapeType, explore_unique};

use crate::convert::{array, point, vector};
use crate::tess;

/// Samples a projection brackets its foot with before refining it.
const PROJECTION_SAMPLES: usize = 24;

fn unit(v: Vector) -> [f64; 3] {
    let length = v.magnitude().max(1e-300);
    [v.x / length, v.y / length, v.z / length]
}

/// What `root` answers to `probe`.
pub fn answer(model: &mut Model, root: &Shape, probe: &ShapeProbe) -> Result<ProbeAnswer, String> {
    match *probe {
        ShapeProbe::Face {
            point,
            normal,
            name,
        } => face(
            model,
            root,
            &FaceProbe {
                point,
                normal,
                name,
            },
        ),
        ShapeProbe::Edge {
            point,
            direction,
            faces,
            along,
        } => edge(model, root, point, direction, faces, along),
        ShapeProbe::Mass => mass(model, root),
        ShapeProbe::RoundFace {
            point,
            normal,
            name,
        } => round_face(
            model,
            root,
            &FaceProbe {
                point,
                normal,
                name,
            },
        ),
        ShapeProbe::Bore {
            origin,
            axis,
            radius,
        } => bore(model, root, origin, axis, radius),
    }
}

/// A face's surface of revolution, placed: a circular cylinder, or a
/// cone whose radius `z` along its axis from the axis's location is
/// `reference + z * tan`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Round {
    Cylinder {
        axis: Axis,
        radius: f64,
    },
    Cone {
        axis: Axis,
        reference: f64,
        tan: f64,
    },
}

impl Round {
    fn axis(&self) -> Axis {
        match *self {
            Round::Cylinder { axis, .. } | Round::Cone { axis, .. } => axis,
        }
    }

    /// The radius at the point `t` along `line` from its location, which
    /// runs along this surface's axis.
    fn radius_along(&self, line: Axis, t: f64) -> f64 {
        match *self {
            Round::Cylinder { radius, .. } => radius,
            Round::Cone {
                axis,
                reference,
                tan,
            } => {
                let at = line.location + line.direction.vector() * t;
                let z = (at - axis.location).dot(axis.direction.vector());
                (reference + z * tan).abs()
            }
        }
    }
}

/// `face`'s surface when it is a circular cylinder or cone (through any
/// trim), placed where the face stands.
pub(crate) fn round_of(model: &Model, face: &Shape) -> Option<Round> {
    let Some(NodeData::Face(data)) = model.node(face).map(|n| n.data()) else {
        return None;
    };
    let mut surface = model.geometry().surface(data.surface);
    let (frame, round) = loop {
        match surface? {
            SurfaceGeometry::Cylinder(c) => {
                let c = c.cylinder();
                break (
                    c.frame(),
                    Round::Cylinder {
                        axis: c.frame().axis(),
                        radius: c.radius(),
                    },
                );
            }
            SurfaceGeometry::Cone(c) => {
                let c = c.cone();
                break (
                    c.frame(),
                    Round::Cone {
                        axis: c.frame().axis(),
                        reference: c.reference_radius(),
                        tan: c.half_angle().tan(),
                    },
                );
            }
            SurfaceGeometry::Trimmed(t) => surface = Some(t.basis()),
            _ => return None,
        }
    };
    let placement = face.transform(model.datums()).ok()?;
    let axis = Axis {
        location: placement.apply(frame.origin()),
        direction: placement
            .apply_direction(frame.z(), tess::tolerances())
            .ok()?,
    };
    Some(match round {
        Round::Cylinder { radius, .. } => Round::Cylinder { axis, radius },
        Round::Cone { reference, tan, .. } => Round::Cone {
            axis,
            reference,
            tan,
        },
    })
}

/// Whether `other` runs along the same line as `line`, either way, to
/// within `slack` mm.
fn coaxial(line: Axis, other: Axis, slack: f64) -> bool {
    let (a, b) = (line.direction.vector(), other.direction.vector());
    let off = other.location - line.location;
    let square = off - a * off.dot(a);
    a.cross(b).magnitude() <= 1e-6 && square.magnitude() <= slack
}

/// The stretch of `line`, from its location, that the faces of `root` on
/// a surface of revolution about it cover, of those `keep` takes (given
/// the surface and the face's own stretch); `None` when it takes none.
fn reach_along(
    model: &Model,
    root: &Shape,
    line: Axis,
    slack: f64,
    keep: impl Fn(&Round, f64, f64) -> bool,
) -> Result<Option<(f64, f64)>, String> {
    let faces = explore_unique(model, root, ShapeType::Face)
        .map_err(|e| format!("exploring the solid failed: {e}"))?;
    let mut reach: Option<(f64, f64)> = None;
    for face in faces {
        let Some(round) = round_of(model, &face) else {
            continue;
        };
        if !coaxial(line, round.axis(), slack) {
            continue;
        }
        let (low, high) = extent_along(model, &face, line, tess::tolerances())
            .map_err(|e| format!("measuring a face along its axis failed: {e}"))?;
        if keep(&round, low, high) {
            reach = Some(reach.map_or((low, high), |(l, h)| (l.min(low), h.max(high))));
        }
    }
    Ok(reach)
}

/// How far apart two lines or radii may be and still count as the same.
fn round_slack(radius: f64) -> f64 {
    1e-3 * radius.max(1.0)
}

fn round_face(model: &mut Model, root: &Shape, probe: &FaceProbe) -> Result<ProbeAnswer, String> {
    let face = face_for(model, root, probe, Reach::Any)?;
    let Some(round) = round_of(model, &face) else {
        return Err("the face is not on a circular cylinder or cone".into());
    };
    let axis = round.axis();
    let at = |t: f64| round.radius_along(axis, t);
    // The same surface: coaxial, and as round as this one at both ends of
    // each face's stretch.
    let (low, high) = reach_along(model, root, axis, round_slack(at(0.0)), |other, lo, hi| {
        [lo, hi]
            .iter()
            .all(|&t| (other.radius_along(axis, t) - at(t)).abs() <= round_slack(at(t)))
    })?
    .ok_or("the round face has no extent along its axis")?;
    let (on_face, outward) = outward_at(model, &face, point(probe.point))?;
    let along = axis.direction.vector();
    let off = on_face - axis.location;
    let radial = off - along * off.dot(along);
    let middle = (low + high) * 0.5;
    let half = (high - low) * 0.5;
    Ok(ProbeAnswer::RoundFace {
        origin: array(axis.location + along * middle),
        axis: array(along),
        radius: at(middle),
        low: -half,
        high: half,
        facing_axis: outward.dot(radial) < 0.0,
        taper: if half > 0.0 {
            (at(high) - at(low)) / (high - low)
        } else {
            0.0
        },
    })
}

/// The inward-facing wall the drill left, its entry depth and which end
/// of its support is at the entry. A seat or a drill point can share the
/// axis, but not the drill's radius at both ends of the face.
pub(crate) fn drilled_wall(
    model: &Model,
    root: &Shape,
    mouth: [f64; 3],
    into: [f64; 3],
    radius: f64,
    slope: f64,
    end: Option<f64>,
) -> Result<(Shape, f64, f64, bool), String> {
    let tol = tess::tolerances();
    let direction = ogeom::math::Direction::new(vector(into), tol)
        .map_err(|_| "the bore's axis has no direction".to_string())?;
    let line = Axis::new(point(mouth), direction);
    let slack = 10.0 * tol.confusion();
    let mut wall = None;
    for face in explore_unique(model, root, ShapeType::Face).map_err(|e| e.to_string())? {
        let Some(round) = round_of(model, &face) else {
            continue;
        };
        if !coaxial(line, round.axis(), slack) {
            continue;
        }
        let (lo, hi) = extent_along(model, &face, line, tol).map_err(|e| e.to_string())?;
        if hi <= slack
            || lo < -slack
            || end.is_some_and(|d| lo >= d - slack)
            || [lo, hi]
                .iter()
                .any(|&t| (round.radius_along(line, t) - (radius + slope * t)).abs() > slack)
        {
            continue;
        }
        let mid = (lo + hi) * 0.5;
        let near =
            line.point_at(mid) + direction.any_perpendicular().vector() * (radius + slope * mid);
        let (on, normal) = outward_at(model, &face, near)?;
        if normal.dot(on - line.project(on)) >= 0.0 {
            continue;
        }
        if wall.is_some() {
            return Err("the thread crosses more than one drilled wall".into());
        }
        let far = direction.vector().dot(round.axis().direction.vector()) < 0.0;
        wall = Some((face, lo, hi - lo, far));
    }
    wall.ok_or_else(|| "the thread does not reach a matching drilled wall".into())
}

fn bore(
    model: &mut Model,
    root: &Shape,
    origin: [f64; 3],
    axis: [f64; 3],
    radius: f64,
) -> Result<ProbeAnswer, String> {
    let tol = tess::tolerances();
    let direction = ogeom::math::Direction::new(vector(axis), tol)
        .map_err(|_| "the bore's axis has no direction".to_string())?;
    if !(radius > 0.0 && radius.is_finite()) {
        return Err("the bore's radius must be more than zero".into());
    }
    let line = Axis {
        location: point(origin),
        direction,
    };
    let slack = round_slack(radius);
    let widest = radius * 1.01 + 1e-3;
    let (low, high) = reach_along(model, root, line, slack, |round, low, high| {
        round.radius_along(line, low) <= widest && round.radius_along(line, high) <= widest
    })?
    .ok_or_else(|| format!("the solid has no bore {:.3} mm across there", radius * 2.0))?;
    Ok(ProbeAnswer::Bore { low, high })
}

fn face(model: &mut Model, root: &Shape, probe: &FaceProbe) -> Result<ProbeAnswer, String> {
    // A datum's pick follows its face however far an upstream edit moves it.
    let face = face_for(model, root, probe, Reach::Any)?;
    let (on_face, outward) = outward_at(model, &face, point(probe.point))?;
    let outward = unit(outward);
    let facing = outward.map(|c| c as f32);
    Ok(ProbeAnswer::Face {
        point: array(on_face),
        normal: outward,
        surface: tess::face_surface(model, &face, facing),
    })
}

/// The point of `face` nearest `near`, and the face's outward normal there
/// (its surface's normal, turned where the face is reversed).
pub(crate) fn outward_at(
    model: &Model,
    face: &Shape,
    near: Point,
) -> Result<(Point, Vector), String> {
    let tol = tess::tolerances();
    let (_, on_face) = PointDistance::of(model, face, tol)
        .and_then(|d| d.nearest(near, tol))
        .map_err(|e| format!("measuring to the face failed: {e}"))?;
    let Some(NodeData::Face(data)) = model.node(face).map(|n| n.data()) else {
        return Err("the face holds no face data".into());
    };
    let surface = model
        .geometry()
        .surface(data.surface)
        .ok_or("the face's surface is missing")?;
    let placement = face.transform(model.datums()).map_err(|e| e.to_string())?;
    let local = placement
        .inverse()
        .map_err(|e| e.to_string())?
        .apply(on_face);
    let foot = project_on_surface(surface, local, PROJECTION_SAMPLES, tol)
        .map_err(|e| format!("finding the point on the face failed: {e}"))?;
    let (u, v) = foot.parameters;
    let normal = surface
        .normal_at(u, v, tol)
        .map_err(|e| format!("the face has no normal there: {e}"))?;
    let placed = placement.apply_vector(normal.vector());
    let outward = if face.orientation() == Orientation::Reversed {
        -placed
    } else {
        placed
    };
    Ok((on_face, outward))
}

/// Least cosine between a probe's direction and an edge's tangent where the
/// edge passes the probe's point nearest, for the edge to run that way.
const RUNS_ALONG: f64 = 0.866;

fn edge(
    model: &mut Model,
    root: &Shape,
    point: [f64; 3],
    direction: [f64; 3],
    faces: [kernel_api::TopoName; 2],
    along: Option<f64>,
) -> Result<ProbeAnswer, String> {
    let found = edge_near(
        model,
        root,
        crate::convert::point(point),
        direction,
        faces,
        // A datum's pick follows its edge however far an upstream edit moves it.
        Reach::Any,
    )?;
    describe_edge(model, &found, point, along)
}

/// How far from a probe's point the face or edge found for it may lie.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reach {
    /// A tenth of the solid's diagonal: room for a face or edge to move
    /// with an upstream edit, while a point lost in the middle of another
    /// face names nothing.
    Pick,
    /// Within this many millimetres.
    Within(f64),
    /// However far.
    Any,
}

impl Reach {
    /// The distance in millimetres this reach allows on `root`.
    pub(crate) fn limit(self, model: &Model, root: &Shape) -> f64 {
        match self {
            Reach::Pick => tess::guaranteed_bounds(model, root)
                .map(|(lo, hi)| (hi - lo).magnitude() * 0.1)
                .unwrap_or(f64::INFINITY),
            Reach::Within(mm) => mm,
            Reach::Any => f64::INFINITY,
        }
    }
}

/// A probe of the face at `point`, named `name` (0 for none), preferring no
/// facing.
pub(crate) fn at_point(point: Point, name: kernel_api::TopoName) -> FaceProbe {
    FaceProbe {
        point: array(point),
        normal: [0.0; 3],
        name,
    }
}

/// The sub-shapes of `root` of type `want`, nearest `point` first, each with
/// its distance.
pub(crate) fn by_distance(
    model: &Model,
    root: &Shape,
    want: ShapeType,
    point: Point,
) -> Result<Vec<(f64, Shape)>, String> {
    let tol = tess::tolerances();
    let shapes = explore_unique(model, root, want)
        .map_err(|e| format!("exploring the solid failed: {e}"))?;
    let mut near: Vec<(f64, Shape)> = shapes
        .into_iter()
        .filter_map(|shape| {
            PointDistance::of(model, &shape, tol)
                .and_then(|d| d.nearest(point, tol))
                .ok()
                .map(|(d, _)| (d, shape))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(near)
}

fn too_far(what: &str, point: Point, distance: f64) -> String {
    format!(
        "no {what} near ({:.3}, {:.3}, {:.3}): the nearest is {distance:.3} mm away",
        point.x, point.y, point.z
    )
}

thread_local! {
    /// What the op running on this thread found by position because the
    /// names it held were lost.
    static FOUND_BY_POSITION: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether a reference holding `names` lost them: the solid's names are
/// known (an op of a chain is running) and they hold none of these.
/// Such a reference is found by position only within [`Reach::Pick`].
pub(crate) fn names_lost(named: bool) -> bool {
    named && crate::naming::names_known()
}

/// The reach a reference is found by position within: `reach`, no
/// further than [`Reach::Pick`] once its names are lost, since a face
/// or edge that far from where it was picked is not the one it named.
pub(crate) fn position_reach(model: &Model, root: &Shape, reach: Reach, lost: bool) -> f64 {
    let limit = reach.limit(model, root);
    if lost {
        limit.min(Reach::Pick.limit(model, root))
    } else {
        limit
    }
}

/// Keep that a reference whose names were lost was found by position,
/// `distance` from where it was picked.
pub(crate) fn note_found_by_position(what: &str, point: Point, distance: f64) {
    let message = format!(
        "the {what} picked at ({:.3}, {:.3}, {:.3}) was not found by its name; the {what} \
         nearest, {distance:.3} mm away, stands in for it",
        point.x, point.y, point.z
    );
    FOUND_BY_POSITION.with(|f| f.borrow_mut().push(message));
}

/// What the op running on this thread found by position since this was
/// last asked.
pub(crate) fn take_found_by_position() -> Vec<String> {
    FOUND_BY_POSITION.with(|f| std::mem::take(&mut *f.borrow_mut()))
}

/// Why a reference whose names were lost is not found: nothing lies
/// within reach of where it was picked.
pub(crate) fn lost_too_far(what: &str, point: Point, distance: f64, limit: f64) -> String {
    format!(
        "the {what} picked at ({:.3}, {:.3}, {:.3}) is gone: no {what} keeps its name, \
         and the nearest, {distance:.3} mm away, is past the {limit:.3} mm it may have moved",
        point.x, point.y, point.z
    )
}

/// Least cosine between a probe's normal and a face's outward normal for
/// the face to face the probe's way.
const FACES_ALONG: f64 = 0.5;

/// The face of `root` a probe names and how far its point is from it: the
/// face its name finds (at no distance), else the nearest within `reach`,
/// and among faces as near (a point on the edge between them) the one
/// whose outward normal agrees best with the probe's. A probe with a
/// normal takes the nearest face within reach that faces its way over a
/// nearer one turned another way, so a pick on a cylinder's side finds
/// the side after the cylinder grew past it, not an end cap that came
/// nearer. None when no face lies within reach.
pub(crate) fn face_within(
    model: &mut Model,
    root: &Shape,
    probe: &FaceProbe,
    reach: Reach,
) -> Result<Option<(Shape, f64)>, String> {
    let point = point(probe.point);
    if let Some(face) = crate::naming::find_face(model, root, probe.name, point) {
        return Ok(Some((face, 0.0)));
    }
    let lost = names_lost(probe.name != 0);
    let near = by_distance(model, root, ShapeType::Face, point)?;
    let Some(&(best, _)) = near.first() else {
        return Ok(None);
    };
    let limit = position_reach(model, root, reach, lost);
    if best > limit {
        return Ok(None);
    }
    let facing = vector(probe.normal).magnitude() > 1e-12;
    let normal = unit(vector(probe.normal));
    let agreement = |model: &mut Model, face: &Shape| {
        outward_at(model, face, point).map_or(0.0, |(_, n)| {
            let n = unit(n);
            (0..3).map(|i| n[i] * normal[i]).sum::<f64>()
        })
    };
    // Among equals the first stays, so a probe with no normal takes the
    // nearest.
    let mut within = near.into_iter().take_while(|(d, _)| *d <= limit);
    let mut chosen: Option<(f64, f64, Shape)> = None;
    let mut further = None;
    for (d, face) in within.by_ref() {
        if d > best + 1e-6 {
            further = Some((d, face));
            break;
        }
        let agrees = if facing { agreement(model, &face) } else { 0.0 };
        if chosen.as_ref().is_none_or(|(a, _, _)| agrees > *a) {
            chosen = Some((agrees, d, face));
        }
    }
    if facing && chosen.as_ref().is_some_and(|(a, _, _)| *a < FACES_ALONG) {
        for (d, face) in further.into_iter().chain(within) {
            let agrees = agreement(model, &face);
            if agrees >= FACES_ALONG {
                chosen = Some((agrees, d, face));
                break;
            }
        }
    }
    let chosen = chosen.map(|(_, d, face)| (face, d));
    if lost && let Some((_, d)) = &chosen {
        note_found_by_position("face", point, *d);
    }
    Ok(chosen)
}

/// [`face_within`], with no face in reach an error.
pub(crate) fn face_for(
    model: &mut Model,
    root: &Shape,
    probe: &FaceProbe,
    reach: Reach,
) -> Result<Shape, String> {
    if let Some((face, _)) = face_within(model, root, probe, reach)? {
        return Ok(face);
    }
    let point = point(probe.point);
    let lost = names_lost(probe.name != 0);
    match by_distance(model, root, ShapeType::Face, point)?.first() {
        Some((d, _)) if lost => Err(lost_too_far(
            "face",
            point,
            *d,
            position_reach(model, root, reach, true),
        )),
        Some((d, _)) => Err(too_far("face", point, *d)),
        None => Err("the solid has no faces".into()),
    }
}

/// The edge of `root` between faces named `faces`, else the nearest to
/// `point` within `reach` that runs along `direction` where it passes
/// nearest (a zero direction taking the nearest whichever way it runs).
pub(crate) fn edge_near(
    model: &mut Model,
    root: &Shape,
    point: Point,
    direction: [f64; 3],
    faces: [kernel_api::TopoName; 2],
    reach: Reach,
) -> Result<Shape, String> {
    if let Some(named) = crate::naming::find_edge(model, root, faces, point) {
        return Ok(named);
    }
    let lost = names_lost(!faces.contains(&0));
    let near = by_distance(model, root, ShapeType::Edge, point)?;
    let Some(&(nearest, _)) = near.first() else {
        return Err("the solid has no edges".into());
    };
    let limit = position_reach(model, root, reach, lost);
    if nearest > limit {
        return Err(if lost {
            lost_too_far("edge", point, nearest, limit)
        } else {
            too_far("edge", point, nearest)
        });
    }
    let length = direction.iter().map(|c| c * c).sum::<f64>().sqrt();
    // The nearest edge that runs the probe's way where it passes nearest,
    // so a rim found again after its circle grew or moved is still the
    // rim, not the straight edge beside it.
    for (distance, edge) in near.into_iter().take_while(|(d, _)| *d <= limit) {
        let Ok(ProbeAnswer::Edge { direction: d, .. }) =
            describe_edge(model, &edge, array(point), None)
        else {
            continue;
        };
        let along = (0..3).map(|i| d[i] * direction[i]).sum::<f64>().abs();
        if length < 1e-9 || along >= RUNS_ALONG * length {
            if lost {
                note_found_by_position("edge", point, distance);
            }
            return Ok(edge);
        }
    }
    let [a, b, c] = direction;
    Err(format!(
        "no edge near the pick at ({:.3}, {:.3}, {:.3}) runs along ({a:.3}, {b:.3}, {c:.3})",
        point.x, point.y, point.z
    ))
}

/// What `edge` is where it passes `point` nearest, and, asked `along`, where
/// it is that share of its parameter from its start.
fn describe_edge(
    model: &Model,
    edge: &Shape,
    point: [f64; 3],
    along: Option<f64>,
) -> Result<ProbeAnswer, String> {
    let tol = tess::tolerances();
    let (curve, range) = crate::queries::edge_curve(model, edge).map_err(|e| e.to_string())?;
    let trimmed = ogeom::geom::TrimmedCurve::new(curve.clone(), range.0, range.1, tol)
        .map_err(|e| format!("trimming the edge's curve failed: {e}"))?;
    let foot = project_on_curve(
        &Curve::Trimmed(Box::new(trimmed)),
        crate::convert::point(point),
        PROJECTION_SAMPLES,
        tol,
    )
    .map_err(|e| format!("finding the point on the edge failed: {e}"))?;
    let at = |t: f64| curve.point_at(t, tol).map_err(|e| e.to_string());
    let reversed = edge.orientation() == Orientation::Reversed;
    let (mut start, mut end) = (at(range.0)?, at(range.1)?);
    let mut tangent = curve
        .d1_at(foot.parameter, tol)
        .map_err(|e| e.to_string())?;
    if reversed {
        std::mem::swap(&mut start, &mut end);
        tangent = -tangent;
    }
    let circle = match &curve {
        Curve::Circle(c) => {
            let circle = c.circle();
            Some(ProbedCircle {
                centre: array(circle.centre()),
                normal: unit(circle.frame().z().vector()),
                radius: circle.radius(),
            })
        }
        _ => None,
    };
    let along = match along {
        Some(share) => {
            let share = share.clamp(0.0, 1.0);
            let t = if reversed {
                range.1 - share * (range.1 - range.0)
            } else {
                range.0 + share * (range.1 - range.0)
            };
            let mut d = curve.d1_at(t, tol).map_err(|e| e.to_string())?;
            if reversed {
                d = -d;
            }
            Some((array(at(t)?), unit(d)))
        }
        None => None,
    };
    Ok(ProbeAnswer::Edge {
        point: array(foot.point),
        direction: unit(tangent),
        start: array(start),
        end: array(end),
        middle: array(at(f64::midpoint(range.0, range.1))?),
        circle,
        along,
    })
}

#[test]
fn edge_probes_samples_and_path_stations_agree_on_a_placed_trim() {
    use ogeom::geom::LineCurve;
    use ogeom::math::{Direction, Transform};
    use ogeom::topo::{EdgeData, EdgeRepr, Location};
    let tol = tess::tolerances();
    let mut model = Model::with_tolerances(tol);
    let line = LineCurve::segment(Point::ORIGIN, Point::new(10., 0., 0.), tol).unwrap();
    let mut data = EdgeData::new();
    data.representations.push(EdgeRepr::Curve3d {
        curve: model.geometry_mut().add_curve(Curve::Line(line)),
        location: Location::of(model.add_datum(Transform::translation(Vector::new(1., 3., 0.)))),
        range: (2., 6.),
    });
    let inner = model.add_edge(data, &[]).unwrap();
    let turn = Transform::rotation(
        Axis::new(Point::ORIGIN, Direction::Z),
        std::f64::consts::FRAC_PI_2,
    );
    let placement = turn * Transform::scaling(Point::ORIGIN, 2., tol).unwrap();
    let edge = inner.located(Location::of(model.add_datum(placement)));
    // (x,0,0) translates to (x+1,3,0), then scales and turns to (-6,2x+2,0).
    let close =
        |p: [f64; 3], q: [f64; 3]| assert!(point(p).distance(point(q)) < 1e-8, "{p:?} != {q:?}");
    for (edge, reversed) in [(&edge, false), (&edge.reversed(), true)] {
        let ProbeAnswer::Edge {
            start,
            end,
            direction,
            along: Some((quarter, tangent)),
            ..
        } = describe_edge(&model, edge, [-6., 10., 0.], Some(0.25)).unwrap()
        else {
            panic!()
        };
        let sign = if reversed { -1. } else { 1. };
        close(start, [-6., 10. - 4. * sign, 0.]);
        close(end, [-6., 10. + 4. * sign, 0.]);
        close(quarter, [-6., 10. - 2. * sign, 0.]);
        close(direction, [0., sign, 0.]);
        close(tangent, [0., sign, 0.]);
        let stations = [0., 0.25, 1.];
        let samples = crate::queries::edge_samples(&model, edge, &stations).unwrap();
        let path = crate::queries::edge_frames_of(&model, edge, &stations).unwrap();
        assert!((path.length - 8.).abs() < 1e-8);
        assert!((tess::edge_curve(&model, edge, tol).length - 8.).abs() < 1e-6);
        for (i, y) in [6., 8., 14.].into_iter().enumerate() {
            close(array(samples[i]), [-6., y, 0.]);
            close(path.frames[i].point, [-6., y, 0.]);
            close(path.frames[i].tangent, [0., 1., 0.]);
        }
    }
}

fn mass(model: &mut Model, root: &Shape) -> Result<ProbeAnswer, String> {
    let tol = tess::tolerances();
    let solids = explore_unique(model, root, ShapeType::Solid).map_err(|e| e.to_string())?;
    if solids.is_empty() {
        return Err("the shape holds no solid to weigh".into());
    }
    let props = volume_properties(model, root, Deflection::default(), tol)
        .map_err(|e| format!("measuring the solid failed: {e}"))?;
    let axes = props
        .principal_axes(tol)
        .map_err(|e| format!("the solid's axes of inertia failed: {e}"))?;
    let [a, b, _] = axes.map(|(_, axis)| unit(axis.vector()));
    // Right-handed: the third axis is the first two crossed.
    let c = unit(vector(a).cross(vector(b)));
    Ok(ProbeAnswer::Mass {
        centre: array(props.centre),
        axes: [a, b, c],
    })
}
