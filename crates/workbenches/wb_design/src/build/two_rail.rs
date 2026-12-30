//! Complete sketch inputs for the native two-rail solid sweep.

use core_document::{Document, FeatureId};
use kernel_api::{BooleanOp, Profile, SolidOp};
use sketch_model::sketch::{GeometryElement, Sketch};
use sketch_model::{SketchFeature, profile};

use super::load_sketch;

/// Every defining curve counts, including one that closed-profile extraction
/// would leave out. Construction and non-defining external curves are guides.
fn curve_count(sketch: &Sketch) -> usize {
    sketch
        .geometry
        .iter()
        .filter(|element| {
            !matches!(element, GeometryElement::Point(_))
                && !sketch.is_construction(element.id())
                && !sketch
                    .external
                    .get(&element.id())
                    .is_some_and(|source| !source.defining)
        })
        .count()
}

fn closed_profile(sketch: &SketchFeature) -> Result<Profile, String> {
    let sketch_curves = &sketch.sketch;
    if !profile::loose_ends(sketch_curves).is_empty() {
        return Err("the profile must be completely closed, with no loose curves".into());
    }
    let chains = profile::extract_chains(sketch_curves).map_err(|e| e.to_string())?;
    let wires = profile::extract_wires(sketch_curves).map_err(|e| e.to_string())?;
    if chains.len() != 1
        || wires.len() != 1
        || chains[0].segments.len() != curve_count(sketch_curves)
        || wires[0].segments.len() != chains[0].segments.len()
    {
        return Err("the profile must contain exactly one complete closed wire".into());
    }
    Ok(Profile {
        plane: profile::plane_of(&sketch.plane),
        wires,
    })
}

fn rail(document: &Document, id: FeatureId) -> Result<Profile, String> {
    let sketch = load_sketch(document, id)?;
    if curve_count(&sketch.sketch) != 1 || profile::loose_ends(&sketch.sketch).len() != 2 {
        return Err("a rail must contain exactly one open segment".into());
    }
    // A single open curve's chain starts at its drawn start, not the end
    // nearest the profile, and carries its exact spline or conic data.
    let wires = profile::extract_chains(&sketch.sketch).map_err(|e| e.to_string())?;
    if wires.len() != 1 || wires[0].segments.len() != 1 {
        return Err("a rail must contain exactly one open segment".into());
    }
    Ok(Profile {
        plane: profile::plane_of(&sketch.plane),
        wires,
    })
}

pub(super) fn sweep(
    document: &Document,
    profile: FeatureId,
    first_rail: FeatureId,
    second_rail: FeatureId,
    op: BooleanOp,
) -> Result<SolidOp, String> {
    if profile == first_rail || profile == second_rail || first_rail == second_rail {
        return Err("a two-rail sweep needs three distinct sketch inputs".into());
    }
    let profile = closed_profile(&load_sketch(document, profile)?)
        .map_err(|e| format!("two-rail profile: {e}"))?;
    let first_rail = rail(document, first_rail).map_err(|e| format!("first rail: {e}"))?;
    let second_rail = rail(document, second_rail).map_err(|e| format!("second rail: {e}"))?;
    Ok(SolidOp::SweepTwoRails {
        profile,
        first_rail,
        second_rail,
        op,
    })
}
