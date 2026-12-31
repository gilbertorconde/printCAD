//! Exact distances between selected B-rep parts and mesh primitives.
//!
//! Mesh patches enter as their own triangles, not as the bodies they came
//! from. Each triangle is a trimmed plane: holes remain empty, and neither
//! a B-rep nor a patch is tessellated to answer a measurement.

use kernel_api::{Gap, KernelError, KernelResult, TriMesh};
use ogeom::algo::build::trimmed_where_bare;
use ogeom::algo::{distance_between_shapes, make_edge, make_face, make_polygon};
use ogeom::geom::{LineCurve, PlaneSurface, SurfaceGeometry};
use ogeom::math::{Plane, Point};
use ogeom::topo::{Model, Shape};

use crate::convert::{array, point};
use crate::probe::Reach;
use crate::tess;

/// Geometry in its operand's frame. A B-rep part is selected before the
/// relative placement is applied, so its pick point stays body-local.
#[derive(Clone, Copy, Debug)]
pub enum MeasureGeometry<'a> {
    Face {
        blob: &'a [u8],
        near: [f64; 3],
    },
    Edge {
        blob: &'a [u8],
        near: [f64; 3],
    },
    Segment([[f32; 3]; 2]),
    /// A drawn edge's segments, kept separate where the edge is split.
    Polyline(&'a [[[f32; 3]; 2]]),
    /// The triangles of the selected patch, not its entire mesh body.
    Patch(&'a TriMesh),
}

fn other(message: impl std::fmt::Display) -> KernelError {
    KernelError::Other(anyhow::anyhow!("{message}"))
}

/// The least distance and closest points in `first`'s frame. The second
/// operand is carried there by a rigid row-major `second_in_first` matrix.
/// Curved B-rep geometry stays analytic throughout the distance query.
pub fn minimum_distance(
    first: MeasureGeometry<'_>,
    second: MeasureGeometry<'_>,
    second_in_first: &[[f64; 4]; 4],
) -> KernelResult<Gap> {
    let mut model = Model::new();
    let first = geometry(&mut model, first)?;
    let second = geometry(&mut model, second)?;
    shape_gap(&mut model, &first, second, second_in_first)
}

/// Shared by selected measurements and the workbenches' B-rep gap query.
pub(crate) fn shape_gap(
    model: &mut Model,
    first: &Shape,
    second: Shape,
    second_in_first: &[[f64; 4]; 4],
) -> KernelResult<Gap> {
    if second_in_first.iter().flatten().any(|v| !v.is_finite()) {
        return Err(KernelError::InvalidInput(
            "the measurement placement must be finite".into(),
        ));
    }
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let second = if *second_in_first == identity {
        second
    } else {
        crate::ops::pattern::moved(model, &second, second_in_first).map_err(other)?
    };
    let found = distance_between_shapes(
        model,
        first,
        &second,
        ogeom::intersect::ExtremaOptions::default(),
        tess::tolerances(),
    )
    .map_err(other)?;
    let pair = found
        .pairs
        .first()
        .ok_or_else(|| other("the shapes have nothing to measure between"))?;
    if !found.distance.is_finite()
        || [array(pair.point_a), array(pair.point_b)]
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
    {
        return Err(other("the kernel returned a non-finite minimum distance"));
    }
    Ok(Gap {
        distance_mm: found.distance,
        on_a: array(pair.point_a),
        on_b: array(pair.point_b),
    })
}

fn geometry(model: &mut Model, operand: MeasureGeometry<'_>) -> KernelResult<Shape> {
    let tol = tess::tolerances();
    match operand {
        MeasureGeometry::Face { blob, near } => {
            finite_pick(near)?;
            let root = crate::chain::absorb_shape(model, blob).map_err(other)?;
            crate::probe::face_within(
                model,
                &root,
                &crate::probe::at_point(point(near), 0),
                Reach::Within(crate::ops::sweep::FACE_REACH_MM),
            )
            .map_err(other)?
            .map(|(face, _)| face)
            .ok_or_else(|| {
                other(format!(
                    "no face of the solid lies at ({:.1}, {:.1}, {:.1})",
                    near[0], near[1], near[2]
                ))
            })
        }
        MeasureGeometry::Edge { blob, near } => {
            finite_pick(near)?;
            let root = crate::chain::absorb_shape(model, blob).map_err(other)?;
            crate::probe::edge_near(model, &root, point(near), [0.0; 3], [0, 0], Reach::Pick)
                .map_err(other)
        }
        MeasureGeometry::Segment(points) => segment(model, points),
        MeasureGeometry::Polyline(segments) => {
            if segments.is_empty() {
                return Err(KernelError::InvalidInput(
                    "the selected mesh edge has no segments".into(),
                ));
            }
            if let [points] = segments {
                return segment(model, *points);
            }
            let edges = segments
                .iter()
                .map(|points| segment(model, *points))
                .collect::<KernelResult<Vec<_>>>()?;
            model.add_compound(&edges).map_err(other)
        }
        MeasureGeometry::Patch(mesh) => {
            crate::mesh_intake::check(mesh)?;
            if mesh.indices.is_empty() {
                return Err(KernelError::InvalidInput(
                    "the selected mesh patch has no triangles".into(),
                ));
            }
            let mut faces = Vec::with_capacity(mesh.indices.len() / 3);
            for triangle in mesh.indices.as_chunks::<3>().0 {
                let points: [Point; 3] = std::array::from_fn(|i| {
                    point(mesh.positions[triangle[i] as usize].map(f64::from))
                });
                let plane =
                    Plane::through_points(points[0], points[1], points[2], tol).map_err(|e| {
                        other(format!(
                            "the selected mesh patch has an invalid triangle: {e}"
                        ))
                    })?;
                let wire = make_polygon(model, &points, true, tol)
                    .map_err(other)?
                    .shape;
                let face = make_face(
                    model,
                    SurfaceGeometry::Plane(PlaneSurface::new(plane)),
                    std::slice::from_ref(&wire),
                    tol,
                )
                .map_err(other)?
                .shape;
                trimmed_where_bare(model, &face, tol).map_err(other)?;
                faces.push(face);
            }
            if faces.len() == 1 {
                Ok(faces.pop().expect("the patch has one face"))
            } else {
                model.add_compound(&faces).map_err(other)
            }
        }
    }
}

fn segment(model: &mut Model, [a, b]: [[f32; 3]; 2]) -> KernelResult<Shape> {
    let tol = tess::tolerances();
    let [a, b] = [a, b].map(|p| p.map(f64::from));
    finite_pick(a)?;
    finite_pick(b)?;
    let [a, b] = [a, b].map(point);
    let line = LineCurve::segment(a, b, tol).map_err(other)?;
    make_edge(model, line.into(), (0.0, a.distance(b)), tol)
        .map(|built| built.shape)
        .map_err(other)
}

fn finite_pick(point: [f64; 3]) -> KernelResult<()> {
    if point.iter().any(|v| !v.is_finite()) {
        Err(KernelError::InvalidInput(
            "a measurement point must be finite".into(),
        ))
    } else {
        Ok(())
    }
}
