//! An inspection owns only derived answers. The stored sketch stays pickable
//! while one repair is shown, and Apply writes that exact solved copy.
#[cfg(feature = "egui")]
use crate::{SketchFeature, sketch::Vec2D};
use crate::{SketchWorkbench, overlay, sketch::Sketch};
use core_document::{
    FeatureId, InputResult, ScreenSpaceOverlay, SketchPalette, WorkbenchRuntimeContext,
};
use sketch_model::health::{self, Finding, Fix, Report};
#[cfg(feature = "egui")]
use std::sync::Arc;
use std::sync::mpsc;

pub(crate) struct Inspection {
    id: FeatureId,
    seq: u64,
    tolerance: f64,
    pending: Option<mpsc::Receiver<Answer>>,
    report: Option<Report>,
    index: usize,
    preview: Option<Box<Sketch>>,
    note: Option<String>,
}

enum Answer {
    Report(Report),
    #[cfg(feature = "egui")]
    Repair(Result<(Box<Sketch>, String), String>),
}

impl Inspection {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn finding(&self) -> Option<&Finding> {
        self.report.as_ref()?.findings.get(self.index)
    }
    fn run(&mut self, job: impl FnOnce() -> Answer + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.note = None;
        self.preview = None;
        match std::thread::Builder::new()
            .name("printcad-sketch-health".into())
            .spawn(move || {
                let _ = tx.send(job());
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.note = Some(e.to_string()),
        }
    }
    fn receive(&mut self) {
        let Some(rx) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.note = Some("Sketch inspection stopped before finishing.".into())
            }
            Ok(Answer::Report(report)) => {
                self.index = report
                    .findings
                    .iter()
                    .position(|f| f.fix.is_some())
                    .unwrap_or(0);
                self.report = Some(report);
            }
            #[cfg(feature = "egui")]
            Ok(Answer::Repair(result)) => match result {
                Err(reason) => self.note = Some(reason),
                Ok((copy, note)) => {
                    self.preview = Some(copy);
                    self.note = Some(note);
                }
            },
        }
        self.pending = None;
    }

    #[cfg(feature = "egui")]
    pub fn widgets(&self) -> Vec<bench_api::Widget> {
        use bench_api::{ButtonStyle, NoteKind, Select, Widget, panel};
        let mut out = vec![Widget::Heading {
            text: "Sketch health".into(),
        }];
        let mut actions = Vec::new();
        if let Some(report) = &self.report {
            let (kind, summary) = match &report.profile {
                Ok(n) => (
                    NoteKind::Info,
                    format!("Profile available · {n} closed wire(s)"),
                ),
                Err(reason) => (NoteKind::Warning, format!("No profile: {reason}")),
            };
            out.push(panel::note(kind, None, &summary));
            out.push(panel::caption(
                &format!(
                    "Join up to {:.4} mm · Tiny below {:.4} mm²",
                    self.tolerance,
                    self.tolerance * self.tolerance
                ),
                bench_api::Tone::Muted,
                false,
            ));
            if let Some(f) = self.finding() {
                out.push(
                    Select {
                        id: "health.finding".into(),
                        label: "Finding".into(),
                        selected: self.index,
                        options: report
                            .findings
                            .iter()
                            .enumerate()
                            .map(|(i, item)| format!("{} · {}", i + 1, item.label))
                            .collect(),
                        enabled: !self.busy(),
                        ..Default::default()
                    }
                    .into(),
                );
                let role = if f.guide {
                    "Guide · outside the profile"
                } else if report.profile.is_ok() {
                    "Check · profile still closes"
                } else {
                    "Inspect profile geometry"
                };
                out.push(panel::note(
                    NoteKind::Info,
                    Some(role),
                    &format!("{} · X {:.4}, Y {:.4} mm", f.label, f.at.x, f.at.y),
                ));
                actions.push(panel::button(
                    "health.show",
                    "Show",
                    ButtonStyle::Small,
                    true,
                ));
                if let Some(fix) = f.fix {
                    let what = match fix {
                        Fix::Join { .. } => "Join these two ends",
                        Fix::Remove { .. } => "Remove the marked curve",
                        Fix::CloseRing { .. } => "Close the arc into a circle",
                    };
                    out.push(panel::caption(what, bench_api::Tone::Neutral, false));
                    if self.preview.is_some() {
                        actions.push(panel::button(
                            "health.apply",
                            "Apply",
                            ButtonStyle::Primary,
                            true,
                        ));
                    } else {
                        actions.push(panel::button(
                            "health.preview",
                            "Preview",
                            ButtonStyle::Small,
                            !self.busy(),
                        ));
                    }
                }
            } else {
                out.push(panel::caption(
                    "No findings",
                    bench_api::Tone::Neutral,
                    false,
                ));
            }
        }
        if self.busy() {
            out.push(panel::caption(
                "Checking sketch…",
                bench_api::Tone::Muted,
                true,
            ));
        }
        if let Some(note) = &self.note {
            out.push(panel::note(
                if self.preview.is_some() {
                    NoteKind::Info
                } else {
                    NoteKind::Warning
                },
                None,
                note,
            ));
        }
        actions.push(panel::button(
            "health.close",
            "Close",
            ButtonStyle::Small,
            true,
        ));
        out.push(panel::flow(actions));
        out
    }

    pub fn draw(
        &self,
        out: &mut overlay::Overlays,
        proj: &overlay::SketchProjector,
        pal: &SketchPalette,
        original: &Sketch,
    ) {
        let Some(f) = self.finding() else {
            return;
        };
        let color = if f.guide {
            pal.construction
        } else {
            pal.conflict
        };
        let style = overlay::ElementStyle {
            color,
            thickness: 2.5,
            dash: None,
        };
        let centers = Default::default();
        for &id in &f.elements {
            if let Some(g) = original.get_geometry(id) {
                overlay::push_element(out, proj, pal, original, g, style, &centers, false);
            }
        }
        if let Some(center) = proj.to_px(f.at) {
            let ring = (0..=24).map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 24.;
                Some([center[0] + 13. * a.cos(), center[1] + 13. * a.sin()])
            });
            out.lines
                .extend(ScreenSpaceOverlay::polyline(ring, color, 2., None));
        }
        if let Some(after) = self.preview.as_deref() {
            let style = overlay::ElementStyle {
                color: pal.preview,
                thickness: 2.,
                dash: Some((5., 3.)),
            };
            for g in &after.geometry {
                if original.get_geometry(g.id()) != Some(g)
                    || Sketch::curve_point_ids(g)
                        .iter()
                        .any(|id| original.point_position(*id) != after.point_position(*id))
                {
                    overlay::push_element(out, proj, pal, after, g, style, &centers, false);
                }
            }
            if let Some(Fix::Join { keep, .. }) = f.fix
                && let Some(at) = after.point_position(keep).and_then(|p| proj.to_px(p))
            {
                out.marks
                    .push(core_document::ScreenSpaceMark::dot(at, 6., pal.preview));
            }
        }
    }
}

impl SketchWorkbench {
    pub(crate) fn inspect_health(&mut self, ctx: &mut WorkbenchRuntimeContext) -> InputResult {
        let (Some(id), Some(feature)) = (self.tab.active_sketch_id, self.frame_sketch(ctx)) else {
            return InputResult::ignored();
        };
        if feature.generator.is_some()
            || self.tab.corner_task.is_some()
            || self.tab.dim_edit.is_some()
            || self.tab.dragging.is_some()
            || self.tab.label_drag.is_some()
            || !self.tab.tool_state.is_idle()
        {
            ctx.log_warn("Finish the current sketch operation before inspecting the profile");
            return InputResult::consumed();
        }
        let tolerance = Self::snap_tolerance(ctx, &feature.plane) * 0.5;
        let mut inspection = Inspection {
            id,
            seq: ctx.document.mutation_seq(),
            tolerance,
            pending: None,
            report: None,
            index: 0,
            preview: None,
            note: None,
        };
        inspection.run(move || Answer::Report(health::inspect(&feature.sketch, tolerance)));
        self.tab.health = Some(inspection);
        InputResult::consumed()
    }
    pub(crate) fn current_health(&self, ctx: &WorkbenchRuntimeContext) -> Option<&Inspection> {
        self.tab.health.as_ref().filter(|h| {
            self.tab.active_sketch_id == Some(h.id)
                && h.seq == ctx.document.mutation_seq()
                && self.tab.dim_edit.is_none()
                && self.tab.corner_task.is_none()
                && self.tab.dragging.is_none()
                && self.tab.label_drag.is_none()
                && self.tab.tool_state.is_idle()
        })
    }
    pub(crate) fn collect_health(&mut self, ctx: &WorkbenchRuntimeContext) {
        if self.tab.health.is_none() {
            return;
        }
        if self.current_health(ctx).is_none() {
            self.tab.health = None;
            return;
        }
        if self.tab.health.as_ref().is_some_and(Inspection::busy)
            && let Some(h) = &mut self.tab.health
        {
            h.receive();
        }
    }
    #[cfg(feature = "egui")]
    pub(crate) fn choose_finding(&mut self, ctx: &WorkbenchRuntimeContext, index: usize) {
        if self.current_health(ctx).is_none() {
            return;
        }
        if let Some(h) = &mut self.tab.health
            && !h.busy()
            && h.report.as_ref().is_some_and(|r| index < r.findings.len())
        {
            h.index = index;
            h.preview = None;
            h.note = None;
        }
    }
    #[cfg(feature = "egui")]
    pub(crate) fn preview_health(&mut self, ctx: &WorkbenchRuntimeContext) {
        let Some(h) = self.current_health(ctx) else {
            return;
        };
        if h.busy() {
            return;
        }
        let Some(fix) = h.finding().and_then(|f| f.fix) else {
            return;
        };
        let Some(feature) = self.frame_sketch(ctx) else {
            return;
        };
        let bound = self.bound_dimensions(ctx);
        if let Some(h) = &mut self.tab.health {
            h.run(move || Answer::Repair(repair_copy(feature, fix, bound)));
        }
    }
    #[cfg(feature = "egui")]
    pub(crate) fn frame_finding(&self, ctx: &mut WorkbenchRuntimeContext) {
        let Some(h) = self.current_health(ctx) else {
            return;
        };
        let (Some(f), Some(feature)) = (h.finding(), self.frame_sketch(ctx)) else {
            return;
        };
        let reach = h.tolerance.max(0.02) * 6.;
        let proj = overlay::SketchProjector::new(ctx, feature.plane);
        let mut lo = glam::Vec3::splat(f32::INFINITY);
        let mut hi = glam::Vec3::splat(f32::NEG_INFINITY);
        for dx in [-reach, reach] {
            for dy in [-reach, reach] {
                let point = glam::Vec3::from(crate::boundary::narrow3(
                    proj.to_world(f.at + Vec2D::new(dx, dy)),
                ));
                lo = lo.min(point);
                hi = hi.max(point);
            }
        }
        if lo.is_finite() && hi.is_finite() && lo != hi {
            ctx.request(core_document::HostRequest::FrameBounds {
                min: lo.into(),
                max: hi.into(),
            });
        }
    }
    #[cfg(feature = "egui")]
    pub(crate) fn apply_health(&mut self, ctx: &mut WorkbenchRuntimeContext) {
        if self.current_health(ctx).is_none_or(|h| h.preview.is_none()) {
            return;
        }
        let Some(mut feature) = self.get_active_sketch(ctx) else {
            return;
        };
        let Some(h) = self.tab.health.take() else {
            return;
        };
        let Some(copy) = h.preview else {
            return;
        };
        feature.sketch = *copy;
        if !self.store_sketch(ctx, feature) {
            return;
        }
        self.tab.last_diagnosis = None;
        self.tab.last_solve = None;
        self.tab.unsolved_edits = false;
        self.tab.selected.clear();
        self.tab.selected_constraints.clear();
        let args = crate::commands::object(
            serde_json::json!({"sketch":h.id.0.to_string(),"data":ctx.document.get_feature_data(h.id)}),
        );
        ctx.record("sketch.restore", args, serde_json::Value::Null);
        ctx.request(core_document::HostRequest::JournalLabel(
            "Repair sketch".into(),
        ));
        ctx.log_info("Applied one sketch repair");
        self.inspect_health(ctx);
    }
}

#[cfg(feature = "egui")]
fn repair_copy(
    feature: Arc<SketchFeature>,
    fix: Fix,
    bound: std::collections::HashSet<uuid::Uuid>,
) -> Result<(Box<Sketch>, String), String> {
    let copy = health::preview(&feature.sketch, fix)?;
    if !bound.is_empty()
        && !bound
            .iter()
            .all(|id| copy.constraints.iter().any(|c| c.id == *id))
    {
        return Err("This repair would remove a dimension with a formula.".into());
    }
    let removed = feature
        .sketch
        .constraints
        .len()
        .saturating_sub(copy.constraints.len());
    let profile = match crate::profile::extract_wires(&copy) {
        Ok(w) => format!("{} closed wire(s)", w.len()),
        Err(e) => format!("No profile: {e}"),
    };
    Ok((
        Box::new(copy),
        format!("Preview · {profile} · {removed} constraint(s) removed"),
    ))
}
