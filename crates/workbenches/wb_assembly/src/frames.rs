//! Bodies shown where an exploded view or a motion study puts them, and
//! the frames of a drive swept on a copy of the document.

use crate::{
    AssemblyWorkbench, JointFeature, JointKind, Task, exploded, place_bodies, restore_placements,
    solve,
};
use core_document::{BodyId, BodyPlacement, FeatureId, WorkbenchFeature, WorkbenchRuntimeContext};

impl AssemblyWorkbench {
    pub(crate) fn preview_placements(
        &self,
        document: &core_document::Document,
    ) -> Vec<(BodyId, BodyPlacement)> {
        let Some(Task::Explode { spread, steps }) = &self.tab.task else {
            return Vec::new();
        };
        if let Some(view) = steps.arrangement(document) {
            return view.positions(
                document,
                document.bodies().iter().map(|b| (b.id, b.placement)),
                steps.at,
            );
        }
        spread_offsets(document, *spread)
            .map(|(id, base, out)| (id, BodyPlacement::new(base.quat(), base.offset() + out)))
            .collect()
    }

    /// A motion study open: the bodies back where they were.
    pub(crate) fn put_back_motion(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        if let Some(Task::Motion(studying)) = &self.tab.task {
            restore_placements(ctx, &studying.placements);
            self.tab.task = None;
        }
    }

    /// The motion study's bodies where frame `frame` has them.
    pub(crate) fn show_frame(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        let Some(Task::Motion(studying)) = &self.tab.task else {
            return;
        };
        let Some(frames) = &studying.frames else {
            return;
        };
        if let Some((_, placements)) = frames.get(studying.frame) {
            restore_placements(ctx, placements);
        }
    }
}

/// The visible bodies and their offsets from the assembly centre. Use
/// the same vectors in the live preview and a named arrangement.
fn spread_offsets(
    document: &core_document::Document,
    spread: f32,
) -> impl Iterator<Item = (BodyId, BodyPlacement, glam::Vec3)> {
    let centres: Vec<_> = document
        .bodies()
        .iter()
        .filter(|b| document.imported_body_effective_visible(b.id))
        .filter_map(|b| {
            let centre = exploded::centre(document, b.id, &b.placement)?;
            Some((b.id, b.placement, glam::Vec3::from_array(centre)))
        })
        .collect();
    let middle =
        centres.iter().map(|(_, _, c)| *c).sum::<glam::Vec3>() / centres.len().max(1) as f32;
    centres
        .into_iter()
        .map(move |(id, placement, c)| (id, placement, (c - middle) * spread))
}

pub(crate) fn spread_steps(
    document: &core_document::Document,
    spread: f32,
) -> Vec<crate::ExplodeStep> {
    spread_offsets(document, spread)
        .filter(|(_, _, offset)| *offset != glam::Vec3::ZERO)
        .map(|(body, _, offset)| crate::ExplodeStep {
            bodies: vec![body],
            shift: offset.to_array(),
            turn: None,
            radial: None,
        })
        .collect()
}

/// A hinge's or a slider's drive swept from `low` to `high` and back in
/// `count` frames, on a copy of the document: each frame, every body the
/// joints moved and where. Nothing changes in `document`.
pub fn sweep_frames(
    document: &core_document::Document,
    joint: FeatureId,
    low: f32,
    high: f32,
    count: usize,
) -> Vec<Vec<(BodyId, BodyPlacement)>> {
    let values: Vec<f32> = (0..count)
        .map(|i| {
            let t = i as f64 / count as f64;
            (f64::from(low)
                + f64::from(high - low) * (0.5 - 0.5 * (std::f64::consts::TAU * t).cos()))
                as f32
        })
        .collect();
    let frames = sweep_values(document, joint, &values);
    let start: Vec<(BodyId, BodyPlacement)> = document
        .bodies()
        .iter()
        .map(|b| (b.id, b.placement))
        .collect();
    let moved = frames.iter().any(|f| *f != start);
    if moved { frames } else { Vec::new() }
}

/// A hinge's or a slider's drive held at each of `values` in turn, on a
/// copy of the document: every body's placement at each. Empty for a
/// joint that is not a hinge or a slider.
pub fn sweep_values(
    document: &core_document::Document,
    joint: FeatureId,
    values: &[f32],
) -> Vec<Vec<(BodyId, BodyPlacement)>> {
    let Some(mut feature) = document
        .get_feature_data(joint)
        .and_then(|d| JointFeature::from_json(d).ok())
    else {
        return Vec::new();
    };
    let mut copy = document.clone();
    let mut frames = Vec::with_capacity(values.len());
    for value in values {
        match &mut feature.kind {
            JointKind::Hinge { drive, .. } | JointKind::Slider { drive, .. } => {
                drive.to = Some(*value);
            }
            _ => return Vec::new(),
        }
        if copy.update_feature_data(joint, feature.to_json()).is_err() {
            return Vec::new();
        }
        if let Ok(moves) = solve(&copy) {
            place_bodies(&mut copy, &moves);
        }
        frames.push(copy.bodies().iter().map(|b| (b.id, b.placement)).collect());
    }
    frames
}
