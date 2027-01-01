//! Body inspections. Only snapshotting a target belongs on the window thread.

use std::sync::Arc;

use core_document::{BodyId, BodyPlacement, Document, MapLegend, ScalarMap};
use glam::DVec3;
use kernel_api::{
    DistanceTarget, KernelQueries, ProbeAnswer, ShapeProbe, ThicknessRequest, TriMesh,
};
use kernel_ogeom::QUERIES;
use kernel_ogeom::body_clearance::{self, Contact};

#[derive(Clone)]
pub(crate) struct Target {
    body: BodyId,
    placement: BodyPlacement,
    mesh: Arc<TriMesh>,
    source: Source,
}

#[derive(Clone)]
enum Source {
    Shape(Arc<Vec<u8>>),
    Mesh,
    Unavailable(&'static str),
}

impl Target {
    pub(crate) fn new(doc: &Document, id: BodyId) -> Option<Self> {
        let derived = doc.derived();
        let placed = derived.imported_geometry(id)?;
        let (mesh, _) = derived.local_geometry(id)?;
        let source = if placed.health.as_ref().is_some_and(|h| h.is_broken()) {
            Source::Unavailable("repair the broken shape before measuring it")
        } else if let Some(blob) = derived.imported_brep_blob_arc(id) {
            Source::Shape(blob)
        } else if placed.brep_blob_path.is_some() {
            Source::Unavailable("the body's exact shape is unavailable")
        } else {
            Source::Mesh
        };
        Some(Self {
            body: id,
            placement: doc.body_placement(id),
            mesh,
            source,
        })
    }

    fn geometry(&self) -> Result<DistanceTarget<'_>, String> {
        match &self.source {
            Source::Shape(blob) => Ok(DistanceTarget::Shape(blob)),
            Source::Mesh => Ok(DistanceTarget::Mesh(&self.mesh)),
            Source::Unavailable(reason) => Err((*reason).into()),
        }
    }

    fn world(&self, local: [f64; 3]) -> [f32; 3] {
        self.placement.point(local.map(|v| v as f32))
    }
}

pub(crate) fn clearance(
    a: &Target,
    b: &Target,
) -> Result<(f64, [f32; 3], [f32; 3], String), String> {
    let (mm, first, second, contact) = contact_between(a, b)?;
    let status = match contact {
        Contact::Separate => "Separate".into(),
        Contact::Touching => "Touching".into(),
        Contact::Intersecting => "Intersecting".into(),
        Contact::Contained(_) => "Intersecting (containment)".into(),
        Contact::Unknown(reason) => format!("Surface gap only · overlap unknown: {reason}"),
    };
    Ok((mm, first, second, status))
}

type Gap<T> = (f64, [f32; 3], [f32; 3], T);

pub(crate) fn clearance_evidence(a: &Target, b: &Target) -> Result<Gap<Option<String>>, String> {
    let (mm, first, second, contact) = contact_between(a, b)?;
    let reason = if let Contact::Unknown(reason) = contact {
        Some(reason)
    } else {
        None
    };
    Ok((mm, first, second, reason))
}

fn contact_between(a: &Target, b: &Target) -> Result<Gap<Contact>, String> {
    if a.body == b.body {
        return Err("choose two different bodies".into());
    }
    let b_in_a = a.placement.inverse().after(&b.placement).rows();
    let (gap, contact) = body_clearance::between(a.geometry()?, b.geometry()?, &b_in_a)
        .map_err(|e| e.to_string())?;
    let first = a.world(gap.on_a);
    let second = a.world(gap.on_b);
    Ok(match contact {
        Contact::Separate | Contact::Unknown(_) => (gap.distance_mm, first, second, contact),
        Contact::Touching | Contact::Intersecting => (0., first, first, contact),
        Contact::Contained(point) => {
            let shared = a.world(point);
            (0., shared, shared, contact)
        }
    })
}

/// A picked point is on the drawing. Start the ray on the measured surface
/// itself: even single-precision rounding can make a ray hit its own wall.
fn ray_start(
    geometry: DistanceTarget<'_>,
    point: [f64; 3],
    normal: [f64; 3],
) -> Result<([f64; 3], [f64; 3]), String> {
    match geometry {
        DistanceTarget::Shape(blob) => {
            let probe = ShapeProbe::Face {
                point,
                normal,
                name: 0,
            };
            match QUERIES.probe(blob, &probe).map_err(|e| e.to_string())? {
                ProbeAnswer::Face { point, normal, .. } => Ok((point, normal)),
                _ => Err("the picked face could not be located".into()),
            }
        }
        DistanceTarget::Mesh(mesh) => {
            let near = DVec3::from_array(point);
            let vertex = |i: u32| {
                mesh.positions
                    .get(i as usize)
                    .map(|p| DVec3::from_array(p.map(f64::from)))
                    .ok_or("invalid triangle in the picked mesh")
            };
            let mut least = f64::INFINITY;
            let mut start = None;
            for &[i, j, k] in mesh.indices.as_chunks::<3>().0 {
                let on = core_document::mesh_query::closest_on_triangle(
                    near,
                    vertex(i)?,
                    vertex(j)?,
                    vertex(k)?,
                );
                let distance = near.distance_squared(on);
                if distance < least {
                    least = distance;
                    start = Some(on.to_array());
                }
            }
            Ok((start.ok_or("the mesh has no measurable face")?, normal))
        }
    }
}

/// One inward ray, stopping at the first crossing, including on a sloping
/// opposite face. The kernel takes the outward normal and reverses it.
fn walls(
    geometry: DistanceTarget<'_>,
    points: Vec<[f64; 3]>,
    normals: Vec<[f64; 3]>,
) -> Result<Vec<f64>, String> {
    let request = ThicknessRequest {
        points,
        normals,
        rays: 1,
        ..Default::default()
    };
    QUERIES
        .thickness(geometry, &request)
        .map_err(|e| e.to_string())
}

pub(crate) fn thickness(
    t: &Target,
    point: [f32; 3],
    normal: [f32; 3],
) -> Result<(f64, [f32; 3]), String> {
    let geometry = t.geometry()?;
    let local = t.placement.inverse();
    let point = local.point(point).map(f64::from);
    let normal = DVec3::from_array(local.direction(normal).map(f64::from))
        .try_normalize()
        .ok_or("the picked face has no normal")?;
    let (start, outward) = ray_start(geometry, point, normal.to_array())?;
    let distance = walls(geometry, vec![start], vec![outward])?
        .first()
        .copied()
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or("no opposite wall along the inward normal")?;
    let opposite = DVec3::from_array(start) - DVec3::from_array(outward).normalize() * distance;
    Ok((distance, t.world(opposite.to_array())))
}

pub(crate) fn heatmap(t: &Target, threshold_mm: f32) -> Result<ScalarMap, String> {
    let range = [0.9 * threshold_mm, 1.1 * threshold_mm];
    if !(range[0] > 0.0 && range[0] < range[1] && range[1].is_finite()) {
        return Err("the wall threshold must be finite and positive".into());
    }
    let geometry = t.geometry()?;
    let mesh = &t.mesh;
    if mesh.normals.len() != mesh.positions.len() {
        return Err("the mesh needs a normal at each vertex".into());
    }
    let found = walls(
        geometry,
        mesh.positions.iter().map(|p| p.map(f64::from)).collect(),
        mesh.normals.iter().map(|n| n.map(f64::from)).collect(),
    )?;
    let mut missing = 0;
    let mut thin = 0;
    let values: Arc<[f32]> = found
        .into_iter()
        .map(|distance| {
            let mm = distance as f32;
            if !mm.is_finite() || mm <= 0.0 {
                missing += 1;
                f32::NAN
            } else {
                thin += usize::from(mm < threshold_mm);
                mm
            }
        })
        .collect();
    if missing == values.len() {
        return Err("no opposite wall at any vertex".into());
    }
    let red = [0.95, 0.045, 0.025];
    let amber = [1.0, 0.5, 0.015];
    let green = [0.025, 0.65, 0.14];
    Ok(ScalarMap {
        body: t.body,
        revision: core_document::fresh_revision(),
        values,
        range,
        bands: 0,
        ramp: Arc::from([red, amber, green]),
        under: red,
        over: green,
        none: [0.35; 3],
        legend: MapLegend {
            title: "Wall thickness".into(),
            unit: "mm".into(),
            stats: vec![
                ("Threshold".into(), format!("{threshold_mm} mm")),
                ("Below threshold".into(), thin.to_string()),
                ("Unmeasured".into(), missing.to_string()),
            ],
            ..Default::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Cycle the axes exactly, so local Z points along world X.
    fn placed(doc: &mut Document, mesh: &TriMesh, x: f32) -> Target {
        let body = doc.create_mesh_body("Part".into(), mesh).unwrap();
        doc.set_body_placement(
            body,
            BodyPlacement {
                translation: [x, 20.0, 30.0],
                rotation: [0.5; 4],
            },
        );
        Target::new(doc, body).unwrap()
    }

    #[test]
    fn a_placed_wall_reads_inward_and_marks_only_measured_vertices() {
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
        let mut doc = Document::new("Walls");
        let wall = placed(&mut doc, &mesh, 10.0);
        let (distance, hit) = thickness(&wall, [12., 21.25, 31.25], [2., 0., 0.]).unwrap();
        assert_eq!((distance, hit), (2., [10., 21.25, 31.25]));
        let map = heatmap(&wall, 3.0).unwrap();
        assert!(map.values[..3].iter().all(|v| v.is_nan()));
        assert_eq!(&map.values[3..], &[2.0; 3]);
        assert_eq!(map.colour(map.values[3]), map.under);
        assert_eq!(map.colour(map.values[0]), map.none);
        let looser = heatmap(&wall, 1.0).unwrap();
        assert_eq!(looser.colour(looser.values[3]), looser.over);
    }

    #[test]
    fn open_gap_is_between_surfaces_in_world_space_not_a_solid_verdict() {
        let mut doc = Document::new("Sheets");
        let mut sheet = TriMesh {
            positions: vec![[0., 0., 0.], [6., 0., 0.], [0., 6., 0.]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let first = placed(&mut doc, &sheet, 10.0);
        sheet.positions = vec![[1., 1., 0.], [2., 1., 0.], [1., 2., 0.]];
        let second = placed(&mut doc, &sheet, 14.0);
        let (distance, a, b, status) = clearance(&first, &second).unwrap();
        assert_eq!((distance, a[0], b[0]), (4.0, 10.0, 14.0));
        assert_eq!(a[1..], b[1..]);
        assert!(status.contains("unknown"), "{status}");
    }

    #[test]
    fn a_mesh_completely_inside_a_solid_has_zero_clearance_in_either_order() {
        let mut doc = Document::new("Nested");
        let tetrahedron = |size| TriMesh {
            positions: vec![[0.; 3], [size, 0., 0.], [0., size, 0.], [0., 0., size]],
            indices: vec![0, 2, 1, 0, 1, 3, 1, 2, 3, 2, 0, 3],
            ..Default::default()
        };
        let mut outer = placed(&mut doc, &tetrahedron(12.), 10.);
        let solid = kernel_ogeom::OgeomKernel
            .mesh_to_solid(&outer.mesh, &Default::default())
            .unwrap();
        outer.source = Source::Shape(Arc::new(solid.brep_blob));
        let mut inner = placed(&mut doc, &tetrahedron(1.), 12.);
        inner.placement.translation = [12., 22., 32.];
        for (a, b) in [(&inner, &outer), (&outer, &inner)] {
            let (distance, first, second, status) = clearance(a, b).unwrap();
            assert_eq!(distance, 0.0, "{status}");
            assert!(status.contains("containment"), "{status}");
            assert_eq!(first, second);
            let [x, y, z] = [first[0] - 12., first[1] - 22., first[2] - 32.];
            assert!(x >= 0. && y >= 0. && z >= 0. && x + y + z <= 1.);
        }
    }
}
