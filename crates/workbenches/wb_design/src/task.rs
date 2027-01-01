//! The Design task: one feature (or datum) open for editing in the
//! task panel. Edits apply live; Cancel restores the payload captured when
//! the task opened, or deletes a feature the tool itself just created.

mod dimensions;

use bench_api::{ButtonStyle, Entry, Fields, GapSize, NoteKind, PanelEvent, Stack, Widget};
use core_document::{
    FeatureId, TaskInfo, TaskOutcome, TaskRequest, WorkbenchFeature, WorkbenchRuntimeContext,
};
use ui_kit::tokens::{SPACE_2, SPACE_3};

use crate::feature::DesignFeature;
use crate::form::Form;
use crate::{DesignWorkbench, editors};

/// The task panel's id, keeping its widgets' state.
const PANEL: &str = "design_task";

/// The list of a feature's failing edges.
const FAILING: &str = "failing edges";

/// What the open task edits.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TaskKind {
    Part,
    Datum,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskState {
    pub feature: FeatureId,
    pub kind: TaskKind,
    pub count_grip: bool,
    /// The feature payload when the task opened, which OK's recorded
    /// call is told apart from.
    pub snapshot: serde_json::Value,
    /// The tool created this feature just now.
    pub created_by_tool: bool,
    /// The tool that made it and the body it was made for, when a tool
    /// did: OK records the command that makes it.
    pub made_by: Option<(String, core_document::BodyId)>,
    /// The name as typed in the Name field and not yet applied: it goes
    /// in when the field is left or the task accepted, and Esc drops it.
    pub name_draft: Option<String>,
    dimension: Option<dimensions::Editor>,
    /// The bodies a split made, its pieces.
    pub pieces: Vec<core_document::BodyId>,
    /// The sketch the tool closed for the feature: the notice that says
    /// so undoes it, as Cancel does.
    pub repaired: Option<crate::profile_repair::SketchRepair>,
    /// Non-finite numeric input cannot be stored in the feature's JSON.
    pub twist_input_error: Option<&'static str>,
}

/// The Name field of the task panel.
#[cfg(test)]
fn name_field_id() -> egui::Id {
    egui::Id::new(PANEL).with(("entry", "Name"))
}

/// The kind of task node `id` is, if it is one this workbench edits.
pub(crate) fn task_kind(ctx: &WorkbenchRuntimeContext, id: FeatureId) -> Option<TaskKind> {
    let node = ctx.document.get_feature_meta(id)?;
    match node.workbench_id.as_str() {
        "wb.design" => Some(TaskKind::Part),
        "core.datum" => Some(TaskKind::Datum),
        _ => None,
    }
}

impl DesignWorkbench {
    /// The feature the task panel is for: the open task's, else one the
    /// user asked to edit, else one a tool just made. Selecting a feature
    /// alone opens nothing.
    pub(crate) fn task_target(
        &self,
        ctx: &WorkbenchRuntimeContext,
    ) -> Option<(FeatureId, TaskKind)> {
        [
            self.tab.task.as_ref().map(|t| t.feature),
            self.tab.edit_request,
            self.tab.pending_task_from_tool.as_ref().map(|m| m.feature),
        ]
        .into_iter()
        .flatten()
        .find_map(|id| task_kind(ctx, id).map(|kind| (id, kind)))
    }

    /// The task open, or about to open, in the panel.
    pub(crate) fn task_info(&self, ctx: &WorkbenchRuntimeContext) -> Option<TaskInfo> {
        let (id, kind) = self.task_target(ctx)?;
        let node = ctx.document.get_feature_meta(id)?;
        let (icon, subtitle) = match kind {
            TaskKind::Part => DesignFeature::from_json(&node.data)
                .map(|f| (f.icon(), f.kind_label().to_string()))
                .unwrap_or(("tree-feature", String::new())),
            TaskKind::Datum => core_document::DatumFeature::from_json(&node.data)
                .map(|d| (crate::datum_icon(&d), d.shape.label().to_string()))
                .unwrap_or(("datum-plane", String::new())),
        };
        use core_document::{StatusTone, TaskStatus};
        let status = match (ctx.document.derived().error(id), node.dirty) {
            (Some(error), _) => TaskStatus {
                text: "Rebuild failed".into(),
                detail: error.to_string(),
                tone: StatusTone::Bad,
            },
            (None, true) => TaskStatus {
                text: "Rebuilding…".into(),
                detail: String::new(),
                tone: StatusTone::Info,
            },
            (None, false) if self.options.update_while_editing => TaskStatus {
                text: "Live preview".into(),
                detail: "The view shows the result as you edit. Done keeps it, Cancel \
                         puts the feature back."
                    .into(),
                tone: StatusTone::Good,
            },
            (None, false) => TaskStatus {
                text: "Rebuilds on Done".into(),
                detail: "The solid rebuilds when you press Done.".into(),
                tone: StatusTone::Info,
            },
        };
        Some(TaskInfo {
            title: node.name.clone(),
            subtitle,
            status: Some(status),
            icon,
            confirmable: true,
            stepwise: false,
        })
    }

    /// Open the task for `id`, capturing its payload.
    fn open_task(&mut self, ctx: &WorkbenchRuntimeContext, id: FeatureId, kind: TaskKind) {
        let Some(node) = ctx.document.get_feature_meta(id) else {
            return;
        };
        let created = self
            .tab
            .pending_task_from_tool
            .take()
            .filter(|made| made.feature == id);
        self.tab.focused = None;
        self.tab.task = Some(TaskState {
            feature: id,
            kind,
            count_grip: false,
            snapshot: serde_json::Value::clone(&node.data),
            created_by_tool: created.is_some(),
            pieces: created
                .as_ref()
                .map(|m| m.pieces.clone())
                .unwrap_or_default(),
            repaired: created.as_ref().and_then(|m| m.repaired.clone()),
            made_by: created.map(|m| (m.tool, m.body)),
            name_draft: None,
            dimension: None,
            twist_input_error: None,
        });
    }

    /// Draw the task body and settle accept/cancel.
    pub(crate) fn draw_task_panel(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut WorkbenchRuntimeContext,
        request: TaskRequest,
    ) -> TaskOutcome {
        // Selecting something else (or nothing) accepts the open task: the
        // edits so far stay.
        if self
            .tab
            .task
            .as_ref()
            .is_some_and(|t| ctx.active_document_object != Some(t.feature))
        {
            if let Some(task) = &self.tab.task {
                Self::apply_name_draft(ctx, task);
            }
            let label = self.task_label(ctx);
            if let Some(task) = self.tab.task.take() {
                crate::commands::record_task(self, ctx, &task);
                self.rebuild_accepted(ctx, task.feature);
            }
            return TaskOutcome::Accepted { label };
        }
        let Some((target_id, target_kind)) = self.task_target(ctx) else {
            self.tab.edit_request = None;
            return TaskOutcome::Open;
        };
        if self.tab.task.is_none() {
            self.tab.edit_request = None;
            self.open_task(ctx, target_id, target_kind);
            ctx.active_document_object = Some(target_id);
        }

        if request.cancel {
            return self.cancel_task(ctx);
        }
        if request.accept {
            if let Some(task) = &self.tab.task {
                Self::apply_name_draft(ctx, task);
            }
            let label = self.task_label(ctx);
            if let Some(task) = self.tab.task.take() {
                crate::commands::record_task(self, ctx, &task);
            }
            // The feature stays selected, out of its task.
            self.rebuild_accepted(ctx, target_id);
            return TaskOutcome::Accepted { label };
        }

        if ctx.document.get_feature_meta(target_id).is_none() {
            self.tab.task = None;
            return TaskOutcome::Cancelled;
        }
        let widgets = self.task_widgets(ctx, target_id);
        let mut out = bench_panel::show(ui, egui::Id::new(PANEL), &widgets, Some(&*ctx.document));
        if self.tab.held.is_none()
            && self.tab.typed.is_none()
            && let Some(task) = &mut self.tab.task
        {
            dimensions::draw(ui, ctx, target_id, &widgets, &mut task.dimension, &mut out);
        }
        self.tab.focused = focused_number(&widgets, out.focused.as_deref())
            .map(|key| (target_id, key.to_string()));
        self.apply_output(ctx, target_id, out);
        TaskOutcome::Open
    }

    /// What the panel reported: the formulas typed, written to the
    /// feature, then each event through the editor that declared its
    /// widget. A formula's value comes with it and is not written, so the
    /// feature's data keeps the number it had.
    fn apply_output(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        target_id: FeatureId,
        out: bench_panel::PanelOutput,
    ) {
        let by_formula = out.write_formulas(ctx);
        for event in out.events_besides(&by_formula) {
            if self.tab.task.is_some() {
                self.task_event(ctx, target_id, event);
            }
        }
    }

    /// The open task's panel as widgets, after any change the editor
    /// makes on its own (a count of gaps following the occurrences).
    pub(crate) fn task_widgets(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        id: FeatureId,
    ) -> Vec<Widget> {
        let mut f = Form::declare();
        self.task_pass(&mut f, ctx, id);
        let children = f.finish();
        let widgets = vec![
            Stack {
                children: vec![
                    Fields {
                        children,
                        label_width: Some(editors::LABEL_COLUMN),
                    }
                    .into(),
                ],
                spacing: Some(SPACE_3),
                ..Default::default()
            }
            .into(),
        ];
        widgets
    }

    /// What `event` does to the open task's feature, through the editor
    /// that declared the widget it names.
    pub(crate) fn task_event(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        id: FeatureId,
        event: &PanelEvent,
    ) {
        if let PanelEvent::Hover { id: list, index } = event
            && list == FAILING
        {
            self.tab.hovered_failing = *index;
            return;
        }
        if let PanelEvent::DiagramPress {
            id: drawing,
            x,
            y,
            released: true,
            ..
        } = event
            && drawing == editors::HOLE_FIGURE
        {
            let measure = ctx
                .document
                .get_feature_data(id)
                .and_then(|d| DesignFeature::from_json(d).ok())
                .and_then(|feature| editors::hole_measure_at(&feature, [*x, *y]));
            self.tab.task_focus = measure.map(|m| (id, m));
            return;
        }
        let mut f = Form::apply(event);
        self.task_pass(&mut f, ctx, id);
        if !matches!(
            event,
            PanelEvent::Hover { .. } | PanelEvent::DiagramPress { .. }
        ) {
            let key = editors::hole_field_key(event.id()).to_string();
            self.tab.task_focus = Some((id, key));
        }
    }

    /// One pass over the task's panel: the editors declare their widgets,
    /// or apply the event, and what they change is written.
    fn task_pass(&mut self, f: &mut Form, ctx: &mut WorkbenchRuntimeContext, id: FeatureId) {
        let Some(node) = ctx.document.get_feature_meta(id).cloned() else {
            return;
        };
        f.freeze_errors = std::mem::take(&mut self.tab.freeze_errors);
        f.focus = self
            .tab
            .task_focus
            .as_ref()
            .filter(|(feature, _)| *feature == id)
            .map(|(_, key)| key.clone());
        match self.tab.task.as_ref().map(|t| t.kind.clone()) {
            Some(TaskKind::Datum) => self.datum_card(f, ctx, id, &node),
            _ => self.part_card(f, ctx, id, &node),
        }
        self.tab.freeze_errors = std::mem::take(&mut f.freeze_errors);
    }

    /// With the live preview off, the accepted edit is what rebuilds,
    /// however the task was accepted (OK, deselecting, picking another).
    fn rebuild_accepted(&self, ctx: &mut WorkbenchRuntimeContext, feature: FeatureId) {
        if !self.options.update_while_editing {
            ctx.document.mark_feature_dirty(feature);
        }
    }

    /// A name typed and not yet applied goes in with the accepted task.
    fn apply_name_draft(ctx: &mut WorkbenchRuntimeContext, task: &TaskState) {
        if let Some(name) = &task.name_draft
            && !name.trim().is_empty()
            && let Err(why) = ctx.document.rename_feature(task.feature, name.clone())
        {
            ctx.log_warn(format!("The feature keeps its name: {why}"));
        }
    }

    fn task_label(&self, ctx: &WorkbenchRuntimeContext) -> String {
        let Some(task) = &self.tab.task else {
            return "Edit feature".to_string();
        };
        let name = ctx
            .document
            .get_feature_meta(task.feature)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "feature".to_string());
        if task.created_by_tool {
            format!("Create {name}")
        } else {
            format!("Edit {name}")
        }
    }

    /// End the task by its Cancel. The host takes back through the
    /// journal everything done while it was open (the feature a tool made
    /// with its base, own sketch, closed profile and split pieces, or the
    /// edit, its formulas, name and the sketches it showed or hid); here
    /// only what is the bench's own goes. A feature the tool made is let
    /// go of, and the host puts back what was selected before the task;
    /// an edit put back leaves the feature selected.
    fn cancel_task(&mut self, ctx: &mut WorkbenchRuntimeContext) -> TaskOutcome {
        let Some(task) = self.tab.task.take() else {
            return TaskOutcome::Cancelled;
        };
        if task.created_by_tool {
            ctx.active_document_object = None;
            ctx.log_info(if task.pieces.is_empty() {
                "Feature discarded"
            } else {
                "Split discarded"
            });
        }
        TaskOutcome::Cancelled
    }

    /// The Name row. What is typed is held as the task's draft and
    /// applied when the field is left; Esc leaves it with the name as it
    /// was.
    fn name_row(
        &mut self,
        f: &mut Form,
        ctx: &mut WorkbenchRuntimeContext,
        feature_id: FeatureId,
        node_name: &str,
    ) {
        let Some(task) = self.tab.task.as_mut() else {
            return;
        };
        let typed = f.entry(
            "Name",
            Entry {
                label: "Name".into(),
                value: task
                    .name_draft
                    .clone()
                    .unwrap_or_else(|| node_name.to_owned()),
                width: Some(160.0),
                live: true,
                ..Default::default()
            },
        );
        match typed {
            Some(PanelEvent::Text { value, .. }) => task.name_draft = Some(value.clone()),
            Some(PanelEvent::TextLeft { escaped, .. }) => {
                if let Some(name) = task.name_draft.take()
                    && !escaped
                    && name != node_name
                    && !name.trim().is_empty()
                    && let Err(why) = ctx.document.rename_feature(feature_id, name)
                {
                    ctx.log_warn(format!("The feature keeps its name: {why}"));
                }
            }
            _ => {}
        }
    }

    fn part_card(
        &mut self,
        f: &mut Form,
        ctx: &mut WorkbenchRuntimeContext,
        feature_id: FeatureId,
        node: &core_document::FeatureNode,
    ) {
        let built = ctx
            .document
            .derived()
            .status(feature_id)
            .cloned()
            .unwrap_or_default();
        let Some(mut feature) = DesignFeature::from_json(&node.data).ok() else {
            f.note(
                NoteKind::Error,
                Some("Unreadable feature"),
                "The stored payload does not parse.",
            );
            return;
        };
        let Some(body) = node.body else {
            return;
        };
        if let Some(drawing) = editors::hole_figure(&feature, f.focus.as_deref()) {
            f.drawing(drawing);
        }
        self.name_row(f, ctx, feature_id, &node.name);
        self.repair_notice(f, ctx);
        let even = match &feature {
            DesignFeature::LinearPattern { spacings, .. } => spacings.is_empty(),
            DesignFeature::PolarPattern { angles, .. } => angles.is_empty(),
            _ => false,
        };
        if even && let Some(task) = self.tab.task.as_mut() {
            let options = vec!["Spacing".into(), "Count".into()];
            if let Some(i)=f.select_hinted("last_grip",bench_api::Select{label:"Last grip".into(),options,selected:usize::from(task.count_grip) ,..Default::default()},"Drag the arrow beside the final copy. Spacing keeps the count; Count keeps the gap."){
                task.count_grip=i==1;
            }
        }
        let deps_before = ctx.document.feature_tree().dependencies(feature_id);
        let sketch_before = feature.sketch();
        let (changed, formula_edits) = {
            let shown: &WorkbenchRuntimeContext = ctx;
            let mut fx = editors::Formulas::of(shown.document, feature_id);
            let changed =
                editors::feature_editor(f, shown, &mut fx, body, feature_id, &mut feature);
            (changed, std::mem::take(&mut fx.edits))
        };
        let formulas_set = !formula_edits.is_empty();
        for (key, formula) in formula_edits {
            if let Err(why) = ctx.document.set_feature_formula(feature_id, key, formula) {
                ctx.log_warn(why.to_string());
            }
        }
        if changed {
            let finite_twist = match &feature {
                DesignFeature::Pipe { twist, .. } => match twist {
                    kernel_api::PipeTwist::Linear(angle) => angle.is_finite(),
                    kernel_api::PipeTwist::Through(stations) => stations
                        .iter()
                        .all(|(share, angle)| share.is_finite() && angle.is_finite()),
                },
                _ => true,
            };
            if let Some(task) = self.tab.task.as_mut() {
                task.twist_input_error = (!finite_twist).then_some(
                    "Twist shares and angles must be finite. The input was not applied.",
                );
            }
            if finite_twist {
                self.apply_part_edit(ctx, feature_id, &deps_before, sketch_before, &feature);
            }
        } else if formulas_set
            && matches!(feature, DesignFeature::Text { .. })
            && let Err(why) = crate::text_feature::sync(ctx.document, feature_id)
        {
            ctx.log_warn(why);
        }
        if let Some(reason) = self
            .tab
            .task
            .as_ref()
            .and_then(|task| task.twist_input_error)
        {
            f.note(NoteKind::Error, Some("Invalid twist input"), reason);
        }

        // The header's pill says it is rebuilding or previewing; a failure
        // also gets its whole message here.
        let Some(error) = &built.error else {
            self.tab.hovered_failing = None;
            return;
        };
        f.gap(GapSize::Small);
        f.note(NoteKind::Error, Some("Recompute failed"), error);
        if built.refused_edges.failing.is_empty() || node.dirty || changed {
            self.tab.hovered_failing = None;
        } else {
            f.gap(GapSize::Small);
            let sharp = crate::failing::sharp_count(ctx.document, feature_id);
            let largest = crate::failing::largest_size(ctx.document, feature_id);
            let rows = crate::failing::rows(
                f,
                &built.refused_edges.failing,
                ctx.document
                    .read_feature::<DesignFeature>(feature_id)
                    .as_ref()
                    .and_then(crate::failing::asked_size),
                largest,
                sharp,
            );
            if rows.show {
                crate::failing::show_failed(ctx, feature_id);
            }
            if rows.leave_sharp
                && let Err(why) = crate::failing::leave_sharp(ctx, feature_id)
            {
                ctx.log_warn(why);
            }
            if rows.use_largest
                && let Err(why) = crate::failing::use_largest(ctx, feature_id)
            {
                ctx.log_warn(why);
            }
        }
        if let Some(hint) = faceted_hint(ctx.document, body, feature_id) {
            f.gap(GapSize::Small);
            f.note(
                NoteKind::Warning,
                Some("The body is still in facets"),
                &hint,
            );
        }
    }

    /// What the tool closed in the sketch for the feature, and the button
    /// that puts the sketch back.
    fn repair_notice(&mut self, f: &mut Form, ctx: &mut WorkbenchRuntimeContext) {
        let Some(repair) = self.tab.task.as_ref().and_then(|t| t.repaired.clone()) else {
            return;
        };
        f.gap(GapSize::Small);
        f.note(
            NoteKind::Info,
            Some("Profile closed"),
            &repair.describe(ctx.document),
        );
        if f.button(
            "Undo the join",
            ButtonStyle::Small,
            true,
            "Puts the sketch back as it was; the feature then names its loose ends",
        ) {
            match repair.undo(ctx.document) {
                Ok(()) => {
                    if let Some(task) = self.tab.task.as_mut() {
                        task.repaired = None;
                    }
                }
                Err(why) => ctx.log_warn(why),
            }
        }
        f.gap(GapSize::Small);
    }

    /// Write an edit the panel made to the feature: its data, the
    /// dependencies it reads, and the sketches it consumes.
    fn apply_part_edit(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        feature_id: FeatureId,
        deps_before: &[FeatureId],
        sketch_before: Option<FeatureId>,
        feature: &DesignFeature,
    ) {
        let deps_after = ctx
            .document
            .get_feature_meta(feature_id)
            .and_then(|node| node.body)
            .map(|body| feature.dependencies_in(ctx.document, body, Some(feature_id)))
            .unwrap_or_else(|| feature.dependencies());
        let before = ctx
            .document
            .get_feature_data(feature_id)
            .and_then(|data| DesignFeature::from_json(data).ok());
        if ctx
            .document
            .update_feature_data(feature_id, feature.to_json())
            .is_ok()
        {
            if let Some(before) = &before {
                crate::split::sync(ctx.document, feature_id, before, feature);
            }
            if deps_before != deps_after.as_slice() {
                ctx.document
                    .set_feature_dependencies(feature_id, deps_after);
            }
            // A new profile is consumed like the first: it hides, and
            // the one it replaced shows again.
            if let Some(before @ DesignFeature::TwoRail { .. }) = &before {
                let old = before.sketches();
                let new = feature.sketches();
                for removed in old.iter().filter(|id| !new.contains(id)) {
                    crate::references::swap_consumed_sketch(
                        ctx.document,
                        feature_id,
                        Some(*removed),
                        None,
                    );
                }
                for added in new.iter().filter(|id| !old.contains(id)) {
                    crate::references::swap_consumed_sketch(
                        ctx.document,
                        feature_id,
                        None,
                        Some(*added),
                    );
                }
            } else if sketch_before != feature.sketch() {
                crate::references::swap_consumed_sketch(
                    ctx.document,
                    feature_id,
                    sketch_before,
                    feature.sketch(),
                );
            }
            if matches!(feature, DesignFeature::Text { .. })
                && let Err(why) = crate::text_feature::sync(ctx.document, feature_id)
            {
                ctx.log_warn(why);
            }
            if self.options.update_while_editing {
                ctx.document.mark_feature_dirty(feature_id);
            }
        }
    }

    fn datum_card(
        &mut self,
        f: &mut Form,
        ctx: &mut WorkbenchRuntimeContext,
        datum_id: FeatureId,
        node: &core_document::FeatureNode,
    ) {
        let Some(mut datum) = core_document::DatumFeature::from_json(&node.data).ok() else {
            f.note(
                NoteKind::Error,
                Some("Unreadable datum"),
                "The stored payload does not parse.",
            );
            return;
        };
        self.name_row(f, ctx, datum_id, &node.name);
        let (changed, formula_edits) = {
            let shown: &WorkbenchRuntimeContext = ctx;
            let mut fx = editors::Formulas::of(shown.document, datum_id);
            let changed = editors::datum_editor(f, shown, &mut fx, datum_id, &mut datum);
            (changed, std::mem::take(&mut fx.edits))
        };
        for (key, formula) in formula_edits {
            if let Err(why) = ctx.document.set_feature_formula(datum_id, key, formula) {
                ctx.log_warn(why.to_string());
            }
        }
        if changed {
            // A sketch drawn on this datum follows it (`BenchBuild::derive`),
            // and what stands on the sketch rebuilds.
            match ctx.document.update_feature_data(datum_id, datum.to_json()) {
                Ok(()) => crate::datum_refs::sync_dependencies(ctx, datum_id, &datum),
                Err(why) => ctx.log_warn(why.to_string()),
            }
        }
        f.gap(GapSize::Small);
        let delete = f.card(SPACE_2, |f| {
            f.button(
                "Delete datum",
                ButtonStyle::Destructive,
                true,
                "Remove this datum",
            )
        });
        if delete && ctx.document.remove_feature(datum_id).is_ok() {
            self.tab.task = None;
            ctx.active_document_object = None;
        }
    }
}

/// What to do about a feature that failed on a solid converted from a mesh
/// whose curved areas are still facets: refine the body first. `None` for
/// any other body.
fn faceted_hint(
    document: &core_document::Document,
    body: core_document::BodyId,
    feature: FeatureId,
) -> Option<String> {
    if !document.body_health(body).is_some_and(|h| h.faceted) {
        return None;
    }
    let others = crate::build::design_features_of_body(document, body)
        .into_iter()
        .filter(|(id, f)| *id != feature && !matches!(f, DesignFeature::Base { .. }))
        .count();
    let intro = "This body was converted from a mesh and its curved areas are still flat \
                 facets, which features on or along them may fail against.";
    Some(if others == 0 {
        format!(
            "{intro} Cancel, right-click the body › Refine shape to find its round faces, \
             then make this feature again."
        )
    } else {
        format!(
            "{intro} Refine shape is offered while the body has no features: delete them \
             (the Base last), then right-click the body › Refine shape."
        )
    })
}

/// The place in the feature's data of the number whose field is
/// `focused`, among `widgets`; `None` for a field bound to nothing.
fn focused_number<'w>(widgets: &'w [Widget], focused: Option<&str>) -> Option<&'w str> {
    let focused = focused?;
    bench_api::walk_widgets(widgets)
        .into_iter()
        .find_map(|w| match w {
            Widget::Quantity(q) if q.id == focused => q.bind.as_ref().map(|b| b.key.as_str()),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{bare_geometry, pad};
    use core_document::{BenchPanels, BenchTools, Document};
    use sketch_model::SketchFeature;
    use sketch_model::sketch::{GeometryElement, Point, Sketch, Vec2D};

    fn rect_sketch() -> SketchFeature {
        crate::test_support::rect_sketch(10.0, 5.0)
    }

    /// A body with two sketches, a pad on each, the first sketch hidden
    /// as its pad's tool leaves it.
    struct Scene {
        doc: Document,
        first: FeatureId,
        second: FeatureId,
        pad: FeatureId,
        other_pad: FeatureId,
    }

    fn scene() -> Scene {
        let mut doc = Document::new("t");
        let body = doc.create_body(None);
        let first = doc
            .add_feature_in_body(rect_sketch(), "Sketch".into(), Some(body))
            .unwrap();
        let second = doc
            .add_feature_in_body(rect_sketch(), "Sketch_1".into(), Some(body))
            .unwrap();
        let pad_id = doc
            .add_feature_in_body(pad(first, 10.0), "Pad".into(), Some(body))
            .unwrap();
        let other_pad = doc
            .add_feature_in_body(pad(second, 3.0), "Pad_1".into(), Some(body))
            .unwrap();
        doc.set_feature_visible(first, false);
        doc.clear_feature_dirty(pad_id);
        doc.clear_feature_dirty(other_pad);
        Scene {
            doc,
            first,
            second,
            pad: pad_id,
            other_pad,
        }
    }

    fn panel() -> egui::Context {
        let panel = egui::Context::default();
        ui_kit::apply_theme(&panel);
        panel
    }

    /// One frame of the task panel with `active` selected.
    fn frame(
        wb: &mut DesignWorkbench,
        panel: &egui::Context,
        doc: &mut Document,
        active: Option<FeatureId>,
        request: TaskRequest,
        events: Vec<egui::Event>,
    ) -> TaskOutcome {
        let mut ctx = WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.active_document_object = active;
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut outcome = TaskOutcome::Open;
        let mut output = panel.run_ui(input, |ui| {
            outcome = wb.draw_task_panel(ui, &mut ctx, request);
        });
        output.textures_delta.clear();
        outcome
    }

    /// The id of the first declared widget `named` (a field's label, a
    /// check box's or a button's words).
    fn widget_id(widgets: &[Widget], named: &str) -> Option<String> {
        bench_api::walk_widgets(widgets)
            .into_iter()
            .find_map(|w| match w {
                Widget::Quantity(q) if q.label == named => Some(q.id.clone()),
                Widget::Select(c) if c.label == named => Some(c.id.clone()),
                Widget::Check(c) if c.text == named => Some(c.id.clone()),
                Widget::Entry(e) if e.label == named => Some(e.id.clone()),
                Widget::Button { id, label, .. } if label == named => Some(id.clone()),
                _ => None,
            })
    }

    #[test]
    fn two_rail_task_edits_each_input_previews_and_cancel_restores_consumed_sketches() {
        let (mut doc, body, inputs) = crate::test_support::two_rail_inputs();
        let replacements = [
            (crate::test_support::rect_sketch(8.0, 4.0), "new_profile"),
            (
                crate::test_support::rail_sketch(1.0, 0.0, 20.0),
                "new_first",
            ),
            (
                crate::test_support::rail_sketch(9.0, 0.0, 20.0),
                "new_second",
            ),
        ]
        .map(|(sketch, name)| {
            doc.add_feature_in_body(sketch, name.into(), Some(body))
                .unwrap()
        });
        let feature = DesignFeature::TwoRail {
            profile: inputs[0],
            first_rail: inputs[1],
            second_rail: inputs[2],
            subtractive: false,
            refine: false,
            boolean_tolerance: None,
        };
        let id = doc
            .add_feature_in_body(feature, "sweep".into(), Some(body))
            .unwrap();
        for input in inputs {
            doc.set_feature_visible(input, false);
        }
        let original = doc.get_feature_data(id).unwrap().clone();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        core_document::history::assert_cancel_takes_back(&mut doc, |doc| {
            let mut expected = inputs;
            for (slot, label) in ["Profile", "First rail", "Second rail"]
                .into_iter()
                .enumerate()
            {
                doc.clear_feature_dirty(id);
                let mut ctx = core_document::testing::ctx(doc);
                ctx.active_document_object = Some(id);
                let widgets = wb.task_widgets(&mut ctx, id);
                let choices = bench_api::walk_widgets(&widgets)
                    .into_iter()
                    .find_map(|widget| match widget {
                        Widget::Select(select) if select.label == label => Some(select),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("no {label} choice"));
                let name = &ctx
                    .document
                    .get_feature_meta(replacements[slot])
                    .unwrap()
                    .name;
                let index = choices
                    .options
                    .iter()
                    .position(|option| option == name)
                    .unwrap();
                wb.task_event(
                    &mut ctx,
                    id,
                    &PanelEvent::Choice {
                        id: choices.id.clone(),
                        index,
                    },
                );
                expected[slot] = replacements[slot];
                assert_eq!(ctx.document.feature_tree().dependencies(id), expected);
                assert!(
                    ctx.document.get_feature_meta(id).unwrap().dirty,
                    "{label} previews"
                );
                assert!(ctx.document.get_feature_meta(inputs[slot]).unwrap().visible);
                assert!(
                    !ctx.document
                        .get_feature_meta(replacements[slot])
                        .unwrap()
                        .visible
                );
            }
            let preview = crate::build::body_build_ops(doc, body).unwrap();
            assert!(matches!(
                preview.ops[0],
                kernel_api::SolidOp::SweepTwoRails { .. }
            ));
            assert_eq!(
                frame(&mut wb, &panel, doc, Some(id), CANCEL, vec![]),
                TaskOutcome::Cancelled
            );
        });
        assert_eq!(doc.get_feature_data(id), Some(&original));
        assert_eq!(doc.feature_tree().dependencies(id), inputs);
        assert!(
            inputs
                .iter()
                .all(|input| !doc.get_feature_meta(*input).unwrap().visible)
        );
        assert!(
            replacements
                .iter()
                .all(|input| doc.get_feature_meta(*input).unwrap().visible)
        );
    }

    /// Each kind of control the editors declare edits the feature through
    /// the event its widget tells, as one live edit of the open task.
    #[test]
    fn panel_events_edit_the_feature_through_its_editor() {
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        type Event = fn(String) -> PanelEvent;
        let cases: [(&str, Event); 4] = [
            ("Type", |id| PanelEvent::Choice { id, index: 1 }),
            ("Reversed", |id| PanelEvent::Toggle { id, on: true }),
            ("Taper", |id| PanelEvent::Number { id, value: 5.0 }),
            ("Name", |id| PanelEvent::Text {
                id,
                value: "Boss".into(),
            }),
        ];
        for (named, event) in cases {
            let mut ctx =
                WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
            ctx.active_document_object = Some(id);
            let widgets = wb.task_widgets(&mut ctx, id);
            let wid = widget_id(&widgets, named).unwrap_or_else(|| panic!("no {named}"));
            if named == "Taper" {
                // Bound to its formula, the taper keeps its range, which a
                // drag stops at.
                let taper = bench_api::walk_widgets(&widgets)
                    .into_iter()
                    .find_map(|w| match w {
                        Widget::Quantity(q) if q.id == wid => {
                            Some((q.bind.is_some(), q.min, q.max))
                        }
                        _ => None,
                    });
                assert_eq!(taper, Some((true, Some(-85.0), Some(85.0))));
            }
            wb.task_event(&mut ctx, id, &event(wid));
        }
        let DesignFeature::Pad {
            mode,
            reversed,
            taper_deg,
            ..
        } = DesignFeature::from_json(doc.get_feature_data(id).unwrap()).unwrap()
        else {
            panic!("a pad");
        };
        assert_ne!(
            mode,
            crate::feature::ExtrudeMode::Dimension,
            "the second end offered"
        );
        assert!(reversed);
        assert_eq!(taper_deg, 5.0);
        assert_eq!(
            wb.tab.task.as_ref().unwrap().name_draft.as_deref(),
            Some("Boss")
        );
        assert_eq!(
            frame(&mut wb, &panel, &mut doc, Some(id), OK, vec![]),
            TaskOutcome::Accepted {
                label: "Edit Boss".into()
            }
        );
        assert_eq!(doc.get_feature_meta(id).unwrap().name, "Boss");
    }

    #[test]
    fn a_pipe_task_enables_edits_and_disables_certification_in_mm() {
        let Scene {
            mut doc,
            first,
            second,
            ..
        } = scene();
        let body = doc.get_feature_meta(first).unwrap().body;
        let feature = DesignFeature::from_json(&serde_json::json!({"Pipe": {
            "profile": first, "spine": second, "subtractive": false
        }}))
        .unwrap();
        let id = doc
            .add_feature_in_body(feature, "Pipe".into(), body)
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let mut ctx = core_document::testing::ctx(&mut doc);
        ctx.active_document_object = Some(id);
        let widgets = wb.task_widgets(&mut ctx, id);
        assert!(widget_id(&widgets, "Maximum error").is_none());
        let enable = widget_id(&widgets, "Certify sweep").unwrap();
        wb.task_event(
            &mut ctx,
            id,
            &PanelEvent::Toggle {
                id: enable,
                on: true,
            },
        );
        assert_eq!(
            ctx.document.get_feature_data(id).unwrap()["Pipe"]["certification"],
            0.001
        );
        let widgets = wb.task_widgets(&mut ctx, id);
        let quantity = bench_api::walk_widgets(&widgets)
            .into_iter()
            .find_map(|widget| match widget {
                Widget::Quantity(q) if q.label == "Maximum error" => Some(q),
                _ => None,
            })
            .unwrap();
        assert_eq!(quantity.dim, bench_api::Dim::Length);
        assert_eq!(quantity.unit.as_deref(), Some("mm"));
        let value = 0.000_000_000_123_456_789;
        wb.task_event(
            &mut ctx,
            id,
            &PanelEvent::Number {
                id: quantity.id.clone(),
                value,
            },
        );
        assert_eq!(
            ctx.document.get_feature_data(id).unwrap()["Pipe"]["certification"],
            value
        );
        let stored = ctx.document.get_feature_data(id).unwrap().clone();
        ctx.document.clear_feature_dirty(id);
        let stamp = ctx.document.derived_mut().start_pipe_build(body.unwrap());
        let achieved = 1.234_567_890_123_456e-120;
        ctx.document
            .derived_mut()
            .store_pipe_errors(stamp, &[id], &[(0, achieved)]);
        let widgets = wb.task_widgets(&mut ctx, id);
        let reading = bench_api::walk_widgets(&widgets)
            .into_iter()
            .find_map(|widget| match widget {
                Widget::Caption(c) => c
                    .text
                    .strip_prefix("Achieved bound: ")
                    .and_then(|text| text.strip_suffix(" mm")),
                _ => None,
            })
            .expect("the task shows the computed bound in mm");
        assert_eq!(reading.parse::<f64>().unwrap(), achieved);
        assert_eq!(ctx.document.get_feature_data(id).unwrap(), &stored);
        let widgets = wb.task_widgets(&mut ctx, id);
        let disable = widget_id(&widgets, "Certify sweep").unwrap();
        wb.task_event(
            &mut ctx,
            id,
            &PanelEvent::Toggle {
                id: disable,
                on: false,
            },
        );
        assert!(ctx.document.get_feature_data(id).unwrap()["Pipe"]["certification"].is_null());
        let widgets = wb.task_widgets(&mut ctx, id);
        assert!(widget_id(&widgets, "Maximum error").is_none());
        assert!(
            !bench_api::walk_widgets(&widgets).into_iter().any(|widget| {
                matches!(widget, Widget::Caption(c) if c.text.starts_with("Achieved bound: "))
            })
        );
    }

    #[test]
    fn pipe_twist_task_edits_stations_preserves_errors_and_cancel_restores_settings() {
        use kernel_api::PipeTwist;

        fn send(
            wb: &mut DesignWorkbench,
            ctx: &mut WorkbenchRuntimeContext,
            id: FeatureId,
            label: &str,
            event: impl FnOnce(String) -> PanelEvent,
        ) {
            let widgets = wb.task_widgets(ctx, id);
            let field = widget_id(&widgets, label).unwrap_or_else(|| panic!("no {label}"));
            wb.task_event(ctx, id, &event(field));
        }

        for certification in [None, Some(0.000_02)] {
            let Scene {
                mut doc,
                first,
                second,
                ..
            } = scene();
            let body = doc.get_feature_meta(first).unwrap().body;
            let feature = DesignFeature::from_json(&serde_json::json!({"Pipe": {
                "profile": first, "spine": second, "subtractive": false,
                "certification": certification
            }}))
            .unwrap();
            let id = doc
                .add_feature_in_body(feature, "Pipe".into(), body)
                .unwrap();
            let original = doc.get_feature_data(id).unwrap().clone();
            let current =
                |doc: &Document| match DesignFeature::from_json(doc.get_feature_data(id).unwrap())
                    .unwrap()
                {
                    DesignFeature::Pipe {
                        twist,
                        certification,
                        ..
                    } => (twist, certification),
                    _ => panic!("a pipe"),
                };
            let mut wb = DesignWorkbench::default();
            let panel = panel();
            open(&mut wb, &panel, &mut doc, id);
            core_document::history::assert_cancel_takes_back(&mut doc, |doc| {
                let mut ctx = core_document::testing::ctx(doc);
                ctx.active_document_object = Some(id);
                ctx.document.clear_feature_dirty(id);
                let tolerance = certification.or(Some(0.001));
                send(&mut wb, &mut ctx, id, "End twist", |id| {
                    PanelEvent::Number { id, value: -720.0 }
                });
                assert_eq!(
                    current(ctx.document),
                    (PipeTwist::Linear(-720.0), tolerance)
                );
                assert!(ctx.document.get_feature_meta(id).unwrap().dirty);
                send(&mut wb, &mut ctx, id, "Twist", |id| PanelEvent::Choice {
                    id,
                    index: 1,
                });
                send(&mut wb, &mut ctx, id, "Add twist station", |id| {
                    PanelEvent::Button { id }
                });
                assert_eq!(
                    current(ctx.document),
                    (
                        PipeTwist::Through(vec![(0.5, -360.0), (1.0, -720.0)]),
                        tolerance
                    )
                );
                for (label, value) in [("Twist share 1", 0.25), ("Twist angle 1", -450.0)] {
                    send(&mut wb, &mut ctx, id, label, |id| PanelEvent::Number {
                        id,
                        value,
                    });
                }
                send(&mut wb, &mut ctx, id, "Add twist station", |id| {
                    PanelEvent::Button { id }
                });
                assert_eq!(
                    current(ctx.document).0,
                    PipeTwist::Through(vec![(0.25, -450.0), (0.625, -585.0), (1.0, -720.0)])
                );
                send(&mut wb, &mut ctx, id, "Remove twist station 2", |id| {
                    PanelEvent::Button { id }
                });
                let stations = PipeTwist::Through(vec![(0.25, -450.0), (1.0, -720.0)]);
                assert_eq!(current(ctx.document), (stations.clone(), tolerance));
                for (label, value) in [
                    ("Twist share 1", f64::NAN),
                    ("Twist angle 2", f64::INFINITY),
                ] {
                    send(&mut wb, &mut ctx, id, label, |id| PanelEvent::Number {
                        id,
                        value,
                    });
                    assert_eq!(current(ctx.document), (stations.clone(), tolerance));
                    let widgets = wb.task_widgets(&mut ctx, id);
                    assert!(bench_api::walk_widgets(&widgets).into_iter().any(|widget| {
                        matches!(widget, Widget::Note { kind: NoteKind::Error, title: Some(title), .. } if title == "Invalid twist input")
                    }));
                }
                for (label, value, expected, invalid) in [
                    (
                        "Twist share 1",
                        1.25,
                        vec![(1.25, -450.0), (1.0, -720.0)],
                        true,
                    ),
                    (
                        "Twist share 1",
                        0.25,
                        vec![(0.25, -450.0), (1.0, -720.0)],
                        false,
                    ),
                    (
                        "Twist share 2",
                        0.9,
                        vec![(0.25, -450.0), (0.9, -720.0)],
                        true,
                    ),
                ] {
                    send(&mut wb, &mut ctx, id, label, |id| PanelEvent::Number {
                        id,
                        value,
                    });
                    let expected = PipeTwist::Through(expected);
                    assert_eq!(current(ctx.document), (expected, tolerance));
                    let widgets = wb.task_widgets(&mut ctx, id);
                    assert_eq!(
                        bench_api::walk_widgets(&widgets).into_iter().any(|widget| {
                            matches!(widget, Widget::Note { kind: NoteKind::Error, title: Some(title), .. } if title == "Invalid twist")
                        }),
                        invalid
                    );
                }
                send(&mut wb, &mut ctx, id, "Twist", |id| PanelEvent::Choice {
                    id,
                    index: 0,
                });
                assert_eq!(
                    current(ctx.document),
                    (PipeTwist::Linear(-720.0), tolerance)
                );
                send(&mut wb, &mut ctx, id, "End twist", |id| {
                    PanelEvent::Number { id, value: 90.0 }
                });
                send(&mut wb, &mut ctx, id, "Reset twist", |id| {
                    PanelEvent::Button { id }
                });
                assert_eq!(current(ctx.document), (PipeTwist::default(), tolerance));
                send(&mut wb, &mut ctx, id, "Certify sweep", |id| {
                    PanelEvent::Toggle { id, on: false }
                });
                assert_eq!(current(ctx.document), (PipeTwist::default(), None));
                send(&mut wb, &mut ctx, id, "Twist", |id| PanelEvent::Choice {
                    id,
                    index: 1,
                });
                assert_eq!(
                    current(ctx.document),
                    (PipeTwist::Through(vec![(1.0, 0.0)]), Some(0.001)),
                    "explicit stations require certification even with zero angles"
                );
                send(&mut wb, &mut ctx, id, "Twist angle 1", |id| {
                    PanelEvent::Number { id, value: 1080.0 }
                });
                drop(ctx);
                assert_eq!(
                    frame(&mut wb, &panel, doc, Some(id), CANCEL, vec![]),
                    TaskOutcome::Cancelled
                );
            });
            assert_eq!(doc.get_feature_data(id), Some(&original));
            assert_eq!(current(&doc), (PipeTwist::default(), certification));
        }
    }

    #[test]
    fn pipe_support_tasks_pick_repick_track_history_and_restore_on_cancel() {
        for (label, kind) in [
            ("Surface normal", "SurfaceNormal"),
            ("Face normal", "FaceNormal"),
        ] {
            let Scene {
                mut doc,
                first,
                second,
                pad,
                other_pad,
            } = scene();
            let body = doc.get_feature_meta(first).unwrap().body.unwrap();
            let foreign = doc.create_body(None);
            let mut geometry = bare_geometry(None);
            geometry.mesh = std::sync::Arc::new(kernel_api::TriMesh {
                face_names: vec![701, 702],
                face_makers: [pad, other_pad]
                    .map(|id| kernel_api::naming::name_of_id(id.0.as_bytes()))
                    .to_vec(),
                ..Default::default()
            });
            doc.derived_mut().set_imported_geometry(body, geometry);
            let feature = DesignFeature::from_json(&serde_json::json!({"Pipe": {
                "profile": first, "spine": second, "subtractive": false
            }}))
            .unwrap();
            let id = doc
                .add_feature_in_body(feature, "Pipe".into(), Some(body))
                .unwrap();
            let before = doc.get_feature_data(id).unwrap().clone();
            let mut wb = DesignWorkbench::default();
            let panel = panel();
            open(&mut wb, &panel, &mut doc, id);
            core_document::history::assert_cancel_takes_back(&mut doc, |doc| {
                let mut ctx = core_document::testing::ctx(doc);
                ctx.active_document_object = Some(id);
                ctx.selected_body_id = Some(body.0);
                let widgets = wb.task_widgets(&mut ctx, id);
                let select = bench_api::walk_widgets(&widgets)
                    .into_iter()
                    .find_map(|widget| match widget {
                        Widget::Select(select) if select.label == "Orientation" => Some(select),
                        _ => None,
                    })
                    .unwrap();
                let index = select
                    .options
                    .iter()
                    .position(|option| option == label)
                    .unwrap();
                wb.task_event(
                    &mut ctx,
                    id,
                    &PanelEvent::Choice {
                        id: select.id.clone(),
                        index,
                    },
                );
                assert!(ctx.document.get_feature_data(id).unwrap()["Pipe"]["orientation"][kind]["support"].is_null());
                assert_eq!(
                    ctx.document.get_feature_data(id).unwrap()["Pipe"]["certification"],
                    0.001
                );
                let widgets = wb.task_widgets(&mut ctx, id);
                let error = widget_id(&widgets, "Maximum error").unwrap();
                let requested = 0.000_000_000_123_456_789;
                wb.task_event(
                    &mut ctx,
                    id,
                    &PanelEvent::Number {
                        id: error,
                        value: requested,
                    },
                );
                for (name, maker, point) in [
                    (701, pad, [1.0, 2.0, 3.0]),
                    (702, other_pad, [4.0, 5.0, 6.0]),
                ] {
                    ctx.selected_face = Some(core_document::FaceRef {
                        name,
                        point,
                        normal: [0.0, 1.0, 0.0],
                        surface: None,
                    });
                    let widgets = wb.task_widgets(&mut ctx, id);
                    let button = widget_id(&widgets, "Use selected support face").unwrap();
                    wb.task_event(&mut ctx, id, &PanelEvent::Button { id: button });
                    let data = ctx.document.get_feature_data(id).unwrap();
                    assert_eq!(data["Pipe"]["orientation"][kind]["support"]["name"], name);
                    assert_eq!(
                        data["Pipe"]["orientation"][kind]["support"]["point"],
                        serde_json::json!(point)
                    );
                    assert_eq!(data["Pipe"]["certification"], requested);
                    assert_eq!(
                        ctx.document.feature_tree().dependencies(id),
                        vec![first, second, maker]
                    );
                    assert!(ctx.document.get_feature_meta(id).unwrap().dirty);
                }
                let picked = ctx.document.get_feature_data(id).unwrap().clone();
                ctx.selected_body_id = Some(foreign.0);
                ctx.selected_face = Some(core_document::FaceRef {
                    name: 999,
                    point: [9.0; 3],
                    normal: [1.0, 0.0, 0.0],
                    surface: None,
                });
                let widgets = wb.task_widgets(&mut ctx, id);
                let button = widget_id(&widgets, "Use selected support face").unwrap();
                wb.task_event(&mut ctx, id, &PanelEvent::Button { id: button });
                assert_eq!(ctx.document.get_feature_data(id), Some(&picked));
                let widgets = wb.task_widgets(&mut ctx, id);
                let choice = widget_id(&widgets, "Orientation").unwrap();
                wb.task_event(
                    &mut ctx,
                    id,
                    &PanelEvent::Choice {
                        id: choice,
                        index: 0,
                    },
                );
                assert_eq!(
                    ctx.document.feature_tree().dependencies(id),
                    vec![first, second]
                );
                drop(ctx);
                frame(&mut wb, &panel, doc, Some(id), CANCEL, vec![]);
            });
            assert_eq!(doc.get_feature_data(id), Some(&before));
            assert_eq!(doc.feature_tree().dependencies(id), vec![first, second]);
        }
    }

    #[test]
    fn driving_label_edits_the_pad_in_panel_units_and_preserves_untouched_source() {
        let Scene { mut doc, pad, .. } = scene();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        doc.set_feature_formula(pad, "/Pad/length", Some("2 * 5 mm".into()))
            .unwrap();
        open(&mut wb, &panel, &mut doc, pad);
        let mut time = 1.0;
        let mut draw = |doc: &mut Document, events: Vec<egui::Event>| {
            time += if events.is_empty() { 0.4 } else { 0.05 };
            let mut ctx =
                WorkbenchRuntimeContext::new(doc, [0., -20., 0.], [0.; 3], (0, 0, 800, 600));
            ctx.active_document_object = Some(pad);
            ctx.pixels_per_point = 1.;
            ctx.view_proj = Some([
                [0.05, 0., 0., 0.],
                [0., 0., 0.05, 0.],
                [0., -0.05, 0., 0.],
                [0., 0., 0., 1.],
            ]);
            let mut output = panel.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    wb.draw_task_panel(ui, &mut ctx, OPEN);
                },
            );
            output.textures_delta.clear();
        };
        let at = egui::pos2(555., 150.);
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for typed in [None, Some("1 in")] {
            for _ in 0..3 {
                draw(&mut doc, vec![egui::Event::PointerMoved(at)]);
            }
            for _ in 0..2 {
                draw(&mut doc, vec![click(true)]);
                draw(&mut doc, vec![click(false)]);
            }
            draw(&mut doc, vec![]);
            draw(&mut doc, vec![]);
            assert!(panel.egui_wants_keyboard_input(), "edit {typed:?}");
            let focused = panel.memory(|m| m.focused()).unwrap();
            let field = panel.read_response(focused).unwrap().rect;
            assert!(
                field.height() < 50. && (field.center().y - at.y).abs() < 40.,
                "{field:?}"
            );
            if let Some(text) = typed {
                draw(&mut doc, vec![egui::Event::Text(text.into())]);
            }
            draw(
                &mut doc,
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            if typed.is_none() {
                assert_eq!(doc.feature_formula(pad, "/Pad/length"), Some("2 * 5 mm"));
            }
        }
        assert!(doc.feature_formula(pad, "/Pad/length").is_none());
        let value = doc
            .get_feature_data(pad)
            .unwrap()
            .pointer("/Pad/length")
            .unwrap()
            .as_f64()
            .unwrap();
        assert!((value - 25.4).abs() < 1e-5, "{value}");
    }

    /// A formula typed into a field goes to the feature and leaves its
    /// number; a number typed over a formula takes the formula away; the
    /// pointer on a failing edge's row lights that edge.
    #[test]
    fn formulas_and_values_from_the_panel_reach_the_feature() {
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let length =
            |doc: &Document| match DesignFeature::from_json(doc.get_feature_data(id).unwrap()) {
                Ok(DesignFeature::Pad { length, .. }) => length,
                _ => panic!("a pad"),
            };
        let mut ctx = WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        let widgets = wb.task_widgets(&mut ctx, id);
        let wid = widget_id(&widgets, "Length").unwrap();
        let bind = match bench_api::walk_widgets(&widgets)
            .into_iter()
            .find(|w| w.id() == Some(wid.as_str()))
        {
            Some(Widget::Quantity(q)) => q.bind.clone().expect("the length takes formulas"),
            other => panic!("{other:?}"),
        };
        let key = bind.key.clone();
        let typed = |formula: Option<&str>, value: f64| {
            let mut out = bench_panel::PanelOutput::default();
            out.events = vec![PanelEvent::Number {
                id: wid.clone(),
                value,
            }];
            out.formulas = vec![bench_panel::FormulaSet {
                id: wid.clone(),
                bind: bind.clone(),
                formula: formula.map(String::from),
            }];
            out
        };
        wb.apply_output(&mut ctx, id, typed(Some("6 mm * 2"), 12.0));
        assert_eq!(ctx.document.feature_formula(id, &key), Some("6 mm * 2"));
        assert_eq!(
            length(ctx.document),
            10.0,
            "the formula's value is not written"
        );
        wb.apply_output(&mut ctx, id, typed(None, 7.0));
        assert_eq!(ctx.document.feature_formula(id, &key), None);
        assert_eq!(length(ctx.document), 7.0);
        let hover = PanelEvent::Hover {
            id: FAILING.into(),
            index: Some(1),
        };
        wb.task_event(&mut ctx, id, &hover);
        assert_eq!(wb.tab.hovered_failing, Some(1));
    }

    #[test]
    fn a_refusal_frames_the_reported_edge_and_only_applies_a_confirmed_fit() {
        let Scene { mut doc, pad, .. } = scene();
        let body = doc.get_feature_meta(pad).unwrap().body;
        let chamfer=serde_json::from_value::<DesignFeature>(serde_json::json!({"Chamfer":{"size":8.0,"size2":4.0,"mode":"TwoDistances","edges":"All"}})).unwrap();
        let id = doc
            .add_feature_in_body(chamfer, "Chamfer".into(), body)
            .unwrap();
        let mut wb = DesignWorkbench::default();
        open(&mut wb, &panel(), &mut doc, id);
        doc.clear_feature_dirty(id);
        let mut refusal = kernel_api::EdgeRefusal {
            failing: vec![kernel_api::FailingEdge {
                points: vec![[2., 5., 1.], [2., 1., 1.]],
                fits: Some(0.8),
                ..Default::default()
            }],
            ..Default::default()
        };
        doc.derived_mut()
            .set_feature_failure(id, "Cannot bevel".into(), refusal.clone());
        assert_eq!(crate::failing::largest_size(&doc, id), None);
        let mut ctx = core_document::testing::ctx(&mut doc);
        ctx.active_document_object = Some(id);
        let seq = ctx.document.mutation_seq();
        crate::failing::show_failed(&mut ctx, id);
        assert_eq!(
            ctx.take_requests(),
            [core_document::HostRequest::FrameBounds {
                min: [2., 1., 1.],
                max: [2., 5., 1.]
            }]
        );
        assert_eq!(seq, ctx.document.mutation_seq());
        refusal.fits = Some(0.5);
        ctx.document
            .derived_mut()
            .set_feature_failure(id, "Cannot bevel".into(), refusal);
        assert_eq!(crate::failing::use_largest(&mut ctx, id).unwrap(), 4.);
        let DesignFeature::Chamfer { size, size2, .. } =
            ctx.document.feature_as::<DesignFeature>(id).unwrap()
        else {
            unreachable!()
        };
        assert_eq!((size, size2), (4., 2.));
        assert_eq!(crate::failing::largest_size(ctx.document, id), None);
    }

    /// A chamfer's sizes, bound to formulas, are lengths above zero: a drag
    /// stops short of zero instead of going negative.
    #[test]
    fn a_chamfer_s_sizes_stop_above_zero() {
        let Scene {
            mut doc,
            pad: pad_id,
            ..
        } = scene();
        let body = doc.get_feature_meta(pad_id).unwrap().body;
        let chamfer = serde_json::from_value::<DesignFeature>(serde_json::json!({
            "Chamfer": {"size": 1.0, "size2": 2.0, "mode": "TwoDistances", "edges": "All"}
        }))
        .unwrap();
        let id = doc
            .add_feature_in_body(chamfer, "Chamfer".into(), body)
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let mut ctx = WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        let widgets = wb.task_widgets(&mut ctx, id);
        let sizes: Vec<_> = bench_api::walk_widgets(&widgets)
            .into_iter()
            .filter_map(|w| match w {
                Widget::Quantity(q) if q.label.starts_with("Size") => Some(q.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(sizes.len(), 2, "both sizes shown");
        for size in sizes {
            assert!(size.bind.is_some(), "{} takes a formula", size.label);
            assert!(
                size.min.is_some_and(|m| m > 0.0),
                "{}: {:?}",
                size.label,
                size.min
            );
        }
    }

    /// With the largest radius the preview build found, the radius field
    /// and the view's handle stop a drag there, while a typed radius goes
    /// past it (and is refused by the build).
    #[test]
    fn a_fillet_drag_stops_at_the_largest_radius_and_typing_goes_past() {
        let Scene {
            mut doc,
            pad: pad_id,
            ..
        } = scene();
        let body = doc.get_feature_meta(pad_id).unwrap().body;
        let edge = crate::feature::EdgePick {
            point: [5.0, 0.0, 10.0],
            direction: [1.0, 0.0, 0.0],
            faces: [0; 2],
        };
        let fillet = DesignFeature::Fillet {
            radius: 1.0,
            edges: crate::feature::EdgeSel::Edges(vec![edge]),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
            refine: false,
            mode: Default::default(),
            radius2: 0.0,
            flip: false,
            profile: Default::default(),
            rho: 0.5,
            points: Vec::new(),
        };
        let key = crate::build::edge_op(&fillet)
            .unwrap()
            .unwrap()
            .size_limit_key()
            .unwrap();
        let id = doc
            .add_feature_in_body(fillet, "Fillet".into(), body)
            .unwrap();
        let built = kernel_api::SolidBuildResult {
            size_limit: Some(kernel_api::SizeLimit {
                op_index: 0,
                key,
                largest: Some(2.4999),
                sides: None,
                law: Vec::new(),
            }),
            ..Default::default()
        };
        doc.derived_mut().store_size_limit(&[id], &built);
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let mut ctx = WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        let widgets = wb.task_widgets(&mut ctx, id);
        let radius = bench_api::walk_widgets(&widgets)
            .into_iter()
            .find_map(|w| match w {
                Widget::Quantity(q) if q.label == "Radius" => Some(q.clone()),
                _ => None,
            })
            .expect("a radius field");
        assert_eq!(
            radius.drag_max,
            Some(2.49_f32 as f64),
            "down to a hundredth"
        );
        // The handle: a ray far past the edge stops at the limit; the same
        // number typed is kept.
        let eye = glam::Vec3::new(5.0, -50.0, 10.0);
        let handle = crate::handles::handles_of(ctx.document, id, eye, false)
            .pop()
            .unwrap();
        let dragged = handle
            .value_at(glam::Vec3::new(5.0, -30.0, 40.0), glam::Vec3::NEG_Z, 1.0)
            .unwrap();
        assert_eq!(dragged, 2.49);
        assert_eq!(handle.clamped(9.0), 9.0);
        wb.task_event(
            &mut ctx,
            id,
            &PanelEvent::Number {
                id: radius.id,
                value: 9.0,
            },
        );
        let Ok(DesignFeature::Fillet { radius, .. }) =
            DesignFeature::from_json(ctx.document.get_feature_data(id).unwrap())
        else {
            panic!("a fillet");
        };
        assert_eq!(radius, 9.0, "typed, not held to the limit");
    }

    /// A fillet or chamfer of two distances has a handle on each face
    /// beside its edge, running the way the face does and stopping where
    /// that face runs out, whatever the other distance; a new size of
    /// either keeps the limits found.
    #[test]
    fn each_of_two_distances_drags_on_its_own_face_to_its_own_limit() {
        fn edges() -> crate::feature::EdgeSel {
            crate::feature::EdgeSel::Edges(vec![crate::feature::EdgePick {
                point: [5.0, 0.0, 10.0],
                direction: [1.0, 0.0, 0.0],
                faces: [0; 2],
            }])
        }
        let fillet = |radius: f32, radius2: f32| DesignFeature::Fillet {
            radius,
            edges: edges(),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
            refine: false,
            mode: crate::feature::FilletMode::TwoDistances,
            radius2,
            flip: false,
            profile: Default::default(),
            rho: 0.5,
            points: Vec::new(),
        };
        let chamfer = |size: f32, size2: f32| DesignFeature::Chamfer {
            size,
            mode: crate::feature::ChamferMode::TwoDistances,
            size2,
            angle_deg: 45.0,
            flip: false,
            edges: edges(),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
            refine: false,
        };
        type Made = fn(f32, f32) -> DesignFeature;
        let cases: [(Made, [&str; 2]); 2] = [
            (fillet, ["/Fillet/radius", "/Fillet/radius2"]),
            (chamfer, ["/Chamfer/size", "/Chamfer/size2"]),
        ];
        for (made, [first_pointer, second_pointer]) in cases {
            let Scene {
                mut doc,
                pad: pad_id,
                ..
            } = scene();
            let body = doc.get_feature_meta(pad_id).unwrap().body;
            let key = |f: &DesignFeature| {
                crate::build::edge_op(f)
                    .unwrap()
                    .unwrap()
                    .size_limit_key()
                    .unwrap()
            };
            let first = made(1.0, 1.0);
            let id = doc
                .add_feature_in_body(first.clone(), "Dress-up".into(), body)
                .unwrap();
            let side = |direction, largest| kernel_api::RoundSide { direction, largest };
            let built = kernel_api::SolidBuildResult {
                size_limit: Some(kernel_api::SizeLimit {
                    op_index: 0,
                    key: key(&first),
                    largest: Some(3.0),
                    sides: Some(kernel_api::RoundSides {
                        at: [5.0, 0.0, 10.0],
                        sides: [
                            side([0.0, 1.0, 0.0], Some(3.0)),
                            side([0.0, 0.0, -1.0], Some(7.0)),
                        ],
                    }),
                    law: Vec::new(),
                }),
                ..Default::default()
            };
            doc.derived_mut().store_size_limit(&[id], &built);
            let moved = made(2.5, 6.0);
            assert_eq!(key(&moved), key(&first), "the limits hold for any sizes");
            doc.update_feature_data(id, moved.to_json()).unwrap();
            let eye = glam::Vec3::new(5.0, -50.0, 50.0);
            let found: Vec<(String, [f32; 3], f32, f32)> =
                crate::handles::handles_of(&doc, id, eye, false)
                    .iter()
                    .map(|h| match h.shape {
                        crate::handles::Shape::Line { dir, .. } => {
                            (h.pointer.clone(), dir.to_array(), h.value, h.stop)
                        }
                        _ => panic!("a line handle"),
                    })
                    .collect();
            assert_eq!(
                found,
                vec![
                    (first_pointer.into(), [0.0, 1.0, 0.0], 2.5, 3.0),
                    (second_pointer.into(), [0.0, 0.0, -1.0], 6.0, 7.0),
                ]
            );
        }
    }

    /// The body menu's Split makes two pieces, hides the body and opens
    /// the first piece's task; Cancel takes the pieces away and shows the
    /// body again, Done keeps them.
    #[test]
    fn a_split_from_the_body_menu_is_taken_back_by_cancel() {
        for accept in [false, true] {
            let mut doc = Document::new("t");
            let body = doc.create_body(Some("Plate".into()));
            doc.derived_mut()
                .set_imported_brep_data(body, b"ogeom".to_vec(), Vec::new());
            let hidden =
                |doc: &Document| doc.bodies().iter().find(|b| b.id == body).unwrap().hidden;
            let split = |doc: &mut Document| {
                let mut wb = DesignWorkbench::default();
                let active = {
                    let mut ctx =
                        WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
                    let scope = core_document::MenuScope::TreeBody(body);
                    assert!(wb.on_command(crate::SPLIT, &scope, &mut ctx));
                    ctx.active_document_object
                };
                assert_eq!((doc.bodies().len(), hidden(doc)), (3, true));
                let panel = panel();
                let ask = |accept, cancel| TaskRequest { accept, cancel };
                frame(&mut wb, &panel, doc, active, ask(false, false), Vec::new());
                assert!(wb.tab.task.as_ref().is_some_and(|t| t.pieces.len() == 2));
                frame(
                    &mut wb,
                    &panel,
                    doc,
                    active,
                    ask(accept, !accept),
                    Vec::new(),
                );
            };
            if accept {
                split(&mut doc);
                assert_eq!((doc.bodies().len(), hidden(&doc)), (3, true));
            } else {
                core_document::history::assert_cancel_takes_back(&mut doc, split);
            }
        }
    }

    /// A double click on `id`'s row: the bench is asked to edit it, and
    /// the panel draws with it selected.
    fn open(
        wb: &mut DesignWorkbench,
        panel: &egui::Context,
        doc: &mut Document,
        id: FeatureId,
    ) -> TaskOutcome {
        {
            let mut ctx = WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
            ctx.active_document_object = Some(id);
            core_document::BenchFeatures::edit_feature(wb, &mut ctx, id);
        }
        frame(wb, panel, doc, Some(id), OPEN, vec![])
    }

    /// Text's mode and how it lies on the face are rows of icon buttons:
    /// a click sets what it lights, and the lit way clicked again lays
    /// the text flat.
    #[test]
    fn text_on_a_face_sets_its_mode_and_wrap_with_icon_buttons() {
        let Scene { mut doc, first, .. } = scene();
        let body = doc.get_feature_meta(first).and_then(|n| n.body);
        let id = doc
            .add_feature_in_body(
                DesignFeature::Text {
                    sketch: first,
                    faces: Vec::new(),
                    mode: kernel_api::ProjectMode::Emboss,
                    height: 0.6,
                    wrap: true,
                    tight_wrap_bounds: true,
                    text: "AB".into(),
                    font: sketch_model::text::DEFAULT_FONT.into(),
                    size: 5.0,
                    spacing: 0.0,
                    angle: 0.0,
                    across: 0.0,
                    up: 0.0,
                    along: false,
                    full_turn: false,
                    radius: 10.0,
                },
                "Text".to_string(),
                body,
            )
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let click = |wb: &mut DesignWorkbench, doc: &mut Document, row: &str, n: usize| {
            let mut ctx = WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
            ctx.active_document_object = Some(id);
            let widgets = wb.task_widgets(&mut ctx, id);
            let button = bench_api::walk_widgets(&widgets)
                .into_iter()
                .find_map(|w| match w {
                    Widget::Toggles(t) if t.label == row => Some(t.buttons[n].id.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {row}"));
            wb.task_event(&mut ctx, id, &PanelEvent::Button { id: button });
            match DesignFeature::from_json(doc.get_feature_data(id).unwrap()).unwrap() {
                DesignFeature::Text {
                    mode,
                    wrap,
                    along,
                    full_turn,
                    ..
                } => (mode, wrap, along, full_turn),
                _ => unreachable!(),
            }
        };
        use kernel_api::ProjectMode::{Deboss, Split};
        assert_eq!(click(&mut wb, &mut doc, "Mode", 1).0, Deboss);
        assert_eq!(
            click(&mut wb, &mut doc, "Wrap", 1),
            (Deboss, true, true, false)
        );
        assert_eq!(
            click(&mut wb, &mut doc, "Wrap", 2),
            (Deboss, true, false, true)
        );
        assert_eq!(
            click(&mut wb, &mut doc, "Wrap", 2),
            (Deboss, false, false, false)
        );
        assert_eq!(click(&mut wb, &mut doc, "Mode", 2).0, Split);
    }

    #[test]
    fn loft_profile_replacement_and_reorder_keep_the_remaining_sections() {
        use crate::feature::LoftSection::Feature;
        let Scene {
            mut doc,
            first,
            second,
            ..
        } = scene();
        let body = doc.get_feature_meta(first).unwrap().body;
        let extra = doc
            .add_feature_in_body(rect_sketch(), "Middle".into(), body)
            .unwrap();
        let spare = doc
            .add_feature_in_body(rect_sketch(), "Spare".into(), body)
            .unwrap();
        let id = doc
            .add_feature_in_body(
                DesignFeature::Loft {
                    sections: vec![Feature(first), Feature(second), Feature(extra)],
                    ruled: true,
                    closed: false,
                    start: Default::default(),
                    end: Default::default(),
                    subtractive: false,
                    keep_inside: false,
                    refine: false,
                    boolean_tolerance: None,
                },
                "Loft".into(),
                body,
            )
            .unwrap();
        let mut wb = DesignWorkbench::default();
        open(&mut wb, &panel(), &mut doc, id);
        let mut ctx = core_document::testing::ctx(&mut doc);
        ctx.active_document_object = Some(id);
        wb.task_event(
            &mut ctx,
            id,
            &PanelEvent::Choice {
                id: "Replace 1".into(),
                index: 0,
            },
        );
        wb.task_event(
            &mut ctx,
            id,
            &PanelEvent::Button {
                id: "Sections:up:1".into(),
            },
        );
        let DesignFeature::Loft {
            sections, ruled, ..
        } = ctx.document.feature_as::<DesignFeature>(id).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(sections, [Feature(second), Feature(spare), Feature(extra)]);
        assert!(ruled);
    }

    /// A loft's start set tangent to a face takes no face until one is
    /// picked; "Use selected face" then takes the picked face, as the
    /// kernel's probe finds it, and the strength typed stays with it.
    #[test]
    fn a_lofts_start_takes_a_picked_face_to_be_tangent_to() {
        use kernel_api::{FaceProbe, LoftEnd};
        let Scene {
            mut doc,
            first,
            second,
            ..
        } = scene();
        let body = doc.get_feature_meta(first).and_then(|n| n.body);
        let id = doc
            .add_feature_in_body(
                DesignFeature::Loft {
                    keep_inside: false,
                    sections: vec![
                        crate::feature::LoftSection::Feature(first),
                        crate::feature::LoftSection::Feature(second),
                    ],
                    ruled: false,
                    closed: false,
                    start: LoftEnd::Free,
                    end: LoftEnd::Free,
                    subtractive: false,
                    refine: false,
                    boolean_tolerance: None,
                },
                "Loft".to_string(),
                body,
            )
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let wall = core_document::FaceRef {
            point: [10.0, 2.0, 5.0],
            normal: [1.0, 0.0, 0.0],
            surface: None,
            name: 3,
        };
        let edit = |wb: &mut DesignWorkbench,
                    doc: &mut Document,
                    picked: Option<core_document::FaceRef>,
                    named: &str,
                    event: fn(String) -> PanelEvent| {
            let mut ctx = WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
            ctx.active_document_object = Some(id);
            ctx.selected_face = picked;
            let widgets = wb.task_widgets(&mut ctx, id);
            let wid = widget_id(&widgets, named).unwrap_or_else(|| panic!("no {named}"));
            wb.task_event(&mut ctx, id, &event(wid));
            match DesignFeature::from_json(doc.get_feature_data(id).unwrap()).unwrap() {
                DesignFeature::Loft { start, .. } => start,
                _ => unreachable!(),
            }
        };
        assert_eq!(
            edit(&mut wb, &mut doc, None, "Start", |id| PanelEvent::Choice {
                id,
                index: 3
            }),
            LoftEnd::Tangent {
                face: None,
                strength: 1.0
            }
        );
        let picked = edit(&mut wb, &mut doc, Some(wall), "Use selected face", |id| {
            PanelEvent::Button { id }
        });
        let wall_probe = FaceProbe {
            point: [10.0, 2.0, 5.0],
            normal: [1.0, 0.0, 0.0],
            name: 3,
        };
        assert_eq!(
            picked,
            LoftEnd::Tangent {
                face: Some(wall_probe),
                strength: 1.0
            }
        );
        assert_eq!(
            edit(&mut wb, &mut doc, None, "Start strength", |id| {
                PanelEvent::Number { id, value: 0.5 }
            }),
            LoftEnd::Tangent {
                face: Some(wall_probe),
                strength: 0.5
            }
        );
    }

    /// Selecting a feature opens nothing; asking to edit it does, and
    /// accepting leaves it selected, out of its task.
    #[test]
    fn a_selected_feature_opens_only_when_asked_to_edit() {
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        {
            let mut ctx = core_document::testing::ctx(&mut doc);
            ctx.active_document_object = Some(id);
            assert!(wb.task_info(&ctx).is_none(), "selected, not edited");
        }
        frame(&mut wb, &panel, &mut doc, Some(id), OPEN, vec![]);
        assert!(wb.tab.task.is_none());

        open(&mut wb, &panel, &mut doc, id);
        assert_eq!(wb.tab.task.as_ref().map(|t| t.feature), Some(id));

        let mut ctx = WorkbenchRuntimeContext::new(&mut doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        let mut outcome = TaskOutcome::Open;
        let mut output = panel.run_ui(egui::RawInput::default(), |ui| {
            outcome = wb.draw_task_panel(ui, &mut ctx, OK);
        });
        output.textures_delta.clear();
        assert!(matches!(outcome, TaskOutcome::Accepted { .. }));
        assert_eq!(ctx.active_document_object, Some(id), "still selected");
        assert!(wb.tab.task.is_none());
        let again = wb.task_info(&ctx);
        assert!(again.is_none(), "accepting does not reopen it");
    }

    const OPEN: TaskRequest = TaskRequest {
        accept: false,
        cancel: false,
    };
    const OK: TaskRequest = TaskRequest {
        accept: true,
        cancel: false,
    };
    const CANCEL: TaskRequest = TaskRequest {
        accept: false,
        cancel: true,
    };

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// An edit the panel makes, written as its fields write it.
    fn edit(wb: &mut DesignWorkbench, doc: &mut Document, id: FeatureId, to: DesignFeature) {
        let before = DesignFeature::from_json(doc.get_feature_data(id).unwrap()).unwrap();
        let mut ctx = WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        wb.apply_part_edit(&mut ctx, id, &before.dependencies(), before.sketch(), &to);
    }

    /// The open pad's end carries a handle; dragging it sets the length.
    #[test]
    fn dragging_the_pad_handle_sets_its_length() {
        use core_document::{MouseButton, WorkbenchInputEvent as E};
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);

        let eye = glam::Vec3::new(60.0, -60.0, 30.0);
        let view = glam::camera::rh::view::look_at_mat4(
            eye,
            glam::Vec3::new(5.0, 2.5, 5.0),
            glam::Vec3::Z,
        );
        let proj = glam::camera::rh::proj::directx::perspective(0.8, 800.0 / 600.0, 0.1, 1000.0);
        let mut ctx = WorkbenchRuntimeContext::new(
            &mut doc,
            eye.to_array(),
            [5.0, 2.5, 5.0],
            (0, 0, 800, 600),
        );
        ctx.view_proj = Some((proj * view).to_cols_array_2d());

        let handle = wb
            .handles(&ctx)
            .into_iter()
            .find(|h| h.label == "Length")
            .expect("the pad offers a handle");
        assert!((handle.position() - glam::Vec3::new(5.0, 2.5, 10.0)).length() < 1e-4);
        let at = ctx.world_to_viewport([5.0, 2.5, 10.0]).unwrap();
        let to = ctx.world_to_viewport([5.0, 2.5, 17.0]).unwrap();
        let far = ctx.world_to_viewport([40.0, 2.5, 10.0]).unwrap();

        let press = |pos| E::MousePress {
            button: MouseButton::Left,
            viewport_pos: pos,
        };
        assert!(
            !wb.on_input(&press(far), None, &mut ctx).consumed,
            "away from it"
        );
        let release = E::MouseRelease {
            button: MouseButton::Left,
            viewport_pos: to,
        };
        let length = |ctx: &WorkbenchRuntimeContext| {
            let data = ctx.document.get_feature_data(id).unwrap();
            let DesignFeature::Pad { length, .. } = DesignFeature::from_json(data).unwrap() else {
                panic!()
            };
            length
        };
        type End = fn(&mut DesignWorkbench, &mut WorkbenchRuntimeContext, &E);
        // Each ending of a drag to 17 mm, and the length it leaves: the
        // release keeps it, Escape and a cancel (focus lost, the tab put
        // away) put back the press's 10 mm.
        let ends: [(&str, End, f32); 3] = [
            (
                "Escape",
                |wb, ctx, _| {
                    let escape = E::KeyPress {
                        key: core_document::KeyCode::Escape,
                    };
                    assert!(wb.on_input(&escape, None, ctx).consumed);
                },
                10.0,
            ),
            ("cancel", |wb, ctx, _| wb.cancel_pointer_gesture(ctx), 10.0),
            (
                "release",
                |wb, ctx, release| assert!(wb.on_input(release, None, ctx).consumed),
                17.0,
            ),
        ];
        for (name, end, left) in ends {
            assert!(wb.on_input(&press(at), None, &mut ctx).consumed, "{name}");
            assert!(
                wb.on_input(&E::MouseMove { viewport_pos: to }, None, &mut ctx)
                    .consumed
            );
            assert!((length(&ctx) - 17.0).abs() < 0.051, "{name}");
            end(&mut wb, &mut ctx, &release);
            // Moves after the end take nothing, and the release is no
            // drag's.
            let past = E::MouseMove { viewport_pos: far };
            assert!(!wb.on_input(&past, None, &mut ctx).consumed, "{name}");
            assert!(!wb.on_input(&release, None, &mut ctx).consumed, "{name}");
            assert!(wb.tab.held.is_none(), "{name}");
            let length = length(&ctx);
            assert!((length - left).abs() < 0.051, "{name}: {length}");
        }
    }

    /// The handle being edited is lit: the one held, the one whose value
    /// is typed past its release, or the one whose field in the panel
    /// holds the keyboard.
    #[test]
    fn the_handle_being_edited_is_lit() {
        use core_document::{KeyCode, WorkbenchInputEvent as E};
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        let mut wb = DesignWorkbench::default();
        open(&mut wb, &panel(), &mut doc, id);
        let mut ctx =
            WorkbenchRuntimeContext::new(&mut doc, [60.0, -60.0, 30.0], [5.0; 3], (0, 0, 800, 600));
        let handles = wb.handles(&ctx);
        let length = handles.iter().find(|h| h.label == "Length").unwrap();
        let lit = |wb: &DesignWorkbench| -> Vec<String> {
            let lit = handles.iter().filter(|h| wb.is_lit(h));
            lit.map(|h| h.label.clone()).collect()
        };
        // Typed for the held handle, it stays lit past the release.
        wb.tab.held = Some(length.clone());
        wb.on_input(&E::Text { text: "1".into() }, None, &mut ctx);
        wb.tab.held = None;
        assert_eq!(lit(&wb), ["Length"]);
        let escape = E::KeyPress {
            key: KeyCode::Escape,
        };
        wb.on_input(&escape, None, &mut ctx);
        assert!(lit(&wb).is_empty());
        // Its field edited in the panel lights it too.
        let widgets = wb.task_widgets(&mut ctx, id);
        let field = bench_api::walk_widgets(&widgets)
            .into_iter()
            .find_map(|w| match w {
                Widget::Quantity(q) if q.bind.as_ref().is_some_and(|b| b.key == length.pointer) => {
                    Some(q.id.clone())
                }
                _ => None,
            })
            .unwrap();
        let typed = PanelEvent::Number {
            id: field,
            value: 12.0,
        };
        wb.task_event(&mut ctx, id, &typed);
        assert!(lit(&wb).is_empty(), "a value set lights nothing");
        // Its field in the panel lights it while the keyboard is in it.
        let panel = panel();
        let tab = || {
            let key = |pressed| egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            vec![key(true), key(false)]
        };
        let mut walked = Vec::new();
        for _ in 0..12 {
            frame(&mut wb, &panel, &mut doc, Some(id), OPEN, tab());
            frame(&mut wb, &panel, &mut doc, Some(id), OPEN, vec![]);
            walked.push(lit(&wb));
        }
        // One at a time, and only while its field holds the keyboard.
        assert!(walked.iter().all(|l| l.len() <= 1), "{walked:?}");
        let at = walked.iter().position(|l| l == &["Length"]);
        let at = at.unwrap_or_else(|| panic!("{walked:?}"));
        assert!(walked[at + 1].is_empty(), "{walked:?}");
        assert!(walked[at + 1..].iter().any(|l| !l.is_empty()), "{walked:?}");
    }

    /// Digits typed while the pad's handle is held set its length on
    /// Enter, and text that is no number sets its formula.
    #[test]
    fn typing_on_a_held_handle_sets_its_number_or_formula() {
        use core_document::{KeyCode, WorkbenchInputEvent as E};
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let mut ctx =
            WorkbenchRuntimeContext::new(&mut doc, [60.0, -60.0, 30.0], [5.0; 3], (0, 0, 800, 600));
        let length = wb
            .handles(&ctx)
            .into_iter()
            .find(|h| h.label == "Length")
            .unwrap();
        let take = |wb: &mut DesignWorkbench, ctx: &mut WorkbenchRuntimeContext, text: &str| {
            wb.tab.held = Some(length.clone());
            assert!(wb.takes_numeric_input());
            for c in text.chars() {
                wb.on_input(
                    &E::Text {
                        text: c.to_string(),
                    },
                    None,
                    ctx,
                );
            }
            wb.tab.held = None;
            assert!(
                wb.takes_text_input(),
                "the field stays open past the release"
            );
            wb.on_input(
                &E::KeyPress {
                    key: KeyCode::Enter,
                },
                None,
                ctx,
            );
        };
        take(&mut wb, &mut ctx, "12.5");
        let DesignFeature::Pad { length: set, .. } =
            DesignFeature::from_json(ctx.document.get_feature_data(id).unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(set, 12.5);
        take(&mut wb, &mut ctx, "2*4");
        let formulas = &ctx.document.get_feature_meta(id).unwrap().formulas;
        assert_eq!(
            formulas.values().next().map(String::as_str),
            Some("2*4"),
            "{formulas:?}"
        );
    }
    /// The pad's length dragged near a flat face square to its way lands
    /// on the face, lit while it holds; with Alt it drags past.
    #[test]
    fn a_dragged_pad_length_snaps_to_a_parallel_face() {
        use core_document::{MouseButton, WorkbenchInputEvent as E};
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        // Another body with a flat top at z = 17.3, off to the side.
        let other = doc.create_body(None);
        let top = kernel_api::TriMesh {
            positions: vec![[30.0, 0.0, 17.3], [40.0, 0.0, 17.3], [30.0, 10.0, 17.3]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            indices: vec![0, 1, 2],
            faces: vec![0],
            face_surfaces: vec![kernel_api::FaceSurface::Plane {
                origin: [30.0, 0.0, 17.3],
                normal: [0.0, 0.0, 1.0],
            }],
            ..Default::default()
        };
        doc.derived_mut().set_imported_geometry(
            other,
            core_document::ImportedGeometry {
                mesh: std::sync::Arc::new(top),
                source_asset: None,
                revision: 0,
                bounds_mm: None,
                brep_blob_path: None,
                mesh_path: None,
                face_colors_path: None,
                health: None,
            },
        );
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        let eye = glam::Vec3::new(60.0, -60.0, 30.0);
        let view = glam::camera::rh::view::look_at_mat4(
            eye,
            glam::Vec3::new(5.0, 2.5, 5.0),
            glam::Vec3::Z,
        );
        let proj = glam::camera::rh::proj::directx::perspective(0.8, 800.0 / 600.0, 0.1, 1000.0);
        let length_after = |wb: &mut DesignWorkbench, doc: &mut Document, alt: bool| {
            let mut ctx = WorkbenchRuntimeContext::new(
                doc,
                eye.to_array(),
                [5.0, 2.5, 5.0],
                (0, 0, 800, 600),
            );
            ctx.view_proj = Some((proj * view).to_cols_array_2d());
            ctx.alt_down = alt;
            let handle = wb
                .handles(&ctx)
                .into_iter()
                .find(|h| h.label == "Length")
                .unwrap();
            let at = ctx.world_to_viewport(handle.position().to_array()).unwrap();
            let near = ctx.world_to_viewport([5.0, 2.5, 17.1]).unwrap();
            let press = E::MousePress {
                button: MouseButton::Left,
                viewport_pos: at,
            };
            assert!(wb.on_input(&press, None, &mut ctx).consumed);
            wb.on_input(&E::MouseMove { viewport_pos: near }, None, &mut ctx);
            let lit = wb.tab.snapped.is_some();
            let release = E::MouseRelease {
                button: MouseButton::Left,
                viewport_pos: near,
            };
            wb.on_input(&release, None, &mut ctx);
            let DesignFeature::Pad { length, .. } =
                DesignFeature::from_json(ctx.document.get_feature_data(id).unwrap()).unwrap()
            else {
                panic!()
            };
            (length, lit)
        };
        let (snapped, lit) = length_after(&mut wb, &mut doc, false);
        assert!((snapped - 17.3).abs() < 1e-4 && lit, "{snapped}");
        let (free, lit) = length_after(&mut wb, &mut doc, true);
        assert!((free - 17.3).abs() > 0.05 && !lit, "{free}");
    }

    /// With a pad's task open on two crossing circles, a click on the lens
    /// takes it alone and Ctrl+click adds a crescent; a click off the
    /// circles goes on to pick as any click.
    #[test]
    fn clicking_regions_in_the_view_chooses_what_the_pad_takes() {
        use core_document::{MouseButton, WorkbenchInputEvent as E};
        use sketch_model::sketch::Circle;
        let mut sketch = Sketch::new("venn");
        for x in [0.0, 10.0] {
            let c = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, 0.0))));
            sketch.add_geometry(GeometryElement::Circle(Circle::new(c, 10.0)));
        }
        let plane = sketch.plane;
        let regions = sketch_model::profile::regions(&sketch).unwrap();
        let name_at = |x: f64| {
            regions
                .iter()
                .find(|r| (r.inside[0] - x).abs() < 3.0)
                .map(|r| r.name.clone())
                .expect("a region there")
        };
        let (left, lens) = (name_at(-5.0), name_at(5.0));
        let mut doc = Document::new("t");
        let body = doc.create_body(None);
        let sketch_id = doc
            .add_feature_in_body(
                SketchFeature::new(sketch, plane),
                "Sketch".into(),
                Some(body),
            )
            .unwrap();
        let id = doc
            .add_feature_in_body(pad(sketch_id, 2.0), "Pad".into(), Some(body))
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);

        let eye = glam::Vec3::new(5.0, -40.0, 80.0);
        let view = glam::camera::rh::view::look_at_mat4(
            eye,
            glam::Vec3::new(5.0, 0.0, 0.0),
            glam::Vec3::Z,
        );
        let proj = glam::camera::rh::proj::directx::perspective(0.8, 800.0 / 600.0, 0.1, 1000.0);
        let mut ctx = WorkbenchRuntimeContext::new(
            &mut doc,
            eye.to_array(),
            [5.0, 0.0, 0.0],
            (0, 0, 800, 600),
        );
        ctx.view_proj = Some((proj * view).to_cols_array_2d());
        let press = |ctx: &WorkbenchRuntimeContext, at: [f32; 3]| E::MousePress {
            button: MouseButton::Left,
            viewport_pos: ctx.world_to_viewport(at).unwrap(),
        };
        let taken = |ctx: &WorkbenchRuntimeContext| {
            DesignFeature::from_json(ctx.document.get_feature_data(id).unwrap())
                .unwrap()
                .regions()
                .to_vec()
        };

        let event = press(&ctx, [5.0, 6.0, 0.0]);
        assert!(wb.on_input(&event, None, &mut ctx).consumed);
        assert_eq!(taken(&ctx), vec![lens.clone()], "the lens alone");
        ctx.ctrl_down = true;
        let event = press(&ctx, [-6.0, 0.0, 0.0]);
        assert!(wb.on_input(&event, None, &mut ctx).consumed);
        let mut both = taken(&ctx);
        both.sort();
        let mut expected = vec![lens, left];
        expected.sort();
        assert_eq!(both, expected, "the crescent added");
        ctx.ctrl_down = false;
        let event = press(&ctx, [30.0, 0.0, 0.0]);
        assert!(
            !wb.on_input(&event, None, &mut ctx).consumed,
            "off the circles"
        );
    }

    /// Cancel puts back everything the task changed: the data and what it
    /// depends on, the formulas, the name and the sketches it hid or showed.
    #[test]
    fn cancel_restores_formulas_name_and_sketch_visibility() {
        let Scene {
            mut doc,
            first,
            second,
            pad: id,
            ..
        } = scene();
        doc.set_feature_visible(second, true);
        doc.set_feature_formula(id, "/Pad/length", Some("4 mm".into()))
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        core_document::history::assert_cancel_takes_back(&mut doc, |doc| {
            doc.rename_feature(id, "Renamed").unwrap();
            doc.set_feature_formula(id, "/Pad/length", None).unwrap();
            doc.set_feature_formula(id, "/Pad/taper_deg", Some("2 deg".into()))
                .unwrap();
            edit(&mut wb, doc, id, pad(second, 7.0));
            assert!(doc.get_feature_meta(first).unwrap().visible);
            assert!(!doc.get_feature_meta(second).unwrap().visible);
            let outcome = frame(&mut wb, &panel, doc, Some(id), CANCEL, vec![]);
            assert_eq!(outcome, TaskOutcome::Cancelled);
        });
    }

    /// A whole-body mirror given an original in its task and cancelled
    /// reads nothing again: what it depends on follows its data back.
    #[test]
    fn cancel_leaves_a_whole_body_mirror_reading_nothing() {
        let Scene { mut doc, pad, .. } = scene();
        let body = doc.get_feature_meta(pad).unwrap().body;
        let mirror = |originals| DesignFeature::Mirrored {
            originals,
            plane: crate::feature::MirrorPlane::YZ,
            refine: false,
            boolean_tolerance: None,
            skipped: Vec::new(),
        };
        let id = doc
            .add_feature_in_body(mirror(Vec::new()), "Mirrored".into(), body)
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        open(&mut wb, &panel, &mut doc, id);
        core_document::history::assert_cancel_takes_back(&mut doc, |doc| {
            edit(&mut wb, doc, id, mirror(vec![pad]));
            assert_eq!(doc.feature_tree().dependencies(id), vec![pad]);
            let outcome = frame(&mut wb, &panel, doc, Some(id), CANCEL, vec![]);
            assert_eq!(outcome, TaskOutcome::Cancelled);
        });
        assert!(doc.feature_tree().dependencies(id).is_empty());
    }

    /// A pad the tool makes from an outline that stops just short closes
    /// it, and says so; Cancel takes the pad away and puts the gap back.
    #[test]
    fn a_tool_made_pad_closes_its_outline_and_cancel_opens_it_again() {
        use sketch_model::sketch::{GeometryElement, Line, Point, Vec2D};
        let mut gapped = rect_sketch();
        let start = gapped
            .sketch
            .add_geometry(GeometryElement::Point(Point::new(Vec2D::new(0.0, 0.05))));
        // The last side, from the top left corner down, ends 0.05 short.
        let corners: Vec<_> = gapped
            .sketch
            .geometry
            .iter()
            .filter_map(|g| match g {
                GeometryElement::Point(p) if p.id != start => Some(p.id),
                _ => None,
            })
            .collect();
        gapped.sketch.geometry.retain(|g| !matches!(g, GeometryElement::Line(l) if l.end == corners[0] && l.start == corners[3]));
        gapped
            .sketch
            .add_geometry(GeometryElement::Line(Line::new(corners[3], start)));
        assert!(!sketch_model::profile::loose_ends(&gapped.sketch).is_empty());

        let mut doc = Document::new("t");
        let body = doc.create_body(None);
        let sketch = doc
            .add_feature_in_body(gapped, "Sketch".into(), Some(body))
            .unwrap();
        let mut wb = DesignWorkbench::default();
        let panel = panel();
        let closed = |doc: &Document| {
            let data = doc.get_feature_data(sketch).unwrap();
            sketch_model::profile::loose_ends(&SketchFeature::from_json(data).unwrap().sketch)
                .is_empty()
        };
        core_document::history::assert_cancel_takes_back(&mut doc, |doc| {
            let made = {
                let mut ctx =
                    WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
                ctx.active_document_object = Some(sketch);
                wb.insert_feature(&mut ctx, "design.pad");
                ctx.active_document_object.unwrap()
            };
            assert!(closed(doc), "the tool closed the outline");
            frame(&mut wb, &panel, doc, Some(made), OPEN, vec![]);
            assert!(
                wb.tab.task.as_ref().unwrap().repaired.is_some(),
                "the task says what it joined"
            );
            let outcome = frame(&mut wb, &panel, doc, Some(made), CANCEL, vec![]);
            assert_eq!(outcome, TaskOutcome::Cancelled);
        });
        assert!(!closed(&doc), "the gap is back");
    }

    /// With the live preview off an edit waits, and however the task is
    /// accepted (OK, deselecting, selecting another feature) it rebuilds.
    #[test]
    fn every_accept_rebuilds_with_the_live_preview_off() {
        for how in ["OK", "deselected", "another selected"] {
            let Scene {
                mut doc,
                first,
                pad: id,
                other_pad,
                ..
            } = scene();
            let mut wb = DesignWorkbench::default();
            wb.options.update_while_editing = false;
            let panel = panel();
            open(&mut wb, &panel, &mut doc, id);
            edit(&mut wb, &mut doc, id, pad(first, 12.0));
            assert!(!doc.get_feature_meta(id).unwrap().dirty, "{how}: waits");

            let (active, request) = match how {
                "OK" => (Some(id), OK),
                "deselected" => (None, OPEN),
                _ => (Some(other_pad), OPEN),
            };
            let outcome = frame(&mut wb, &panel, &mut doc, active, request, vec![]);
            assert!(
                matches!(outcome, TaskOutcome::Accepted { .. }),
                "{how}: {outcome:?}"
            );
            assert!(doc.get_feature_meta(id).unwrap().dirty, "{how}: rebuilds");
        }
    }

    /// The Name field keeps what is typed; leaving it with Enter or
    /// accepting the task applies it, Esc drops it.
    #[test]
    fn a_typed_name_applies_on_enter_or_accept_and_esc_drops_it() {
        let typed = |finish: Vec<egui::Event>, request: TaskRequest| {
            let Scene {
                mut doc, pad: id, ..
            } = scene();
            let mut wb = DesignWorkbench::default();
            let panel = panel();
            open(&mut wb, &panel, &mut doc, id);
            panel.memory_mut(|m| m.request_focus(name_field_id()));
            for text in ["X", "Y"] {
                let events = vec![egui::Event::Text(text.into())];
                frame(&mut wb, &panel, &mut doc, Some(id), OPEN, events);
            }
            assert_eq!(
                doc.get_feature_meta(id).unwrap().name,
                "Pad",
                "nothing applies while typing"
            );
            frame(&mut wb, &panel, &mut doc, Some(id), request, finish);
            doc.get_feature_meta(id).unwrap().name.clone()
        };
        assert_eq!(typed(vec![key(egui::Key::Enter)], OPEN), "PadXY");
        assert_eq!(typed(vec![key(egui::Key::Escape)], OPEN), "Pad");
        assert_eq!(typed(vec![], OK), "PadXY");
    }

    /// A feature failing on a converted solid still in facets says to
    /// refine it: cancel and refine when it is the body's first feature,
    /// clear the features first otherwise; any other body gets no hint.
    #[test]
    fn a_failure_on_a_faceted_body_says_to_refine_it() {
        let mut doc = Document::new("t");
        let body = doc.create_body(Some("Part".into()));
        let geometry = |faceted: bool| core_document::ImportedGeometry {
            health: Some(kernel_api::ShapeHealth {
                faceted,
                ..Default::default()
            }),
            ..bare_geometry(Some(uuid::Uuid::new_v4()))
        };
        let sketch = doc
            .add_feature_in_body(rect_sketch(), "Sketch".into(), Some(body))
            .unwrap();
        let first = doc
            .add_feature_in_body(pad(sketch, 10.0), "Pad".into(), Some(body))
            .unwrap();

        doc.derived_mut()
            .set_imported_geometry(body, geometry(false));
        assert_eq!(faceted_hint(&doc, body, first), None);

        doc.derived_mut()
            .set_imported_geometry(body, geometry(true));
        let hint = faceted_hint(&doc, body, first).expect("a hint");
        assert!(hint.contains("Cancel"), "{hint}");

        let second = doc
            .add_feature_in_body(pad(sketch, 5.0), "Pad001".into(), Some(body))
            .unwrap();
        let hint = faceted_hint(&doc, body, second).expect("a hint");
        assert!(hint.contains("delete them"), "{hint}");
    }

    /// Which of `named` the panel of `id`, opened afresh, declares.
    fn rows_shown<const N: usize>(
        doc: &mut Document,
        id: FeatureId,
        named: [&str; N],
    ) -> [bool; N] {
        let mut wb = DesignWorkbench::default();
        open(&mut wb, &panel(), doc, id);
        let mut ctx = WorkbenchRuntimeContext::new(doc, [0.0; 3], [0.0; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        let widgets = wb.task_widgets(&mut ctx, id);
        named.map(|row| widget_id(&widgets, row).is_some())
    }

    /// Symmetric shows with every end it acts on, through all as well as
    /// a single dimension, and hides the second side there; an end it
    /// does not act on shows the second side instead.
    #[test]
    fn symmetric_shows_with_every_end_it_acts_on() {
        use crate::feature::ExtrudeMode;
        let Scene {
            mut doc, pad: id, ..
        } = scene();
        for (end, want) in [
            (ExtrudeMode::Dimension, [true, false]),
            (ExtrudeMode::ThroughAll, [true, false]),
            (ExtrudeMode::ToLast, [false, true]),
        ] {
            let mut pad = DesignFeature::from_json(doc.get_feature_data(id).unwrap()).unwrap();
            if let DesignFeature::Pad {
                mode, symmetric, ..
            } = &mut pad
            {
                (*mode, *symmetric) = (end, true);
            }
            doc.update_feature_data(id, pad.to_json()).unwrap();
            let shown = rows_shown(&mut doc, id, ["Symmetric to plane", "Second side"]);
            assert_eq!(shown, want, "{end:?}");
        }
    }

    /// A revolution's Midplane splits its angle half each way, so the
    /// panel offers a second angle only with Midplane off.
    #[test]
    fn a_midplane_revolution_offers_no_second_angle() {
        let Scene {
            mut doc, second, ..
        } = scene();
        let body = doc.get_feature_meta(second).and_then(|n| n.body);
        for midplane in [true, false] {
            let revolution = DesignFeature::from_json(&serde_json::json!({"Revolution": {
                "sketch": second.0.to_string(), "angle_deg": 120.0,
                "midplane": midplane, "second_angle_deg": 90.0}}))
            .unwrap();
            let id = doc
                .add_feature_in_body(revolution, "Revolution".into(), body)
                .unwrap();
            let shown = rows_shown(&mut doc, id, ["Midplane", "Second angle", "Angle 2"]);
            assert_eq!(shown, [true, !midplane, !midplane], "midplane {midplane}");
        }
    }
}
