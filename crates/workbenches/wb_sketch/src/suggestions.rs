//! Explicit trials for the fixed selection actions. Keep the original geometry
//! pickable and draw the solve as a ghost until the user accepts it.
use crate::{
    SketchWorkbench, commands, constrain, operations::SolveOutcome, overlay, sketch::Sketch, solver,
};
use core_document::{FeatureId, SketchPalette, ToolDescriptor, WorkbenchRuntimeContext};
use std::sync::mpsc;
use uuid::Uuid;

pub(crate) struct Trial {
    id: FeatureId,
    seq: u64,
    picks: Vec<Uuid>,
    tool: String,
    label: String,
    remove_redundant: bool,
    answer: Answer,
}

enum Answer {
    Pending(mpsc::Receiver<Answer>),
    Refused(&'static str),
    Solved {
        sketch: Box<Sketch>,
        changed: Vec<usize>,
        note: String,
    },
}

fn solve(original: &Sketch, which: &str, picks: &[Uuid], remove: bool) -> Answer {
    if commands::held_relation(original, which, picks).is_some()
        || commands::held_dimension(original, which, picks).is_some()
    {
        return Answer::Refused("Redundant: this constraint is already present.");
    }
    let mut sketch = Box::new(original.clone());
    let Ok(made) = commands::constrain(&mut sketch, which, picks, None) else {
        return Answer::Refused("These picks do not support this constraint.");
    };
    let removed = if remove {
        commands::remove_superseded(&mut sketch, &made)
    } else {
        0
    };
    let diagnosis = solver::diagnose(&sketch);
    if !diagnosis.conflicting.is_empty() {
        return Answer::Refused("Conflicting constraints in the proposed sketch.");
    }
    let involves_new = diagnosis
        .redundant
        .iter()
        .any(|id| made.iter().any(|s| s.parse::<Uuid>() == Ok(*id)));
    if involves_new {
        return Answer::Refused("Redundant: the selection is already constrained this way.");
    }
    if !matches!(
        solver::solve_checked(&mut sketch),
        Ok(SolveOutcome::Converged { .. } | SolveOutcome::NothingToSolve)
    ) || !solver::holds(&sketch)
    {
        return Answer::Refused("No verified solution. Try another relationship.");
    }
    let mut note = if diagnosis.analyzed {
        format!("Solved preview · {} DoF", diagnosis.dof)
    } else {
        "Solved preview · Redundancy not checked".into()
    };
    if !diagnosis.redundant.is_empty() {
        note.push_str(" · Redundant constraints in the result");
    }
    if removed > 0 {
        note.push_str(&format!(" · Replaces {removed} redundant constraint(s)"));
    }
    let changed = sketch
        .geometry
        .iter()
        .enumerate()
        .filter_map(|(i, g)| {
            let moved = original.get_geometry(g.id()) != Some(g)
                || Sketch::curve_point_ids(g)
                    .iter()
                    .any(|id| original.point_position(*id) != sketch.point_position(*id));
            (moved || picks.contains(&g.id())).then_some(i)
        })
        .collect();
    Answer::Solved {
        sketch,
        changed,
        note,
    }
}

impl Trial {
    pub fn pending(&self) -> bool {
        matches!(self.answer, Answer::Pending(_))
    }
    pub fn draw(
        &self,
        out: &mut overlay::Overlays,
        proj: &overlay::SketchProjector,
        pal: &SketchPalette,
    ) {
        let Answer::Solved {
            sketch, changed, ..
        } = &self.answer
        else {
            return;
        };
        let style = overlay::ElementStyle {
            color: pal.preview,
            thickness: 2.,
            dash: Some((6., 4.)),
        };
        let centers = Default::default();
        for &i in changed {
            overlay::push_element(
                out,
                proj,
                pal,
                sketch,
                &sketch.geometry[i],
                style,
                &centers,
                false,
            );
        }
    }
    #[cfg(feature = "egui")]
    pub fn widgets(&self, widgets: &mut Vec<bench_api::Widget>) {
        use bench_api::{ButtonStyle, NoteKind, panel};
        let (kind, text, apply) = match &self.answer {
            Answer::Pending(_) => (NoteKind::Info, "Checking the proposed constraint…", false),
            Answer::Refused(reason) => (NoteKind::Warning, *reason, false),
            Answer::Solved { note, .. } => (NoteKind::Info, note.as_str(), true),
        };
        widgets.push(panel::note(kind, Some(&self.label), text));
        widgets.push(panel::flow([
            panel::button("suggestion.apply", "Apply", ButtonStyle::Small, apply),
            panel::button("suggestion.cancel", "Dismiss", ButtonStyle::Small, true),
        ]));
    }
}

impl SketchWorkbench {
    fn suggesting(&self) -> bool {
        !self.tab.selected.is_empty()
            && self.tab.selected_constraints.is_empty()
            && self.tab.tool_state.is_idle()
            && self.tab.dragging.is_none()
            && self.tab.box_select.is_none()
            && self.tab.armed.is_none()
            && self.tab.corner_task.is_none()
            && self.tab.dim_edit.is_none()
            && self.tab.pending_creation.is_none()
            && self.tab.label_drag.is_none()
            && self
                .tab
                .last_tool
                .as_deref()
                .is_none_or(|id| id == "sketch.select")
    }
    pub(crate) fn suggestion_rank(&self, tool: &str, ctx: &WorkbenchRuntimeContext) -> u8 {
        let Some(which) = tool.strip_prefix("sketch.constrain.") else {
            return 0;
        };
        if !self.suggesting() || matches!(which, "dimension" | "group" | "block") {
            return 0;
        }
        let shape = &self.tab.selection_shape;
        if shape.picked != self.tab.selected.in_order()
            || (which == "coincident" && shape.points.len() == 1)
        {
            return 0;
        }
        let Some(feature) = self.frame_sketch(ctx) else {
            return 0;
        };
        if feature.generator.is_some()
            || constrain::kinds_for(which, shape, &feature.sketch).is_none()
        {
            return 0;
        }
        match which {
            "point_on_object" | "parallel" | "coincident" | "tangent" | "lock" => 100,
            "horizontal" | "vertical" | "perpendicular" | "equal" | "radius" | "diameter" => 90,
            "distance" | "angle" | "collinear" | "symmetric" => 80,
            _ => 60,
        }
    }
    pub(crate) fn preview_constraint(
        &mut self,
        tool: &ToolDescriptor,
        ctx: &WorkbenchRuntimeContext,
    ) {
        if self.suggestion_rank(&tool.id, ctx) == 0 {
            return;
        }
        let (Some(id), Some(feature)) = (self.tab.active_sketch_id, self.frame_sketch(ctx)) else {
            return;
        };
        let picks = self.tab.selected.in_order().to_vec();
        let items = picks.clone();
        let which = tool.id.trim_start_matches("sketch.constrain.").to_owned();
        let remove = self.options.auto_remove_redundant;
        let (tx, rx) = mpsc::channel();
        let answer = match std::thread::Builder::new()
            .name("printcad-constraint-trial".into())
            .spawn(move || {
                let _ = tx.send(solve(&feature.sketch, &which, &items, remove));
            }) {
            Ok(_) => Answer::Pending(rx),
            Err(_) => Answer::Refused("The preview worker could not start."),
        };
        self.tab.suggestion = Some(Trial {
            id,
            seq: ctx.document.mutation_seq(),
            picks,
            tool: tool.id.clone(),
            label: tool.label.clone(),
            remove_redundant: remove,
            answer,
        });
    }
    pub(crate) fn current_suggestion(&self, ctx: &WorkbenchRuntimeContext) -> Option<&Trial> {
        self.tab.suggestion.as_ref().filter(|t| {
            Some(t.id) == self.tab.active_sketch_id
                && t.seq == ctx.document.mutation_seq()
                && t.picks == self.tab.selected.in_order()
                && t.remove_redundant == self.options.auto_remove_redundant
                && self.suggesting()
        })
    }
    pub(crate) fn drop_stale_suggestion(&mut self, ctx: &WorkbenchRuntimeContext) {
        if self.tab.suggestion.is_some() && self.current_suggestion(ctx).is_none() {
            self.tab.suggestion = None;
        }
    }
    pub(crate) fn collect_suggestion(&mut self, ctx: &WorkbenchRuntimeContext) {
        let Some(Trial {
            answer: Answer::Pending(rx),
            ..
        }) = self.current_suggestion(ctx)
        else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(a) => a,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Answer::Refused("The preview worker stopped."),
        };
        if let Some(t) = &mut self.tab.suggestion {
            t.answer = result;
        }
    }
    #[cfg(feature = "egui")]
    pub(crate) fn apply_suggestion(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        self.drop_stale_suggestion(ctx);
        let Some(trial) = self.tab.suggestion.take() else {
            return;
        };
        if matches!(trial.answer, Answer::Solved { .. }) {
            let which = trial.tool.trim_start_matches("sketch.constrain.");
            self.apply_constraint_tool(ctx, &trial.tool, which);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SketchFeature,
        sketch::{Circle, ConstraintKind, GeometryElement as G, Line, Point, SketchPlane, Vec2D},
    };
    use core_document::{Document, Workbench};
    fn line() -> (Sketch, Uuid, Uuid, Uuid) {
        let mut sketch = Sketch::new("test");
        let [a, b] = [(0., 0.), (10., 2.)]
            .map(|(x, y)| sketch.add_geometry(G::Point(Point::new(Vec2D::new(x, y)))));
        let l = sketch.add_geometry(G::Line(Line::new(a, b)));
        (sketch, a, b, l)
    }
    #[test]
    fn solve_a_copy_and_reject_duplicates_and_conflicts() {
        let (mut sketch, a, b, l) = line();
        let Answer::Solved { sketch: copy, .. } = solve(&sketch, "horizontal", &[l], false) else {
            panic!("free segment")
        };
        assert!(
            (copy.point_position(a).unwrap().y - copy.point_position(b).unwrap().y).abs() < 1e-5
        );
        assert_eq!(sketch.point_position(b).unwrap().y, 2.);
        let Answer::Refused(reason) = solve(&copy, "horizontal", &[l], false) else {
            panic!("already horizontal")
        };
        assert!(reason.contains("Redundant"));
        for point in [a, b] {
            sketch.add_constraint(ConstraintKind::FixedPoint {
                point,
                position: sketch.point_position(point).unwrap(),
            });
        }
        let Answer::Refused(reason) = solve(&sketch, "horizontal", &[l], false) else {
            panic!("inconsistent")
        };
        assert!(reason.contains("Conflicting"), "{reason}");
    }
    #[test]
    fn suggestions_match_the_picks_without_arming_partial_tools() {
        let (mut sketch, a, b, l) = line();
        let p = sketch.add_geometry(G::Point(Point::new(Vec2D::new(30., 20.))));
        let circle = sketch.add_geometry(G::Circle(Circle::new(p, 4.)));
        let mut doc = Document::new("test");
        let id = doc
            .add_feature(SketchFeature::new(sketch, SketchPlane::xy()), "s".into())
            .unwrap();
        let mut ctx =
            WorkbenchRuntimeContext::new(&mut doc, [0., 0., 20.], [0.; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        let mut wb = SketchWorkbench::default();
        wb.tab.active_sketch_id = Some(id);
        for (picks, yes, no) in [
            (vec![l], "horizontal", "parallel"),
            (vec![a], "lock", "tangent"),
            (vec![circle], "radius", "vertical"),
            (vec![l, circle], "tangent", "parallel"),
            (vec![a, circle], "point_on_object", "coincident"),
            (vec![a, b], "horizontal", "coincident"),
        ] {
            wb.tab.selected.clear();
            wb.tab.selected.extend(picks);
            wb.on_frame(0., &mut ctx);
            assert!(
                wb.suggestion_rank(&format!("sketch.constrain.{yes}"), &ctx) > 0,
                "{yes}"
            );
            assert_eq!(
                wb.suggestion_rank(&format!("sketch.constrain.{no}"), &ctx),
                0,
                "{no}"
            );
        }
    }
}
