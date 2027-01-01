//! Explain the solver's conflict set and try one relaxation on a private sketch.
use super::*;
use crate::sketch::{ConstraintKind, DimensionUnit};
use crate::{SketchFeature, commands, operations, solver};
use core_document::SketchPalette;
use std::sync::mpsc;

struct Requirement {
    id: Uuid,
    name: String,
    detail: String,
    elements: Vec<Uuid>,
    bound: bool,
}

#[derive(Clone, Copy)]
enum Change {
    Deactivate,
    Remove,
}
impl Change {
    fn label(self) -> &'static str {
        match self {
            Self::Deactivate => "Deactivate",
            Self::Remove => "Remove",
        }
    }
}

struct Proposal {
    change: Change,
    sketch: Sketch,
    summary: String,
    moved: Vec<Uuid>,
}
type Answer = Result<Proposal, String>;

pub(crate) struct Inspector {
    id: FeatureId,
    seq: u64,
    content: crate::frame_memo::ContentKey,
    rows: Vec<Requirement>,
    index: usize,
    pending: Option<mpsc::Receiver<Answer>>,
    answer: Option<Box<Answer>>,
}

fn quantity(kind: &ConstraintKind, v: f64) -> String {
    match sketch::dimension_unit(kind) {
        DimensionUnit::Angle => format!("{v:.2}°"),
        DimensionUnit::Length => format!("{v:.3} mm"),
        DimensionUnit::Ratio => format!("{v:.4}"),
    }
}

fn explain(s: &Sketch, c: &Constraint, names: &crate::style::ElementNames) -> String {
    let kind = &c.kind;
    let mut text = crate::constraint_operands(names, c);
    if let Some(value) = sketch::dimension_value(kind) {
        text.push_str(&format!(" · requires {}", quantity(kind, value)));
        if let Some(actual) = sketch::measured_value(s, kind) {
            text.push_str(&format!(" · measures {}", quantity(kind, actual)));
        }
        let ends = match *kind {
            ConstraintKind::Length { line, .. } => {
                s.get_geometry(line).and_then(Sketch::curve_ends)
            }
            ConstraintKind::Distance { point1, point2, .. } => Some([point1, point2]),
            _ => None,
        };
        let fixed = |id| {
            s.constraints.iter().find_map(|c| match c.kind {
                ConstraintKind::FixedPoint { point, position } if c.active && point == id => {
                    Some(position.to_glam())
                }
                _ => None,
            })
        };
        if let Some([a, b]) = ends
            && let (Some(a), Some(b)) = (fixed(a), fixed(b))
        {
            text.push_str(&format!(" · fixed ends {:.3} mm apart", a.distance(b)));
        }
    } else if let ConstraintKind::FixedPoint { point, position } = *kind {
        text.push_str(&format!(
            " · fixed at ({:.3}, {:.3}) mm",
            position.x, position.y
        ));
        if let Some(p) = s.point_position(point) {
            text.push_str(&format!(" · now ({:.3}, {:.3}) mm", p.x, p.y));
        }
    } else {
        for id in sketch::constraint_refs(kind) {
            if let Some(g) = s.get_geometry(id) {
                text.push_str(" · ");
                text.push_str(&lists::element_value(s, g));
            }
        }
    }
    text
}

fn trial(source: &Sketch, id: Uuid, change: Change) -> Answer {
    let mut sketch = source.clone();
    match change {
        Change::Deactivate => commands::set_constraints(
            &mut sketch,
            &[id],
            commands::ConstraintFlags {
                active: Some(false),
                ..Default::default()
            },
        ),
        Change::Remove => {
            commands::delete_items(&mut sketch, &[id]);
        }
    }
    let result = operations::solve(&mut sketch).map_err(|e| format!("Cannot solve: {e}"))?;
    if matches!(result, operations::SolveOutcome::NotConverged { .. })
        || sketch.unsolved
        || !solver::holds(&sketch)
    {
        return Err("The remaining constraints do not solve. Try another constraint.".into());
    }
    let moved: Vec<_> = sketch
        .geometry
        .iter()
        .filter(|g| {
            source.get_geometry(g.id()) != Some(*g)
                || Sketch::curve_point_ids(g)
                    .iter()
                    .any(|p| source.point_position(*p) != sketch.point_position(*p))
        })
        .map(|g| g.id())
        .collect();
    let mut summary: String = if moved.is_empty() {
        "Solved · geometry unchanged".into()
    } else {
        format!("Solved · {} changed elements shown dashed", moved.len())
    };
    let c = source
        .constraints
        .iter()
        .find(|c| c.id == id)
        .ok_or("Constraint not found")?;
    if let Some(v) = sketch::measured_value(&sketch, &c.kind) {
        summary.push_str(&format!(" · would measure {}", quantity(&c.kind, v)));
    } else if let ConstraintKind::FixedPoint { point, .. } = c.kind
        && let Some(p) = sketch.point_position(point)
    {
        summary.push_str(&format!(" · point at ({:.3}, {:.3}) mm", p.x, p.y));
    }
    Ok(Proposal {
        change,
        sketch,
        summary,
        moved,
    })
}

impl Inspector {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn receive(&mut self) {
        let Some(rx) = &self.pending else {
            return;
        };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The preview stopped before finishing.".into())
            }
            Ok(answer) => answer,
        };
        self.answer = Some(Box::new(result));
        self.pending = None;
    }
    pub(super) fn widgets(&self) -> Vec<Widget> {
        let current = &self.rows[self.index];
        let mut out = vec![Widget::Heading {
            text: "Conflicting requirements".into(),
        }];
        out.push(
            Select {
                id: "conflict.target".into(),
                label: "Change".into(),
                selected: self.index,
                enabled: !self.busy(),
                options: self.rows.iter().map(|r| r.name.clone()).collect(),
                ..Default::default()
            }
            .into(),
        );
        out.push(panel::note(
            NoteKind::Error,
            Some(&current.name),
            &current.detail,
        ));
        if current.bound {
            out.push(panel::note(
                NoteKind::Warning,
                None,
                "Remove the formula binding before removing this constraint.",
            ));
        }
        out.push(panel::flow(vec![
            panel::button(
                "conflict.deactivate",
                "Preview deactivation",
                ButtonStyle::Small,
                !self.busy(),
            ),
            panel::button(
                "conflict.remove",
                "Preview removal",
                ButtonStyle::Small,
                !self.busy() && !current.bound,
            ),
        ]));
        let mut actions = Vec::new();
        if self.busy() {
            out.push(panel::caption("Solving preview…", Tone::Muted, true));
        }
        if let Some(answer) = self.answer.as_deref() {
            match answer {
                Ok(p) => {
                    out.push(panel::note(
                        NoteKind::Info,
                        Some(&format!("{} {}", p.change.label(), current.name)),
                        &p.summary,
                    ));
                    actions.push(panel::button(
                        "conflict.apply",
                        "Apply",
                        ButtonStyle::Primary,
                        true,
                    ));
                }
                Err(e) => out.push(panel::note(NoteKind::Warning, None, e)),
            }
        }
        actions.push(panel::button(
            "conflict.close",
            "Close",
            ButtonStyle::Small,
            true,
        ));
        out.push(panel::flow(actions));
        out.push(panel::caption("Competes with", Tone::Muted, false));
        for r in &self.rows {
            if r.id != current.id {
                out.push(panel::note(NoteKind::Info, Some(&r.name), &r.detail));
            }
        }
        out
    }
    pub(crate) fn draw(
        &self,
        out: &mut overlay::Overlays,
        proj: &overlay::SketchProjector,
        pal: &SketchPalette,
        s: &Sketch,
    ) {
        let centers = Default::default();
        let mut draw = |source: &Sketch, ids: &[Uuid], style| {
            for id in ids {
                if let Some(g) = source.get_geometry(*id) {
                    overlay::push_element(out, proj, pal, source, g, style, &centers, false);
                }
            }
        };
        for row in &self.rows {
            draw(
                s,
                &row.elements,
                overlay::ElementStyle {
                    color: pal.conflict,
                    thickness: 2.5,
                    dash: None,
                },
            );
        }
        draw(
            s,
            &self.rows[self.index].elements,
            overlay::ElementStyle {
                color: pal.constraint,
                thickness: 3.,
                dash: None,
            },
        );
        if let Some(Ok(p)) = self.answer.as_deref() {
            draw(
                &p.sketch,
                &p.moved,
                overlay::ElementStyle {
                    color: pal.preview,
                    thickness: 2.5,
                    dash: Some((6., 3.)),
                },
            );
        }
    }
}

impl SketchWorkbench {
    fn conflict_ready(&self, feature: &SketchFeature) -> bool {
        feature.generator.is_none()
            && self.tab.tool_state.is_idle()
            && self.tab.dragging.is_none()
            && self.tab.label_drag.is_none()
            && self.tab.dim_edit.is_none()
            && self.tab.corner_task.is_none()
    }
    pub(super) fn explain_conflict(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        let (Some(id), Some(feature)) = (self.tab.active_sketch_id, self.frame_sketch(ctx)) else {
            return;
        };
        if !self.conflict_ready(&feature) {
            ctx.log_warn("Finish the sketch operation before inspecting conflicts");
            return;
        }
        let verdict = self.diagnosed_verdict(&feature);
        if verdict.kind != crate::verdict::SolverKind::Conflicting {
            return;
        }
        let s = &feature.sketch;
        let names = crate::style::ElementNames::new(s);
        let bound = self.bound_dimensions(ctx);
        let mut rows = Vec::new();
        for (i, c) in s.constraints.iter().enumerate() {
            if !c.is_solved() || !verdict.offenders.contains(&c.id) {
                continue;
            }
            let mut name = format!("{} · {}", i + 1, crate::constraint_row_label(c));
            if c.name.is_some() {
                name.push_str(&format!(" ({})", sketch::constraint_label(&c.kind)));
            }
            rows.push(Requirement {
                id: c.id,
                name,
                detail: explain(s, c, &names),
                elements: sketch::constraint_refs(&c.kind),
                bound: bound.contains(&c.id),
            });
        }
        if rows.is_empty() {
            return;
        }
        self.tab.panel.conflicts = Some(Inspector {
            id,
            seq: ctx.document.mutation_seq(),
            content: self.frame.content(&feature),
            rows,
            index: 0,
            pending: None,
            answer: None,
        });
    }
    pub(crate) fn current_conflicts(&self, ctx: &WorkbenchRuntimeContext) -> Option<&Inspector> {
        let v = self.tab.panel.conflicts.as_ref()?;
        if self.tab.active_sketch_id != Some(v.id) || ctx.document.mutation_seq() != v.seq {
            return None;
        }
        let feature = self.frame_sketch(ctx)?;
        (self.conflict_ready(&feature) && self.frame.content(&feature) == v.content).then_some(v)
    }
    pub(crate) fn collect_conflict(&mut self, ctx: &WorkbenchRuntimeContext) {
        if self.tab.panel.conflicts.is_none() {
            return;
        }
        if self.current_conflicts(ctx).is_none() {
            self.tab.panel.conflicts = None;
        } else if let Some(v) = &mut self.tab.panel.conflicts {
            v.receive();
        }
    }
    pub(super) fn choose_conflict(&mut self, ctx: &WorkbenchRuntimeContext, index: usize) {
        if self.current_conflicts(ctx).is_some()
            && let Some(v) = &mut self.tab.panel.conflicts
            && !v.busy()
            && index < v.rows.len()
        {
            v.answer = None;
            v.index = index;
        }
    }
    pub(super) fn try_constraint(&mut self, ctx: &WorkbenchRuntimeContext, remove: bool) {
        let Some(v) = self.current_conflicts(ctx) else {
            return;
        };
        let target = &v.rows[v.index];
        if v.busy() || (remove && target.bound) {
            return;
        }
        let id = target.id;
        let Some(feature) = self.frame_sketch(ctx) else {
            return;
        };
        let Some(v) = &mut self.tab.panel.conflicts else {
            return;
        };
        let change = if remove {
            Change::Remove
        } else {
            Change::Deactivate
        };
        v.answer = None;
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("printcad-conflict".into())
            .spawn(move || {
                let _ = tx.send(trial(&feature.sketch, id, change));
            }) {
            Ok(_) => v.pending = Some(rx),
            Err(e) => v.answer = Some(Box::new(Err(e.to_string()))),
        }
    }
    pub(super) fn accept_constraint(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        if self
            .current_conflicts(ctx)
            .is_none_or(|v| !matches!(v.answer.as_deref(), Some(Ok(_))))
        {
            return;
        }
        let Some(mut feature) = self.get_active_sketch(ctx) else {
            return;
        };
        let Some(v) = self.tab.panel.conflicts.take() else {
            return;
        };
        let Some(answer) = v.answer else {
            return;
        };
        let Ok(proposal) = *answer else {
            return;
        };
        feature.sketch = proposal.sketch;
        if !self.store_sketch(ctx, feature) {
            return;
        }
        let target = &v.rows[v.index];
        self.tab.last_diagnosis = None;
        self.tab.last_solve = None;
        self.tab.unsolved_edits = false;
        self.tab.selected_constraints.remove(&target.id);
        let mut args =
            serde_json::json!({"sketch":v.id.0.to_string(),"items":[target.id.to_string()]});
        let command = match proposal.change {
            Change::Remove => "sketch.delete",
            Change::Deactivate => {
                args["active"] = false.into();
                "sketch.set_constraint"
            }
        };
        ctx.record(command, commands::object(args), serde_json::Value::Null);
        let label = format!("{} {}", proposal.change.label(), target.name);
        ctx.log_info(&label);
        ctx.request(core_document::HostRequest::JournalLabel(label));
    }
}
