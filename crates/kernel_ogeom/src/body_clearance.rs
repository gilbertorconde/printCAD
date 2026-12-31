//! Body clearance in the first body's frame. A mesh contributes its own
//! facets, including for mixed pairs: a solid is never measured to its drawing.

use std::borrow::Cow;

use kernel_api::{DistanceTarget, Gap, KernelError, KernelQueries, KernelResult, Overlap};
use ogeom::algo::{MeshSolidOptions, shape_bounds, solid_from_mesh};
use ogeom::math::Aabb;
use ogeom::topo::{Model, Shape, ShapeType, explore_unique};

use crate::mesh_intake::{self, Degenerate, HISTORY_POINT, Weld};
use crate::{QUERIES, tess};

#[derive(Debug)]
pub enum Contact {
    Separate,
    Touching,
    Intersecting,
    /// Shared material with a positive boundary gap. A point of that material.
    Contained([f64; 3]),
    /// Only the distance between the surfaces could be established.
    Unknown(String),
}

/// Minimum boundary distance and whether the bodies share material. Positive
/// boundary distance alone cannot rule out one body inside the other.
pub fn between(
    a: DistanceTarget<'_>,
    b: DistanceTarget<'_>,
    b_in_a: &[[f64; 4]; 4],
) -> KernelResult<(Gap, Contact)> {
    let (gap, overlap) = match (a, b) {
        (DistanceTarget::Shape(x), DistanceTarget::Shape(y)) => {
            let gap = QUERIES.gap(x, y, b_in_a)?;
            let closed = |blob: &[u8]| {
                let (model, root) = tess::read_blob(blob)?;
                solids_only(&model, &root)
            };
            if !closed(x)? || !closed(y)? {
                return Ok((gap, open()));
            }
            (gap, QUERIES.overlap(x, y, b_in_a))
        }
        _ => {
            let mut model = Model::new();
            let (first, closed_a) = operand(&mut model, a)?;
            let (second, closed_b) = operand(&mut model, b)?;
            let placed = crate::ops::pattern::moved(&mut model, &second, b_in_a).map_err(other)?;
            let left = Cluster::of(&mut model, &first)?;
            let right = Cluster::of(&mut model, &placed)?;
            let mut best = None;
            nearest(&mut model, &left, &right, &mut best)?;
            let gap = best.ok_or_else(|| other("no measurable surfaces"))?;
            if !closed_a || !closed_b {
                return Ok((gap, open()));
            }
            if !left.bounds.intersects(&right.bounds) {
                return Ok((gap, Contact::Separate));
            }
            let x = snapshot(&model, a, &first)?;
            let y = snapshot(&model, b, &second)?;
            (gap, QUERIES.overlap(&x, &y, b_in_a))
        }
    };
    let meet = gap.distance_mm <= tess::tolerances().confusion();
    let contact = match overlap {
        Ok(Some(_)) if meet => Contact::Intersecting,
        Ok(Some(shared)) => Contact::Contained(common_point(&shared)?),
        Ok(None) if meet => Contact::Touching,
        Ok(None) => Contact::Separate,
        Err(error) => Contact::Unknown(error.to_string()),
    };
    Ok((gap, contact))
}

fn open() -> Contact {
    Contact::Unknown("not two closed solids".into())
}

// The centre of mass may be in a hole or between disjoint pieces. Use a
// vertex of the kernel's common volume, not the centre or a box corner.
fn common_point(shared: &Overlap) -> KernelResult<[f64; 3]> {
    shared
        .mesh
        .indices
        .first()
        .and_then(|&i| shared.mesh.positions.get(i as usize))
        .filter(|p| p.iter().all(|v| v.is_finite()))
        .map(|p| p.map(f64::from))
        .ok_or_else(|| other("the common volume has no point to mark"))
}

fn other(error: impl std::fmt::Display) -> KernelError {
    KernelError::Other(anyhow::anyhow!("{error}"))
}

fn solids_only(model: &Model, root: &Shape) -> KernelResult<bool> {
    match model.kind_of(root).map_err(other)? {
        ShapeType::Solid => Ok(true),
        ShapeType::Compound | ShapeType::CompSolid => {
            let parts = model.children_of(root).map_err(other)?;
            for part in &parts {
                if !solids_only(model, part)? {
                    return Ok(false);
                }
            }
            Ok(!parts.is_empty())
        }
        _ => Ok(false),
    }
}

fn operand(model: &mut Model, target: DistanceTarget<'_>) -> KernelResult<(Shape, bool)> {
    match target {
        DistanceTarget::Shape(blob) => {
            let root = crate::chain::absorb_shape(model, blob).map_err(other)?;
            let closed = solids_only(model, &root)?;
            Ok((root, closed))
        }
        DistanceTarget::Mesh(mesh) => {
            let tri =
                mesh_intake::intake(mesh, Weld::Compact(HISTORY_POINT), Degenerate::Keep)?.tri;
            let tol = tess::tolerances();
            let options = MeshSolidOptions {
                recognize: false,
                keep_vertices: true,
                coplanar_distance: Some(tol.confusion()),
                coplanar_angle: 0.0,
                ..Default::default()
            };
            let built = solid_from_mesh(model, &tri, &options, tol).map_err(other)?;
            if built.report.triangles != tri.triangles.len() || built.report.vertices_welded != 0 {
                return Err(KernelError::InvalidInput(
                    "measuring this mesh would merge vertices or discard triangles".into(),
                ));
            }
            Ok((built.shape, built.closed))
        }
    }
}

fn snapshot<'a>(
    model: &Model,
    target: DistanceTarget<'a>,
    root: &Shape,
) -> KernelResult<Cow<'a, [u8]>> {
    match target {
        DistanceTarget::Shape(blob) => Ok(Cow::Borrowed(blob)),
        DistanceTarget::Mesh(_) => tess::write_blob(model, root).map(Cow::Owned),
    }
}

// A shape-gap call retains every candidate element pair. Bound the working
// set on scans by asking it about nearby clusters of trimmed faces.
struct Cluster {
    bounds: Aabb,
    contents: Contents,
}

enum Contents {
    Faces(Shape),
    Split(Box<[Cluster; 2]>),
}

impl Cluster {
    fn of(model: &mut Model, root: &Shape) -> KernelResult<Self> {
        let mut faces = explore_unique(model, root, ShapeType::Face)
            .map_err(other)?
            .into_iter()
            .map(|face| {
                let bounds = shape_bounds(model, &face, tess::tolerances()).map_err(other)?;
                let centre = bounds.centre().ok_or_else(|| other("an unbounded face"))?;
                Ok((face, bounds, crate::convert::array(centre)))
            })
            .collect::<KernelResult<Vec<_>>>()?;
        if faces.is_empty() {
            return Err(other("the body has no faces to measure"));
        }
        Self::split(model, &mut faces)
    }

    fn split(model: &mut Model, faces: &mut [(Shape, Aabb, [f64; 3])]) -> KernelResult<Self> {
        let bounds = faces.iter().fold(Aabb::EMPTY, |b, f| b.union(&f.1));
        let contents = if faces.len() <= 8 {
            let group: Vec<_> = faces.iter().map(|f| f.0.clone()).collect();
            Contents::Faces(model.add_compound(&group).map_err(other)?)
        } else {
            let size = bounds.size();
            let axis = if size.x >= size.y && size.x >= size.z {
                0
            } else if size.y >= size.z {
                1
            } else {
                2
            };
            let mid = faces.len() / 2;
            faces.select_nth_unstable_by(mid, |a, b| a.2[axis].total_cmp(&b.2[axis]));
            let (left, right) = faces.split_at_mut(mid);
            Contents::Split(Box::new([
                Self::split(model, left)?,
                Self::split(model, right)?,
            ]))
        };
        Ok(Self { bounds, contents })
    }
}

fn nearest(
    model: &mut Model,
    a: &Cluster,
    b: &Cluster,
    best: &mut Option<Gap>,
) -> KernelResult<()> {
    if best.is_some_and(|held| a.bounds.distance_to_box(&b.bounds) >= held.distance_mm) {
        return Ok(());
    }
    let mut pairs = match (&a.contents, &b.contents) {
        (Contents::Faces(left), Contents::Faces(right)) => {
            let identity = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            let gap = crate::measure::shape_gap(model, left, right.clone(), &identity)?;
            if best.is_none_or(|held| gap.distance_mm < held.distance_mm) {
                *best = Some(gap);
            }
            return Ok(());
        }
        (Contents::Split(left), Contents::Split(_))
            if a.bounds.extent_max() >= b.bounds.extent_max() =>
        {
            [(&left[0], b), (&left[1], b)]
        }
        (_, Contents::Split(right)) => [(a, &right[0]), (a, &right[1])],
        (Contents::Split(left), _) => [(&left[0], b), (&left[1], b)],
    };
    if pairs[0].0.bounds.distance_to_box(&pairs[0].1.bounds)
        > pairs[1].0.bounds.distance_to_box(&pairs[1].1.bounds)
    {
        pairs.swap(0, 1);
    }
    for (left, right) in pairs {
        nearest(model, left, right, best)?;
    }
    Ok(())
}
