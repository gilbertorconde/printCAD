//! Geometric print-orientation comparisons in the part's local frame.
//!
//! Areas use triangle winding, not shading normals. They do not predict
//! support volume, bridging, material behaviour, or measured surface finish.

use std::sync::atomic::{AtomicBool, Ordering};

use core_document::PrintRest;
use glam::DVec3;
use kernel_api::{KernelQueries, TriMesh};

use super::face_normal;

/// One applicable print rest and its tessellated geometric evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub rest: PrintRest,
    /// Only kernel-confirmed stable rests are labelled stable.
    pub label: String,
    /// Outward down in the local part frame; custom directions use the
    /// normalized persisted millionths, not the unrounded proposal.
    pub down: [f64; 3],
    /// Projected area of triangles wholly on the lowest plane, mm².
    pub contact_mm2: f64,
    /// Non-bed surface area facing down more steeply than a 45° overhang
    /// from vertical (normal within 45° of down), mm². Not support volume.
    pub unsupported_mm2: f64,
    pub height_mm: f64,
    /// Height divided by the requested layer height, rounded up.
    pub layers: u64,
    /// Non-bed surface area tilted strictly 5°–85° from the bed, mm²,
    /// counting both upward and downward surfaces. A stair-step exposure
    /// proxy, not roughness: horizontal and vertical facets are excluded.
    pub finish_mm2: f64,
}

struct Triangle {
    vertices: [u32; 3],
    normal: DVec3,
    area: f64,
}

/// Compare as-modelled, distinct chosen rests, and every unique stable
/// direction reported by the kernel, preserving that order. Chosen faces
/// retain their names; stable proposals apply as persisted directions.
///
/// A failed stability query is an error, not evidence that no stable rests
/// exist. An empty or wholly unstable result adds no stable candidates.
/// Invalid meshes, unavailable chosen faces and non-finite evidence are
/// errors rather than silently compared fallback poses. The caller must
/// supply the local, unplaced mesh with outward-wound triangles.
///
/// Project onto the persisted down vector in double precision. Rotation
/// about that axis cannot change height or projected area. Bed tolerance
/// allows for mesh precision and quantized directions.
pub fn compare(
    mesh: &TriMesh,
    kernel: &dyn KernelQueries,
    chosen: &[PrintRest],
    layer_mm: f64,
    stop: &AtomicBool,
) -> Result<Vec<Candidate>, String> {
    cancelled(stop)?;
    if !layer_mm.is_finite() || layer_mm <= 0.0 {
        return Err("Layer height must be finite and positive".into());
    }
    let triangles = triangles(mesh, stop)?;
    let rests = kernel
        .resting_faces(mesh)
        .map_err(|error| format!("Stable resting directions unavailable: {error}"))?;
    cancelled(stop)?;

    let mut proposals = vec![(PrintRest::AsModelled, "As modelled".to_owned())];
    for &rest in chosen {
        cancelled(stop)?;
        if proposals.iter().any(|(existing, _)| *existing == rest) {
            continue;
        }
        let label = match rest {
            PrintRest::AsModelled => "As modelled".to_owned(),
            PrintRest::Face(face) => format!("Chosen face {}", u64::from(face.index) + 1),
            PrintRest::Direction(_) => "Custom direction".to_owned(),
        };
        proposals.push((rest, label));
    }
    let mut stable_downs: Vec<DVec3> = Vec::new();
    for evidence in rests.into_iter().filter(|rest| rest.stable) {
        cancelled(stop)?;
        if !evidence.area.is_finite()
            || evidence.area < 0.0
            || !evidence.height.is_finite()
            || evidence.height < 0.0
        {
            return Err("The kernel returned non-finite or negative stable-rest evidence".into());
        }
        let rest = PrintRest::direction(evidence.down)
            .ok_or("The kernel returned an invalid stable resting direction")?;
        let down = DVec3::from_array(rest.down().ok_or("Invalid stored resting direction")?);
        // Two millionths of a radian covers quantization of one direction.
        if stable_downs
            .iter()
            .any(|existing| existing.distance_squared(down) <= 4e-12)
        {
            continue;
        }
        stable_downs.push(down);
        if let Some((_, label)) = proposals.iter_mut().find(|(existing, _)| *existing == rest) {
            label.push_str(" (stable rest)");
        } else {
            proposals.push((rest, format!("Stable rest {}", stable_downs.len())));
        }
    }

    let mut candidates = Vec::with_capacity(proposals.len());
    let mut heights = Vec::with_capacity(mesh.positions.len());
    let slope_low = 5_f64.to_radians().sin();
    let slope_high = 5_f64.to_radians().cos();
    for (rest, label) in proposals {
        cancelled(stop)?;
        let down = match rest {
            PrintRest::AsModelled => DVec3::NEG_Z,
            PrintRest::Face(face) => face_normal(mesh, face)
                .ok_or_else(|| format!("{label} is missing or is not flat"))?,
            PrintRest::Direction(_) => DVec3::from_array(
                rest.down()
                    .ok_or("A chosen print direction is zero or invalid")?,
            ),
        };
        heights.clear();
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        let mut magnitude = 0.0_f64;
        for point in &mesh.positions {
            cancelled(stop)?;
            let z = -DVec3::from_array(point.map(f64::from)).dot(down);
            low = low.min(z);
            high = high.max(z);
            magnitude = magnitude.max(z.abs());
            heights.push(z);
        }
        let height_mm = high - low;
        let layers = (height_mm / layer_mm).ceil();
        if !layers.is_finite() || layers >= u64::MAX as f64 {
            return Err("Layer count is outside the supported range".into());
        }
        let tolerance = (height_mm * 1e-6).max(magnitude * f64::from(f32::EPSILON) * 8.0);
        let mut contact_mm2 = 0.0;
        let mut unsupported_mm2 = 0.0;
        let mut finish_mm2 = 0.0;
        for triangle in &triangles {
            cancelled(stop)?;
            let facing = triangle.normal.dot(down).clamp(-1.0, 1.0);
            let on_bed = triangle
                .vertices
                .iter()
                .all(|&index| heights[index as usize] - low <= tolerance);
            if on_bed {
                contact_mm2 += triangle.area * facing.abs();
            } else {
                if facing > std::f64::consts::FRAC_1_SQRT_2 + 1e-7 {
                    unsupported_mm2 += triangle.area;
                }
                if facing.abs() > slope_low && facing.abs() < slope_high {
                    finish_mm2 += triangle.area;
                }
            }
        }
        if ![contact_mm2, unsupported_mm2, finish_mm2, height_mm]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err("Print surface metrics are not finite".into());
        }
        candidates.push(Candidate {
            rest,
            label,
            down: down.to_array(),
            contact_mm2,
            unsupported_mm2,
            height_mm,
            layers: layers as u64,
            finish_mm2,
        });
    }
    cancelled(stop)?;
    Ok(candidates)
}

fn cancelled(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) {
        Err("Orientation comparison cancelled".into())
    } else {
        Ok(())
    }
}

fn triangles(mesh: &TriMesh, stop: &AtomicBool) -> Result<Vec<Triangle>, String> {
    if mesh.positions.is_empty() || mesh.indices.is_empty() || !mesh.indices.len().is_multiple_of(3)
    {
        return Err("A nonempty triangle mesh is required".into());
    }
    for point in &mesh.positions {
        cancelled(stop)?;
        if !point.iter().all(|value| value.is_finite()) {
            return Err("Mesh coordinates must be finite".into());
        }
    }
    let mut triangles = Vec::with_capacity(mesh.indices.len() / 3);
    for &vertices in mesh.indices.as_chunks::<3>().0 {
        cancelled(stop)?;
        let [Some(a), Some(b), Some(c)] = vertices.map(|index| {
            mesh.positions
                .get(index as usize)
                .map(|point| DVec3::from_array(point.map(f64::from)))
        }) else {
            return Err("Mesh triangle index is outside the vertex list".into());
        };
        let cross = (b - a).cross(c - a);
        let length = cross.length();
        if length == 0.0 {
            continue;
        }
        triangles.push(Triangle {
            vertices,
            normal: cross / length,
            area: length * 0.5,
        });
    }
    if triangles.is_empty() {
        return Err("Mesh has no nondegenerate surface triangles".into());
    }
    Ok(triangles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::block;
    use glam::Vec3;

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-3, "{actual} != {expected}");
    }

    #[test]
    fn box_rests_have_geometric_metrics_and_apply_as_predicted() {
        use crate::print_layout::{LayoutSettings, RestCache, lay_out, piece_mesh};
        use core_document::{Document, PrintPart};

        let mut mesh = block([10.0, 20.0, 60.0], [5.0, -3.0, 7.0]);
        mesh.faces = (0..6).flat_map(|face| [face, face]).collect();
        let face = PrintRest::Face(core_document::FaceKey { name: 0, index: 1 });
        let custom = PrintRest::direction([1.0, 0.0, 2.0]).unwrap();
        let candidates = compare(
            &mesh,
            &kernel_ogeom::QUERIES,
            &[face, custom, custom],
            0.25,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            candidates.len(),
            9,
            "as-modelled, two choices, six stable box sides"
        );
        let modelled = &candidates[0];
        close(modelled.contact_mm2, 200.0);
        close(modelled.unsupported_mm2, 0.0);
        close(modelled.finish_mm2, 0.0);
        close(modelled.height_mm, 60.0);
        assert_eq!(modelled.layers, 240);
        let tilted = candidates
            .iter()
            .find(|candidate| candidate.rest == custom)
            .unwrap();
        close(tilted.contact_mm2, 0.0);
        close(tilted.finish_mm2, 2800.0);
        close(tilted.unsupported_mm2, 200.0);
        let ideal_height = 130.0 / 5_f64.sqrt();
        close(tilted.height_mm, ideal_height);
        assert_eq!(tilted.layers, 233);
        let stable: Vec<_> = candidates
            .iter()
            .filter(|candidate| candidate.label.starts_with("Stable"))
            .collect();
        assert_eq!(stable.len(), 6);
        for candidate in stable {
            assert!(matches!(candidate.rest, PrintRest::Direction(_)));
            close(candidate.contact_mm2 * candidate.height_mm, 12000.0);
            close(candidate.unsupported_mm2, 0.0);
        }

        let mut document = Document::new("Orientation evidence");
        let body = document.create_body(Some("Box".into()));
        document
            .derived_mut()
            .set_imported_geometry(body, crate::test_support::geometry(mesh));
        let parts = [PrintPart {
            name: "Box".into(),
            bodies: vec![body],
            count: 1,
        }];
        let settings = LayoutSettings {
            bed_mm: [220.0, 220.0, 250.0],
            origin_center: false,
            gap_mm: 5.0,
        };
        for candidate in candidates {
            document.set_body_print_rest(body, Some(candidate.rest));
            let layout = lay_out(
                &document,
                &parts,
                &settings,
                &kernel_ogeom::QUERIES,
                &mut RestCache::default(),
            );
            assert!(layout.rest_lost.is_empty());
            let printed = piece_mesh(&document, &layout.pieces[0]).unwrap();
            let (low, high) = printed.bounds().unwrap();
            close(f64::from(low[2]), 0.0);
            close(f64::from(high[2] - low[2]), candidate.height_mm);
            if let Some(down) = candidate.rest.down() {
                let on_bed = layout.pieces[0].placement.quat() * DVec3::from_array(down).as_vec3();
                assert!(on_bed.distance(Vec3::NEG_Z) < 1e-5);
            }
        }
    }

    #[test]
    fn overhangs_exclude_the_bed_and_the_45_degree_boundary() {
        let bottom = block([40.0, 40.0, 4.0], [0.0; 3]);
        let top = block([10.0, 10.0, 20.0], [15.0, 15.0, 4.0]);
        let mut mesh = bottom;
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(top.positions);
        mesh.indices
            .extend(top.indices.into_iter().map(|index| index + base));
        let diagonal = PrintRest::direction([1.0, 0.0, -1.0]).unwrap();
        let candidates = compare(
            &mesh,
            &kernel_ogeom::QUERIES,
            &[diagonal],
            0.2,
            &AtomicBool::new(false),
        )
        .unwrap();
        close(candidates[0].contact_mm2, 1600.0);
        close(candidates[0].unsupported_mm2, 100.0);
        close(candidates[1].unsupported_mm2, 0.0);
    }

    #[test]
    fn absent_stability_invalid_evidence_and_cancellation_are_errors() {
        let mesh = block([10.0; 3], [0.0; 3]);
        assert!(
            compare(&mesh, &Evidence(None), &[], 0.2, &AtomicBool::new(false))
                .unwrap_err()
                .contains("unavailable")
        );
        for layer in [0.0, -0.2, f64::NAN, f64::INFINITY, f64::MIN_POSITIVE] {
            assert!(
                compare(
                    &mesh,
                    &kernel_ogeom::QUERIES,
                    &[],
                    layer,
                    &AtomicBool::new(false)
                )
                .is_err()
            );
        }
        for rest in [
            PrintRest::Direction([0; 3]),
            PrintRest::Face(core_document::FaceKey { name: 0, index: 99 }),
            PrintRest::Face(core_document::FaceKey {
                name: 0,
                index: u32::MAX,
            }),
        ] {
            assert!(
                compare(
                    &mesh,
                    &kernel_ogeom::QUERIES,
                    &[rest],
                    0.2,
                    &AtomicBool::new(false)
                )
                .is_err()
            );
        }
        let mut invalid = mesh.clone();
        invalid.positions[0][0] = f32::NAN;
        assert!(
            compare(
                &invalid,
                &kernel_ogeom::QUERIES,
                &[],
                0.2,
                &AtomicBool::new(false)
            )
            .is_err()
        );
        invalid = mesh.clone();
        invalid.indices[0] = u32::MAX;
        assert!(
            compare(
                &invalid,
                &kernel_ogeom::QUERIES,
                &[],
                0.2,
                &AtomicBool::new(false)
            )
            .is_err()
        );
        assert!(
            compare(
                &mesh,
                &kernel_ogeom::QUERIES,
                &[],
                0.2,
                &AtomicBool::new(true)
            )
            .unwrap_err()
            .contains("cancelled")
        );
    }

    struct Evidence(Option<Vec<kernel_api::RestingFace>>);

    impl KernelQueries for Evidence {
        fn project_edge(
            &self,
            brep: &[u8],
            near: [f64; 3],
            plane: &kernel_api::ProfilePlane,
        ) -> kernel_api::KernelResult<kernel_api::ProjectedEdge> {
            kernel_ogeom::QUERIES.project_edge(brep, near, plane)
        }
        fn resting_faces(
            &self,
            _: &TriMesh,
        ) -> kernel_api::KernelResult<Vec<kernel_api::RestingFace>> {
            self.0
                .clone()
                .ok_or_else(|| kernel_api::KernelError::Unsupported("resting_faces".into()))
        }
    }

    #[test]
    fn only_unique_finite_stable_evidence_adds_candidates() {
        let mesh = block([10.0; 3], [0.0; 3]);
        let stop = AtomicBool::new(false);
        let stable = kernel_api::RestingFace {
            down: [0.0, 0.0, -1.0],
            area: 100.0,
            height: 10.0,
            stable: true,
        };
        let unstable = kernel_api::RestingFace {
            stable: false,
            ..stable
        };
        for evidence in [vec![], vec![unstable]] {
            let candidates = compare(&mesh, &Evidence(Some(evidence)), &[], 0.2, &stop).unwrap();
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].rest, PrintRest::AsModelled);
            assert!(!candidates[0].label.contains("stable"));
        }
        let duplicate = kernel_api::RestingFace {
            down: [0.0, 0.0, -10.0],
            ..stable
        };
        let candidates = compare(
            &mesh,
            &Evidence(Some(vec![stable, duplicate, unstable])),
            &[],
            0.2,
            &stop,
        )
        .unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates[1].rest,
            PrintRest::direction(stable.down).unwrap()
        );
        for invalid in [
            kernel_api::RestingFace {
                down: [0.0; 3],
                ..stable
            },
            kernel_api::RestingFace {
                down: [f64::NAN; 3],
                ..stable
            },
            kernel_api::RestingFace {
                area: f64::NAN,
                ..stable
            },
            kernel_api::RestingFace {
                height: f64::INFINITY,
                ..stable
            },
        ] {
            assert!(compare(&mesh, &Evidence(Some(vec![invalid])), &[], 0.2, &stop).is_err());
        }
    }
}
