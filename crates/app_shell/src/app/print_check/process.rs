//! Process evidence in the model's world orientation: +Z is above the bed.
//! Wall rays and tessellated overhang candidates do not certify slicer output.

use super::*;
use crate::app::measure::inspection;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

const BED_EPS_MM: f32 = 1.0e-4;

pub(super) fn checks(
    parts: &[Part],
    profile: &settings::PrintProfile,
    stop: &AtomicBool,
) -> Vec<Check> {
    vec![
        walls(parts, profile.min_wall_mm, stop),
        clearances(parts, profile.fit_mm[1], stop),
        overhangs(parts, profile, stop),
    ]
}

fn cancelled(check: &mut Check, stop: &AtomicBool) -> bool {
    if stop.load(Ordering::Relaxed) {
        check.skip("Cancelled before all evidence was collected".into());
        true
    } else {
        false
    }
}

fn finite(point: [f32; 3]) -> bool {
    point.into_iter().all(f32::is_finite)
}

fn walls(parts: &[Part], threshold: f64, stop: &AtomicBool) -> Check {
    let mut check = Check::new(
        "Wall thickness",
        format!("Vertex-ray samples ≥ {threshold:.3} mm; not a global minimum-wall proof"),
    );
    check.sampled();
    let threshold_f32 = threshold as f32;
    if !(threshold.is_finite()
        && threshold > 0.0
        && threshold_f32.is_finite()
        && threshold_f32 > 0.0)
    {
        check.skip("Minimum wall thickness must be finite and positive".into());
        return check;
    }
    if parts.is_empty() {
        check.skip("No parts to sample".into());
    }
    for part in parts {
        if cancelled(&mut check, stop) {
            return check;
        }
        let Some(target) = &part.target else {
            check.skip(format!("{}: no measurable geometry", part.name));
            continue;
        };
        let map = match inspection::heatmap(target, threshold_f32) {
            Ok(map) => map,
            Err(reason) => {
                check.skip(format!("{}: {reason}", part.name));
                continue;
            }
        };
        if cancelled(&mut check, stop) {
            return check;
        }
        let mut regions = Regions::default();
        let mut measured = 0;
        let mut missing = map.values.len().abs_diff(part.mesh.positions.len());
        for (index, (&mm, &point)) in map.values.iter().zip(&part.mesh.positions).enumerate() {
            if index % 1024 == 0 && cancelled(&mut check, stop) {
                return check;
            }
            if mm.is_finite() && mm > 0.0 && finite(point) {
                measured += 1;
                if f64::from(mm) < threshold {
                    regions.add(&[point]);
                }
            } else {
                missing += 1;
            }
        }
        check.measured(measured);
        if missing > 0 {
            check.skip(format!(
                "{}: {missing} missing/invalid vertex-ray samples; {measured} measured",
                part.name,
            ));
        }
        if measured == 0 && missing == 0 {
            check.skip(format!("{}: no vertex-ray samples", part.name));
        }
        if regions.nodes.is_empty() {
            continue;
        }
        let mut invalid = usize::from(part.mesh.indices.len() % 3 != 0);
        for (index, triangle) in part.mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            if index % 1024 == 0 && cancelled(&mut check, stop) {
                return check;
            }
            match triangle_points(&part.mesh, triangle) {
                Some(points) => {
                    regions.connect(points[0], points[1]);
                    regions.connect(points[1], points[2]);
                    regions.connect(points[2], points[0]);
                }
                None => invalid += 1,
            }
        }
        if invalid > 0 {
            check.skip(format!(
                "{}: {invalid} invalid triangles prevent complete wall-region grouping",
                part.name,
            ));
        }
        for region in regions.finish() {
            let region_bounds = if region.bounds[0] == region.bounds[1] {
                around(region.bounds[0], threshold_f32.max(0.1) * 0.5)
            } else {
                region.bounds
            };
            check.fail(
                format!(
                    "{}: {} vertex-ray samples below {threshold:.3} mm in one sampled region",
                    part.name, region.count,
                ),
                region_bounds,
            );
        }
    }
    check
}

fn clearances(parts: &[Part], threshold: f64, stop: &AtomicBool) -> Check {
    let mut check = Check::new(
        "Body clearance",
        format!("Body-pair gap ≥ {threshold:.3} mm (sliding fit, per side)"),
    );
    if !(threshold.is_finite() && threshold >= 0.0) {
        check.skip("Sliding-fit clearance must be finite and nonnegative".into());
        return check;
    }
    if parts.len() < 2 {
        check.skip("At least two bodies are required; intra-body gaps are not measured".into());
        return check;
    }
    for (index, first) in parts.iter().enumerate() {
        for second in &parts[index + 1..] {
            if cancelled(&mut check, stop) {
                return check;
            }
            let (Some(a), Some(b)) = (&first.target, &second.target) else {
                check.skip(format!(
                    "{} ↔ {}: at least one body has no measurable geometry",
                    first.name, second.name,
                ));
                continue;
            };
            if first.blob.is_none() || second.blob.is_none() {
                check.sampled();
            }
            match inspection::clearance_evidence(a, b) {
                Ok((gap, on_a, on_b, unknown))
                    if gap.is_finite() && gap >= 0.0 && finite(on_a) && finite(on_b) =>
                {
                    check.measured(1);
                    if let Some(reason) = &unknown {
                        check.skip(format!(
                            "{} ↔ {}: boundary gap measured, material overlap unknown: {reason}",
                            first.name, second.name,
                        ));
                    }
                    if gap < threshold {
                        let qualifier = if unknown.is_some() {
                            "; material overlap unknown"
                        } else {
                            ""
                        };
                        check.fail(
                            format!(
                                "{} ↔ {}: 1 body pair, {gap:.3} mm gap below {threshold:.3} mm{qualifier}",
                                first.name, second.name,
                            ),
                            if on_a == on_b {
                                around(on_a, 0.1)
                            } else {
                                bounds([on_a, on_b]).expect("finite pair of points")
                            },
                        );
                    }
                }
                Ok(_) => check.skip(format!(
                    "{} ↔ {}: invalid clearance result",
                    first.name, second.name,
                )),
                Err(reason) => check.skip(format!("{} ↔ {}: {reason}", first.name, second.name,)),
            }
        }
    }
    check
}

fn triangle_points(mesh: &kernel_api::TriMesh, triangle: &[u32]) -> Option<[[f32; 3]; 3]> {
    let points = [
        *mesh.positions.get(triangle[0] as usize)?,
        *mesh.positions.get(triangle[1] as usize)?,
        *mesh.positions.get(triangle[2] as usize)?,
    ];
    points.into_iter().all(finite).then_some(points)
}

fn overhangs(parts: &[Part], profile: &settings::PrintProfile, stop: &AtomicBool) -> Check {
    let mut check = Check::new(
        "Unsupported overhang candidates",
        "Downward facets > 45° past vertical, except contact with the +Z bed; not sliced support analysis".into(),
    );
    check.sampled();
    if !profile.bed_mm[..2]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
    {
        check.skip("Bed width and depth must be finite and positive".into());
        return check;
    }
    let low = if profile.origin_center {
        [-profile.bed_mm[0] * 0.5, -profile.bed_mm[1] * 0.5]
    } else {
        [0.0; 2]
    };
    let high = [low[0] + profile.bed_mm[0], low[1] + profile.bed_mm[1]];
    if parts.is_empty() {
        check.skip("No parts to inspect".into());
    }
    for part in parts {
        if cancelled(&mut check, stop) {
            return check;
        }
        let mut regions = Regions::default();
        let mut measured = 0;
        let mut invalid = usize::from(part.mesh.indices.len() % 3 != 0);
        let mut below_bed = 0;
        for (index, triangle) in part.mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            if index % 1024 == 0 && cancelled(&mut check, stop) {
                return check;
            }
            let Some(points) = triangle_points(&part.mesh, triangle) else {
                invalid += 1;
                continue;
            };
            let [a, b, c] = points.map(|p| glam::DVec3::from_array(p.map(f64::from)));
            let Some(normal) = (b - a).cross(c - a).try_normalize() else {
                invalid += 1;
                continue;
            };
            if points.iter().any(|p| p[2] < -BED_EPS_MM) {
                below_bed += 1;
                continue;
            }
            measured += 1;
            let on_bed = points.iter().all(|p| {
                p[2].abs() <= BED_EPS_MM
                    && (0..2).all(|axis| p[axis] >= low[axis] && p[axis] <= high[axis])
            });
            if normal.z < -std::f64::consts::FRAC_1_SQRT_2 && !on_bed {
                regions.add(&points);
            }
        }
        check.measured(measured);
        if invalid > 0 {
            check.skip(format!(
                "{}: {invalid} invalid/degenerate triangles",
                part.name
            ));
        }
        if below_bed > 0 {
            check.skip(format!(
                "{}: {below_bed} triangles cross below the bed; orient/place the part first",
                part.name,
            ));
        }
        if part.mesh.indices.is_empty() {
            check.skip(format!("{}: no facets to inspect", part.name));
        }
        for region in regions.finish() {
            check.fail(
                format!(
                    "{}: {} potentially unsupported facets in one connected region; tessellated outward winding, no bridge/support-path proof",
                    part.name, region.count,
                ),
                region.bounds,
            );
        }
    }
    check
}

#[derive(Default)]
struct Regions {
    nodes: Vec<Region>,
    at: HashMap<[i64; 3], usize>,
}

struct Region {
    parent: usize,
    count: usize,
    bounds: [[f32; 3]; 2],
}

impl Regions {
    fn root(&mut self, mut node: usize) -> usize {
        while self.nodes[node].parent != node {
            let parent = self.nodes[node].parent;
            self.nodes[node].parent = self.nodes[parent].parent;
            node = parent;
        }
        node
    }

    fn join(&mut self, first: usize, second: usize) {
        let a = self.root(first);
        let b = self.root(second);
        if a == b {
            return;
        }
        let (a, b) = if self.nodes[a].count >= self.nodes[b].count {
            (a, b)
        } else {
            (b, a)
        };
        self.nodes[b].parent = a;
        self.nodes[a].count += self.nodes[b].count;
        for axis in 0..3 {
            self.nodes[a].bounds[0][axis] =
                self.nodes[a].bounds[0][axis].min(self.nodes[b].bounds[0][axis]);
            self.nodes[a].bounds[1][axis] =
                self.nodes[a].bounds[1][axis].max(self.nodes[b].bounds[1][axis]);
        }
    }

    fn add(&mut self, points: &[[f32; 3]]) {
        let node = self.nodes.len();
        self.nodes.push(Region {
            parent: node,
            count: 1,
            bounds: bounds(points.iter().copied()).expect("nonempty finite region"),
        });
        for &point in points {
            let key = kernel_api::PointMatch::Exact.key(point);
            if let Some(&other) = self.at.get(&key) {
                self.join(node, other);
            } else {
                self.at.insert(key, node);
            }
        }
    }

    fn connect(&mut self, a: [f32; 3], b: [f32; 3]) {
        if let (Some(&a), Some(&b)) = (
            self.at.get(&kernel_api::PointMatch::Exact.key(a)),
            self.at.get(&kernel_api::PointMatch::Exact.key(b)),
        ) {
            self.join(a, b);
        }
    }

    fn finish(self) -> impl Iterator<Item = Region> {
        self.nodes
            .into_iter()
            .enumerate()
            .filter_map(|(index, region)| (region.parent == index).then_some(region))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{BodyPlacement, Document};
    use kernel_api::TriMesh;

    fn part(name: &str, mesh: TriMesh, placement: BodyPlacement) -> Part {
        let mut doc = Document::new("Process evidence");
        let body = doc.create_mesh_body(name.into(), &mesh).unwrap();
        doc.set_body_placement(body, placement);
        Part {
            name: name.into(),
            mesh: Arc::new(placement.mesh(&mesh)),
            target: Some(inspection::Target::new(&doc, body).unwrap()),
            blob: None,
            placement,
        }
    }

    fn facet(points: [[f32; 3]; 3]) -> TriMesh {
        TriMesh {
            positions: points.into(),
            indices: vec![0, 1, 2],
            ..Default::default()
        }
    }

    fn profile() -> settings::PrintProfile {
        settings::PrintProfile {
            bed_mm: [20.0; 3],
            origin_center: false,
            ..Default::default()
        }
    }

    #[test]
    fn wall_findings_keep_unmeasured_rays_and_world_regions_visible() {
        let mesh = TriMesh {
            positions: vec![
                [0., 0., 0.],
                [6., 0., 0.],
                [0., 6., 0.],
                [1., 1., 2.],
                [2., 1., 2.],
                [1., 2., 2.],
            ],
            normals: [[0., 0., -1.], [0., 0., 1.]]
                .into_iter()
                .flat_map(|n| [n; 3])
                .collect(),
            indices: vec![0, 2, 1, 3, 4, 5],
            ..Default::default()
        };
        let parts = [part(
            "Wall",
            mesh,
            BodyPlacement {
                translation: [10., 20., 30.],
                rotation: [0.5; 4],
            },
        )];
        let stop = AtomicBool::new(false);
        let thin = walls(&parts, 3.0, &stop).0;
        assert_eq!(thin.measured, 3);
        assert!(thin.sampled);
        assert!(!thin.missing.is_empty());
        assert_eq!(thin.findings.len(), 1);
        assert_eq!(thin.findings[0].bounds, [[12., 21., 31.], [12., 22., 32.]]);
        assert!(thin.findings[0].description.contains("Wall"));
        let thick = walls(&parts, 1.0, &stop).0;
        assert_eq!(thick.measured, 3);
        assert!(thick.findings.is_empty());
        assert!(
            !thick.missing.is_empty(),
            "missing rays must not become a clean result"
        );
    }

    #[test]
    fn open_surface_clearance_and_single_body_never_claim_solid_clearance() {
        let first = facet([[0., 0., 0.], [6., 0., 0.], [0., 6., 0.]]);
        let second = facet([[1., 1., 0.], [2., 1., 0.], [1., 2., 0.]]);
        let placement = |x| BodyPlacement {
            translation: [x, 20., 30.],
            rotation: [0.5; 4],
        };
        let parts = [
            part("A", first, placement(10.)),
            part("B", second, placement(14.)),
        ];
        let stop = AtomicBool::new(false);
        let single = clearances(&parts[..1], 5.0, &stop).0;
        assert_eq!(single.measured, 0);
        assert!(!single.missing.is_empty());
        for (threshold, findings) in [(5.0, 1), (3.0, 0)] {
            let result = clearances(&parts, threshold, &stop).0;
            assert_eq!(result.measured, 1);
            assert!(result.sampled);
            assert!(!result.missing.is_empty());
            assert_eq!(result.findings.len(), findings);
            if let Some(finding) = result.findings.first() {
                assert_eq!(finding.bounds[0][0], 10.0);
                assert_eq!(finding.bounds[1][0], 14.0);
                assert!(finding.description.contains("A ↔ B"));
            }
        }
    }

    #[test]
    fn overhang_boundary_respects_bed_footprint_height_and_strict_45_degrees() {
        let stop = AtomicBool::new(false);
        let cases = [
            ([[1., 1., 0.], [1., 2., 0.], [2., 1., 0.]], 0),
            ([[1., 1., 2.], [1., 2., 2.], [2., 1., 2.]], 1),
            ([[1., 1., 1.], [1., 2., 1.], [2., 1., 2.]], 0),
            ([[1., 1., 1.], [1., 2., 1.], [2., 1., 1.9]], 1),
            ([[-2., -2., 0.], [-2., -1., 0.], [-1., -2., 0.]], 1),
        ];
        for (points, findings) in cases {
            let parts = [part("Facet", facet(points), BodyPlacement::IDENTITY)];
            let result = overhangs(&parts, &profile(), &stop).0;
            assert_eq!(result.measured, 1);
            assert!(result.sampled);
            assert!(result.missing.is_empty());
            assert_eq!(result.findings.len(), findings, "{points:?}");
        }
        let parts = [part("Centered", facet(cases[4].0), BodyPlacement::IDENTITY)];
        let centered = settings::PrintProfile {
            origin_center: true,
            ..profile()
        };
        assert!(overhangs(&parts, &centered, &stop).0.findings.is_empty());
    }

    #[test]
    fn overhang_regions_join_seams_but_preserve_disconnected_world_bounds() {
        let mesh = TriMesh {
            positions: vec![
                [1., 1., 2.],
                [1., 2., 2.],
                [2., 1., 2.],
                [2., 1., 2.],
                [1., 2., 2.],
                [2., 2., 2.],
                [8., 8., 2.],
                [8., 9., 2.],
                [9., 8., 2.],
            ],
            indices: (0..9).collect(),
            ..Default::default()
        };
        let stop = AtomicBool::new(false);
        let parts = [part("Islands", mesh.clone(), BodyPlacement::IDENTITY)];
        let result = overhangs(&parts, &profile(), &stop).0;
        assert_eq!(result.measured, 3);
        assert_eq!(result.findings.len(), 2);
        assert_eq!(result.findings[0].bounds, [[1., 1., 2.], [2., 2., 2.]]);
        assert_eq!(result.findings[1].bounds, [[8., 8., 2.], [9., 9., 2.]]);
        let turned = BodyPlacement::new(
            glam::Quat::from_rotation_x(std::f32::consts::PI),
            glam::Vec3::new(0., 10., 5.),
        );
        let parts = [part("Turned", mesh, turned)];
        let result = overhangs(&parts, &profile(), &stop).0;
        assert_eq!(result.measured, 3);
        assert!(
            result.findings.is_empty(),
            "world orientation, not local normals, determines overhangs"
        );
    }

    #[test]
    fn malformed_below_bed_and_cancelled_evidence_is_not_counted_as_checked() {
        let mesh = TriMesh {
            positions: vec![
                [1., 1., -1.],
                [1., 2., -1.],
                [2., 1., -1.],
                [1., 1., 2.],
                [1., 2., 2.],
                [2., 1., 2.],
            ],
            indices: vec![0, 1, 2, 3, 4, 5, 3, 3, 3, 3, 4, 99, 0],
            ..Default::default()
        };
        let mut candidate = part(
            "Invalid",
            facet([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]),
            BodyPlacement::IDENTITY,
        );
        candidate.mesh = Arc::new(mesh);
        let parts = [candidate];
        let result = overhangs(&parts, &profile(), &AtomicBool::new(false)).0;
        assert_eq!(result.measured, 1);
        assert_eq!(result.findings.len(), 1);
        assert_eq!(result.missing.len(), 2);
        for result in checks(&parts, &profile(), &AtomicBool::new(true)) {
            assert_eq!(result.0.measured, 0);
            assert!(result.0.findings.is_empty());
            assert!(!result.0.missing.is_empty());
        }
    }
}
