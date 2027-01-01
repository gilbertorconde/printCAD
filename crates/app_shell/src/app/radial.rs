//! A still right press or the held shortcut opens a ring under the cursor.
//! Custom positions win over suggestions, then the bench's defaults or
//! most-used tools. A quick click and a drag stay with the view.

use std::time::{Duration, Instant};

use core_document::workbench::ToolState;
use core_document::{CommandArgs, RADIAL_SLOTS, ToolDescriptor, WorkbenchId};
use glam::Vec2;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey, PhysicalKey};

use crate::PrintCadApp;
use crate::contract::{RadialView, Screen, context_tools};

/// How long a right press stays still before the menu opens.
pub(crate) const HOLD: Duration = Duration::from_millis(300);

/// The middle, in logical pixels, where letting go starts nothing.
const DEAD_ZONE: f32 = 24.0;

/// A right press waiting to become the menu.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Press {
    pub at: Instant,
    /// Where it went down, in the view's physical pixels.
    pub centre: Vec2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Right,
    Key(PhysicalKey),
}

/// Even a cancelled hold owns its matching release, never the next click.
#[derive(Default)]
pub(crate) struct RadialInput {
    release: Option<Trigger>,
    pub escape: bool,
    pub open_selection_actions: bool,
}

impl RadialInput {
    fn released(&mut self, trigger: Trigger) -> bool {
        self.release.take_if(|held| *held == trigger).is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Action {
    Tool(String),
    Command(String),
    More,
}

/// One slice: what it starts and how it shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Slice {
    pub action: Option<Action>,
    pub label: String,
    pub icon: &'static str,
}

impl Slice {
    fn tool(tool: &ToolDescriptor, state: ToolState<'_>) -> Self {
        let reason = state.reason.or(tool.planned);
        Self {
            action: reason.is_none().then(|| Action::Tool(tool.id.clone())),
            label: match reason {
                Some(reason) => format!("{} · {reason}", tool.label),
                None => tool.label.clone(),
            },
            icon: tool.icon.unwrap_or("more"),
        }
    }
}

/// The open menu.
#[derive(Debug, Clone)]
pub(crate) struct Radial {
    /// Its middle, in the view's physical pixels.
    pub centre: Vec2,
    pub slices: Vec<Slice>,
    bench: WorkbenchId,
}

impl Radial {
    /// The slice the cursor at `cursor` (view physical pixels) points to,
    /// with `scale` physical pixels a logical one: slices go clockwise
    /// from the top, each the same share of the turn.
    pub(crate) fn pointed(&self, cursor: Vec2, scale: f32) -> Option<usize> {
        pointed(self.slices.len(), cursor - self.centre, scale)
    }
}

fn fits(centre: Vec2, size: Vec2, scale: f32) -> bool {
    let radius = RadialView::RADIUS * scale;
    centre.x >= radius
        && centre.y >= radius
        && centre.x + radius <= size.x
        && centre.y + radius + RadialView::CAPTION * scale <= size.y
}

fn pointed(count: usize, offset: Vec2, scale: f32) -> Option<usize> {
    if count == 0 || offset.length() < DEAD_ZONE * scale {
        return None;
    }
    // Clockwise from the top, with screen Y down.
    let turn = offset.x.atan2(-offset.y).rem_euclid(std::f32::consts::TAU);
    let share = std::f32::consts::TAU / count as f32;
    Some(((turn + share / 2.0) / share) as usize % count)
}

impl PrintCadApp {
    fn radial_available(&self) -> bool {
        self.input.window_focused
            && self.session.screen == Screen::Workspace
            && self.input.cursor_in_viewport.is_some()
            && self.session.gestures.held.is_none()
            && self.session.card.is_none()
            && self.session.viewport_menu.is_none()
            && self.session.bench_menu.is_none()
            && self.questions.unsaved.is_none()
            && self.questions.save_over.is_none()
            && !self.autosave.recovery.view.open
            && self.session.file.mesh_units_pending.is_none()
            && self
                .gfx
                .as_ref()
                .is_some_and(|gfx| gfx.ui_layer.radial_available())
    }

    /// When this key can start a hold, whether a bench owns numeric keys.
    pub(crate) fn radial_key_focus(&self, event: &WindowEvent) -> Option<bool> {
        let WindowEvent::KeyboardInput {
            event: key,
            is_synthetic: false,
            ..
        } = event
        else {
            return None;
        };
        if !key.state.is_pressed()
            || key.repeat
            || self.input.mouse_buttons_down != 0
            || self.input.radial.release.is_some()
            || !self.radial_available()
        {
            return None;
        }
        let bench = &self.session.active_workbench.0;
        let wb = self.registry.workbench(bench).ok()?;
        (!wb.takes_text_input()).then(|| wb.takes_numeric_input())
    }

    fn radial_slices(&mut self) -> Vec<Slice> {
        let bench = &self.session.active_workbench.0;
        let Ok(wb) = self.registry.workbench(bench) else {
            return Vec::new();
        };
        let tools = self.registry.tools_for(bench).unwrap_or_default();
        let mut ctx = self
            .overlay_ctx_params()
            .context(&mut self.session.document, &self.registry);
        ctx.selected_face = self.session.selection.face();
        ctx.selected_faces = self.session.selection.face_refs();
        let selected = self.session.selection.tree.is_some()
            || self.session.selection.body.is_some()
            || !ctx.selected_edges.is_empty()
            || !ctx.selected_faces.is_empty()
            || !ctx.selected_parts.is_empty();
        let states: Vec<_> = tools
            .iter()
            .map(|tool| {
                let mut state = wb.tool_state(&tool.id, &ctx);
                if !selected {
                    state.relevance = 0;
                }
                state
            })
            .collect();
        slices(bench, tools, &states, &self.user_settings, &self.registry)
    }
}

fn slices(
    bench: &WorkbenchId,
    tools: &[ToolDescriptor],
    states: &[ToolState<'_>],
    settings: &settings::UserSettings,
    registry: &core_document::DocumentService,
) -> Vec<Slice> {
    if !settings.radial.contains_key(bench.as_str()) {
        let suggested = context_tools(tools, states, settings);
        if !suggested.is_empty() {
            let overflow = suggested.len() > RADIAL_SLOTS;
            let mut slices = Vec::with_capacity(suggested.len().min(RADIAL_SLOTS));
            for i in suggested
                .into_iter()
                .take(RADIAL_SLOTS - usize::from(overflow))
            {
                slices.push(Slice::tool(&tools[i], states[i]));
            }
            if overflow {
                slices.push(Slice {
                    action: Some(Action::More),
                    label: "More".into(),
                    icon: "more",
                });
            }
            return slices;
        }
    }
    let declared = registry
        .descriptor(bench)
        .map_or(&[][..], |d| d.radial.as_slice());
    let mut specs = None;
    RadialView::chosen_ids(bench, declared, tools, settings)
        .into_iter()
        .map(|id| {
            if let Some(i) = tools.iter().position(|tool| tool.id == id) {
                return Slice::tool(&tools[i], states[i]);
            }
            if !id.is_empty()
                && let Some(spec) = specs
                    .get_or_insert_with(|| crate::app::scripts::command_specs(registry))
                    .iter()
                    .find(|spec| spec.id == id)
            {
                return Slice {
                    action: Some(Action::Command(id)),
                    label: spec.summary.clone(),
                    icon: "console",
                };
            }
            Slice {
                action: None,
                label: id,
                icon: "more",
            }
        })
        .collect()
}

impl PrintCadApp {
    /// A right press on the view: the menu waits for it to stay still.
    pub(crate) fn radial_pressed(&mut self, centre: Vec2) {
        if self.input.mouse_buttons_down != 1
            || self.input.radial.release.is_some()
            || !self.radial_available()
        {
            return;
        }
        self.session.gestures.radial_press = Some(Press {
            at: Instant::now(),
            centre,
        });
    }

    /// The cursor moved to `cursor` in the view: a press that moved is a
    /// pan, never the menu.
    fn radial_moved(&mut self, cursor: Vec2) {
        let scale = self.session.view.camera.pixels_per_point();
        let reach = self.user_settings.camera.click_drag_threshold_px * scale;
        if self
            .session
            .gestures
            .radial_press
            .is_some_and(|press| press.centre.distance(cursor) > reach)
        {
            self.session.gestures.radial_press = None;
        }
        if self.session.gestures.radial.is_some() {
            self.redraw_needed = true;
        }
    }

    /// Open the menu once its press has been held still long enough; the
    /// view lets go of the pan the press began.
    pub(crate) fn radial_tick(&mut self) {
        let Some(press) = self.session.gestures.radial_press else {
            return;
        };
        if press.at.elapsed() < HOLD {
            return;
        }
        self.session.gestures.radial_press = None;
        if self.input.held_buttons[1] && self.radial_available() {
            self.take_right_press();
            self.open_radial(press.centre);
        }
    }

    /// Neither the camera nor a bench waiting to distinguish a click from
    /// a drag should treat the eventual release as a click.
    fn take_right_press(&mut self) {
        self.input.radial.release = Some(Trigger::Right);
        self.session.view.camera.let_go_of_pan();
        let bench = self.active_workbench_id();
        let params = self.interaction_ctx_params();
        if let Some(((), outcome)) =
            self.with_workbench_ctx(&bench, params, |wb, ctx| wb.cancel_pointer_gesture(ctx))
        {
            self.apply_hook_outcome(outcome, super::workbench_host::HookSite::Interaction);
        }
    }

    pub(crate) fn radial_key_pressed(&mut self, key: PhysicalKey, centre: Vec2) {
        self.input.radial.release = Some(Trigger::Key(key));
        self.open_radial(centre);
    }

    fn open_radial(&mut self, centre: Vec2) {
        self.redraw_needed = true;
        let (_, _, width, height) = self.session.view.camera.viewport_info();
        if !fits(
            centre,
            Vec2::new(width as f32, height as f32),
            self.pixels_per_point(),
        ) {
            self.input.radial.open_selection_actions = true;
            return;
        }
        let slices = self.radial_slices();
        if slices.iter().any(|slice| !slice.label.is_empty()) {
            self.session.gestures.radial = Some(Radial {
                centre,
                slices,
                bench: self.session.active_workbench.0.clone(),
            });
        }
    }

    fn cancel_radial(&mut self) {
        self.session.gestures.radial_press = None;
        self.redraw_needed |= self.session.gestures.radial.take().is_some();
        self.input.radial.open_selection_actions = false;
    }

    /// Run before any consumer can drop a release. Other presses cancel
    /// without being taken: in particular a left press is still a pick.
    pub(crate) fn radial_event(
        &mut self,
        event: &WindowEvent,
        event_loop: &ActiveEventLoop,
    ) -> bool {
        let trigger = match event {
            WindowEvent::KeyboardInput {
                event: key,
                is_synthetic,
                ..
            } => {
                if key.logical_key == Key::Named(NamedKey::Escape) {
                    if !key.state.is_pressed() {
                        return std::mem::take(&mut self.input.radial.escape);
                    }
                    if self.input.radial.escape && key.repeat {
                        return true;
                    }
                    if self.session.gestures.radial_press.is_some()
                        || self.session.gestures.radial.is_some()
                        || self.input.radial.open_selection_actions
                    {
                        if self.session.gestures.radial_press.is_some() {
                            self.take_right_press();
                        }
                        self.cancel_radial();
                        self.input.radial.escape = true;
                        return true;
                    }
                }
                let trigger = Trigger::Key(key.physical_key);
                if key.state.is_pressed() {
                    if self.input.radial.release == Some(trigger) {
                        if key.repeat {
                            return true;
                        }
                        self.input.radial.release = None;
                    }
                    if !key.repeat {
                        self.cancel_radial();
                    }
                    return false;
                }
                if *is_synthetic {
                    self.cancel_radial();
                }
                trigger
            }
            WindowEvent::MouseInput {
                button: MouseButton::Right,
                state: ElementState::Released,
                ..
            } => {
                self.session.gestures.radial_press = None;
                Trigger::Right
            }
            WindowEvent::CursorMoved { .. } => {
                if let Some((x, y)) = self.input.cursor_in_viewport {
                    self.radial_moved(Vec2::new(x, y));
                } else {
                    self.cancel_radial();
                }
                return false;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                self.input.radial.released(Trigger::Right);
                self.cancel_radial();
                return false;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                self.cancel_radial();
                return false;
            }
            _ => return false,
        };
        if !self.input.radial.released(trigger) {
            return false;
        }
        if let Some(ring) = self.session.gestures.radial.take() {
            self.redraw_needed = true;
            if ring.bench == self.session.active_workbench.0 && self.radial_available() {
                self.commit_radial(ring, event_loop);
            }
        }
        true
    }

    fn commit_radial(&mut self, ring: Radial, event_loop: &ActiveEventLoop) {
        let Some((x, y)) = self.input.cursor_in_viewport else {
            return;
        };
        let Some(i) = ring.pointed(Vec2::new(x, y), self.pixels_per_point()) else {
            return;
        };
        let slice = &ring.slices[i];
        match &slice.action {
            Some(Action::Tool(id)) => {
                if self.tool_blocker(&ring.bench, id).is_some() {
                    return;
                }
                let tools = self.registry.tools_for(&ring.bench).unwrap_or_default();
                let Some(tool) = tools
                    .iter()
                    .find(|tool| tool.id == *id && tool.planned.is_none())
                else {
                    return;
                };
                self.session.active_tool.activate(tools, tool, id);
                if self.session.active_tool.active_ids.contains(id) && !id.ends_with(".select") {
                    self.session.last_tool = Some((ring.bench, id.clone()));
                }
            }
            Some(Action::Command(id)) => {
                if let Err(err) = self.execute_command(id, CommandArgs::new(), event_loop) {
                    app_log::warn(format!("{}: {err}", slice.label));
                }
            }
            Some(Action::More) => self.input.radial.open_selection_actions = true,
            None => {}
        }
    }

    /// Count each tool started since the last frame, for the slices of a
    /// bench that names none.
    pub(crate) fn count_tool_uses(&mut self) {
        let now: Vec<String> = self
            .session
            .active_tool
            .active_ids
            .iter()
            .cloned()
            .collect();
        let started: Vec<String> = now
            .iter()
            .filter(|id| !self.tools_last_frame.contains(*id))
            .cloned()
            .collect();
        self.tools_last_frame = now;
        if started.is_empty() {
            return;
        }
        for id in started {
            *self.user_settings.tool_uses.entry(id).or_default() += 1;
        }
        if let Err(err) = self.settings_store.save(&self.user_settings) {
            app_log::warn(format!("Tool counts not saved: {err}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_initiating_release_finishes_a_hold_once() {
        let key = |code| Trigger::Key(PhysicalKey::Code(code));
        let held = key(winit::keyboard::KeyCode::KeyQ);
        let mut input = RadialInput {
            release: Some(held),
            ..Default::default()
        };
        assert!(!input.released(key(winit::keyboard::KeyCode::ControlLeft)));
        assert!(!input.released(Trigger::Right));
        assert!(input.released(held));
        assert!(!input.released(held));
    }

    #[test]
    fn viewport_must_fit_the_scaled_ring_and_its_caption() {
        let centre = Vec2::splat(200.0);
        let size = Vec2::splat(400.0);
        assert!(fits(centre, size, 1.0));
        assert!(!fits(centre, size, 2.0), "caption below the view");
        assert!(fits(centre, Vec2::new(400.0, 480.0), 2.0));
        assert!(!fits(Vec2::new(40.0, 200.0), size, 1.0));
    }

    #[test]
    fn disabled_slots_cannot_start_a_tool_or_move_the_next_position() {
        let tool = |id: &str| ToolDescriptor::new_action(id, id, None::<String>);
        let bench = WorkbenchId::from("b");
        let mut settings = settings::UserSettings::default();
        settings.radial.insert(
            "b".into(),
            vec![
                "first".into(),
                String::new(),
                "second".into(),
                "unknown".into(),
            ],
        );
        let ring = Radial {
            centre: Vec2::ZERO,
            slices: slices(
                &bench,
                &[tool("first"), tool("second")],
                &[ToolState::blocked("Pick a face"), ToolState::ready(90)],
                &settings,
                &core_document::DocumentService::default(),
            ),
            bench,
        };
        let at = |y| &ring.slices[ring.pointed(Vec2::new(0.0, y), 1.0).unwrap()];
        assert!(at(-60.0).action.is_none());
        assert_eq!(at(60.0).action, Some(Action::Tool("second".into())));
        assert!(ring.slices[1].label.is_empty());
        assert!(ring.slices[3].action.is_none());
    }

    /// Slices go clockwise from the top; the middle points at none.
    #[test]
    fn a_direction_points_at_its_slice() {
        let at = |x: f32, y: f32| pointed(8, Vec2::new(x, y), 1.0);
        assert_eq!(at(0.0, -50.0), Some(0), "up");
        assert_eq!(at(50.0, -50.0), Some(1), "up and right");
        assert_eq!(at(50.0, 0.0), Some(2), "right");
        assert_eq!(at(0.0, 50.0), Some(4), "down");
        assert_eq!(at(-50.0, 0.0), Some(6), "left");
        assert_eq!(at(5.0, 5.0), None, "the middle");
        assert_eq!(
            pointed(3, Vec2::new(52.0, 30.0), 1.0),
            Some(1),
            "three slices"
        );
    }

    /// The user's slices win over the bench's, which win over its most
    /// used tools.
    #[test]
    fn the_user_then_the_bench_then_use_choose_the_slices() {
        let tool = |id: &str| ToolDescriptor::new_action(id, id, None::<String>);
        let tools = [tool("b.one"), tool("b.two"), tool("b.three")];
        let bench = WorkbenchId::from("b");
        let mut settings = settings::UserSettings::default();
        settings.tool_uses.insert("b.three".into(), 4);
        settings.tool_uses.insert("b.two".into(), 1);
        assert_eq!(
            crate::contract::RadialView::chosen_ids(&bench, &[], &tools, &settings),
            ["b.three", "b.two", "b.one"]
        );
        let declared = vec!["b.one".to_string()];
        assert_eq!(
            crate::contract::RadialView::chosen_ids(&bench, &declared, &tools, &settings),
            ["b.one"]
        );
        settings
            .radial
            .insert("b".into(), vec!["b.two".into(), "file.save".into()]);
        assert_eq!(
            crate::contract::RadialView::chosen_ids(&bench, &declared, &tools, &settings),
            ["b.two", "file.save"]
        );
    }
}
