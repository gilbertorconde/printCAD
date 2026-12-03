//! A sketch carried onto faces of the solid along its plane's normal, or
//! wrapped onto the curved surface they lie on (`ops::wrap`).
//!
//! Each picked face is split along the curves where they land on it; the
//! pieces the sketch's regions cover are what an emboss raises and a
//! deboss sinks: each piece thickened into a slab of its own, out of the
//! solid or into it, then fused on or cut away. Projected, each wire of
//! the sketch is one curve of the kernel's split, which leaves out the
//! wires that miss a face and says which closed wires each piece lies
//! inside; a piece is in a region where it lies inside the region's outer
//! wire and none of its holes. Wrapped, a piece is told to be in a region
//! by a point inside it carried back off the sheet it was wrapped by.

use kernel_api::{FaceProbe, Profile, ProjectMode};
use ogeom::algo::copied;
use ogeom::heal::{Projection, SplitOptions, split_face_with};
use ogeom::offset::make_thick_sheet;
use ogeom::topo::{Model, Shape};

use super::tol;
use super::wrap::Development;
use crate::profile::{self, BuiltWire};

pub fn apply(
    model: &mut Model,
    base: &Shape,
    sketch: &Profile,
    faces: &[FaceProbe],
    mode: ProjectMode,
    height: f64,
    wrap: bool,
) -> Result<Shape, String> {
    if faces.is_empty() {
        return Err("pick the faces to project the sketch onto".into());
    }
    if mode != ProjectMode::Split && !(height.is_finite() && height > 0.0) {
        return Err("the height must be above zero".into());
    }
    let built = profile::build_profile(model, sketch)?;
    let along = profile::plane_normal(&sketch.plane)
        .map_err(|e| format!("the sketch's plane has no normal: {e}"))?;
    let wires: Vec<&BuiltWire> = built
        .groups
        .iter()
        .flat_map(|g| std::iter::once(&g.outer).chain(&g.holes))
        .collect();
    let (development, wrapped) = if wrap {
        let picked = faces
            .iter()
            .map(|pick| super::surface::picked_face(model, base, pick))
            .collect::<Result<Vec<_>, _>>()?;
        let development = Development::of(
            model,
            &picked,
            &wires,
            along,
            crate::convert::vector(sketch.plane.x_axis),
        )?;
        let wrapped = development.edges(model, &wires)?;
        (Some(development), wrapped)
    } else {
        (None, Vec::new())
    };
    let projected: Vec<Shape> = wires.iter().map(|w| w.wire.clone()).collect();

    // The picked faces split one after another; `pieces` holds what became
    // of them so far, carried through every later split, each with whether
    // a region of the sketch covers it where the split tells (projected);
    // a wrapped piece is told after the splits, by `Development::covers`.
    let covers = |inside_of: &[usize]| {
        let mut at = 0;
        built.groups.iter().any(|g| {
            let outer = at;
            let holes = outer + 1..outer + 1 + g.holes.len();
            at = holes.end;
            inside_of.contains(&outer) && !inside_of.iter().any(|i| holes.contains(i))
        })
    };
    let options = SplitOptions { skip_misses: true };
    let mut shape = base.clone();
    let mut pieces: Vec<(Shape, Option<bool>)> = Vec::new();
    let mut cut_any = false;
    for pick in faces {
        let face = super::surface::picked_face(model, &shape, pick)?;
        if pieces.iter().any(|(p, _)| p.node() == face.node()) {
            continue;
        }
        // A wrapped edge that misses the face costs the kernel's split
        // more than sampling it here does, so only those landing go in.
        let (cuts, projection): (Vec<Shape>, Projection) = match &development {
            Some(development) => {
                if !development.holds(model, &face) {
                    return Err("wrapping needs every picked face on the same surface".into());
                }
                let cuts = wrapped
                    .iter()
                    .filter(|(_, points)| Development::lands(model, &face, points))
                    .map(|(edge, _)| edge.clone())
                    .collect();
                (cuts, Projection::OnFace)
            }
            None => (projected.clone(), Projection::Along(along)),
        };
        let told = |inside_of: &[usize]| development.is_none().then(|| covers(inside_of));
        if cuts.is_empty() {
            pieces.push((face, None));
            continue;
        }
        let split = split_face_with(model, &shape, &face, &cuts, projection, options, tol())
            .map_err(|e| format!("splitting a face along the sketch failed: {e}"))?;
        if split.missed.len() == cuts.len() {
            // Nothing lands on it: it is wholly in a region or wholly out.
            let covered = development
                .is_none()
                .then(|| split.pieces.iter().any(|p| covers(&p.inside_of)));
            pieces.push((face, covered));
            continue;
        }
        crate::naming::record(&split.built.history);
        let mut carried: Vec<(Shape, Option<bool>)> = pieces
            .iter()
            .flat_map(|(p, covered)| {
                split
                    .built
                    .history
                    .trace(p)
                    .iter()
                    .map(|q| (q.clone(), *covered))
                    .collect::<Vec<_>>()
            })
            .collect();
        carried.extend(
            split
                .pieces
                .iter()
                .map(|p| (p.piece.clone(), told(&p.inside_of))),
        );
        pieces = carried;
        shape = split.built.shape;
        cut_any = true;
    }
    if !cut_any {
        return Err(if wrap {
            "the wrapped sketch's curves do not land on the picked faces".into()
        } else {
            "the sketch's curves do not land on the picked faces along its plane's normal".into()
        });
    }
    if mode == ProjectMode::Split {
        return Ok(shape);
    }

    let mut covered = Vec::new();
    for (piece, told) in pieces {
        let in_region = match (told, &development) {
            (Some(covered), _) => covered,
            (None, Some(development)) => development.covers(model, &piece, &built.faces)?,
            (None, None) => false,
        };
        if in_region {
            covered.push(piece);
        }
    }
    if covered.is_empty() {
        return Err("no region of the sketch lands on the picked faces".into());
    }

    let raise = mode == ProjectMode::Emboss;
    let kind = if raise {
        kernel_api::BoolKind::Fuse
    } else {
        kernel_api::BoolKind::Cut
    };
    for piece in covered {
        let slab = slab(model, &piece, height, raise)?;
        shape = super::combine_solids(model, &shape, &slab, kind)?;
    }
    Ok(shape)
}

/// `piece` thickened by `height` out of the solid (`raise`) or into it:
/// a face of the solid faces out of it, and the kernel thickens a face
/// the way it faces.
fn slab(model: &mut Model, piece: &Shape, height: f64, raise: bool) -> Result<Shape, String> {
    let sheet = copied(model, piece)
        .map_err(|e| format!("copying a region failed: {e}"))?
        .shape;
    let thickness = if raise { height } else { -height };
    let built = make_thick_sheet(model, &sheet, thickness, false, tol())
        .map_err(|e| format!("thickening a region failed: {e}"))?;
    crate::naming::record(&built.history);
    Ok(built.shape)
}
