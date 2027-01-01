//! Display-only exploded arrangements, named and saved explicitly.

use super::*;

/// What a field of the exploded view's panel asks.
pub(super) enum ExplodeEdit {
    Spread(f32),
    Name(String),
    Save,
    At(f32),
    TurnAxis(usize),
    TurnDegrees(f32),
    Radial(f32),
    Shift(usize, f32),
    Play,
    AddStep,
    EditStep(usize),
    SaveStep,
    CancelStep,
    RemoveStep(usize),
}

impl AssemblyWorkbench {
    /// Describe the automatic spread or the arrangement being edited.
    pub(super) fn explode_walk(
        ctx: &WorkbenchRuntimeContext,
        spread: f32,
        steps: &crate::Stepping,
        form: &mut Form<'_>,
    ) -> Option<ExplodeEdit> {
        let mut edit = None;
        let slider = |id: String, label: &str, value: f32, max: f64| Widget::Slider {
            id,
            label: label.into(),
            value: f64::from(value),
            min: 0.0,
            max,
            step: None,
            decimals: 2,
            show_value: true,
        };
        let number = |event: Option<&PanelEvent>| match event {
            Some(PanelEvent::Number { value, .. }) => Some(*value as f32),
            _ => None,
        };
        let (id, event) = f::raw(form, "name");
        form.push(Widget::Entry(bench_api::Entry {
            id,
            label: "Name".into(),
            value: steps.name.clone(),
            placeholder: "Arrangement name".into(),
            ..Default::default()
        }));
        if let Some(PanelEvent::Text { value, .. }) = event {
            edit = Some(ExplodeEdit::Name(value.clone()));
        }
        let save = form.button(
            "save_view",
            if steps.view.is_some() {
                "Save / rename"
            } else {
                "Save arrangement"
            },
            ButtonStyle::Primary,
            !steps.name.trim().is_empty() && steps.editing.is_none(),
        );
        form.push(save.widget);
        if save.set {
            edit = Some(ExplodeEdit::Save);
        }
        if steps.view.is_none() && steps.draft.is_none() {
            let (id, event) = f::raw(form, "spread");
            form.push(w::hinted(
                "How far each body moves out, as a share of its distance from the middle",
                slider(id, "Separation", spread, 3.0),
            ));
            if let Some(value) = number(event) {
                edit = Some(ExplodeEdit::Spread(value));
            }
        }
        let view = steps.arrangement(ctx.document).unwrap_or_default();
        for (i, step) in view.steps.iter().enumerate() {
            let names: Vec<String> = step.bodies.iter().map(|b| body_name(ctx, *b)).collect();
            let (change, pressed) = f::button(
                form,
                &format!("edit_step:{i}"),
                "Edit direction",
                ButtonStyle::Small,
            );
            if pressed {
                edit = Some(ExplodeEdit::EditStep(i));
            }
            let (remove, pressed) = f::button(
                form,
                &format!("remove_step:{i}"),
                "Remove",
                ButtonStyle::Small,
            );
            if pressed {
                edit = Some(ExplodeEdit::RemoveStep(i));
            }
            form.push(w::row(vec![
                change,
                remove,
                w::text(format!(
                    "{}. {}: {}",
                    i + 1,
                    names.join(", "),
                    step.summary()
                )),
            ]));
        }
        if !view.steps.is_empty() {
            let (id, event) = f::raw(form, "at");
            if let Some(at) = number(event) {
                edit = Some(ExplodeEdit::At(at));
            }
            form.push(slider(id, "Progress", steps.at, view.steps.len() as f64));
            let (play, pressed) = f::button(
                form,
                "play",
                if steps.playing { "Stop" } else { "Play" },
                ButtonStyle::Secondary,
            );
            if pressed {
                edit = Some(ExplodeEdit::Play);
            }
            form.push(w::hinted(
                "Play a step a second, repeating at the end",
                play,
            ));
        }
        let picked: Vec<String> = steps.picked.iter().map(|b| body_name(ctx, *b)).collect();
        let mut next = vec![w::text(if let Some(i) = steps.editing {
            format!(
                "Translation of step {}. Its rotation and radial spread are kept.",
                i + 1
            )
        } else if picked.is_empty() {
            "Click the bodies the next step moves".to_string()
        } else {
            picked.join(", ")
        })];
        for (k, label) in ["Shift x", "Shift y", "Shift z"].into_iter().enumerate() {
            let (shift, typed) = f::number(
                form,
                &format!("shift_{k}"),
                label,
                steps.shift[k],
                Dim::Length,
            );
            next.push(shift);
            if let Some(value) = typed {
                edit = Some(ExplodeEdit::Shift(k, value as f32));
            }
        }
        if steps.editing.is_some() {
            for (id, label, action) in [
                ("save_step", "Apply direction", ExplodeEdit::SaveStep),
                (
                    "cancel_step",
                    "Cancel direction edit",
                    ExplodeEdit::CancelStep,
                ),
            ] {
                let (button, pressed) = f::button(form, id, label, ButtonStyle::Secondary);
                next.push(button);
                if pressed {
                    edit = Some(action);
                }
            }
        } else {
            let (axis, picked_axis) = f::choice(
                form,
                "turn_axis",
                "Turn about",
                &["X", "Y", "Z"],
                steps.turn_axis.min(2),
            );
            next.push(axis);
            if let Some(index) = picked_axis {
                edit = Some(ExplodeEdit::TurnAxis(index));
            }
            let (turn, typed) =
                f::number(form, "turn_degrees", "Turn", steps.turn_degrees, Dim::Angle);
            next.push(turn);
            if let Some(value) = typed {
                edit = Some(ExplodeEdit::TurnDegrees(value as f32));
            }
            let (radial, typed) =
                f::number(form, "radial", "Spread out", steps.radial, Dim::Length);
            next.push(w::hinted(
                "How far each body moves straight out from the middle of the step's bodies",
                radial,
            ));
            if let Some(value) = typed {
                edit = Some(ExplodeEdit::Radial(value as f32));
            }
            if !steps.picked.is_empty() {
                let (add, pressed) =
                    f::button(form, "add_step", "Add step", ButtonStyle::Secondary);
                next.push(add);
                if pressed {
                    edit = Some(ExplodeEdit::AddStep);
                }
            }
        }
        form.push(w::section(
            if steps.editing.is_some() {
                "Edit direction"
            } else {
                "Next step"
            },
            next,
        ));
        form.push(w::text(
            "Only the display changes. Enter a name and save to keep this arrangement; \
             double-click it in the tree to reopen it. Unsaved edits are discarded on close.",
        ));
        edit
    }

    /// Change the display draft; only Save writes and records the arrangement.
    pub(super) fn explode_edit(
        &mut self,
        ctx: &mut WorkbenchRuntimeContext,
        edit: ExplodeEdit,
    ) -> Option<TaskOutcome> {
        let Some(Task::Explode { spread, steps }) = &mut self.tab.task else {
            return None;
        };
        match edit {
            ExplodeEdit::Spread(value) => *spread = value,
            ExplodeEdit::Name(value) => steps.name = value,
            ExplodeEdit::At(value) => {
                steps.at = value;
                steps.playing = false;
            }
            ExplodeEdit::TurnAxis(index) => steps.turn_axis = index.min(2),
            ExplodeEdit::TurnDegrees(value) => steps.turn_degrees = value,
            ExplodeEdit::Radial(value) => steps.radial = value,
            ExplodeEdit::Shift(k, value) => {
                if let Some(shift) = steps.shift.get_mut(k) {
                    *shift = value;
                }
            }
            ExplodeEdit::Play => steps.playing = !steps.playing,
            ExplodeEdit::CancelStep => {
                steps.editing = None;
                steps.shift = [0.0; 3];
            }
            ExplodeEdit::Save => {
                if steps.name.trim().is_empty() || steps.editing.is_some() {
                    return None;
                }
                if let Some(id) = steps.view {
                    let current = crate::exploded::view_of(ctx.document, id);
                    if current.is_none()
                        || steps
                            .before
                            .as_ref()
                            .is_some_and(|before| Some(before) != current.as_ref())
                    {
                        ctx.log_warn(
                            "The saved arrangement changed or was removed; reopen it before saving",
                        );
                        return None;
                    }
                }
                let mut args = serde_json::json!({"name": steps.name});
                if let Some(id) = steps.view {
                    args["view"] = serde_json::json!(id.0.to_string());
                }
                if let Some(draft) = &steps.draft {
                    args["steps"] = serde_json::json!(draft.steps);
                } else if steps.view.is_none() {
                    args["steps"] =
                        serde_json::json!(crate::frames::spread_steps(ctx.document, *spread));
                }
                match crate::commands::run(
                    "asm.exploded_view",
                    &crate::commands::object(args.clone()),
                    ctx,
                ) {
                    Ok(result) => {
                        if let Some(id) = result
                            .as_str()
                            .and_then(|id| uuid::Uuid::parse_str(id).ok())
                        {
                            let new = steps.view.is_none();
                            steps.view = Some(FeatureId(id));
                            steps.draft = None;
                            steps.before = None;
                            if new {
                                steps.at = crate::exploded::view_of(ctx.document, FeatureId(id))
                                    .map_or(0.0, |view| view.steps.len() as f32);
                            }
                            ctx.record("asm.exploded_view", crate::commands::object(args), result);
                        }
                    }
                    Err(error) => ctx.log_warn(format!("Could not save the arrangement: {error}")),
                }
            }
            action => {
                let saved = steps
                    .view
                    .and_then(|id| crate::exploded::view_of(ctx.document, id));
                if steps.view.is_some() && saved.is_none() {
                    ctx.log_warn(
                        "The saved arrangement was removed; reopen an arrangement before editing",
                    );
                    return None;
                }
                if steps.draft.is_none() {
                    steps.before = saved.clone();
                    steps.draft = Some(saved.unwrap_or_default());
                }
                let draft = steps.draft.as_mut()?;
                steps.playing = false;
                match action {
                    ExplodeEdit::EditStep(i) => {
                        let step = draft.steps.get(i)?;
                        steps.shift = step.shift;
                        steps.editing = Some(i);
                    }
                    ExplodeEdit::SaveStep => {
                        let i = steps.editing?;
                        draft.steps.get_mut(i)?.shift = steps.shift;
                        steps.editing = None;
                        steps.shift = [0.0; 3];
                    }
                    ExplodeEdit::RemoveStep(i) => {
                        if i >= draft.steps.len() {
                            return None;
                        }
                        draft.steps.remove(i);
                        steps.editing = match steps.editing {
                            Some(editing) if editing == i => None,
                            Some(editing) if editing > i => Some(editing - 1),
                            other => other,
                        };
                        steps.at = steps.at.min(draft.steps.len() as f32);
                    }
                    ExplodeEdit::AddStep => {
                        if steps.picked.is_empty() || steps.editing.is_some() {
                            return None;
                        }
                        let bodies = std::mem::take(&mut steps.picked);
                        let placed = draft.positions(
                            ctx.document,
                            ctx.document
                                .bodies()
                                .iter()
                                .filter(|body| bodies.contains(&body.id))
                                .map(|body| (body.id, body.placement)),
                            draft.steps.len() as f32,
                        );
                        let mut middle = glam::Vec3::ZERO;
                        let count = placed.len();
                        for (body, at) in &placed {
                            middle += crate::exploded::centre(ctx.document, *body, at)
                                .map(glam::Vec3::from_array)
                                .unwrap_or_else(|| at.offset());
                        }
                        let middle = (middle / count.max(1) as f32).to_array();
                        draft.steps.push(crate::ExplodeStep {
                            bodies,
                            shift: steps.shift,
                            turn: (steps.turn_degrees != 0.0).then_some(
                                crate::exploded::StepTurn {
                                    point: middle,
                                    axis: AXES[steps.turn_axis.min(2)],
                                    degrees: steps.turn_degrees,
                                },
                            ),
                            radial: (steps.radial != 0.0).then_some(crate::exploded::StepRadial {
                                centre: middle,
                                axis: None,
                                distance: steps.radial,
                            }),
                        });
                        steps.at = draft.steps.len() as f32;
                    }
                    _ => unreachable!(),
                }
            }
        }
        None
    }
}
