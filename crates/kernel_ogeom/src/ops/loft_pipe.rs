//! Loft through section profiles and sweep along a sketch spine or two rails.

use kernel_api::{LoftEnd, LoftSection, PipeCorner, PipeFrame, PipePath, PipeTwist, Profile};
use ogeom::algo::transformed;
use ogeom::geom::{Curve3d, SurfaceGeometry, Transformable};
use ogeom::math::{Axis, Direction, Point, Transform, Vector};
use ogeom::offset::{
    LoftContact, PipeCorners, PipeLaw, SpineLaw, make_loft, make_loft_skinned,
    make_loft_skinned_closed, make_loft_solid, make_loft_solid_with_contacts, make_pipe_sections,
    make_pipe_shell_with, make_sweep_two_rails_solid,
};
use ogeom::topo::{Model, Shape};

use super::{fuse_all, tol};
use crate::convert::{point, vector};
use crate::profile;

const SKIN_TOLERANCE: f64 = 1e-3;

struct Section {
    outer: Shape,
    holes: Vec<Shape>,
    /// The direction the outer wire winds counter-clockwise about; none
    /// for a point.
    facing: Option<Vector>,
}

/// The single region `prof` encloses as a loft section, `what` naming it
/// in refusals; its edges kept for the tool's names
/// (`naming::record_profile`) when `keep` holds.
fn single_region_kept(
    model: &mut Model,
    prof: &Profile,
    what: &str,
    keep: bool,
) -> Result<Section, String> {
    let built = profile::build_profile(model, prof)?;
    if keep {
        crate::naming::record_profile(&built);
    }
    let mut groups = built.groups;
    if groups.len() != 1 {
        return Err(format!("{what} must enclose a single region"));
    }
    let group = groups.remove(0);
    let facing = profile::plane_normal(&prof.plane)
        .map_err(|e| format!("{what}: {e}"))?
        .vector();
    Ok(Section {
        outer: group.outer.wire,
        holes: group.holes.into_iter().map(|h| h.wire).collect(),
        facing: Some(facing),
    })
}

/// `built`'s shape, what the kernel said it did kept for the tool it
/// builds (`naming::record_tool`).
fn traced(built: ogeom::algo::Built) -> Shape {
    crate::naming::record_tool(&built.history);
    built.shape
}

pub fn loft_tool(
    model: &mut Model,
    sections: &[Profile],
    ruled: bool,
    closed: bool,
) -> Result<Shape, String> {
    if sections.len() < 2 {
        return Err("loft needs at least two sections".into());
    }
    // The walls are named after the first section's segments.
    let built: Vec<Section> = sections
        .iter()
        .enumerate()
        .map(|(i, p)| single_region_kept(model, p, "a loft section", i == 0))
        .collect::<Result<_, _>>()?;
    loft_sections(model, built, Skin::Plain { ruled, closed })
}

/// How a loft's walls run between its sections.
#[derive(Clone)]
enum Skin {
    /// Smooth or ruled, open or closed back round to the first section.
    Plain { ruled: bool, closed: bool },
    /// Smooth and open, meeting its first and last sections as these say.
    Ends(LoftContact, LoftContact),
}

/// A loft through sections that may be profiles, flat faces of `base` or
/// points (the first or the last).
pub fn loft_through_tool(
    model: &mut Model,
    base: Option<&Shape>,
    sections: &[LoftSection],
    ruled: bool,
    closed: bool,
) -> Result<Shape, String> {
    let built = through_sections(model, base, sections, closed)?;
    loft_sections(model, built, Skin::Plain { ruled, closed })
}

/// A smooth, open loft through sections as [`loft_through_tool`] takes
/// them, leaving its first section as `start` says and arriving at its
/// last as `end` says.
pub fn loft_with_ends_tool(
    model: &mut Model,
    base: Option<&Shape>,
    sections: &[LoftSection],
    start: LoftEnd,
    end: LoftEnd,
) -> Result<Shape, String> {
    let built = through_sections(model, base, sections, false)?;
    let mut start = kernel_contact(model, base, start, "start")?;
    let mut end = kernel_contact(model, base, end, "end")?;
    // A first point goes last: the conditions go round with it, a
    // direction leaving the first section arriving at the last.
    if matches!(sections.first(), Some(LoftSection::Point(_))) {
        std::mem::swap(&mut start, &mut end);
        for condition in [&mut start, &mut end] {
            if let LoftContact::End(ogeom::offset::LoftEnd::Direction(v)) = condition {
                *v = -*v;
            }
        }
    }
    loft_sections(model, built, Skin::Ends(start, end))
}

/// The kernel's form of an end condition, a tangent face found in `base`,
/// `which` end it is for its refusals.
pub(crate) fn kernel_contact(
    model: &mut Model,
    base: Option<&Shape>,
    end: LoftEnd,
    which: &str,
) -> Result<LoftContact, String> {
    Ok(match end {
        LoftEnd::Free => LoftContact::End(ogeom::offset::LoftEnd::Free),
        LoftEnd::Normal { strength } => LoftContact::End(ogeom::offset::LoftEnd::Normal(strength)),
        LoftEnd::Direction {
            direction,
            strength,
        } => {
            // The kernel reads the vector's length as the strength: one
            // that is not positive would turn the direction round.
            if strength.is_nan() || strength <= 0.0 {
                return Err(format!(
                    "the {which} condition has strength {strength}; it must be positive"
                ));
            }
            let v = vector(direction);
            let length = v.magnitude();
            // A direction of no length goes as it is, for the kernel to
            // refuse by name.
            LoftContact::End(ogeom::offset::LoftEnd::Direction(
                if length.is_finite() && length > 0.0 {
                    v * (strength / length)
                } else {
                    v
                },
            ))
        }
        LoftEnd::Tangent { face, strength } => LoftContact::Tangent {
            face: contact_face(model, base, face, which)?,
            magnitude: strength,
        },
        LoftEnd::Curvature { face, strength } => LoftContact::Curvature {
            face: contact_face(model, base, face, which)?,
            magnitude: strength,
        },
    })
}

/// The face of `base` a tangent or curvature condition carries on.
fn contact_face(
    model: &mut Model,
    base: Option<&Shape>,
    face: Option<kernel_api::FaceProbe>,
    which: &str,
) -> Result<Shape, String> {
    let face = face.ok_or_else(|| format!("pick the face the {which} is to carry on"))?;
    let base =
        base.ok_or_else(|| format!("the {which} condition's face needs a shape to take it from"))?;
    crate::probe::face_for(model, base, &face, crate::probe::Reach::Pick)
        .map_err(|e| format!("the {which} condition's face: {e}"))
}

/// The sections of a loft through profiles, flat faces of `base` and
/// points, each winding as the one before it, a first point put last;
/// the edges of the first that is not a point kept for the walls' names
/// (`naming::record_profile`, `naming::record_face`).
fn through_sections(
    model: &mut Model,
    base: Option<&Shape>,
    sections: &[LoftSection],
    closed: bool,
) -> Result<Vec<Section>, String> {
    if sections.len() < 2 {
        return Err("loft needs at least two sections".into());
    }
    let last = sections.len() - 1;
    let named = naming_section(sections);
    let mut built = Vec::with_capacity(sections.len());
    for (i, section) in sections.iter().enumerate() {
        built.push(match section {
            LoftSection::Profile(p) => {
                single_region_kept(model, p, "a loft section", named == Some(i))?
            }
            LoftSection::Face(probe) => face_section(model, base, probe)?,
            LoftSection::Point(p) => {
                if i != 0 && i != last {
                    return Err(
                        "only the first or the last section of a loft may be a point".into(),
                    );
                }
                if closed {
                    return Err("a closed loop of sections takes no point".into());
                }
                Section {
                    outer: model.add_vertex(ogeom::topo::VertexData::new(point(p))),
                    holes: Vec::new(),
                    facing: None,
                }
            }
        });
    }
    wind_alike(&mut built);
    // The kernel closes to a point at the end: a first point goes last.
    if matches!(sections[0], LoftSection::Point(_)) {
        built.reverse();
    }
    Ok(built)
}

/// The section of a loft through `sections` its walls are named after:
/// the first that is not a point.
pub(crate) fn naming_section(sections: &[LoftSection]) -> Option<usize> {
    sections
        .iter()
        .position(|s| !matches!(s, LoftSection::Point(_)))
}

/// Reverse each section that winds against the one before it, so every
/// section winds the same way about the loft: the kernel pairs sections
/// as their wires run. A face's boundary winds about its outward normal,
/// so a face facing down winds against a sketch or a face facing up.
fn wind_alike(sections: &mut [Section]) {
    let mut before: Option<Vector> = None;
    for section in sections {
        let Some(facing) = section.facing else {
            continue;
        };
        if before.is_some_and(|b| b.dot(facing) < 0.0) {
            section.outer = section.outer.reversed();
            for hole in &mut section.holes {
                *hole = hole.reversed();
            }
            section.facing = Some(-facing);
        }
        before = section.facing;
    }
}

/// The boundaries of the flat face of `base` the probe finds.
fn face_section(
    model: &mut Model,
    base: Option<&Shape>,
    probe: &kernel_api::FaceProbe,
) -> Result<Section, String> {
    let base = base.ok_or("a face section needs a solid to take the face from")?;
    let face = super::sweep::face_by_name(model, base, probe.name, point(probe.point))?
        .ok_or("no face of the solid lies where the section's face was picked")?;
    let mut wires: Vec<(f64, Shape)> = model
        .children_of(&face)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|c| model.kind_of(c) == Ok(ogeom::topo::ShapeType::Wire))
        .map(|w| {
            let size = crate::tess::guaranteed_bounds(model, &w)
                .map(|(lo, hi)| (hi - lo).magnitude())
                .unwrap_or(0.0);
            (size, w)
        })
        .collect();
    wires.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut wires = wires.into_iter().map(|(_, w)| w);
    let outer = wires.next().ok_or("the section's face has no boundary")?;
    let (at, normal) =
        super::sweep::face_plane(model, &face).ok_or("the section's face is not flat")?;
    let outward = if face.orientation() == ogeom::topo::Orientation::Reversed {
        normal.reversed()
    } else {
        normal
    };
    crate::naming::record_face(model, &face, &face, at, outward.vector());
    Ok(Section {
        outer,
        holes: wires.collect(),
        facing: Some(outward.vector()),
    })
}

fn loft_sections(model: &mut Model, built: Vec<Section>, skin: Skin) -> Result<Shape, String> {
    let points = built
        .iter()
        .filter(|s| model.kind_of(&s.outer) == Ok(ogeom::topo::ShapeType::Vertex))
        .count();
    if points > 0 && built.iter().any(|s| !s.holes.is_empty()) {
        return Err("a loft to a point takes sections without holes".into());
    }
    let hole_count = built[0].holes.len();
    if built.iter().any(|s| s.holes.len() != hole_count) {
        return Err("loft sections must have matching hole counts".into());
    }

    let outers: Vec<Shape> = built.iter().map(|s| s.outer.clone()).collect();
    let mut solid = loft_wires(model, &outers, &skin)?;

    for hole in 0..hole_count {
        let hole_wires: Vec<Shape> = built.iter().map(|s| s.holes[hole].clone()).collect();
        let hole_solid = loft_wires(model, &hole_wires, &skin)?;
        solid = ogeom::boolean::cut(model, &solid, &hole_solid, tol())
            .map(traced)
            .map_err(|e| format!("subtracting a hole loft failed: {e}"))?;
    }
    Ok(solid)
}

fn loft_wires(model: &mut Model, wires: &[Shape], skin: &Skin) -> Result<Shape, String> {
    let (ruled, closed) = match skin {
        Skin::Plain { ruled, closed } => (*ruled, *closed),
        Skin::Ends(start, end) => {
            return make_loft_solid_with_contacts(model, wires, start, end, tol())
                .map(traced)
                .map_err(|e| format!("loft failed: {e}"));
        }
    };
    if closed {
        return make_loft_skinned_closed(model, wires, SKIN_TOLERANCE, tol())
            .map(traced)
            .map_err(|e| format!("closed loft failed: {e}"));
    }
    // Two sections, one a point: the smooth loft is the ruled one, a cone
    // or a pyramid, built exactly. A point is only ever the last section.
    let to_point = wires
        .last()
        .is_some_and(|w| model.kind_of(w) == Ok(ogeom::topo::ShapeType::Vertex));
    if ruled || (to_point && wires.len() == 2) {
        if !to_point {
            return make_loft_solid(model, wires, &[], true, tol())
                .map(traced)
                .map_err(|e| format!("ruled loft failed: {e}"));
        }
        // Ruled through the closed sections, then to the point.
        let (apex, rings) = wires.split_last().ok_or("a loft needs sections")?;
        let last = rings.last().ok_or("a loft needs sections")?;
        // The cone takes a circle and a polygon; the skinned loft through
        // the two, ruled through two sections, takes any other.
        let cone = match make_loft(model, last, apex, tol()) {
            Ok(cone) => traced(cone),
            Err(ruled) => {
                make_loft_skinned(model, &[last.clone(), apex.clone()], SKIN_TOLERANCE, tol())
                    .map(traced)
                    .map_err(|e| format!("ruled loft failed: {ruled}; skinned: {e}"))?
            }
        };
        if rings.len() < 2 {
            return Ok(cone);
        }
        let walls = make_loft_solid(model, rings, &[], true, tol())
            .map(traced)
            .map_err(|e| format!("ruled loft failed: {e}"))?;
        fuse_all(model, vec![walls, cone])
    } else {
        make_loft_skinned(model, wires, SKIN_TOLERANCE, tol())
            .map(traced)
            .map_err(|e| format!("loft failed: {e}"))
    }
}

/// A closed section carried in parallel planes by two ordered rails,
/// without reorienting or relocating any of the sketch inputs.
pub fn two_rail_tool(
    model: &mut Model,
    prof: &Profile,
    first_rail: &Profile,
    second_rail: &Profile,
) -> Result<Shape, String> {
    if prof.wires.len() != 1 {
        return Err("a two-rail solid needs exactly one closed profile wire, without holes".into());
    }
    let section = single_region_kept(model, prof, "two-rail profile", true)
        .map_err(|e| format!("two-rail profile: {e}"))?;
    let first = solid_rail(model, first_rail, "first")?;
    let second = solid_rail(model, second_rail, "second")?;
    let swept = make_sweep_two_rails_solid(model, &section.outer, &first, &second, tol())
        .map_err(|e| format!("two-rail solid sweep failed: {e}"))?;
    Ok(traced(swept))
}

/// One open sketch segment, kept in its drawn direction as a solid's rail.
fn solid_rail(model: &mut Model, rail: &Profile, which: &str) -> Result<Shape, String> {
    let wire = match rail.wires.as_slice() {
        [wire] if wire.segments.len() == 1 => wire,
        _ => {
            return Err(format!(
                "the {which} rail must contain exactly one open segment"
            ));
        }
    };
    let mut built = profile::build_wire_edges(model, &rail.plane, wire, false)
        .map_err(|e| format!("two-rail {which} rail: {e}"))?;
    let edge = built
        .edges
        .pop()
        .ok_or_else(|| format!("the two-rail solid's {which} rail has no edge"))?;
    let ends = ogeom::algo::edge_vertices(model, &edge)
        .map_err(|e| format!("two-rail {which} rail endpoints: {e}"))?;
    if ends.is_none_or(|(start, end)| start.is_same(&end)) {
        return Err(format!("the two-rail solid's {which} rail must be open"));
    }
    Ok(edge)
}

/// Sweep `prof` down `spine`, the section turning as `frame` says and
/// turning the path's sharp corners as `corner` says; with further
/// `sections`, the section changes shape down the path through each, where
/// the path crosses its plane.
#[allow(clippy::too_many_arguments)]
pub fn pipe_tool(
    model: &mut Model,
    base: Option<&Shape>,
    prof: &Profile,
    spine: &Profile,
    frame: &PipeFrame,
    corner: PipeCorner,
    sections: &[Profile],
    twist: &PipeTwist,
    certification: Option<f64>,
) -> Result<(Shape, Option<f64>), String> {
    validate_twist(twist, certification)?;
    let built = profile::build_profile(model, prof)?;
    let normal = profile::plane_normal(&prof.plane).map_err(|e| format!("pipe profile: {e}"))?;
    let spine_wire = spine_of(model, spine, certification.is_some())?;
    let mut faces = Vec::with_capacity(sections.len());
    for section in sections {
        faces.push(section_face(model, section)?);
    }
    pipe_from(
        model,
        base,
        built,
        normal,
        (&spine_wire, Anchor::Occurrence),
        frame,
        corner,
        faces,
        twist,
        certification,
    )
}

fn validate_twist(twist: &PipeTwist, certification: Option<f64>) -> Result<(), String> {
    twist.validate()?;
    if !twist.is_zero() && certification.is_none() {
        return Err("a twisted pipe requires a certification tolerance".into());
    }
    Ok(())
}

/// The wire of a sketch's path.
fn spine_of(model: &mut Model, spine: &Profile, certified: bool) -> Result<Shape, String> {
    if certified && spine.wires.len() != 1 {
        return Err("a certified pipe needs exactly one spine wire".into());
    }
    let spine_wire_desc = spine
        .wires
        .first()
        .ok_or_else(|| "pipe spine has no wire".to_string())?;
    let spine_built = profile::build_wire_edges(model, &spine.plane, spine_wire_desc, false)
        .map_err(|e| format!("pipe spine: {e}"))?;
    Ok(spine_built.wire.clone())
}

/// The single region a section profile encloses, as a face.
fn section_face(model: &mut Model, section: &Profile) -> Result<Shape, String> {
    let section = profile::build_profile(model, section)?;
    let [face] = section.faces.as_slice() else {
        return Err("each of the pipe's sections must enclose a single region".into());
    };
    Ok(face.clone())
}

/// A pipe whose profile may be a face of `base`, whose path may be edges
/// of a solid, and whose sections may end at a point.
#[allow(clippy::too_many_arguments)]
pub fn pipe_through_tool(
    model: &mut Model,
    base: Option<&Shape>,
    profile: &LoftSection,
    path: &PipePath,
    placed_edge_start: bool,
    frame: &PipeFrame,
    corner: PipeCorner,
    sections: &[LoftSection],
    twist: &PipeTwist,
    certification: Option<f64>,
) -> Result<(Shape, Option<f64>), String> {
    validate_twist(twist, certification)?;
    let (built, normal) = match profile {
        LoftSection::Profile(prof) => (
            profile::build_profile(model, prof)?,
            profile::plane_normal(&prof.plane).map_err(|e| format!("pipe profile: {e}"))?,
        ),
        LoftSection::Face(probe) => {
            let base = base.ok_or("a face as the profile needs a solid to take it from")?;
            let found = super::sweep::face_by_name(model, base, probe.name, point(probe.point))?
                .ok_or("no face of the solid lies where the profile's face was picked")?;
            let (at, normal) =
                super::sweep::face_plane(model, &found).ok_or("the profile's face is not flat")?;
            let copy = ogeom::algo::copied(model, &found)
                .map_err(|e| format!("copying the profile's face failed: {e}"))?
                .shape;
            crate::naming::record_face(model, &found, &copy, at, normal.vector());
            (
                profile::BuiltProfile {
                    faces: vec![copy],
                    groups: Vec::new(),
                },
                normal,
            )
        }
        LoftSection::Point(_) => return Err("a pipe's profile is a region, not a point".into()),
    };
    let spine_wire = match path {
        PipePath::Profile(spine) => spine_of(model, spine, certification.is_some())?,
        PipePath::Edges(picks) => {
            let base = base.ok_or("a path along edges needs a solid to take them from")?;
            let edges = super::dressup::picked_edges(model, base, picks)?;
            edge_wire(model, &edges)?
        }
        PipePath::EdgesOf {
            shape,
            transform,
            edges,
        } => {
            let mut other = crate::chain::absorb_shape(model, shape)?;
            if let Some(matrix) = transform {
                other = super::pattern::moved(model, &other, matrix)?;
            }
            let found = super::dressup::picked_edges_elsewhere(model, &other, edges)?;
            edge_wire(model, &found)?
        }
    };
    let last = sections.len().saturating_sub(1);
    let mut faces = Vec::with_capacity(sections.len());
    for (i, section) in sections.iter().enumerate() {
        faces.push(match section {
            LoftSection::Profile(p) => section_face(model, p)?,
            LoftSection::Point(p) if i == last => {
                model.add_vertex(ogeom::topo::VertexData::new(point(p)))
            }
            LoftSection::Point(_) => {
                return Err("only the last of a pipe's sections may be a point".into());
            }
            LoftSection::Face(_) => {
                return Err("a pipe's further sections are sketches or a last point".into());
            }
        });
    }
    let anchor = if placed_edge_start || matches!(path, PipePath::Profile(_)) {
        Anchor::Occurrence
    } else {
        Anchor::Local
    };
    pipe_from(
        model,
        base,
        built,
        normal,
        (&spine_wire, anchor),
        frame,
        corner,
        faces,
        twist,
        certification,
    )
}

/// Edges joined end to end into one wire, in whatever order they come.
fn edge_wire(model: &mut Model, edges: &[Shape]) -> Result<Shape, String> {
    if edges.is_empty() {
        return Err("the pipe's path names no edges".into());
    }
    ogeom::algo::make_wire_unordered(model, edges, tol())
        .map(|b| b.shape)
        .map_err(|e| format!("the path's edges do not join end to end: {e}"))
}

enum Anchor {
    Local,
    Occurrence,
}

/// Sweep the built profile (whose plane's normal is `normal`) down
/// `spine`, as [`pipe_tool`] says.
#[allow(clippy::too_many_arguments)]
fn pipe_from(
    model: &mut Model,
    base: Option<&Shape>,
    built: profile::BuiltProfile,
    normal: Direction,
    spine: (&Shape, Anchor),
    frame: &PipeFrame,
    corner: PipeCorner,
    section_faces: Vec<Shape>,
    twist: &PipeTwist,
    certification: Option<f64>,
) -> Result<(Shape, Option<f64>), String> {
    if certification.is_some() {
        if !section_faces.is_empty() {
            return Err("certified pipes do not support further sections".into());
        }
        if corner != PipeCorner::Transformed {
            return Err("certified pipes do not support corner transitions".into());
        }
    }
    let support = match frame {
        PipeFrame::SurfaceNormal { support } | PipeFrame::FaceNormal { support } => {
            if certification.is_none() {
                return Err("support-normal pipes require a certification tolerance".into());
            }
            if !support
                .point
                .iter()
                .chain(&support.normal)
                .all(|v| v.is_finite())
            {
                return Err("the pipe's support face probe must be finite".into());
            }
            let base = base.ok_or("the pipe's support face needs an existing solid")?;
            Some(
                crate::probe::face_for(model, base, support, crate::probe::Reach::Pick)
                    .map_err(|e| format!("the pipe's support face: {e}"))?,
            )
        }
        _ => None,
    };
    let surface = if matches!(frame, PipeFrame::SurfaceNormal { .. }) {
        Some(support_surface(
            model,
            support.as_ref().expect("resolved above"),
        )?)
    } else {
        None
    };
    let (spine_wire, anchor) = spine;
    // The walls are named after the profile's segments.
    crate::naming::record_profile(&built);
    let guide = match frame {
        PipeFrame::Auxiliary { path } => {
            let wire = path
                .wires
                .first()
                .ok_or_else(|| "the pipe's auxiliary path has no wire".to_string())?;
            Some(
                profile::build_wire(model, &path.plane, wire, false)
                    .map_err(|e| format!("the pipe's auxiliary path: {e}"))?,
            )
        }
        _ => None,
    };
    let law = match frame {
        PipeFrame::RotationMinimizing => PipeLaw::RotationMinimizing,
        PipeFrame::Frenet => PipeLaw::Frenet,
        PipeFrame::Binormal { direction } => {
            let d = vector(direction);
            PipeLaw::Binormal(
                Direction::new(d, tol())
                    .map_err(|_| "the pipe's binormal direction is zero".to_string())?,
            )
        }
        PipeFrame::Auxiliary { .. } => PipeLaw::Auxiliary {
            guide: guide.as_ref().expect("built above"),
        },
        PipeFrame::SurfaceNormal { .. } => {
            PipeLaw::SurfaceNormal(surface.as_ref().expect("placed above"))
        }
        PipeFrame::FaceNormal { .. } => {
            PipeLaw::FaceNormal(support.as_ref().expect("resolved above"))
        }
        PipeFrame::Fixed => PipeLaw::Fixed,
    };
    let corners = match corner {
        PipeCorner::Transformed => PipeCorners::Mitre,
        PipeCorner::Right => PipeCorners::Extended,
        PipeCorner::Round => PipeCorners::Round,
    };

    let (start, tangent) = spine_start(model, spine_wire, anchor)?;

    // The sweep wants the profile sitting at the spine start, square to its
    // tangent. Sketches rarely oblige exactly: rotate the profile's normal
    // onto the tangent and move its centroid onto the start.
    let centroid = profile::profile_centroid(model, &built)?;
    let rotate = rotation_aligning(normal, tangent, centroid);
    let translate = Transform::translation(start - centroid);
    let place = translate * rotate;

    if !section_faces.is_empty() {
        let [face] = built.faces.as_slice() else {
            return Err("a pipe through several sections sweeps a single region".into());
        };
        let mut faces = vec![
            transformed(model, face, place)
                .map(traced)
                .map_err(|e| format!("placing the pipe profile failed: {e}"))?,
        ];
        faces.extend(section_faces);
        let frenet = matches!(frame, PipeFrame::Frenet);
        return make_pipe_sections(model, &faces, spine_wire, frenet, SKIN_TOLERANCE, tol())
            .map(|built| (traced(built), None))
            .map_err(|e| format!("pipe sweep failed: {e}"));
    }

    let faces = super::sweep::profile_faces(model, &built)?;
    let placed = transformed(model, &faces, place)
        .map(traced)
        .map_err(|e| format!("placing the pipe profile failed: {e}"))?;
    if let Some(tolerance) = certification {
        let twist = match twist {
            PipeTwist::Linear(degrees) => SpineLaw::Linear(degrees.to_radians()),
            PipeTwist::Through(points) => SpineLaw::Through(
                points
                    .iter()
                    .map(|&(share, degrees)| (share, degrees.to_radians()))
                    .collect(),
            ),
        };
        let certified = ogeom::offset::make_pipe_shell_certified(
            model,
            &placed,
            spine_wire,
            &law,
            &twist,
            tolerance,
            tol(),
        )
        .map_err(|e| format!("certified pipe sweep failed: {e}"))?;
        return Ok((traced(certified.built), Some(certified.error)));
    }
    make_pipe_shell_with(
        model,
        &placed,
        spine_wire,
        &law,
        corners,
        SKIN_TOLERANCE,
        tol(),
    )
    .map(|built| (traced(built), None))
    .map_err(|e| format!("pipe sweep failed: {e}"))
}

/// The support face's untrimmed carrier, including both geometry and
/// occurrence placements, in the body's frame.
fn support_surface(model: &Model, face: &Shape) -> Result<SurfaceGeometry, String> {
    let data = model
        .node(face)
        .and_then(|node| node.data().as_face())
        .ok_or("the pipe's support is not a face")?;
    let surface = model
        .geometry()
        .surface(data.surface)
        .ok_or("the pipe's support face has no surface")?;
    let occurrence = face
        .transform(model.datums())
        .map_err(|e| format!("placing the pipe's support face failed: {e}"))?;
    let geometry = data
        .location
        .composed(model.datums())
        .map_err(|e| format!("placing the pipe's support surface failed: {e}"))?;
    surface
        .transformed(&(occurrence * geometry), tol())
        .map_err(|e| format!("placing the pipe's support surface failed: {e}"))
}

/// Start point and unit tangent of a wire's first edge.
fn spine_start(model: &Model, wire: &Shape, anchor: Anchor) -> Result<(Point, Vector), String> {
    let edges = model
        .children_of(wire)
        .map_err(|e| format!("pipe spine wire: {e}"))?;
    let mut first = edges
        .into_iter()
        .next()
        .ok_or_else(|| "pipe spine wire has no edges".to_string())?;
    if matches!(anchor, Anchor::Local) {
        first = first.located(ogeom::topo::Location::identity());
    }
    let (geometry, range) =
        crate::queries::edge_curve(model, &first).map_err(|e| format!("pipe spine: {e}"))?;
    // The profile's lean needs the exact tangent in the direction of travel.
    let reversed = first.orientation() == ogeom::topo::Orientation::Reversed;
    let t0 = if reversed { range.1 } else { range.0 };
    let start = geometry
        .point_at(t0, tol())
        .map_err(|e| format!("pipe spine start: {e}"))?;
    let tangent = geometry
        .d1_at(t0, tol())
        .map_err(|e| format!("pipe spine tangent: {e}"))?;
    let len = tangent.magnitude();
    if len <= 1e-12 {
        return Err("pipe spine tangent is degenerate".into());
    }
    let direction = if reversed { -tangent } else { tangent };
    Ok((start, direction * (1.0 / len)))
}

/// Rotation about the profile centroid taking `normal` onto whichever of
/// ±`tangent` it is closer to. Identity when already aligned.
fn rotation_aligning(normal: Direction, tangent: Vector, about: Point) -> Transform {
    let n = normal.vector();
    let t = if n.dot(tangent) >= 0.0 {
        tangent
    } else {
        -tangent
    };
    let cross = n.cross(t);
    let sin = cross.magnitude();
    let cos = n.dot(t);
    let angle = sin.atan2(cos);
    if angle.abs() < 1e-9 {
        return Transform::IDENTITY;
    }
    let Ok(axis_dir) = Direction::new(cross, tol()) else {
        return Transform::IDENTITY;
    };
    Transform::rotation(Axis::new(about, axis_dir), angle)
}
