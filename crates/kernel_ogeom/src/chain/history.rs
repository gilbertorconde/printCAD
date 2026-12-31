//! The same model supplies the next build's restart and the tree's previews.

use crate::tess;
use kernel_api::{StepHistory, StepMeshes, TessellationSettings, TopoName};
use ogeom::topo::{Filter, Model, SameKey, Shape, ShapeType, explore};
use std::collections::HashSet;

#[derive(Clone)]
pub(super) struct Step {
    pub tag: TopoName,
    pub result: Shape,
}

pub(super) struct History {
    pub model: Model,
    pub steps: Vec<Step>,
}

impl std::fmt::Debug for History {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("History")
            .field("steps", &self.steps.len())
            .finish_non_exhaustive()
    }
}

impl StepHistory for History {
    fn sample(&self, feature: TopoName) -> Option<StepMeshes> {
        let index = self.steps.iter().position(|s| s.tag == feature)?;
        let after = &self.steps[index].result;
        let detail = TessellationSettings {
            generate_boundary_edges: false,
            ..Default::default()
        };
        let mesh = |shape: &Shape| tess::mesh_shape(&self.model, shape, &[], &detail).ok();
        let faces =
            |shape: &Shape| explore(&self.model, shape, Filter::OfType(ShapeType::Face)).ok();
        let mut earlier = HashSet::<SameKey>::new();
        let before = if index == 0 {
            None
        } else {
            let shape = &self.steps[index - 1].result;
            earlier.extend(faces(shape)?.into_iter().map(SameKey));
            Some(mesh(shape)?)
        };
        let result = mesh(after)?;
        let drawn = faces(after)?;
        // A skipped face shifts every later mesh ordinal.
        if drawn.len() != result.face_surfaces.len() {
            return None;
        }
        let changed = drawn
            .into_iter()
            .enumerate()
            .filter_map(|(i, f)| (!earlier.contains(&SameKey(f))).then_some(i as u32))
            .collect();
        Some(StepMeshes {
            before,
            result,
            changed,
        })
    }
}
