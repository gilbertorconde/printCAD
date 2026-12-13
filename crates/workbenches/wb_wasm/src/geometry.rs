//! What a package asks of a body's geometry (`geom.*` calls), and the
//! cosmetic threads its plans declare, drawn on the round faces the
//! body's build measured for them.
//!
//! The kernel answers in the body's own frame; the names come from the
//! body's mesh, which records each face's name and the two faces each
//! outline edge runs between, matched to the kernel's answer by where it
//! lies.

use bench_api::{CosmeticThread, calls};
use core_document::mesh_query::{nearest_on_segment, triangle_distance_sq};
use core_document::{BodyPlacement, EdgeCircle, WorkbenchRuntimeContext};
use glam::{DVec3, Vec3};
use kernel_api::{ProbeAnswer, ProfilePlane, ShapeProbe, TriMesh};
use serde_json::{Value, json};

use crate::host::{body_id, str_arg};

/// A read-only geometry question: the kernel asked of a body's solid in
/// its own frame, the answer put where the body sits.
pub(crate) fn call(
    ctx: &WorkbenchRuntimeContext<'static>,
    command: &str,
    args: &Value,
) -> Result<Value, String> {
    let kernel = ctx.kernel.ok_or("no kernel is at hand to answer")?;
    let text = str_arg(args, "body")?;
    let body = body_id(text)?;
    let document = &*ctx.document;
    let brep = document
        .derived()
        .imported_brep_blob(body)
        .ok_or_else(|| format!("body {text} has no solid shape"))?;
    let placement = document.body_placement(body);
    let mesh = document.derived().imported_geometry(body).map(|g| &*g.mesh);
    let point = |p: [f64; 3]| placement.point(p.map(|v| v as f32));
    let direction = |d: [f64; 3]| placement.direction(d.map(|v| v as f32));
    let local = |p: [f32; 3]| placement.inverse().point(p).map(f64::from);
    match command {
        calls::GEOM_HOLES => {
            let (holes, _) = kernel.recognize_holes(brep).map_err(|e| e.to_string())?;
            Ok(Value::Array(
                holes
                    .into_iter()
                    .map(|h| {
                        json!({
                            "entry": point(h.entry),
                            "direction": direction(h.direction),
                            "diameter": h.diameter,
                            "depth": h.depth,
                            "through": h.through,
                            "drill_point_deg": h.drill_point_deg,
                        })
                    })
                    .collect(),
            ))
        }
        calls::GEOM_FACE_EDGES => {
            let at = vec3_arg(args, "point")?;
            let edges = kernel
                .face_edges(brep, local(at))
                .map_err(|e| e.to_string())?;
            Ok(Value::Array(
                edges
                    .into_iter()
                    .map(|(p, d)| json!({"point": point(p), "direction": direction(d)}))
                    .collect(),
            ))
        }
        calls::GEOM_SECTION => {
            let world = plane_arg(args)?;
            let plane = placed_plane(&world, &placement.inverse());
            let near = match args.get("face") {
                Some(Value::Null) | None => None,
                Some(_) => Some(local(vec3_arg(args, "face")?)),
            };
            let runs = kernel
                .section(brep, &plane, near)
                .map_err(|e| e.to_string())?;
            let loops = runs
                .into_iter()
                .map(|run| bench_api::SectionLoop {
                    closed: run.closed,
                    curves: run
                        .curves
                        .into_iter()
                        .map(|c| {
                            let points = world_points(&placement, &c.points);
                            let face = mesh.and_then(|m| {
                                let at = middle(&points)?;
                                face_name(m, nearest_face(m, at)?)
                            });
                            bench_api::SectionCurve {
                                curve: c.curve,
                                reversed: c.reversed,
                                points: points.iter().map(|p| p.map(f64::from)).collect(),
                                face,
                            }
                        })
                        .collect(),
                })
                .collect();
            serde_json::to_value(bench_api::Section {
                plane: world,
                loops,
            })
            .map_err(|e| e.to_string())
        }
        calls::GEOM_FACE_LOOPS => {
            let near = match args.get("point") {
                Some(Value::Null) | None => None,
                Some(_) => Some(vec3_arg(args, "point")?),
            };
            let name = args.get("name").and_then(Value::as_u64);
            let at = match (name, near) {
                (Some(name), near) => mesh
                    .and_then(|m| point_on_named(m, name, near.map(Vec3::from_array)))
                    .map(|p| p.to_array())
                    .ok_or_else(|| format!("body {text} has no face named {name}"))?,
                (None, Some(near)) => near,
                (None, None) => return Err("argument `point` or `name` is required".into()),
            };
            let name =
                name.or_else(|| mesh.and_then(|m| face_name(m, nearest_face(m, Vec3::from(at))?)));
            let loops = kernel
                .face_loops(brep, local(at))
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|edges| {
                    edges
                        .into_iter()
                        .map(|e| {
                            let points = world_points(&placement, &e.points);
                            let curve = e.curve.map(|c| {
                                c.moved(|p| placement.point(p), |d| placement.direction(d))
                            });
                            let (length, circle) = match curve {
                                Some(curve) => {
                                    (f64::from(curve.length), EdgeCircle::of_curve(&curve))
                                }
                                None => (
                                    points
                                        .windows(2)
                                        .map(|w| {
                                            f64::from(Vec3::from(w[0]).distance(Vec3::from(w[1])))
                                        })
                                        .sum(),
                                    EdgeCircle::fit(&points),
                                ),
                            };
                            bench_api::LoopEdge {
                                length,
                                circle: circle.map(|c| bench_api::EdgeCircle {
                                    center: c.center,
                                    normal: c.normal,
                                    radius: c.radius,
                                }),
                                seam: e.seam,
                                faces: mesh.and_then(|m| edge_faces(m, middle(&points)?)),
                                points: points.iter().map(|p| p.map(f64::from)).collect(),
                            }
                        })
                        .collect()
                })
                .collect();
            serde_json::to_value(bench_api::FaceLoops { name, loops }).map_err(|e| e.to_string())
        }
        other => Err(format!("no geometry question `{other}`")),
    }
}

fn vec3_arg(args: &Value, name: &str) -> Result<[f32; 3], String> {
    let at: Vec<f32> = args
        .get(name)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_f64)
                .map(|v| v as f32)
                .collect()
        })
        .unwrap_or_default();
    match at[..] {
        [x, y, z] if at.iter().all(|v| v.is_finite()) => Ok([x, y, z]),
        _ => Err(format!("argument `{name}` must be [x, y, z]")),
    }
}

/// The `plane` argument: an origin and a normal, and the direction its
/// 2D coordinates run along when given (square to the normal), else one
/// chosen square to it.
fn plane_arg(args: &Value) -> Result<ProfilePlane, String> {
    let plane = args.get("plane").ok_or("argument `plane` is required")?;
    let origin = Vec3::from(vec3_arg(plane, "origin").map_err(|e| format!("plane: {e}"))?);
    let normal = Vec3::from(vec3_arg(plane, "normal").map_err(|e| format!("plane: {e}"))?)
        .try_normalize()
        .ok_or("plane: `normal` has no length")?;
    let given = match plane.get("x_axis") {
        Some(Value::Null) | None => None,
        Some(_) => Some(Vec3::from(
            vec3_arg(plane, "x_axis").map_err(|e| format!("plane: {e}"))?,
        )),
    };
    let x = given
        .unwrap_or_else(|| normal.any_orthonormal_vector())
        .reject_from_normalized(normal)
        .try_normalize()
        .ok_or("plane: `x_axis` runs along the normal")?;
    let y = normal.cross(x);
    let f = |v: Vec3| v.to_array().map(f64::from);
    Ok(ProfilePlane {
        origin: f(origin),
        x_axis: f(x),
        y_axis: f(y),
        normal: f(normal),
    })
}

/// `plane` moved by `placement`, its 2D coordinates kept.
fn placed_plane(plane: &ProfilePlane, placement: &BodyPlacement) -> ProfilePlane {
    let point = |p: [f64; 3]| placement.point(p.map(|c| c as f32)).map(f64::from);
    let turn = |d: [f64; 3]| placement.direction(d.map(|c| c as f32)).map(f64::from);
    ProfilePlane {
        origin: point(plane.origin),
        x_axis: turn(plane.x_axis),
        y_axis: turn(plane.y_axis),
        normal: turn(plane.normal),
    }
}

fn world_points(placement: &BodyPlacement, points: &[[f64; 3]]) -> Vec<[f32; 3]> {
    points
        .iter()
        .map(|p| placement.point(p.map(|v| v as f32)))
        .collect()
}

/// Halfway along a polyline's middle piece: on the curve for a straight
/// one, and away from the ends a neighbouring curve shares.
fn middle(points: &[[f32; 3]]) -> Option<Vec3> {
    let i = points.len().checked_sub(2)? / 2;
    Some((Vec3::from(points[i]) + Vec3::from(points[i + 1])) * 0.5)
}

/// The kernel face of `mesh` whose triangles pass nearest `p`.
pub(crate) fn nearest_face(mesh: &TriMesh, p: Vec3) -> Option<u32> {
    let mut best: Option<(f32, u32)> = None;
    for (t, face) in mesh.faces.iter().enumerate() {
        let corner = |k: usize| Vec3::from(mesh.positions[mesh.indices[3 * t + k] as usize]);
        let d = triangle_distance_sq(p, corner(0), corner(1), corner(2));
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, *face));
        }
    }
    best.map(|(_, face)| face)
}

fn face_name(mesh: &TriMesh, face: u32) -> Option<u64> {
    mesh.face_names
        .get(face as usize)
        .copied()
        .filter(|n| *n != 0)
}

/// A point on the face named `name`: of several (a face a later feature
/// split), the one nearest `near`.
fn point_on_named(mesh: &TriMesh, name: u64, near: Option<Vec3>) -> Option<Vec3> {
    let mut best: Option<(f32, Vec3)> = None;
    for (t, face) in mesh.faces.iter().enumerate() {
        if face_name(mesh, *face) != Some(name) {
            continue;
        }
        let corner = |k: usize| Vec3::from(mesh.positions[mesh.indices[3 * t + k] as usize]);
        let (a, b, c) = (corner(0), corner(1), corner(2));
        let centre = (a + b + c) / 3.0;
        let d = near.map_or(0.0, |n| triangle_distance_sq(n, a, b, c));
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, centre));
        }
        if near.is_none() {
            break;
        }
    }
    best.map(|(_, p)| p)
}

/// The names of the two faces the outline edge of `mesh` nearest `p` runs
/// between.
fn edge_faces(mesh: &TriMesh, p: Vec3) -> Option<[u64; 2]> {
    let mut best: Option<(f32, u32)> = None;
    for (pair, id) in mesh.edges.as_chunks::<2>().0.iter().zip(&mesh.edge_ids) {
        let a = Vec3::from(mesh.positions[pair[0] as usize]);
        let b = Vec3::from(mesh.positions[pair[1] as usize]);
        let d = nearest_on_segment(p, a, b).distance_squared(p);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, *id));
        }
    }
    let names = *mesh.edge_faces.get(best?.1 as usize)?;
    names.iter().all(|n| *n != 0).then_some(names)
}

/// How many line pieces a cosmetic thread draws per turn.
const THREAD_SEGMENTS_PER_TURN: f32 = 24.0;

/// Past this many pieces a thread is not drawn: a pitch far too fine for
/// its length.
const THREAD_MOST_PIECES: f32 = 100_000.0;

/// How far off its face a thread is drawn, as a part of the radius, so
/// the face does not hide it.
const THREAD_CLEARANCE: f32 = 0.02;

/// The round face a thread is on, in the body's frame.
pub(crate) struct ThreadFace {
    /// Where on the axis the thread starts: at the face's end nearest the
    /// thread's point.
    pub start: Vec3,
    /// Along the axis from `start`, over the face.
    pub into: Vec3,
    /// The face's radius at `start`.
    pub radius: f32,
    /// How much the radius grows per unit along `into`: zero on a
    /// cylinder.
    pub taper: f32,
    /// A bore's face, facing its axis, rather than a shank's.
    pub bore: bool,
    /// How far the face runs along its axis.
    pub length: f32,
}

/// What `thread` asks of its body's solid: its round face (found by name,
/// else at its point), the face's cylinder or cone and how far the faces
/// on it reach along its axis.
pub(crate) fn thread_probe(thread: &CosmeticThread) -> ShapeProbe {
    ShapeProbe::RoundFace {
        point: thread.point,
        normal: [0.0; 3],
        name: thread.name.unwrap_or(0),
    }
}

/// `thread`'s round face as the solid answered [`thread_probe`] (both in
/// the body's frame). `None` when the answer is not a round face's.
pub(crate) fn thread_face(answer: &ProbeAnswer, thread: &CosmeticThread) -> Option<ThreadFace> {
    let ProbeAnswer::RoundFace {
        origin,
        axis,
        radius,
        low,
        high,
        facing_axis,
        taper,
    } = *answer
    else {
        return None;
    };
    let (origin, axis) = (DVec3::from(origin), DVec3::from(axis).normalize_or_zero());
    let radius_at = |t: f64| radius + taper * t;
    if axis == DVec3::ZERO || radius_at(low) <= 0.0 || radius_at(high) <= 0.0 || high <= low {
        return None;
    }
    let along = (DVec3::from(thread.point) - origin).dot(axis);
    let (start, into, taper) = if along - low <= high - along {
        (low, axis, taper)
    } else {
        (high, -axis, -taper)
    };
    Some(ThreadFace {
        start: (origin + axis * start).as_vec3(),
        into: into.as_vec3(),
        radius: radius_at(start) as f32,
        taper: taper as f32,
        bore: facing_axis,
        length: (high - low) as f32,
    })
}

/// `thread` as a helix over its round face as the solid answered
/// [`thread_probe`] ([`thread_face`]). Empty when it has no such face, or
/// the thread has no pitch or length.
pub(crate) fn thread_helix(answer: &ProbeAnswer, thread: &CosmeticThread) -> Vec<[f32; 3]> {
    let Some(face) = thread_face(answer, thread) else {
        return Vec::new();
    };
    let pitch = thread.pitch as f32;
    if !pitch.is_finite() || pitch <= 0.0 {
        return Vec::new();
    }
    // A bore faces its axis: the thread goes just inside it.
    let drawn = |down: f32| {
        let radius = face.radius + face.taper * down;
        if face.bore {
            radius * (1.0 - THREAD_CLEARANCE)
        } else {
            radius * (1.0 + THREAD_CLEARANCE)
        }
    };
    let length = match thread.length as f32 {
        l if l > 0.0 => l.min(face.length),
        _ => face.length,
    };
    let pieces = (length / pitch * THREAD_SEGMENTS_PER_TURN).ceil();
    if !pieces.is_finite() || !(1.0..=THREAD_MOST_PIECES).contains(&pieces) {
        return Vec::new();
    }
    let into = face.into;
    let u = into.any_orthonormal_vector();
    let v = into.cross(u);
    let turn = if thread.left_handed { -1.0 } else { 1.0 };
    let pieces = pieces as usize;
    (0..=pieces)
        .map(|i| {
            let down = length * i as f32 / pieces as f32;
            let angle = turn * std::f32::consts::TAU * down / pitch;
            let (sin, cos) = angle.sin_cos();
            (face.start + into * down + drawn(down) * (cos * u + sin * v)).to_array()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_api::FaceSurface;

    /// A tube's two round faces, as a mesh carries them: an outside of
    /// radius 5 facing out (face 0, named 11) and a bore of radius 3 facing
    /// in (face 1, named 22), both from z = 0 to 10 about the Z axis.
    fn tube() -> TriMesh {
        let mut mesh = TriMesh::default();
        for (face, radius, out) in [(0u32, 5.0f32, 1.0f32), (1, 3.0, -1.0)] {
            let base = mesh.positions.len() as u32;
            let sides = 24;
            for i in 0..sides {
                let a = i as f32 * std::f32::consts::TAU / sides as f32;
                let (s, c) = a.sin_cos();
                for z in [0.0, 10.0] {
                    mesh.positions.push([radius * c, radius * s, z]);
                    mesh.normals.push([out * c, out * s, 0.0]);
                }
            }
            for i in 0..sides {
                let (a, b) = (base + 2 * i, base + 2 * ((i + 1) % sides));
                mesh.indices.extend([a, b, a + 1, b, b + 1, a + 1]);
                mesh.faces.extend([face, face]);
            }
            mesh.face_surfaces.push(FaceSurface::Cylinder {
                origin: [0.0; 3],
                axis: [0.0, 0.0, 1.0],
                radius,
            });
        }
        mesh.face_names = vec![11, 22];
        mesh
    }

    fn radius_of(p: &[f32; 3]) -> f32 {
        (p[0] * p[0] + p[1] * p[1]).sqrt()
    }

    /// The answer a tube's round face gives about the Z axis from z = 0
    /// to 10: its bore of radius 3, facing the axis, or its outside of
    /// radius 5.
    fn tube_face(bore: bool) -> ProbeAnswer {
        ProbeAnswer::RoundFace {
            origin: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            radius: if bore { 3.0 } else { 5.0 },
            low: 0.0,
            high: 10.0,
            facing_axis: bore,
            taper: 0.0,
        }
    }

    /// A thread on a bore is drawn just inside it, one helix of its pitch
    /// down the face from the end nearest its point; on a shank, just
    /// outside, and as long as asked.
    #[test]
    fn a_thread_winds_down_its_round_face_inside_a_bore_and_outside_a_shank() {
        let bore = CosmeticThread {
            point: [3.0, 0.0, 9.0],
            pitch: 1.0,
            ..Default::default()
        };
        let helix = thread_helix(&tube_face(true), &bore);
        assert_eq!(helix.len(), 10 * 24 + 1, "ten turns");
        assert!(helix.iter().all(|p| {
            let r = radius_of(p);
            r < 3.0 && r > 2.9
        }));
        assert!((helix[0][2] - 10.0).abs() < 1e-4, "from the near end");
        assert!(helix[helix.len() - 1][2].abs() < 1e-4);
        // Each turn comes back round to where it began.
        let (a, b) = (Vec3::from(helix[0]), Vec3::from(helix[24]));
        assert!(((a - b).length() - 1.0).abs() < 1e-3);

        let shank = CosmeticThread {
            point: [0.0, 5.0, 1.0],
            pitch: 0.5,
            length: 4.0,
            ..Default::default()
        };
        let helix = thread_helix(&tube_face(false), &shank);
        assert!(
            helix
                .iter()
                .all(|p| radius_of(p) > 5.0 && radius_of(p) < 5.2)
        );
        assert!(helix[0][2].abs() < 1e-4);
        assert!((helix[helix.len() - 1][2] - 4.0).abs() < 1e-4);
    }

    /// On a cone the helix's radius follows the answer's taper from the
    /// end it starts at: a taper narrowing from 5 at z = 0 to 4 at z = 10,
    /// its answer given about its middle, drawn just outside all along.
    #[test]
    fn a_thread_on_a_cone_follows_its_radius() {
        let cone = ProbeAnswer::RoundFace {
            origin: [0.0, 0.0, 5.0],
            axis: [0.0, 0.0, 1.0],
            radius: 4.5,
            low: -5.0,
            high: 5.0,
            facing_axis: false,
            taper: -0.1,
        };
        let shank = CosmeticThread {
            point: [0.0, 4.9, 1.0],
            pitch: 1.0,
            ..Default::default()
        };
        let helix = thread_helix(&cone, &shank);
        assert_eq!(helix.len(), 10 * 24 + 1, "ten turns");
        for p in &helix {
            let want = (5.0 - 0.1 * p[2]) * (1.0 + THREAD_CLEARANCE);
            assert!(
                (radius_of(p) - want).abs() < 1e-4,
                "{p:?}: {}",
                radius_of(p)
            );
        }
        let face = thread_face(&cone, &shank).expect("the taper is round");
        assert!((face.radius - 5.0).abs() < 1e-6 && face.start.distance(Vec3::ZERO) < 1e-6);
    }

    /// A thread's face starts at the end nearest its point and runs along
    /// the axis from there, as long as the answer's stretch: where a
    /// bore's thread opens and which way it goes in.
    #[test]
    fn a_thread_face_starts_at_the_end_nearest_its_point() {
        let bore = CosmeticThread {
            point: [3.0, 0.0, 9.0],
            pitch: 1.0,
            ..Default::default()
        };
        let face = thread_face(&tube_face(true), &bore).expect("the bore is round");
        assert!(face.bore);
        assert!(face.start.distance(Vec3::new(0.0, 0.0, 10.0)) < 1e-5);
        assert!(face.into.distance(Vec3::NEG_Z) < 1e-6);
        assert!((face.radius - 3.0).abs() < 1e-6 && (face.length - 10.0).abs() < 1e-5);
        let shank = CosmeticThread {
            point: [0.0, 5.0, 1.0],
            ..bore
        };
        let face = thread_face(&tube_face(false), &shank).expect("the outside is round");
        assert!(!face.bore);
        assert!(face.start.distance(Vec3::ZERO) < 1e-5 && face.into.distance(Vec3::Z) < 1e-6);
    }

    /// A thread asks for its face by name and point; an answer that is
    /// not a round face's, or no pitch, draws nothing.
    #[test]
    fn a_thread_asks_its_face_and_draws_nothing_off_a_round_one() {
        let named = CosmeticThread {
            point: [5.0, 0.0, 0.0],
            name: Some(22),
            pitch: 1.0,
            ..Default::default()
        };
        assert_eq!(
            thread_probe(&named),
            ShapeProbe::RoundFace {
                point: [5.0, 0.0, 0.0],
                normal: [0.0; 3],
                name: 22
            }
        );
        let flat = CosmeticThread {
            pitch: 0.0,
            ..named.clone()
        };
        assert!(thread_helix(&tube_face(true), &flat).is_empty());
        let off_round = ProbeAnswer::Face {
            point: [0.0; 3],
            normal: [0.0, 0.0, 1.0],
            surface: FaceSurface::Other,
        };
        assert!(thread_helix(&off_round, &named).is_empty());
    }

    /// A point finds the face its triangles pass nearest, and that face's
    /// name; a name finds a point on its face.
    #[test]
    fn faces_are_found_by_point_and_by_name() {
        let mesh = tube();
        assert_eq!(nearest_face(&mesh, Vec3::new(0.0, 3.1, 5.0)), Some(1));
        assert_eq!(face_name(&mesh, 0), Some(11));
        let on = point_on_named(&mesh, 11, None).expect("a point on the outside");
        assert_eq!(nearest_face(&mesh, on), Some(0));
        assert!(point_on_named(&mesh, 99, None).is_none());
    }

    /// An outline edge near a point gives the names of its two faces, none
    /// where the mesh names them not.
    #[test]
    fn an_edge_is_named_by_its_two_faces() {
        let mut mesh = TriMesh {
            positions: vec![[0.0; 3], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]],
            edges: vec![0, 1, 1, 2],
            edge_ids: vec![0, 1],
            edge_faces: vec![[1, 2], [2, 0]],
            ..Default::default()
        };
        assert_eq!(edge_faces(&mesh, Vec3::new(5.0, 0.1, 0.0)), Some([1, 2]));
        assert_eq!(edge_faces(&mesh, Vec3::new(10.0, 6.0, 0.0)), None);
        mesh.edge_faces.clear();
        assert_eq!(edge_faces(&mesh, Vec3::new(5.0, 0.1, 0.0)), None);
    }

    /// A plane given by its origin and normal alone gets axes square to
    /// it; a body's frame moves it keeping its 2D coordinates.
    #[test]
    fn a_plane_argument_reads_with_or_without_its_axis() {
        let plane = plane_arg(&json!({"plane": {"origin": [0, 0, 4], "normal": [0, 0, 2]}}))
            .expect("reads");
        let n = Vec3::from(plane.normal.map(|v| v as f32));
        let x = Vec3::from(plane.x_axis.map(|v| v as f32));
        let y = Vec3::from(plane.y_axis.map(|v| v as f32));
        assert!((n - Vec3::Z).length() < 1e-6);
        assert!(x.dot(n).abs() < 1e-6 && (x.cross(y) - n).length() < 1e-6);
        let given = plane_arg(&json!({"plane": {
            "origin": [0, 0, 0], "normal": [0, 0, 1], "x_axis": [1, 0, 0.5]
        }}))
        .unwrap();
        assert_eq!(given.x_axis, [1.0, 0.0, 0.0]);
        assert!(plane_arg(&json!({"plane": {"origin": [0, 0, 0], "normal": [0, 0, 0]}})).is_err());
        assert!(plane_arg(&json!({})).is_err());
    }
}
