//! The least tolerance at which each face, edge or whole bore joins the pick.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use glam::DVec3;
use kernel_api::{EdgeKind, FaceSurface, RecognizedHole, TriMesh};
use kernel_ogeom::QUERIES;

use crate::contract::SimilarKind;

pub(super) struct Matches {
    seed: usize,
    /// Indexed by entity id, or by hole when a match spans several faces.
    /// An entity with no comparable geometry stays at infinity.
    threshold: Vec<f64>,
    holes: Option<Vec<Vec<u32>>>,
}

impl Matches {
    pub(super) fn new(
        mesh: &TriMesh,
        brep: Option<&[u8]>,
        edge: bool,
        seed: u32,
        kind: SimilarKind,
    ) -> Result<Self, String> {
        use SimilarKind::*;
        let solid = || brep.ok_or("This selection needs the body's solid shape.");
        let faces = &mesh.face_surfaces;
        let edges = &mesh.edge_curves;
        let id = seed as usize;
        let mut threshold = match (edge, kind) {
            (true, Radius) => compare(
                edges,
                id,
                |curve| match curve.kind {
                    EdgeKind::Circle { radius, .. } => dimension(radius),
                    _ => None,
                },
                |a, b| (a - b).abs(),
                "Pick a circular edge or arc.",
            )?,
            (false, Radius) => compare(
                faces,
                id,
                |face| match *face {
                    FaceSurface::Cylinder { radius, .. } | FaceSurface::Sphere { radius, .. } => {
                        dimension(radius)
                    }
                    FaceSurface::Torus { minor_radius, .. } => dimension(minor_radius),
                    _ => None,
                },
                |a, b| (a - b).abs(),
                "Pick a cylindrical, spherical or toroidal face.",
            )?,
            (true, Length) => compare(
                edges,
                id,
                |curve| dimension(curve.length),
                |a, b| (a - b).abs(),
                "Pick an edge with a known curve length.",
            )?,
            (false, Parallel) => compare(
                faces,
                id,
                |face| match *face {
                    FaceSurface::Plane { normal, .. } => {
                        let n = DVec3::from_array(normal.map(f64::from));
                        (n.is_finite() && n != DVec3::ZERO).then_some(n)
                    }
                    _ => None,
                },
                |a, b| a.cross(b).length().atan2(a.dot(b).abs()).to_degrees(),
                "Pick a planar face.",
            )?,
            (false, Holes) => {
                let (holes, _) = QUERIES
                    .hole_faces(solid()?, faces.len())
                    .map_err(|e| e.to_string())?;
                return Self::bores(holes, seed);
            }
            (false, Tangent) => {
                let joins = QUERIES
                    .face_joins(solid()?, faces.len())
                    .map_err(|e| e.to_string())?;
                return Self::tangent(faces.len(), id, joins);
            }
            (false, Length) => return Err("Pick an edge to compare lengths.".into()),
            (true, _) => return Err("Pick a face for this comparison.".into()),
        };
        if edge {
            let mut shown = vec![false; edges.len()];
            for &i in &mesh.edge_ids {
                if let Some(yes) = shown.get_mut(i as usize) {
                    *yes = true;
                }
            }
            for (limit, visible) in threshold.iter_mut().zip(shown) {
                if !visible {
                    *limit = f64::INFINITY;
                }
            }
        }
        Ok(Self {
            seed: id,
            threshold,
            holes: None,
        })
    }

    fn bores(mut holes: Vec<RecognizedHole>, face: u32) -> Result<Self, String> {
        let (seed, picked) = holes
            .iter()
            .enumerate()
            .find_map(|(i, h)| h.face_ids.iter().position(|&f| f == face).map(|j| (i, j)))
            .ok_or("Pick a wall or bottom of a recognized round hole.")?;
        holes[seed].face_ids[..=picked].rotate_right(1);
        let bore = &holes[seed];
        // Drill points use the same thousandth of a degree as hole recognition;
        // the adjustable tolerance is in millimetres, not degrees.
        let end = |h: &RecognizedHole| (h.through, h.drill_point_deg.map(|a| (a * 1000.0).round()));
        let style = end(bore);
        let threshold = holes
            .iter()
            .map(|h| {
                if end(h) != style {
                    return f64::INFINITY;
                }
                (h.diameter - bore.diameter)
                    .abs()
                    .max((h.depth - bore.depth).abs())
            })
            .collect();
        Ok(Self {
            seed,
            threshold,
            holes: Some(holes.into_iter().map(|h| h.face_ids).collect()),
        })
    }

    fn tangent(count: usize, seed: usize, joins: Vec<([u32; 2], f64)>) -> Result<Self, String> {
        let mut neighbours = vec![Vec::new(); count];
        for ([a, b], angle) in joins {
            let (a, b) = (a as usize, b as usize);
            if a >= count || b >= count || !angle.is_finite() || angle < 0.0 {
                return Err("The solid has an invalid face join.".into());
            }
            neighbours[a].push((b, angle));
            neighbours[b].push((a, angle));
        }
        // A path opens at its worst join. Visit the least such angle first;
        // nonnegative finite angles sort like their bits.
        let mut threshold = vec![f64::INFINITY; count];
        *threshold.get_mut(seed).ok_or("Pick a face on the solid.")? = 0.0;
        let mut queue = BinaryHeap::from([Reverse((0_u64, seed))]);
        while let Some(Reverse((bits, at))) = queue.pop() {
            let cost = f64::from_bits(bits);
            if cost > threshold[at] {
                continue;
            }
            for &(next, angle) in &neighbours[at] {
                let via = cost.max(angle);
                if via < threshold[next] {
                    threshold[next] = via;
                    queue.push(Reverse((via.to_bits(), next)));
                }
            }
        }
        Ok(Self {
            seed,
            threshold,
            holes: None,
        })
    }

    pub(super) fn groups(&self, tolerance: f64) -> Vec<Vec<u32>> {
        let group = |id: usize| match &self.holes {
            Some(holes) => holes[id].clone(),
            None => vec![id as u32],
        };
        let mut groups = vec![group(self.seed)];
        for (id, &limit) in self.threshold.iter().enumerate() {
            if id != self.seed && limit.is_finite() && limit <= tolerance {
                groups.push(group(id));
            }
        }
        groups
    }
}

fn dimension(mm: f32) -> Option<f64> {
    (mm.is_finite() && mm > 0.0).then_some(f64::from(mm))
}

fn compare<T, V: Copy>(
    items: &[T],
    seed: usize,
    read: impl Fn(&T) -> Option<V>,
    difference: impl Fn(V, V) -> f64,
    error: &str,
) -> Result<Vec<f64>, String> {
    let reference = items.get(seed).and_then(&read).ok_or(error)?;
    Ok(items
        .iter()
        .map(|item| read(item).map_or(f64::INFINITY, |v| difference(reference, v)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_api::EdgeCurve;

    #[test]
    fn length_uses_curve_data_and_excludes_unknown_lengths_even_at_wide_tolerance() {
        let mesh = TriMesh {
            edge_ids: vec![0, 1, 2, 3],
            edge_curves: [8.25, 0.0, 8.0, f32::NAN, 8.0]
                .map(|length| EdgeCurve {
                    kind: EdgeKind::Other,
                    length,
                })
                .into(),
            ..Default::default()
        };
        let m = Matches::new(&mesh, None, true, 2, SimilarKind::Length).unwrap();
        assert_eq!(m.groups(0.25), [vec![2], vec![0]]);
        assert_eq!(m.groups(0.125), [vec![2]]);
        assert_eq!(m.groups(10.0), [vec![2], vec![0]]);
    }

    #[test]
    fn parallel_ignores_facing_and_resolves_small_tilts_in_degrees() {
        let plane = |normal| FaceSurface::Plane {
            origin: [0.0; 3],
            normal,
        };
        let mesh = TriMesh {
            face_surfaces: vec![
                plane([0.0, 0.0, 1.0]),
                plane([0.0, 0.0, -1.0]),
                plane([0.0001, 0.0, 1.0]), // atan(0.0001) is about 0.0057 degrees.
            ],
            ..Default::default()
        };
        let m = Matches::new(&mesh, None, false, 0, SimilarKind::Parallel).unwrap();
        assert_eq!(m.groups(0.005), [vec![0], vec![1]]);
        assert_eq!(m.groups(0.006), [vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn tangent_takes_the_smoothest_connected_path_not_the_shortest() {
        let joins = vec![([0, 2], 45.0), ([1, 0], 0.25), ([1, 2], 0.5), ([3, 4], 0.0)];
        let m = Matches::tangent(5, 0, joins).unwrap();
        assert_eq!(m.groups(0.25), [vec![0], vec![1]]);
        assert_eq!(m.groups(0.5), [vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn picking_a_bottom_matches_whole_bores_by_diameter_depth_and_end() {
        let hole = |face_ids, diameter, depth, through, drill_point_deg| RecognizedHole {
            face_ids,
            diameter,
            depth,
            through,
            drill_point_deg,
            entry: [0.0; 3],
            direction: [0.0, 0.0, -1.0],
            faces: Vec::new(),
        };
        let holes = vec![
            hole(vec![0, 1], 4.25, 8.0, false, None),
            hole(vec![2, 3, 4], 4.0, 8.0, false, None),
            hole(vec![5, 6], 4.0, 8.5, false, None),
            hole(vec![7], 4.0, 8.0, true, None),
            hole(vec![8, 9], 4.0, 8.0, false, Some(118.0)),
        ];
        let m = Matches::bores(holes, 4).unwrap();
        assert_eq!(m.groups(0.125), [vec![4, 2, 3]]);
        assert_eq!(m.groups(0.25), [vec![4, 2, 3], vec![0, 1]]);
        assert_eq!(m.groups(0.5), [vec![4, 2, 3], vec![0, 1], vec![5, 6]]);
    }
}
