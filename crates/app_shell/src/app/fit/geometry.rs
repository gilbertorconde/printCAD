//! Signed, per-side clearances in world millimetres. Preview meshes are
//! display-only copies of the second selected face, not solid edits.

use core_document::FaceRef;
use glam::{DVec2, DVec3};
use kernel_api::{FaceSurface, TriMesh};

// Directions and distances allow for the f32 coordinates of placed faces,
// not manufacturing tolerances or a default fit allowance.
const DIRECTION_EPS: f64 = 1e-6;
const ROUNDING: f64 = 8.0 * f32::EPSILON as f64;

#[derive(Debug)]
pub(super) struct Measurement {
    pub(super) gap: f64,
    pub(super) kind: &'static str,
    change: Change,
}

#[derive(Debug)]
enum Change {
    Plane {
        normal: DVec3,
        origin: DVec3,
    },
    Cylinder {
        origin: DVec3,
        axis: DVec3,
        radius: f64,
        gap_sign: f64,
    },
}

impl Measurement {
    /// Move only B's face to a signed per-side target; retain its tessellation,
    /// normals and outline indices. The caller must supply the measured face B.
    pub(super) fn preview(&self, bm: &TriMesh, target: f64) -> Result<TriMesh, String> {
        if !target.is_finite() {
            return Err("The target clearance must be finite.".into());
        }
        validate_mesh(bm)?;
        let delta = target - self.gap;
        let mut ghost = match self.change {
            Change::Plane { normal, origin } => {
                check_plane_mesh(bm, origin, normal)?;
                let mut ghost = bm.clone();
                for p in &mut ghost.positions {
                    *p = finite_position(world(*p) + normal * delta)?;
                }
                for surface in &mut ghost.face_surfaces {
                    if let FaceSurface::Plane { origin, .. } = surface {
                        *origin = finite_position(world(*origin) + normal * delta)?;
                    }
                }
                ghost
            }
            Change::Cylinder {
                origin,
                axis,
                radius,
                gap_sign,
            } => {
                check_cylinder_mesh(bm, origin, axis, radius)?;
                let next_radius = radius + gap_sign * delta;
                if !next_radius.is_finite() || next_radius <= 0.0 {
                    return Err("This target would make face B's radius nonpositive.".into());
                }
                let display_radius = next_radius as f32;
                if !display_radius.is_finite() || display_radius <= 0.0 {
                    return Err("The preview radius is outside the display range.".into());
                }
                let scale = next_radius / radius;
                let mut ghost = bm.clone();
                for p in &mut ghost.positions {
                    let offset = world(*p) - origin;
                    let axial = axis * offset.dot(axis);
                    *p = finite_position(origin + axial + (offset - axial) * scale)?;
                }
                for surface in &mut ghost.face_surfaces {
                    if let FaceSurface::Cylinder { radius: r, .. } = surface {
                        *r = display_radius;
                    }
                }
                ghost
            }
        };
        // Curves describe exact kernel edges; the ghost's outlines are the
        // deformed vertices, not kernel-queryable analytic curves.
        ghost.edge_curves.clear();
        Ok(ghost)
    }
}

pub(super) fn measure(
    a: &FaceRef,
    am: &TriMesh,
    b: &FaceRef,
    bm: &TriMesh,
) -> Result<Measurement, String> {
    validate_pick(a)?;
    validate_pick(b)?;
    validate_mesh(am)?;
    validate_mesh(bm)?;
    match (a.surface, b.surface) {
        (
            Some(FaceSurface::Plane {
                origin: ao,
                normal: an,
            }),
            Some(FaceSurface::Plane {
                origin: bo,
                normal: bn,
            }),
        ) => {
            let (ao, bo) = (finite_vector(ao)?, finite_vector(bo)?);
            let (an, bn) = (direction(an)?, direction(bn)?);
            if an.cross(bn).length() > DIRECTION_EPS || an.dot(bn) >= 0.0 {
                return Err("Select parallel planes with opposite outward normals.".into());
            }
            check_plane_mesh(am, ao, an)?;
            check_plane_mesh(bm, bo, bn)?;
            let (u, v) = basis(an);
            let at = projected_triangles(am, ao, u, v);
            let bt = projected_triangles(bm, ao, u, v);
            let eps = mesh_tolerance(am).max(mesh_tolerance(bm));
            if !at
                .iter()
                .any(|a| bt.iter().any(|b| triangles_overlap(a, b, eps)))
            {
                return Err("The trimmed planar faces have no overlapping area.".into());
            }
            Ok(Measurement {
                gap: (bo - ao).dot(an),
                kind: "Planar clearance",
                change: Change::Plane {
                    normal: an,
                    origin: bo,
                },
            })
        }
        (
            Some(FaceSurface::Cylinder {
                origin: ao,
                axis: aa,
                radius: ar,
            }),
            Some(FaceSurface::Cylinder {
                origin: bo,
                axis: ba,
                radius: br,
            }),
        ) => {
            let (ao, bo) = (finite_vector(ao)?, finite_vector(bo)?);
            let (aa, ba) = (direction(aa)?, direction(ba)?);
            let (ar, br) = (positive_radius(ar)?, positive_radius(br)?);
            if aa.cross(ba).length() > DIRECTION_EPS {
                return Err("Select coaxial cylindrical faces.".into());
            }
            check_cylinder_mesh(am, ao, aa, ar)?;
            check_cylinder_mesh(bm, bo, ba, br)?;
            let eps = mesh_tolerance(am).max(mesh_tolerance(bm));
            let (lo, hi) = axial_overlap(am, bm, ao, aa, eps)
                .ok_or("The cylindrical faces have no axial overlap.")?;
            // Compare both ends of the overlapping interval: axis origins may
            // stand anywhere on their lines, including far beyond the faces.
            for height in [lo, hi] {
                let offset = ao + aa * height - bo;
                if (offset - ba * offset.dot(ba)).length() > eps {
                    return Err("Select coaxial cylindrical faces.".into());
                }
            }
            let sa = material_side(a, ao, aa)?;
            let sb = material_side(b, bo, ba)?;
            if sa == sb {
                return Err(
                    "Select one bore wall and one shaft wall, not two of the same kind.".into(),
                );
            }
            if !cylinder_trims_overlap(am, bm, ao, aa, ar.min(br), eps)? {
                return Err("The trimmed cylindrical faces have no mating area.".into());
            }
            // An outward radial normal is a shaft; an inward one is a bore.
            // The radius difference is radial (per side), never diametral.
            Ok(Measurement {
                gap: sa * (br - ar),
                kind: "Radial clearance (per side)",
                change: Change::Cylinder {
                    origin: bo,
                    axis: ba,
                    radius: br,
                    gap_sign: -sb,
                },
            })
        }
        _ => Err("Select two exact planar faces or a coaxial bore and shaft.".into()),
    }
}

fn world(p: [f32; 3]) -> DVec3 {
    DVec3::from_array(p.map(f64::from))
}

fn finite_vector(p: [f32; 3]) -> Result<DVec3, String> {
    let p = world(p);
    if !p.is_finite() {
        return Err("The selected geometry contains nonfinite coordinates.".into());
    }
    Ok(p)
}

fn direction(p: [f32; 3]) -> Result<DVec3, String> {
    finite_vector(p)?
        .try_normalize()
        .ok_or_else(|| "The selected geometry has an invalid direction.".into())
}

fn positive_radius(radius: f32) -> Result<f64, String> {
    if !radius.is_finite() || radius <= 0.0 {
        return Err("The selected cylinder must have a finite positive radius.".into());
    }
    Ok(f64::from(radius))
}

fn finite_position(p: DVec3) -> Result<[f32; 3], String> {
    let p = p.as_vec3();
    if !p.is_finite() {
        return Err("The preview is outside the display coordinate range.".into());
    }
    Ok(p.to_array())
}

fn validate_pick(face: &FaceRef) -> Result<(), String> {
    finite_vector(face.point)?;
    direction(face.normal)?;
    Ok(())
}

fn validate_mesh(mesh: &TriMesh) -> Result<(), String> {
    if mesh.indices.is_empty()
        || !mesh.indices.len().is_multiple_of(3)
        || !mesh.edges.len().is_multiple_of(2)
        || mesh.normals.len() != mesh.positions.len()
        || mesh
            .indices
            .iter()
            .chain(&mesh.edges)
            .any(|&i| i as usize >= mesh.positions.len())
    {
        return Err("The selected face has no valid highlight mesh.".into());
    }
    for &p in &mesh.positions {
        finite_vector(p)?;
    }
    for &n in &mesh.normals {
        direction(n)?;
    }
    if !mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|i| world(mesh.positions[i as usize]));
        (b - a).cross(c - a).length_squared() > 0.0
    }) {
        return Err("The selected face has no area.".into());
    }
    Ok(())
}

fn mesh_tolerance(mesh: &TriMesh) -> f64 {
    mesh.positions
        .iter()
        .fold(1.0_f64, |scale, &p| scale.max(world(p).abs().max_element()))
        * ROUNDING
}

fn check_plane_mesh(mesh: &TriMesh, origin: DVec3, normal: DVec3) -> Result<(), String> {
    let eps = mesh_tolerance(mesh);
    if mesh
        .positions
        .iter()
        .any(|&p| (world(p) - origin).dot(normal).abs() > eps)
    {
        return Err("The face highlight does not match its exact plane.".into());
    }
    Ok(())
}

fn check_cylinder_mesh(
    mesh: &TriMesh,
    origin: DVec3,
    axis: DVec3,
    radius: f64,
) -> Result<(), String> {
    let eps = mesh_tolerance(mesh).max(radius * ROUNDING);
    if mesh.positions.iter().any(|&p| {
        let p = world(p) - origin;
        let radial = p - axis * p.dot(axis);
        radial.length() <= eps || (radial.length() - radius).abs() > eps
    }) {
        return Err("The face highlight does not match its exact cylinder.".into());
    }
    Ok(())
}

fn material_side(face: &FaceRef, origin: DVec3, axis: DVec3) -> Result<f64, String> {
    let offset = world(face.point) - origin;
    let radial = (offset - axis * offset.dot(axis))
        .try_normalize()
        .ok_or_else(|| "The cylindrical pick is on its axis; pick the wall again.".to_string())?;
    let alignment = radial.dot(direction(face.normal)?);
    // A picked triangle's normal is faceted, not the exact radial normal.
    // Require an unambiguous radial material side without requiring equality.
    if alignment.abs() < 0.5 {
        return Err("The cylinder's material side is ambiguous; pick the wall again.".into());
    }
    Ok(alignment.signum())
}

fn axial_overlap(
    am: &TriMesh,
    bm: &TriMesh,
    origin: DVec3,
    axis: DVec3,
    eps: f64,
) -> Option<(f64, f64)> {
    let intervals = |mesh: &TriMesh| {
        let mut spans: Vec<_> = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|tri| {
                let [a, b, c] = tri.map(|i| world(mesh.positions[i as usize]));
                if (b - a).cross(c - a).length_squared() == 0.0 {
                    return None;
                }
                let heights = [a, b, c].map(|p| (p - origin).dot(axis));
                let lo = heights.into_iter().fold(f64::INFINITY, f64::min);
                let hi = heights.into_iter().fold(f64::NEG_INFINITY, f64::max);
                (hi - lo > eps).then_some((lo, hi))
            })
            .collect();
        spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        spans
    };
    let (a, b) = (intervals(am), intervals(bm));
    let (mut i, mut j) = (0, 0);
    let mut overlap: Option<(f64, f64)> = None;
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if hi - lo > eps {
            overlap = Some(match overlap {
                Some((first, last)) => (first.min(lo), last.max(hi)),
                None => (lo, hi),
            });
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    overlap
}

fn basis(normal: DVec3) -> (DVec3, DVec3) {
    let seed = if normal.x.abs() < 0.9 {
        DVec3::X
    } else {
        DVec3::Y
    };
    let u = normal.cross(seed).normalize();
    (u, normal.cross(u))
}

fn projected_triangles(mesh: &TriMesh, origin: DVec3, u: DVec3, v: DVec3) -> Vec<[DVec2; 3]> {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|tri| {
            tri.map(|i| {
                let p = world(mesh.positions[i as usize]) - origin;
                DVec2::new(p.dot(u), p.dot(v))
            })
        })
        .filter(|tri| (tri[1] - tri[0]).perp_dot(tri[2] - tri[0]).abs() > 0.0)
        .collect()
}

fn cylinder_trims_overlap(
    am: &TriMesh,
    bm: &TriMesh,
    origin: DVec3,
    axis: DVec3,
    radius: f64,
    eps: f64,
) -> Result<bool, String> {
    use std::f64::consts::{PI, TAU};

    let (u, v) = basis(axis);
    // Unroll each trim triangle into angle/height coordinates. Scale angles
    // to millimetres on the smaller cylinder so the overlap tolerance has
    // the same physical meaning in both directions.
    let unroll = |mesh: &TriMesh| -> Result<Vec<[DVec2; 3]>, String> {
        let mut out = Vec::with_capacity(mesh.indices.len() / 3);
        for tri in mesh.indices.as_chunks::<3>().0 {
            let mut uv = tri.map(|i| {
                let p = world(mesh.positions[i as usize]) - origin;
                DVec2::new(p.dot(v).atan2(p.dot(u)), p.dot(axis))
            });
            let anchor = uv[0].x;
            for p in &mut uv {
                p.x = anchor + (p.x - anchor + PI).rem_euclid(TAU) - PI;
            }
            let lo = uv.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let hi = uv.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            if hi - lo >= PI - DIRECTION_EPS {
                return Err("The cylindrical highlight is too coarse; refine the mesh.".into());
            }
            for p in &mut uv {
                p.x *= radius;
            }
            if (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs() > 0.0 {
                out.push(uv);
            }
        }
        Ok(out)
    };
    let (a, b) = (unroll(am)?, unroll(bm)?);
    // The two faces need not choose the same side of the angular seam.
    for shift in [-TAU * radius, 0.0, TAU * radius] {
        for tri in &b {
            let moved = tri.map(|p| p + DVec2::new(shift, 0.0));
            if a.iter().any(|tri| triangles_overlap(tri, &moved, eps)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Separating-axis test on the actual trim triangles, not their convex hull
/// or bounds: a face inside another face's hole is not a mating plane.
fn triangles_overlap(a: &[DVec2; 3], b: &[DVec2; 3], eps: f64) -> bool {
    for tri in [a, b] {
        for i in 0..3 {
            let edge = tri[(i + 1) % 3] - tri[i];
            let axis = DVec2::new(-edge.y, edge.x).normalize();
            let span = |t: &[DVec2; 3]| {
                t.iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                        let d = p.dot(axis);
                        (lo.min(d), hi.max(d))
                    })
            };
            let (al, ah) = span(a);
            let (bl, bh) = span(b);
            if ah.min(bh) - al.max(bl) <= eps {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    // The fixtures use exact small coordinates. 1e-6 mm covers f32 roundoff
    // without hiding a radial/diametral or sign error.
    const EPS: f64 = 1e-6;

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() <= EPS, "{actual} != {expected}");
    }

    fn plane(z: f32, up: bool, x: f32, y: f32) -> (FaceRef, TriMesh) {
        let normal = [0.0, 0.0, if up { 1.0 } else { -1.0 }];
        let origin = [x, y, z];
        (
            FaceRef {
                point: origin,
                normal,
                surface: Some(FaceSurface::Plane { origin, normal }),
                name: 0,
            },
            TriMesh {
                positions: vec![
                    [x, y, z],
                    [x + 1.0, y, z],
                    [x + 1.0, y + 1.0, z],
                    [x, y + 1.0, z],
                ],
                normals: vec![normal; 4],
                indices: vec![0, 1, 2, 0, 2, 3],
                edges: vec![0, 1, 1, 2, 2, 3, 3, 0],
                ..Default::default()
            },
        )
    }

    fn cylinder(radius: f32, bore: bool, z: f32) -> (FaceRef, TriMesh) {
        let sign = if bore { -1.0 } else { 1.0 };
        let mut mesh = TriMesh::default();
        for h in [z, z + 2.0] {
            for radial in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]] {
                mesh.positions
                    .push([radial[0] * radius, radial[1] * radius, h]);
                mesh.normals.push([radial[0] * sign, radial[1] * sign, 0.0]);
            }
        }
        for i in 0..4 {
            let j = (i + 1) % 4;
            mesh.indices.extend([i, j, j + 4, i, j + 4, i + 4]);
            mesh.edges.extend([i, j, i + 4, j + 4]);
        }
        (
            FaceRef {
                point: [radius, 0.0, z + 1.0],
                normal: [sign, 0.0, 0.0],
                surface: Some(FaceSurface::Cylinder {
                    origin: [0.0; 3],
                    axis: [0.0, 0.0, 1.0],
                    radius,
                }),
                name: 0,
            },
            mesh,
        )
    }

    fn assert_ghost(before: &TriMesh, after: &TriMesh) {
        assert_eq!(after.normals, before.normals);
        assert_eq!(after.indices, before.indices);
        assert_eq!(after.edges, before.edges);
    }

    #[test]
    fn planes_keep_signed_interference_and_preview_only_b() {
        let (a, am) = plane(0.0, true, 0.0, 0.0);
        for gap in [-0.25, 0.0, 0.25] {
            let (b, bm) = plane(gap, false, 0.5, 0.0);
            for reverse in [false, true] {
                let (a, am, b, bm) = if reverse {
                    (&b, &bm, &a, &am)
                } else {
                    (&a, &am, &b, &bm)
                };
                let m = measure(a, am, b, bm).unwrap();
                close(m.gap, f64::from(gap));
                for target in [-0.125, 0.125] {
                    let original = bm.positions.clone();
                    let ghost = m.preview(bm, target).unwrap();
                    assert_ghost(bm, &ghost);
                    assert_eq!(bm.positions, original);
                    close(
                        measure(
                            a,
                            am,
                            &FaceRef {
                                surface: Some(FaceSurface::Plane {
                                    origin: ghost.positions[0],
                                    normal: b.normal,
                                }),
                                ..*b
                            },
                            &ghost,
                        )
                        .unwrap()
                        .gap,
                        target,
                    );
                }
            }
        }
    }

    #[test]
    fn plane_overlap_uses_trim_triangles_not_bounds_and_excludes_touching() {
        let (a, mut am) = plane(0.0, true, 0.0, 0.0);
        am.indices = vec![0, 1, 3];
        let (b, mut bm) = plane(0.25, false, 0.6, 0.6);
        bm.indices = vec![0, 1, 3];
        // Bounding boxes overlap, but x+y <= 1 and x+y >= 1.2 do not.
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "The trimmed planar faces have no overlapping area."
        );
        for (x, y) in [(1.0, 0.0), (1.0, 1.0), (2.0, 0.0)] {
            let (b, bm) = plane(0.25, false, x, y);
            assert_eq!(
                measure(&a, &am, &b, &bm).unwrap_err(),
                "The trimmed planar faces have no overlapping area."
            );
        }
        let (b, bm) = plane(0.25, false, 0.1, 0.1);
        close(measure(&a, &am, &b, &bm).unwrap().gap, 0.25);
    }

    #[test]
    fn cylinder_clearance_is_per_side_signed_and_order_independent() {
        let (a, am) = cylinder(5.0, true, 0.0);
        for radius in [4.75, 5.0, 5.25] {
            let (mut b, bm) = cylinder(radius, false, 1.0);
            // Axis direction and origin on the axis cannot change the gap.
            b.surface = Some(FaceSurface::Cylinder {
                origin: [0.0, 0.0, 65536.0],
                axis: [0.0, 0.0, -2.0],
                radius,
            });
            // Opposite picks around the circumference still describe the
            // same shaft material side, not opposing global normal vectors.
            b.point = [-radius, 0.0, 2.0];
            b.normal = [-1.0, 0.0, 0.0];
            for reverse in [false, true] {
                let (a, am, b, bm) = if reverse {
                    (&b, &bm, &a, &am)
                } else {
                    (&a, &am, &b, &bm)
                };
                let m = measure(a, am, b, bm).unwrap();
                close(m.gap, f64::from(5.0 - radius));
                for target in [-0.125, 0.125] {
                    let original = bm.positions.clone();
                    let ghost = m.preview(bm, target).unwrap();
                    assert_ghost(bm, &ghost);
                    assert_eq!(bm.positions, original);
                    let expected_radius = if reverse {
                        f64::from(radius) + target
                    } else {
                        5.0 - target
                    };
                    for (p, old) in ghost.positions.iter().zip(&bm.positions) {
                        close(world(*p).truncate().length(), expected_radius);
                        assert_eq!(p[2], old[2]);
                    }
                }
            }
        }
    }

    #[test]
    fn unsuitable_cylinder_pairs_have_specific_refusals() {
        let (a, am) = cylinder(5.0, true, 0.0);
        let (b, bm) = cylinder(4.75, true, 0.0);
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "Select one bore wall and one shaft wall, not two of the same kind."
        );
        for z in [2.0, 3.0] {
            let (b, bm) = cylinder(4.75, false, z);
            assert_eq!(
                measure(&a, &am, &b, &bm).unwrap_err(),
                "The cylindrical faces have no axial overlap."
            );
        }
        let (mut b, mut bm) = cylinder(4.75, false, 0.0);
        for p in &mut bm.positions {
            p[0] += 0.125;
        }
        b.point[0] += 0.125;
        b.surface = Some(FaceSurface::Cylinder {
            origin: [0.125, 0.0, 0.0],
            axis: [0.0, 0.0, 1.0],
            radius: 4.75,
        });
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "Select coaxial cylindrical faces."
        );
    }

    #[test]
    fn cylindrical_trim_gaps_do_not_count_as_axial_overlap() {
        let (a, mut am) = cylinder(5.0, true, 0.0);
        let (_, upper) = cylinder(5.0, true, 4.0);
        let offset = am.positions.len() as u32;
        am.positions.extend(upper.positions);
        am.normals.extend(upper.normals);
        am.indices
            .extend(upper.indices.into_iter().map(|i| i + offset));
        let (b, bm) = cylinder(4.75, false, 2.0);
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "The cylindrical faces have no axial overlap."
        );
    }

    #[test]
    fn partial_cylinders_need_overlapping_trim_area_across_the_angular_seam() {
        let (mut a, mut am) = cylinder(5.0, true, 0.0);
        let (mut b, mut bm) = cylinder(4.75, false, 0.5);
        am.indices = vec![2, 3, 7, 2, 7, 6];
        bm.indices = vec![0, 1, 5, 0, 5, 4];
        a.point = [-5.0, 0.0, 1.0];
        a.normal = [1.0, 0.0, 0.0];
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "The trimmed cylindrical faces have no mating area."
        );
        // The same quarter-wall, but with different first triangle vertices
        // and rotated across the atan2 seam, must still be accepted.
        bm.indices = vec![3, 7, 2, 7, 6, 2];
        b.point = [-4.75, 0.0, 1.0];
        b.normal = [-1.0, 0.0, 0.0];
        let turn = glam::DQuat::from_rotation_z(0.1);
        for (face, mesh) in [(&mut a, &mut am), (&mut b, &mut bm)] {
            face.point = (turn * world(face.point)).as_vec3().to_array();
            face.normal = (turn * world(face.normal)).as_vec3().to_array();
            for p in &mut mesh.positions {
                *p = (turn * world(*p)).as_vec3().to_array();
            }
            for n in &mut mesh.normals {
                *n = (turn * world(*n)).as_vec3().to_array();
            }
        }
        close(measure(&a, &am, &b, &bm).unwrap().gap, 0.25);
    }

    #[test]
    fn measurement_and_preview_follow_rigid_world_placement() {
        let rotate = glam::DQuat::from_rotation_y(0.7) * glam::DQuat::from_rotation_z(0.4);
        let offset = DVec3::new(12.0, -7.0, 3.0);
        let point = |p| (rotate * world(p) + offset).as_vec3().to_array();
        let direction = |n| (rotate * world(n)).as_vec3().to_array();
        // Two f32 world-coordinate roundings below 20 mm, with room for
        // the three components of the displacement's Euclidean norm.
        let placed_eps = 4.0 * f64::from(f32::EPSILON) * 20.0;
        for round in [false, true] {
            let ((a, am), (b, bm)) = if round {
                (cylinder(5.0, true, 0.0), cylinder(4.75, false, 0.5))
            } else {
                (plane(0.0, true, 0.0, 0.0), plane(0.25, false, 0.0, 0.0))
            };
            let place = |mut face: FaceRef, mut mesh: TriMesh| {
                face.point = point(face.point);
                face.normal = direction(face.normal);
                face.surface = face.surface.map(|s| s.moved(point, direction));
                mesh.positions.iter_mut().for_each(|p| *p = point(*p));
                mesh.normals.iter_mut().for_each(|n| *n = direction(*n));
                (face, mesh)
            };
            let (a, am) = place(a, am);
            let (b, bm) = place(b, bm);
            let m = measure(&a, &am, &b, &bm).unwrap();
            assert!((m.gap - 0.25).abs() <= placed_eps);
            let ghost = m.preview(&bm, 0.125).unwrap();
            assert_ghost(&bm, &ghost);
            for (p, old) in ghost.positions.iter().zip(&bm.positions) {
                // A 0.125 mm change is a translation on planes and a radial
                // motion on cylinders, independent of the world axes.
                assert!((world(*p).distance(world(*old)) - 0.125).abs() <= placed_eps);
            }
        }
    }

    #[test]
    fn same_facing_planes_and_tilted_cylinders_are_not_mating_pairs() {
        let (a, am) = plane(0.0, true, 0.0, 0.0);
        let (b, bm) = plane(0.25, true, 0.0, 0.0);
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "Select parallel planes with opposite outward normals."
        );
        let (a, am) = cylinder(5.0, true, 0.0);
        let (mut b, bm) = cylinder(4.75, false, 0.0);
        b.surface = Some(FaceSurface::Cylinder {
            origin: [0.0; 3],
            axis: [0.0, 0.1, 1.0],
            radius: 4.75,
        });
        assert_eq!(
            measure(&a, &am, &b, &bm).unwrap_err(),
            "Select coaxial cylindrical faces."
        );
    }

    #[test]
    fn invalid_geometry_and_impossible_preview_do_not_produce_a_ghost() {
        let (a, am) = cylinder(5.0, true, 0.0);
        let (b, bm) = cylinder(4.75, false, 0.0);
        let m = measure(&a, &am, &b, &bm).unwrap();
        assert_eq!(
            m.preview(&bm, 5.0).unwrap_err(),
            "This target would make face B's radius nonpositive."
        );
        assert_eq!(
            m.preview(&bm, f64::NAN).unwrap_err(),
            "The target clearance must be finite."
        );
        let mut invalid = bm.clone();
        invalid.positions[0][0] = f32::INFINITY;
        assert_eq!(
            measure(&a, &am, &b, &invalid).unwrap_err(),
            "The selected geometry contains nonfinite coordinates."
        );
        let mut invalid = bm.clone();
        invalid.indices[0] = u32::MAX;
        assert_eq!(
            measure(&a, &am, &b, &invalid).unwrap_err(),
            "The selected face has no valid highlight mesh."
        );
        let mut unsupported = b;
        unsupported.surface = Some(FaceSurface::Other);
        assert_eq!(
            measure(&a, &am, &unsupported, &bm).unwrap_err(),
            "Select two exact planar faces or a coaxial bore and shaft."
        );
    }
}
