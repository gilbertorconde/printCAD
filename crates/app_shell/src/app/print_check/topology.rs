//! Closure and crossings of the displayed mesh, and round holes of the exact solid.

use super::*;
use kernel_api::{KernelQueries, PointMatch, RecognizedHole, TriMesh};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn checks(
    parts: &[Part],
    profile: &settings::PrintProfile,
    stop: &AtomicBool,
) -> Vec<Check> {
    let mut closure = Check::new(
        "Mesh closure",
        "0 open edges; 0 non-manifold vertices".into(),
    );
    let mut crossings = Check::new("Self-intersections", "0 intersecting triangle pairs".into());
    let mut holes = Check::new(
        "Small round holes",
        format!("Recognized diameter ≥ {:.3} mm", profile.min_detail_mm),
    );
    for part in parts {
        if stop.load(Ordering::Relaxed) {
            closure.skip("Cancelled before all parts were checked".into());
            crossings.skip("Cancelled before all parts were checked".into());
            holes.skip("Cancelled before all parts were checked".into());
            break;
        }
        match mesh_evidence(&part.mesh, stop) {
            Err(reason) => {
                closure.skip(format!("{}: {reason}", part.name));
                crossings.skip(format!("{}: {reason}", part.name));
            }
            Ok(()) => {
                check_closure(part, &mut closure, stop);
                if !stop.load(Ordering::Relaxed) {
                    check_crossings(part, &mut crossings, stop);
                } else {
                    crossings.skip(format!("{}: cancelled", part.name));
                }
            }
        }
        if stop.load(Ordering::Relaxed) {
            holes.skip(format!("{}: cancelled", part.name));
            break;
        }
        if !profile.min_detail_mm.is_finite() || profile.min_detail_mm <= 0.0 {
            holes.skip(format!(
                "{}: minimum detail must be finite and positive",
                part.name
            ));
            continue;
        }
        let Some(blob) = &part.blob else {
            holes.skip(format!(
                "{}: no exact solid for round-hole recognition",
                part.name
            ));
            continue;
        };
        match kernel_ogeom::QUERIES.recognize_holes(blob) {
            Ok((recognized, unknown)) => {
                record_holes(
                    part,
                    &recognized,
                    unknown,
                    profile.min_detail_mm,
                    &mut holes,
                    stop,
                );
            }
            Err(error) => holes.skip(format!(
                "{}: round-hole recognition failed: {error}",
                part.name
            )),
        }
    }
    vec![closure, crossings, holes]
}

fn mesh_evidence(mesh: &TriMesh, stop: &AtomicBool) -> Result<(), String> {
    let (triangles, remainder) = mesh.indices.as_chunks::<3>();
    if triangles.is_empty() || !remainder.is_empty() {
        return Err("mesh has no complete triangle surface".into());
    }
    for (i, triangle) in triangles.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let mut points = [[0.0; 3]; 3];
        for (corner, &vertex) in triangle.iter().enumerate() {
            let Some(point) = mesh.positions.get(vertex as usize) else {
                return Err(format!("triangle {i} has an invalid vertex index"));
            };
            if point.iter().any(|c| !c.is_finite()) {
                return Err(format!("triangle {i} has a non-finite position"));
            }
            points[corner] = point.map(f64::from);
        }
        let [a, b, c] = points;
        let u = std::array::from_fn::<_, 3, _>(|j| b[j] - a[j]);
        let v = std::array::from_fn::<_, 3, _>(|j| c[j] - a[j]);
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        if cross.iter().all(|&c| c == 0.0) {
            return Err(format!(
                "triangle {i} has zero area; closure and crossings are incomplete"
            ));
        }
    }
    Ok(())
}

fn check_closure(part: &Part, check: &mut Check, stop: &AtomicBool) {
    let health = match kernel_ogeom::QUERIES.mesh_health(&part.mesh) {
        Ok(health) => health,
        Err(error) => {
            check.skip(format!(
                "{}: mesh topology query failed: {error}",
                part.name
            ));
            return;
        }
    };
    if stop.load(Ordering::Relaxed) {
        check.skip(format!("{}: cancelled", part.name));
        return;
    }
    if health.open_edges == 0 && health.non_manifold == 0 && health.closed {
        check.measured(1);
        return;
    }
    let Some((open, non_manifold)) = closure_regions(&part.mesh, stop) else {
        check.skip(format!(
            "{}: cancelled while locating topology defects",
            part.name
        ));
        return;
    };
    check.measured(1);
    if health.open_edges > 0 {
        if open.is_empty() {
            check.skip(format!(
                "{}: {} open edges could not be localized",
                part.name, health.open_edges
            ));
        }
        for region in open {
            check.fail(
                format!(
                    "{}: {} affected edges in this group ({} open triangle sides across the part)",
                    part.name, region.edges, health.open_edges
                ),
                region.bounds,
            );
        }
    }
    if health.non_manifold > 0 {
        if non_manifold.is_empty() {
            check.skip(format!(
                "{}: {} non-manifold vertices could not be localized",
                part.name, health.non_manifold
            ));
        }
        for region in non_manifold {
            check.fail(
                format!(
                    "{}: {} non-manifold vertices in this group ({} across the part)",
                    part.name, region.vertices, health.non_manifold
                ),
                region.bounds,
            );
        }
    }
    if !health.closed && health.open_edges == 0 && health.non_manifold == 0 {
        check.skip(format!(
            "{}: kernel could not establish mesh closure",
            part.name
        ));
    }
}

struct Sets(Vec<usize>);

impl Sets {
    fn new(size: usize) -> Self {
        Self((0..size).collect())
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[b] = a;
    }
}

struct Region {
    bounds: [[f32; 3]; 2],
    edges: usize,
    vertices: usize,
}

struct Side {
    // Corner ordinals in the original triangle-index array.
    from: usize,
    to: usize,
}

struct Edge {
    first: Side,
    second: Option<Side>,
    uses: usize,
}

fn closure_regions(mesh: &TriMesh, stop: &AtomicBool) -> Option<(Vec<Region>, Vec<Region>)> {
    let mut at = HashMap::new();
    let mut points = Vec::new();
    let mut corners = Vec::with_capacity(mesh.indices.len());
    let mut edges: HashMap<[usize; 2], Edge> = HashMap::new();
    for (i, &index) in mesh.indices.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        let point = mesh.positions[index as usize];
        let vertex = *at.entry(PointMatch::Exact.key(point)).or_insert_with(|| {
            points.push(point);
            points.len() - 1
        });
        corners.push(vertex);
    }
    for (t, triangle) in corners.as_chunks::<3>().0.iter().enumerate() {
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let (a, b) = (t * 3 + a, t * 3 + b);
            let mut key = [triangle[a % 3], triangle[b % 3]];
            key.sort_unstable();
            edges
                .entry(key)
                .and_modify(|edge| {
                    edge.uses += 1;
                    if edge.second.is_none() {
                        edge.second = Some(Side { from: a, to: b });
                    }
                })
                .or_insert(Edge {
                    first: Side { from: a, to: b },
                    second: None,
                    uses: 1,
                });
        }
        if t % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
    }
    let mut fans = Sets::new(corners.len());
    let mut open = Vec::new();
    let mut bad = Vec::new();
    for (i, (&edge, sides)) in edges.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        match (&sides.first, &sides.second, sides.uses) {
            (a, Some(b), 2) if corners[a.from] == corners[b.to] => {
                fans.join(a.from, b.to);
                fans.join(a.to, b.from);
            }
            (_, _, 1) => open.push(edge),
            _ => {
                // Unpaired directed sides include inconsistent winding and overused edges.
                open.push(edge);
                bad.push(edge);
            }
        }
    }
    let mut first_fan = vec![None; points.len()];
    let mut bad_vertices = HashSet::new();
    for (corner, &vertex) in corners.iter().enumerate() {
        let fan = fans.root(corner);
        match first_fan[vertex] {
            Some(first) if first != fan => {
                bad_vertices.insert(vertex);
            }
            None => first_fan[vertex] = Some(fan),
            _ => {}
        }
        if corner % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
    }
    bad_vertices.extend(bad.iter().flatten().copied());
    let bad_vertices: Vec<_> = bad_vertices.into_iter().collect();
    Some((
        regions(&points, &open, &[], stop)?,
        regions(&points, &bad, &bad_vertices, stop)?,
    ))
}

fn regions(
    points: &[[f32; 3]],
    edges: &[[usize; 2]],
    vertices: &[usize],
    stop: &AtomicBool,
) -> Option<Vec<Region>> {
    if edges.is_empty() && vertices.is_empty() {
        return Some(Vec::new());
    }
    let mut sets = Sets::new(points.len());
    for (i, &[a, b]) in edges.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        sets.join(a, b);
    }
    let mut groups: HashMap<usize, (HashSet<usize>, usize)> = HashMap::new();
    for (i, &[a, b]) in edges.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        let group = groups.entry(sets.root(a)).or_default();
        group.0.extend([a, b]);
        group.1 += 1;
    }
    for (i, &v) in vertices.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        groups.entry(sets.root(v)).or_default().0.insert(v);
    }
    let mut result: Vec<_> = groups
        .into_values()
        .filter_map(|(vertices, edges)| {
            Some(Region {
                bounds: bounds(vertices.iter().map(|&v| points[v]))?,
                edges,
                vertices: vertices.len(),
            })
        })
        .collect();
    result.sort_by(|a, b| {
        a.bounds[0]
            .iter()
            .zip(b.bounds[0])
            .find_map(|(a, b)| {
                let order = a.total_cmp(&b);
                (order != std::cmp::Ordering::Equal).then_some(order)
            })
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    (!stop.load(Ordering::Relaxed)).then_some(result)
}

fn check_crossings(part: &Part, check: &mut Check, stop: &AtomicBool) {
    let pairs = match kernel_ogeom::QUERIES.self_intersections(&part.mesh) {
        Ok(pairs) => pairs,
        Err(error) => {
            check.skip(format!(
                "{}: self-intersection query failed: {error}",
                part.name
            ));
            return;
        }
    };
    if stop.load(Ordering::Relaxed) {
        check.skip(format!("{}: cancelled", part.name));
        return;
    }
    let Some(regions) = crossing_regions(&part.mesh, &pairs, stop) else {
        check.skip(format!("{}: cancelled while locating crossings", part.name));
        return;
    };
    check.measured(1);
    for (count, area) in regions {
        check.fail(
            format!(
                "{}: {count} intersecting triangle pairs in this group",
                part.name
            ),
            area,
        );
    }
}

fn crossing_regions(
    mesh: &TriMesh,
    pairs: &[[u32; 2]],
    stop: &AtomicBool,
) -> Option<Vec<(usize, [[f32; 3]; 2])>> {
    if pairs.is_empty() {
        return Some(Vec::new());
    }
    let triangles = mesh.indices.as_chunks::<3>().0;
    let mut sets = Sets::new(triangles.len());
    for (i, &[a, b]) in pairs.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        sets.join(a as usize, b as usize);
    }
    let mut groups: HashMap<usize, (HashSet<u32>, usize)> = HashMap::new();
    for (i, &[a, b]) in pairs.iter().enumerate() {
        if i % 4096 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        let group = groups.entry(sets.root(a as usize)).or_default();
        group.0.extend([a, b]);
        group.1 += 1;
    }
    let mut result: Vec<_> = groups
        .into_values()
        .filter_map(|(ids, count)| {
            let area = bounds(
                ids.into_iter()
                    .flat_map(|t| triangles[t as usize].map(|v| mesh.positions[v as usize])),
            )?;
            Some((count, area))
        })
        .collect();
    result.sort_by(|a, b| a.1[0][0].total_cmp(&b.1[0][0]));
    (!stop.load(Ordering::Relaxed)).then_some(result)
}

fn record_holes(
    part: &Part,
    holes: &[RecognizedHole],
    unknown: usize,
    minimum: f64,
    check: &mut Check,
    stop: &AtomicBool,
) {
    if stop.load(Ordering::Relaxed) {
        check.skip(format!("{}: cancelled during round-hole checks", part.name));
        return;
    }
    if unknown > 0 {
        check.skip(format!(
            "{}: {unknown} bore candidates were not recognized; their diameters were not checked",
            part.name
        ));
    }
    if holes.is_empty() && unknown == 0 {
        check.measured(1);
    }
    for hole in holes {
        if stop.load(Ordering::Relaxed) {
            check.skip(format!("{}: cancelled during round-hole checks", part.name));
            return;
        }
        let Some(area) = hole_bounds(hole, &part.placement) else {
            check.skip(format!(
                "{}: 1 recognized hole has invalid dimensions or placement",
                part.name
            ));
            continue;
        };
        check.measured(1);
        if hole.diameter < minimum {
            check.fail(
                format!(
                    "{}: 1 round hole, diameter {:.3} mm below {:.3} mm",
                    part.name, hole.diameter, minimum
                ),
                area,
            );
        }
    }
}

fn hole_bounds(
    hole: &RecognizedHole,
    placement: &core_document::BodyPlacement,
) -> Option<[[f32; 3]; 2]> {
    if !hole.diameter.is_finite()
        || hole.diameter <= 0.0
        || !hole.depth.is_finite()
        || hole.depth <= 0.0
        || hole
            .entry
            .iter()
            .chain(&hole.direction)
            .any(|c| !c.is_finite())
        || placement
            .translation
            .iter()
            .chain(&placement.rotation)
            .any(|c| !c.is_finite())
        || placement
            .rotation
            .iter()
            .map(|v| f64::from(*v).powi(2))
            .sum::<f64>()
            == 0.0
    {
        return None;
    }
    let length = hole.direction.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !length.is_finite() || length == 0.0 {
        return None;
    }
    let direction = hole.direction.map(|v| v / length);
    let radius = hole.diameter * 0.5;
    let tip = match hole.drill_point_deg {
        Some(angle) if angle.is_finite() && angle > 0.0 && angle < 180.0 => {
            radius / (angle.to_radians() * 0.5).tan()
        }
        Some(_) => return None,
        None => 0.0,
    };
    let entry = placement.point(hole.entry.map(|v| v as f32));
    let end = placement.point(std::array::from_fn(|i| {
        (hole.entry[i] + direction[i] * (hole.depth + tip)) as f32
    }));
    let direction = placement
        .direction(direction.map(|v| v as f32))
        .map(f64::from);
    let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !length.is_finite() || length == 0.0 {
        return None;
    }
    let direction = direction.map(|v| v / length);
    let mut area = [[0.0; 3]; 2];
    for i in 0..3 {
        let extent = (radius * (1.0 - direction[i].powi(2)).max(0.0).sqrt()) as f32;
        area[0][i] = entry[i].min(end[i]) - extent;
        area[1][i] = entry[i].max(end[i]) + extent;
    }
    area.iter().flatten().all(|v| v.is_finite()).then_some(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tetra(offset: [f32; 3]) -> TriMesh {
        TriMesh {
            positions: [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
                .map(|p| std::array::from_fn(|i| p[i] + offset[i]))
                .to_vec(),
            indices: vec![0, 2, 1, 0, 1, 3, 1, 2, 3, 2, 0, 3],
            ..TriMesh::default()
        }
    }

    #[test]
    fn shading_splits_do_not_open_a_closed_mesh() {
        let welded = tetra([0.0; 3]);
        let split = TriMesh {
            positions: welded
                .indices
                .iter()
                .map(|&v| welded.positions[v as usize].map(|c| if c == 0.0 { -0.0 } else { c }))
                .collect(),
            indices: (0..welded.indices.len() as u32).collect(),
            ..TriMesh::default()
        };
        let (open, bad) = closure_regions(&split, &AtomicBool::new(false)).unwrap();
        assert!(open.is_empty() && bad.is_empty());
        let health = kernel_ogeom::QUERIES.mesh_health(&split).unwrap();
        assert_eq!(
            (health.open_edges, health.non_manifold, health.closed),
            (0, 0, true)
        );
    }

    #[test]
    fn missing_face_and_reversed_winding_have_local_bounds() {
        let mut mesh = tetra([0.0; 3]);
        mesh.indices.drain(..3);
        let (open, bad) = closure_regions(&mesh, &AtomicBool::new(false)).unwrap();
        assert!(bad.is_empty());
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].edges, 3);
        assert_eq!(open[0].bounds, [[0.0; 3], [1.0, 1.0, 0.0]]);
        let mut mesh = tetra([0.0; 3]);
        mesh.indices.swap(1, 2);
        let (_, bad) = closure_regions(&mesh, &AtomicBool::new(false)).unwrap();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].vertices, 3);
        assert_eq!(bad[0].bounds, [[0.0; 3], [1.0, 1.0, 0.0]]);
    }

    #[test]
    fn closed_shells_touching_only_at_one_vertex_are_non_manifold() {
        let mut mesh = tetra([0.0; 3]);
        let other = tetra([0.0; 3]);
        // Reflect the second shell into the negative octant; only the origin is shared.
        mesh.positions
            .extend(other.positions.iter().map(|p| p.map(|v| -v)));
        mesh.indices.extend(other.indices.iter().map(|v| v + 4));
        let (open, bad) = closure_regions(&mesh, &AtomicBool::new(false)).unwrap();
        assert!(open.is_empty());
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].vertices, 1);
        assert_eq!(bad[0].bounds, [[0.0; 3]; 2]);
    }

    #[test]
    fn invalid_and_zero_area_meshes_cannot_supply_clean_evidence() {
        let stop = AtomicBool::new(false);
        let mut mesh = tetra([0.0; 3]);
        mesh.indices[0] = 99;
        assert!(
            mesh_evidence(&mesh, &stop)
                .unwrap_err()
                .contains("invalid vertex")
        );
        mesh.indices[0] = mesh.indices[1];
        assert!(
            mesh_evidence(&mesh, &stop)
                .unwrap_err()
                .contains("zero area")
        );
        mesh.indices.clear();
        assert!(
            mesh_evidence(&mesh, &stop)
                .unwrap_err()
                .contains("no complete triangle")
        );
    }

    #[test]
    fn crossing_bounds_exclude_unaffected_geometry() {
        let mesh = TriMesh {
            positions: vec![
                [-1.0, -1.0, 0.0],
                [1.0, -1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, -1.0],
                [0.0, 0.0, 1.0],
                [0.5, 0.0, 0.0],
                [100.0; 3],
                [101.0, 100.0, 100.0],
                [100.0, 101.0, 100.0],
            ],
            indices: (0..9).collect(),
            ..TriMesh::default()
        };
        let pairs = kernel_ogeom::QUERIES.self_intersections(&mesh).unwrap();
        assert_eq!(pairs, vec![[0, 1]]);
        assert_eq!(
            crossing_regions(&mesh, &pairs, &AtomicBool::new(false)).unwrap(),
            vec![(1, [[-1.0; 3], [1.0; 3]])]
        );
    }

    #[test]
    fn round_hole_bounds_follow_rigid_placement_and_drill_point() {
        let hole = RecognizedHole {
            face_ids: vec![],
            entry: [1.0, 2.0, 3.0],
            direction: [0.0, 0.0, -1.0],
            diameter: 2.0,
            depth: 4.0,
            through: false,
            drill_point_deg: Some(90.0),
            faces: vec![],
        };
        let placement = core_document::BodyPlacement::new(
            glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            glam::Vec3::new(10.0, 20.0, 30.0),
        );
        let area = hole_bounds(&hole, &placement).unwrap();
        // A 90° drill adds 1 mm beyond the 4 mm bore. Z turns into X.
        for (actual, expected) in area
            .into_iter()
            .flatten()
            .zip([8.0, 21.0, 28.0, 13.0, 23.0, 30.0])
        {
            assert!((actual - expected).abs() < 2e-5, "{actual} != {expected}");
        }
        let mut invalid = hole;
        invalid.direction = [0.0; 3];
        assert!(hole_bounds(&invalid, &placement).is_none());
    }

    fn part(mesh: TriMesh) -> Part {
        Part {
            name: "test part".into(),
            mesh: Arc::new(mesh),
            target: None,
            blob: None,
            placement: core_document::BodyPlacement::IDENTITY,
        }
    }

    #[test]
    fn clean_mesh_is_checked_but_mesh_only_holes_are_not() {
        let checks = checks(
            &[part(tetra([0.0; 3]))],
            &settings::PrintProfile::default(),
            &AtomicBool::new(false),
        );
        for check in &checks[..2] {
            assert_eq!(check.0.measured, 1);
            assert!(check.0.missing.is_empty());
            assert!(check.0.findings.is_empty());
        }
        assert_eq!(checks[2].0.measured, 0);
        assert_eq!(checks[2].0.missing.len(), 1);
        assert!(checks[2].0.missing[0].contains("no exact solid"));
    }

    #[test]
    fn diameter_limit_is_inclusive_and_unknown_bores_remain_unchecked() {
        let part = part(tetra([0.0; 3]));
        let hole = RecognizedHole {
            face_ids: vec![],
            entry: [1.0, 2.0, 3.0],
            direction: [0.0, 0.0, -1.0],
            diameter: 0.8,
            depth: 4.0,
            through: true,
            drill_point_deg: None,
            faces: vec![],
        };
        let mut small = hole.clone();
        small.diameter = 0.4;
        let mut check = Check::new("holes", String::new());
        record_holes(
            &part,
            &[hole, small],
            2,
            0.8,
            &mut check,
            &AtomicBool::new(false),
        );
        assert_eq!(check.0.measured, 2);
        assert_eq!(check.0.findings.len(), 1);
        assert!(check.0.findings[0].description.contains("test part"));
        assert!(check.0.findings[0].description.contains("0.400 mm"));
        assert_eq!(check.0.missing.len(), 1);
        assert!(check.0.missing[0].contains("2 bore candidates"));
        assert_eq!(
            check.0.findings[0].bounds,
            [[0.8, 1.8, -1.0], [1.2, 2.2, 3.0]]
        );
        let mut unknown_only = Check::new("holes", String::new());
        record_holes(
            &part,
            &[],
            3,
            0.8,
            &mut unknown_only,
            &AtomicBool::new(false),
        );
        assert_eq!(unknown_only.0.measured, 0);
        assert_eq!(unknown_only.0.missing.len(), 1);
        let mut no_holes = Check::new("holes", String::new());
        record_holes(&part, &[], 0, 0.8, &mut no_holes, &AtomicBool::new(false));
        assert_eq!(no_holes.0.measured, 1);
        assert!(no_holes.0.missing.is_empty());
    }

    #[test]
    fn overused_edge_is_localized_without_enclosing_other_triangles() {
        let mesh = TriMesh {
            positions: vec![
                [0.0; 3],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            indices: vec![0, 1, 2, 1, 0, 3, 0, 1, 4],
            ..TriMesh::default()
        };
        let (_, bad) = closure_regions(&mesh, &AtomicBool::new(false)).unwrap();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].vertices, 2);
        assert_eq!(bad[0].bounds, [[0.0; 3], [1.0, 0.0, 0.0]]);
    }

    #[test]
    fn findings_accumulate_across_parts_without_hiding_missing_evidence() {
        let mut open = tetra([0.0; 3]);
        open.indices.drain(..3);
        let mut distant = tetra([100.0; 3]);
        distant.indices.drain(..3);
        let results = checks(
            &[part(open), part(distant), part(TriMesh::default())],
            &settings::PrintProfile::default(),
            &AtomicBool::new(false),
        );
        assert_eq!(results[0].0.measured, 2);
        assert_eq!(results[0].0.findings.len(), 2);
        assert_eq!(results[0].0.missing.len(), 1);
        assert_eq!(results[0].0.findings[0].bounds, [[0.0; 3], [1.0, 1.0, 0.0]]);
        assert_eq!(
            results[0].0.findings[1].bounds,
            [[100.0; 3], [101.0, 101.0, 100.0]]
        );
        let cancelled = checks(
            &[part(tetra([0.0; 3]))],
            &settings::PrintProfile::default(),
            &AtomicBool::new(true),
        );
        for check in cancelled {
            assert_eq!(check.0.measured, 0);
            assert!(check.0.findings.is_empty());
            assert_eq!(check.0.missing.len(), 1);
        }
    }
}
