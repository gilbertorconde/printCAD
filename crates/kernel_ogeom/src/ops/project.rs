//! A sketch carried onto faces of the solid along its plane's normal, or
//! wrapped onto the curved surface they lie on (`ops::wrap`).
//!
//! Each picked face is split along the curves where they land on it; the
//! pieces the sketch's regions cover are what an emboss raises and a
//! deboss sinks: each piece thickened into a slab of its own, out of the
//! solid or into it, then fused on or cut away. Each wire of the sketch is
//! one curve of the kernel's split, which leaves out the wires that miss a
//! face and says which closed wires each piece lies inside; a piece is in
//! a region where it lies inside the region's outer wire and none of its
//! holes.

use std::collections::HashMap;

use kernel_api::{FaceProbe, Profile, ProjectMode, TopoName};
use ogeom::algo::{History, copied};
use ogeom::heal::{Projection, SplitOptions, split_face_with};
use ogeom::offset::make_thick_sheet;
use ogeom::topo::{Model, SameKey, Shape};

use super::tol;
use super::wrap::Development;
use crate::naming::{self, NameMap, Slab};
use crate::profile::{self, BuiltWire};

/// What a projection made: the solid, and the names of the slabs it
/// raised or sank, when they are named from the kernel's record.
pub struct Projected {
    pub shape: Shape,
    pub slabs: Option<NameMap>,
}

/// `sketch` carried onto `faces` of `base` as `mode` says. With `named`,
/// the feature's tag, the slabs' faces are named from the kernel's record
/// of how they were built ([`naming::slab_names`]); without, the chain
/// names them by where they lie.
#[expect(clippy::too_many_arguments, reason = "the op's fields and its naming")]
pub fn apply(
    model: &mut Model,
    base: &Shape,
    sketch: &Profile,
    faces: &[FaceProbe],
    mode: ProjectMode,
    height: f64,
    wrap: bool,
    named: Option<TopoName>,
) -> Result<Projected, String> {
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
    // The sketch's wire each of `wires` was built from.
    let wire_of: Vec<usize> = built
        .groups
        .iter()
        .flat_map(|g| g.wire_indices.iter().copied())
        .collect();
    // Each edge the faces are split along, with the sketch's wire and
    // segment it was laid from.
    let mut segment_of: HashMap<SameKey, (usize, usize)> = HashMap::new();
    let (development, entries, projection) = if wrap {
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
        let laid = development.edges(model, &wires)?;
        for (w, edges) in laid.iter().enumerate() {
            for (edge, s) in edges {
                segment_of.insert(SameKey(edge.clone()), (wire_of[w], *s));
            }
        }
        let entries = laid
            .iter()
            .map(|edges| {
                let edges: Vec<Shape> = edges.iter().map(|(e, _)| e.clone()).collect();
                model.add_compound(&edges)
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("gathering a wrapped curve failed: {e}"))?;
        (Some(development), entries, Projection::OnFace)
    } else {
        for (w, wire) in wires.iter().enumerate() {
            for (s, edge) in wire.edges.iter().enumerate() {
                segment_of.insert(SameKey(edge.clone()), (wire_of[w], s));
            }
        }
        let entries = wires.iter().map(|w| w.wire.clone()).collect();
        (None, entries, Projection::Along(along))
    };

    // The picked faces split one after another; `pieces` holds what became
    // of them so far, carried through every later split, each with whether
    // a region of the sketch covers it: it lies inside a group's outer wire
    // and none of its holes.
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
    let mut pieces: Vec<(Shape, bool)> = Vec::new();
    let mut cut_any = false;
    let mut splits: Vec<History> = Vec::new();
    for pick in faces {
        let face = super::surface::picked_face(model, &shape, pick)?;
        if pieces.iter().any(|(p, _)| p.node() == face.node()) {
            continue;
        }
        if let Some(development) = &development
            && !development.holds(model, &face)
        {
            return Err("wrapping needs every picked face on the same surface".into());
        }
        let split = split_face_with(model, &shape, &face, &entries, projection, options, tol())
            .map_err(|e| format!("splitting a face along the sketch failed: {e}"))?;
        if split.missed.len() == entries.len() {
            // Nothing lands on it: it is wholly in a region or wholly out.
            let covered = split.pieces.iter().any(|p| covers(&p.inside_of));
            pieces.push((face, covered));
            continue;
        }
        naming::record(&split.built.history);
        if named.is_some() {
            splits.push(split.built.history.clone());
        }
        let mut carried: Vec<(Shape, bool)> = pieces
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
                .map(|p| (p.piece.clone(), covers(&p.inside_of))),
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
        return Ok(Projected { shape, slabs: None });
    }

    let covered: Vec<Shape> = pieces
        .into_iter()
        .filter_map(|(piece, covered)| covered.then_some(piece))
        .collect();
    if covered.is_empty() {
        return Err("no region of the sketch lands on the picked faces".into());
    }

    let raise = mode == ProjectMode::Emboss;
    let kind = if raise {
        kernel_api::BoolKind::Fuse
    } else {
        kernel_api::BoolKind::Cut
    };
    // Every slab goes on or comes off in one boolean: the general fuse
    // meets the solid once for all of them, where a boolean per slab
    // meets the whole solid again for each letter. The slabs go on or come
    // off as seated ones, which the kernel lays on or takes out in place
    // where each stands on a flat piece clear of the solid's other faces.
    let slabs = covered
        .iter()
        .map(|piece| slab(model, piece, height, raise, named.is_some()))
        .collect::<Result<Vec<_>, _>>()?;
    let solids: Vec<Shape> = slabs.iter().map(|s| s.solid.clone()).collect();
    let tool = match solids.as_slice() {
        [one] => one.clone(),
        _ => model
            .add_compound(&solids)
            .map_err(|e| format!("gathering the slabs failed: {e}"))?,
    };
    let names = named
        .map(|tag| naming::slab_names(model, &tool, tag, sketch, &segment_of, &splits, &slabs));
    Ok(Projected {
        shape: super::seated_once(model, &shape, &tool, kind)?,
        slabs: names,
    })
}

/// `piece` thickened by `height` out of the solid (`raise`) or into it:
/// a face of the solid faces out of it, and the kernel thickens a face
/// the way it faces. With `keep`, the slab holds the kernel's records of
/// the copy and the thickening, for [`naming::slab_names`]; without, the
/// thickening's record goes to the chain.
fn slab(
    model: &mut Model,
    piece: &Shape,
    height: f64,
    raise: bool,
    keep: bool,
) -> Result<Slab, String> {
    let copy = copied(model, piece).map_err(|e| format!("copying a region failed: {e}"))?;
    let thickness = if raise { height } else { -height };
    let built = make_thick_sheet(model, &copy.shape, thickness, false, tol())
        .map_err(|e| format!("thickening a region failed: {e}"))?;
    if !keep {
        naming::record(&built.history);
    }
    Ok(Slab {
        solid: built.shape,
        piece: piece.clone(),
        histories: if keep {
            vec![copy.history, built.history]
        } else {
            Vec::new()
        },
    })
}
