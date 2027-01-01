//! Window-event handling and workbench input dispatch.

mod peek;
mod through;
pub(crate) use through::PickStack;

use core_document::mesh_query::ray_triangle;
use core_document::{MouseButton as WbMouseButton, WorkbenchId, WorkbenchInputEvent};
use glam::{Vec2, Vec3};
use winit::{
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::ActiveEventLoop,
    window::WindowId,
};

use render_wgpu::RenderBackend;
use std::time::Instant;
use uuid::Uuid;

use crate::PrintCadApp;
use view_camera::CameraPointerResult;

pub(crate) use super::face_pick::*;

impl PrintCadApp {
    /// Handles the pointer move held back by `window_event`, if any.
    pub(crate) fn handle_pending_move(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((window_id, event)) = self.input.pending_move.take() {
            #[cfg(all(feature = "profile", target_os = "linux"))]
            let began = std::time::Instant::now();
            self.handle_window_event(event_loop, window_id, event);
            #[cfg(all(feature = "profile", target_os = "linux"))]
            crate::profile::event(began.elapsed());
        }
    }

    /// Body of the winit `window_event` handler.
    pub(crate) fn handle_window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        mut event: WindowEvent,
    ) {
        if self.gfx.as_ref().map(|g| g.window_id) != Some(window_id) {
            return;
        }

        // Real user input restarts the render-on-demand tail: frames keep
        // coming briefly after the last event, then the loop sleeps.
        if matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::ModifiersChanged(..)
                | WindowEvent::Touch(..)
                | WindowEvent::PinchGesture { .. }
                | WindowEvent::Resized(..)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::Focused(..)
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::DroppedFile(..)
                | WindowEvent::HoveredFile(..)
        ) {
            self.input.last_input_time = Some(std::time::Instant::now());
        }
        // An OS-driven redraw (expose, resize damage) must render once.
        if matches!(event, WindowEvent::RedrawRequested) {
            self.redraw_needed = true;
        }

        // Track modifiers and pressed-button count regardless of who consumes
        // the event: the undo system uses "no button held" as its snapshot
        // boundary, and a release swallowed by egui must still decrement.
        // A release that ends a box selection is not also a click.
        let mut boxed = false;
        match &event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.input.modifiers = modifiers.state();
                self.session.view.camera.set_modifiers(self.input.modifiers);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                match state {
                    ElementState::Pressed => {
                        self.input.mouse_buttons_down =
                            self.input.mouse_buttons_down.saturating_add(1);
                    }
                    ElementState::Released => {
                        self.input.mouse_buttons_down =
                            self.input.mouse_buttons_down.saturating_sub(1);
                    }
                }
                let at = match button {
                    MouseButton::Left => Some(0),
                    MouseButton::Right => Some(1),
                    MouseButton::Middle => Some(2),
                    _ => None,
                };
                if let Some(at) = at {
                    self.input.held_buttons[at] = state.is_pressed();
                }
                // The box ends with its button, whoever takes the release.
                if *button == MouseButton::Left
                    && !state.is_pressed()
                    && let Some(drag) = self.session.gestures.take_box()
                {
                    let threshold =
                        self.user_settings.camera.click_drag_threshold_px * self.pixels_per_point();
                    if drag.dragged(threshold) {
                        self.finish_box_select(drag);
                        boxed = true;
                    }
                    self.redraw_needed = true;
                }
            }
            // egui turns the paste key into the clipboard's text and drops
            // it when there is none; a chat reads a picture from it then.
            WindowEvent::KeyboardInput { event: key, .. }
                if key.state.is_pressed()
                    && !key.repeat
                    && is_paste_key(self.input.modifiers, key) =>
            {
                self.input.paste_pressed = true;
            }
            WindowEvent::Focused(true) => self.input.window_focused = true,
            // A release outside the window never arrives.
            WindowEvent::Focused(false) => {
                self.input.window_focused = false;
                self.redraw_needed |= self.end_peek(None);
                if let Some(compare) = &mut self.session.tools.comparison {
                    compare.release();
                }
                self.input.mouse_buttons_down = 0;
                self.input.held_buttons = [false; 3];
                self.input.radial = Default::default();
                self.end_gestures(crate::app::gesture::GestureEnd::Lost);
            }
            _ => {}
        }
        // A captured physical key keeps its repeats and release, even when
        // modifiers, widget focus or the pointer have changed.
        if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && self.peek_key() == Some(key.physical_key)
        {
            if !key.state.is_pressed() {
                self.redraw_needed |= self.end_peek(Some(key.physical_key));
            }
            return;
        }
        if self.input.cursor_in_viewport.is_some()
            && matches!(
                event,
                WindowEvent::MouseWheel { .. }
                    | WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        ..
                    }
            )
        {
            self.session.view.fit_on_layout = false;
        }
        if matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::Focused(false)
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
        ) {
            self.session
                .view
                .camera
                .forget_released(self.input.held_buttons);
            if let Some(side) = self.session.view.side_camera.as_mut() {
                side.forget_released(self.input.held_buttons);
            }
        }

        // Picking and the viewport-local cursor update before egui sees the
        // event: egui can mark cursor events consumed while a UI drag runs,
        // and 3D hit testing and zoom-to-focal-plane math still need
        // consistent coordinates.
        // A modal, menu or tooltip drawn over the viewport owns the pointer:
        // the scene must neither hover nor zoom under it.
        let floating_ui_owns_pointer = self
            .gfx
            .as_ref()
            .is_some_and(|gfx| gfx.ui_layer.pointer_over_floating_ui());

        if let WindowEvent::CursorMoved { position, .. } = &event {
            // `CursorMoved` is already [`PhysicalPosition`]; match renderer + viewport_rect.
            let phys_x = position.x.max(0.0).round() as u32;
            let phys_y = position.y.max(0.0).round() as u32;

            let vp = self.session.view.camera.viewport_info();
            let cursor_x = phys_x as f32 - vp.0;
            let cursor_y = phys_y as f32 - vp.1;

            if self.session.gestures.mark().is_some() {
                self.mark_move(Vec2::new(cursor_x, cursor_y));
            }
            // The box's corner follows the pointer, held to the view.
            if let Some(drag) = self.session.gestures.boxed_mut() {
                drag.to = Vec2::new(
                    cursor_x.clamp(0.0, vp.2 as f32),
                    cursor_y.clamp(0.0, vp.3 as f32),
                );
                self.redraw_needed = true;
            }

            // The split view's side pane: a cursor over it hovers and picks
            // what it shows, with its camera.
            self.input.cursor_in_side = self.session.view.side_rect.and_then(|(x, y, w, h)| {
                let (sx, sy) = (phys_x as f32 - x as f32, phys_y as f32 - y as f32);
                let inside = sx >= 0.0 && sy >= 0.0 && sx < w as f32 && sy < h as f32;
                (self.input.side_gesture || (inside && !floating_ui_owns_pointer))
                    .then_some((sx, sy))
            });
            if self.input.cursor_in_side.is_some() {
                self.input.cursor_in_viewport = None;
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.renderer.request_pick(phys_x, phys_y);
                }
                self.session.hover.feature = None;
                self.session.hover.part = None;
                self.session.hover.edge = None;
            } else if cursor_x >= 0.0
                && cursor_y >= 0.0
                && cursor_x < vp.2 as f32
                && cursor_y < vp.3 as f32
                && !floating_ui_owns_pointer
            {
                self.input.cursor_in_viewport = Some((cursor_x, cursor_y));
                // Only pick while the cursor is over the 3D viewport; over
                // egui panels the hover state is irrelevant and each pick
                // costs a GPU readback.
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.renderer.request_pick(phys_x, phys_y);
                }
                // Sketch hover feedback (CPU hit-test; the GPU pick can't
                // reliably hit hairline sketch curves). Skipped while
                // editing: the sketcher renders its own hover state.
                self.session.hover.feature = if self.sketch_editing_active() {
                    None
                } else {
                    self.feature_under_cursor()
                };
                self.session.hover.part = self.part_under_cursor();
            } else {
                self.input.cursor_in_viewport = None;
                // No picks are requested off-viewport, so drop the stale
                // hover state instead of letting the highlight linger.
                self.session.hover.body = None;
                self.session.hover.world_pos = None;
                self.session.hover.triangle = None;
                self.session.hover.edge = None;
                self.session.hover.part = None;
            }
        }

        let vp_cursor = self.input.cursor_in_viewport.map(|p| Vec2::new(p.0, p.1));
        self.session.view.camera.set_cursor_viewport(vp_cursor);

        let zoom_wheel_over_viewport = matches!(
            event,
            WindowEvent::MouseWheel { .. } | WindowEvent::PinchGesture { .. }
        ) && (self.input.cursor_in_viewport.is_some()
            || self.input.cursor_in_side.is_some())
            && !floating_ui_owns_pointer;

        if self.through_pointer(&event, floating_ui_owns_pointer) {
            return;
        }

        // A held key's release and Escape belong to the ring before they
        // can reach fields or the bench. Mouse releases still go to egui
        // so its button state stays in sync.
        let radial_took = self.radial_event(&event, event_loop);
        if radial_took
            && let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state.is_pressed()
        {
            return;
        }
        let radial_target = self
            .radial_key_focus(&event)
            .map(|numeric| (&self.session.active_workbench.0, numeric));
        let peek_target = self
            .peek_key_focus(&event)
            .map(|numeric| (&self.session.active_workbench.0, numeric));
        let mut task_key = false;
        if let Some(gfx) = self.gfx.as_mut() {
            let (response, hold_press) =
                gfx.ui_layer
                    .on_window_event(&gfx.window, &event, radial_target, peek_target);
            // egui answers `repaint: true` to RedrawRequested itself;
            // re-requesting there would chain compositor frame callbacks into
            // a display-rate loop that never idles. That event is satisfied
            // by the frame this wake is about to render.
            if response.repaint && !matches!(event, WindowEvent::RedrawRequested) {
                self.redraw_needed = true;
                gfx.window.request_redraw();
            }
            if radial_took {
                return;
            }
            if let Some(hold) = hold_press
                && let WindowEvent::KeyboardInput { event: key, .. } = &event
            {
                match hold {
                    crate::keymap::HostAction::Peek if !key.repeat => {
                        self.redraw_needed |= self.begin_peek(key.physical_key);
                    }
                    crate::keymap::HostAction::Radial => {
                        if let Some(centre) = vp_cursor {
                            self.radial_key_pressed(key.physical_key, centre);
                        }
                    }
                    _ => {}
                }
                return;
            }
            // Escape belongs to the fixed More popup too.
            if let WindowEvent::KeyboardInput { event: key, .. } = &event
                && key.logical_key == winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
                && gfx.ui_layer.popup_open()
            {
                self.input.radial.escape = key.state.is_pressed();
                return;
            }
            // egui-winit marks MouseWheel consumed whenever `wants_pointer_input()`
            // is true, which is most of the central panel, so the camera would
            // never see scroll.
            // It also marks Tab consumed unconditionally; keys belong to the
            // workbench whenever no text field owns the keyboard.
            let key_for_workbench = matches!(event, WindowEvent::KeyboardInput { .. })
                && !gfx.ui_layer.wants_keyboard_input();
            if response.consumed && !zoom_wheel_over_viewport && !key_for_workbench {
                return;
            }
            // A question in the window keeps the keys: no bench or tool
            // takes Escape from under its Cancel.
            if matches!(event, WindowEvent::KeyboardInput { .. })
                && (self.questions.unsaved.is_some()
                    || self.questions.save_over.is_some()
                    || self.autosave.recovery.view.open
                    || self.session.file.mesh_units_pending.is_some())
            {
                return;
            }
            if let WindowEvent::KeyboardInput { event: key, .. } = &event
                && key.state.is_pressed()
                && self.session.card.is_none()
                && self.session.tools.note_card.is_none()
            {
                let active = &self.session.active_workbench.0;
                let (numeric, text) = self
                    .registry
                    .workbench(active)
                    .map(|wb| (wb.takes_numeric_input(), wb.takes_text_input()))
                    .unwrap_or_default();
                match gfx.ui_layer.route_task_key(
                    &mut event,
                    active,
                    self.session.tools.similar.is_some() || self.session.tools.repair.is_some(),
                    numeric,
                    text,
                ) {
                    Some(false) => return,
                    Some(true) => {
                        task_key = true;
                        self.redraw_needed = true;
                    }
                    None => {}
                }
            }
            // A viewport click leaves the last field. A potential radial
            // hold must not surrender that field's focus.
            if let WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } = &event
                && *button != MouseButton::Right
                && self.input.cursor_in_viewport.is_some()
            {
                gfx.ui_layer.release_focus();
            }
        }

        use winit::keyboard::Key;
        // A floating card takes Enter and Escape for its OK and Cancel, and
        // a press in the view elsewhere is its OK: the card closes before
        // the press goes on, and while OK is held back the press does
        // nothing.
        if self.session.card.is_some() {
            if let WindowEvent::KeyboardInput { event: ke, .. } = &event
                && matches!(
                    ke.logical_key,
                    Key::Named(
                        winit::keyboard::NamedKey::Escape | winit::keyboard::NamedKey::Enter
                    )
                )
            {
                self.redraw_needed = true;
                return;
            }
            if matches!(
                event,
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
            ) && self.input.cursor_in_viewport.is_some()
                && !self.close_card(true)
            {
                return;
            }
        }
        if self.session.tools.repair.is_some()
            && let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state.is_pressed()
            && matches!(
                key.logical_key,
                Key::Named(winit::keyboard::NamedKey::Escape)
            )
        {
            if let Some(gfx) = &mut self.gfx {
                gfx.ui_layer.swallow_key(egui::Key::Escape);
            }
            self.repair_action(crate::contract::RepairAction::Cancel);
            return;
        }
        if self.session.tools.similar.is_some()
            && let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state.is_pressed()
            && matches!(
                key.logical_key,
                Key::Named(winit::keyboard::NamedKey::Escape)
            )
        {
            if let Some(gfx) = &mut self.gfx {
                gfx.ui_layer.swallow_key(egui::Key::Escape);
            }
            self.similar_action(crate::contract::SimilarAction::Cancel);
            return;
        }
        if self.through_key(&event) {
            return;
        }
        if self.session.tools.measure.is_some()
            && (self.input.cursor_in_viewport.is_some() || self.input.cursor_in_side.is_some())
            && !floating_ui_owns_pointer
            && !self.input.modifiers.intersects(
                winit::keyboard::ModifiersState::CONTROL
                    | winit::keyboard::ModifiersState::ALT
                    | winit::keyboard::ModifiersState::SUPER,
            )
            && let WindowEvent::KeyboardInput { event: ke, .. } = &event
            && ke.state == ElementState::Pressed
            && matches!(ke.logical_key, Key::Named(winit::keyboard::NamedKey::Tab))
        {
            if let Some(gfx) = &mut self.gfx {
                gfx.ui_layer.swallow_key(egui::Key::Tab);
            }
            self.measure_action(crate::contract::MeasureAction::CycleSnap);
            self.redraw_needed = true;
            return;
        }
        // Escape puts the measure tool away before anything else sees it.
        if let WindowEvent::KeyboardInput { event: ke, .. } = &event
            && matches!(ke.state, ElementState::Pressed)
            && matches!(
                ke.logical_key,
                Key::Named(winit::keyboard::NamedKey::Escape)
            )
            && self.session.tools.measure.is_some()
        {
            self.stop_measuring();
            self.redraw_needed = true;
            return;
        }
        // Then the note card, then the note tool.
        if let WindowEvent::KeyboardInput { event: ke, .. } = &event
            && matches!(ke.state, ElementState::Pressed)
            && matches!(
                ke.logical_key,
                Key::Named(winit::keyboard::NamedKey::Escape)
            )
            && (self.session.tools.note_card.take().is_some()
                || std::mem::take(&mut self.session.tools.note_tool))
        {
            self.redraw_needed = true;
            return;
        }
        if self.side_pane_input(&event, boxed) {
            return;
        }
        // End a box, stroke, handle or clipping plane pick before a bench sees Escape.
        if let WindowEvent::KeyboardInput { event: ke, .. } = &event
            && matches!(ke.state, ElementState::Pressed)
            && ke.logical_key == Key::Named(winit::keyboard::NamedKey::Escape)
            && (self.end_gestures(crate::app::gesture::GestureEnd::Escape)
                || self.session.view.section_pick.take().is_some())
        {
            self.redraw_needed = true;
            return;
        }
        // The array task's spacing handle and the clipping plane's, before
        // a bench or the camera.
        if self.handle_input(&event) {
            if let Some(gfx) = self.gfx.as_ref() {
                gfx.window.request_redraw();
            }
            return;
        }
        let text = self.typed_text_of(&event);
        let menus_before = self.session.bench_menus_opened;
        let mut wb = self.dispatch_workbench_input_without_select(&event);
        if let Some(text) = text {
            let wb_id = self.active_workbench_id();
            let active_tool = self.session.active_tool.active_ids.iter().next().cloned();
            let typed = self.call_workbench_input(
                &wb_id,
                &WorkbenchInputEvent::Text { text },
                active_tool.as_deref(),
            );
            wb.consumed |= typed.consumed;
            wb.redraw |= typed.redraw;
        }
        let mut redraw = wb.redraw;
        // Escape the bench left alone restores the temporary view first.
        if !wb.consumed
            && let WindowEvent::KeyboardInput { event: ke, .. } = &event
            && matches!(ke.state, ElementState::Pressed)
            && ke.logical_key == Key::Named(winit::keyboard::NamedKey::Escape)
        {
            let restored = self.leave_temporary_view();
            let isolated = !restored && self.session.document.isolation().is_some();
            if isolated {
                self.session.document.set_isolation(None);
            }
            if restored || isolated {
                redraw = true;
                wb.consumed = true;
            }
        }
        // A key the workbench consumed must not also reach egui's widgets
        // (Tab would move focus, Enter would accept the open task).
        if wb.consumed
            && let WindowEvent::KeyboardInput { event: ke, .. } = &event
            && let winit::keyboard::Key::Named(named) = &ke.logical_key
            && let Some(gfx) = self.gfx.as_mut()
        {
            use winit::keyboard::NamedKey;
            let key = match named {
                NamedKey::Tab => Some(egui::Key::Tab),
                NamedKey::Enter => Some(egui::Key::Enter),
                NamedKey::Escape => Some(egui::Key::Escape),
                NamedKey::Delete => Some(egui::Key::Delete),
                NamedKey::Backspace => Some(egui::Key::Backspace),
                _ => None,
            };
            if let Some(key) = key {
                gfx.ui_layer.swallow_key(key);
            }
        }
        if wb.consumed {
            if redraw && let Some(gfx) = self.gfx.as_ref() {
                gfx.window.request_redraw();
            }
            return;
        }

        if task_key {
            if let WindowEvent::KeyboardInput { event: key, .. } = &event
                && key.logical_key == Key::Named(winit::keyboard::NamedKey::Enter)
                && self.session.gestures.held.is_none()
                && self.session.view.section_pick.is_none()
                && let Some(gfx) = &mut self.gfx
            {
                gfx.ui_layer.confirm_task();
            }
            return;
        }

        if !floating_ui_owns_pointer && self.cycle_under_cursor(&event) {
            return;
        }

        // While a marking tool is in hand, a drag over the view marks the
        // scan (the right button or Alt rubs out); Shift leaves it to the
        // camera.
        if self.session.tools.mark_arm.is_some()
            && let WindowEvent::MouseInput { button, state, .. } = &event
            && matches!(button, MouseButton::Left | MouseButton::Right)
        {
            if state.is_pressed()
                && !self.input.modifiers.shift_key()
                && let Some((x, y)) = self.input.cursor_in_viewport
            {
                let erase = *button == MouseButton::Right || self.input.modifiers.alt_key();
                self.mark_press(Vec2::new(x, y), erase);
                return;
            }
            if !state.is_pressed() && self.session.gestures.mark().is_some() {
                self.mark_release();
                if let Some(gfx) = self.gfx.as_ref() {
                    gfx.window.request_redraw();
                }
                return;
            }
        }

        // A left press no bench took, on empty space, starts a box.
        if matches!(
            event,
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            }
        ) && let Some((x, y)) = self.input.cursor_in_viewport
            && self.may_start_box()
            && self.session.tools.similar.is_none()
        {
            self.session.gestures.held = Some(crate::app::gesture::HostGesture::Box(
                crate::app::box_select::BoxDrag::at(Vec2::new(x, y)),
            ));
        }

        // Only a press the workbench left for the camera can become a hold.
        if let WindowEvent::MouseInput {
            button: MouseButton::Right,
            state: ElementState::Pressed,
            ..
        } = &event
            && let Some(cursor) = vp_cursor
        {
            self.radial_pressed(cursor);
        }

        let orbit_pick = self.session.hover.world_pos.map(Vec3::from_array);
        let cam_res = self.session.view.camera.on_viewport_pointer(
            &event,
            &self.user_settings.camera,
            orbit_pick,
        );
        redraw |= cam_res.wants_redraw();
        if matches!(cam_res, CameraPointerResult::LmbReleasedMaybeSelect)
            && !boxed
            && self.session.tools.similar.is_none()
        {
            redraw |= if self.session.view.section_pick.is_some() {
                self.section_pick_click()
            } else if self.session.tools.measure.is_some() {
                self.measure_click()
            } else if self.session.tools.note_tool {
                self.note_click()
            } else {
                self.toggle_body_under_cursor_selection()
            };
        }
        // A right click that opened the bench's own menu opens no other.
        if matches!(cam_res, CameraPointerResult::RmbReleasedMaybeMenu)
            && self.session.tools.similar.is_none()
            && self.session.bench_menus_opened == menus_before
        {
            self.session.bench_menu = None;
            redraw |= self.open_viewport_menu();
        }

        if redraw && let Some(gfx) = self.gfx.as_ref() {
            gfx.window.request_redraw();
        }

        match event {
            WindowEvent::CloseRequested => self.request_quit(event_loop),
            WindowEvent::Resized(size) => {
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.renderer.resize(size);
                }
                self.session
                    .view
                    .camera
                    .update_viewport((0, 0), (size.width.max(1), size.height.max(1)));
            }
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } => {
                if let Some(gfx) = self.gfx.as_mut() {
                    let size = gfx.window.inner_size();
                    let _ = inner_size_writer.request_inner_size(size);
                    gfx.renderer.resize(size);
                    self.session
                        .view
                        .camera
                        .update_viewport((0, 0), (size.width.max(1), size.height.max(1)));
                }
            }
            _ => {}
        }
    }

    /// Pointer input over the split view's side pane, or in a gesture
    /// begun there. The pane stands in for the viewport while it is
    /// handled: its camera is the session's (the viewport's own while the
    /// cameras are linked, the pane being the viewport's size) and the
    /// cursor is in its pixels, so the bench, the camera and a click's
    /// selection all read what the side pane's pick found. Whether it took
    /// the event.
    fn side_pane_input(&mut self, event: &WindowEvent, boxed: bool) -> bool {
        let pointer = matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::PinchGesture { .. }
        );
        if !pointer || self.session.view.side_rect.is_none() {
            self.input.side_gesture = false;
            return false;
        }
        let pressed = matches!(
            event,
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            }
        );
        if pressed && self.input.cursor_in_side.is_some() && self.input.mouse_buttons_down == 1 {
            self.input.side_gesture = true;
        }
        if !self.input.side_gesture
            && (self.input.cursor_in_side.is_none() || self.input.mouse_buttons_down > 0)
        {
            return false;
        }
        let viewport_cursor = std::mem::replace(
            &mut self.input.cursor_in_viewport,
            self.input.cursor_in_side,
        );
        let main_camera = self
            .session
            .view
            .side_camera
            .take()
            .map(|side| std::mem::replace(&mut self.session.view.camera, side));
        let redraw = self.side_pane_turn(event, boxed);
        if let Some(main) = main_camera {
            self.session.view.side_camera =
                Some(std::mem::replace(&mut self.session.view.camera, main));
        }
        self.input.cursor_in_viewport = viewport_cursor;
        if self.input.mouse_buttons_down == 0 {
            self.input.side_gesture = false;
        }
        if redraw && let Some(gfx) = self.gfx.as_ref() {
            gfx.window.request_redraw();
        }
        true
    }

    /// [`Self::side_pane_input`]'s event, the side pane standing in for the
    /// viewport. Whether to draw again.
    fn side_pane_turn(&mut self, event: &WindowEvent, boxed: bool) -> bool {
        let wb = self.dispatch_workbench_input_without_select(event);
        if wb.consumed {
            return wb.redraw;
        }
        let cursor = self.input.cursor_in_viewport.map(|(x, y)| Vec2::new(x, y));
        let orbit_pick = self.session.hover.world_pos.map(Vec3::from_array);
        let camera = &mut self.session.view.camera;
        camera.set_modifiers(self.input.modifiers);
        camera.set_cursor_viewport(cursor);
        let result = camera.on_viewport_pointer(event, &self.user_settings.camera, orbit_pick);
        let mut redraw = wb.redraw || result.wants_redraw();
        if matches!(result, CameraPointerResult::LmbReleasedMaybeSelect)
            && !boxed
            && self.session.tools.similar.is_none()
        {
            redraw |= if self.session.view.section_pick.is_some() {
                self.section_pick_click()
            } else if self.session.tools.measure.is_some() {
                self.measure_click()
            } else if self.session.tools.note_tool {
                self.note_click()
            } else {
                self.toggle_body_under_cursor_selection()
            };
        }
        redraw
    }

    fn dispatch_workbench_input_without_select(
        &mut self,
        event: &WindowEvent,
    ) -> core_document::InputResult {
        // The host owns both ends of a measuring click, even in an edit.
        if (self.session.tools.measure.is_some()
            || (self.session.tools.note_tool && self.edited_feature().is_some()))
            && matches!(
                event,
                WindowEvent::MouseInput {
                    button: MouseButton::Left,
                    ..
                }
            )
        {
            return core_document::InputResult::ignored();
        }
        let wb_event = match self.convert_to_wb_event(event) {
            Some(e) => e,
            None => return core_document::InputResult::ignored(),
        };

        let wb_id = self.active_workbench_id();
        let active_tool_id = self.session.active_tool.active_ids.iter().next().cloned();
        let active_tool_str = active_tool_id.as_deref();
        let result = self.call_workbench_input(&wb_id, &wb_event, active_tool_str);

        // Action-behaviour tools fire once: consume them as soon as the
        // workbench handled an event with them active.
        if let Some(tool_id) = active_tool_id
            && result.consumed
            && self.tool_is_action(&wb_id, &tool_id)
        {
            self.session.active_tool.active_ids.remove(&tool_id);
        }

        result
    }

    /// Hand every active Action tool to the workbench now. The toolbar only
    /// sets the id; without this the tool would sit there highlighted until
    /// some unrelated event reached the workbench.
    pub(crate) fn dispatch_activated_tools(&mut self) {
        let wb_id = self.active_workbench_id();
        let pending: Vec<String> = self
            .session
            .active_tool
            .active_ids
            .iter()
            .filter(|id| self.tool_is_action(&wb_id, id))
            .cloned()
            .collect();
        for tool_id in pending {
            let result = self.call_workbench_input(
                &wb_id,
                &WorkbenchInputEvent::ToolActivated,
                Some(&tool_id),
            );
            if result.consumed {
                self.session.active_tool.active_ids.remove(&tool_id);
            }
            if result.redraw || result.consumed {
                self.redraw_needed = true;
            }
        }
    }

    fn tool_is_action(&self, wb_id: &WorkbenchId, tool_id: &str) -> bool {
        self.registry
            .tools_for(wb_id)
            .map(|tools| {
                tools.iter().any(|t| {
                    t.id == core_document::base_tool_id(tool_id)
                        && t.behavior == core_document::ToolBehavior::Action
                })
            })
            .unwrap_or(false)
    }

    /// Run a workbench's keyboard action, bound to a key, with its active
    /// tool, when that workbench is still the active one.
    pub(crate) fn run_bench_action(&mut self, workbench: &WorkbenchId, id: &str) {
        if *workbench != self.active_workbench_id() {
            return;
        }
        let active_tool = self.session.active_tool.active_ids.iter().next().cloned();
        let event = WorkbenchInputEvent::Action { id: id.to_string() };
        let result = self.call_workbench_input(workbench, &event, active_tool.as_deref());
        if result.redraw || result.consumed {
            self.redraw_needed = true;
        }
    }

    pub(crate) fn call_workbench_input(
        &mut self,
        wb_id: &WorkbenchId,
        event: &WorkbenchInputEvent,
        active_tool: Option<&str>,
    ) -> core_document::InputResult {
        // Workbenches project the cursor themselves when no geometry is
        // hovered (the sketcher casts onto its own sketch plane via
        // `WorkbenchRuntimeContext::viewport_to_plane`).
        let params = self.interaction_ctx_params();

        match self.with_workbench_ctx(wb_id, params, |wb, ctx| {
            wb.on_input(event, active_tool, ctx)
        }) {
            Some((result, outcome)) => {
                self.apply_hook_outcome(outcome, crate::app::workbench_host::HookSite::Interaction);
                result
            }
            None => core_document::InputResult::ignored(),
        }
    }

    /// The text a key press types for the active workbench, while it takes
    /// typed values and no text field has the keyboard: what the key types,
    /// unless it runs a shortcut and the workbench is not yet in the middle
    /// of a value; for Ctrl+V, what the clipboard holds.
    fn typed_text_of(&mut self, event: &WindowEvent) -> Option<String> {
        let WindowEvent::KeyboardInput { event: ke, .. } = event else {
            return None;
        };
        if ke.state != ElementState::Pressed {
            return None;
        }
        let wb_id = self.active_workbench_id();
        let (numeric, mid_value) = self
            .registry
            .workbench(&wb_id)
            .map(|wb| (wb.takes_numeric_input(), wb.takes_text_input()))
            .unwrap_or_default();
        let gfx = self.gfx.as_mut()?;
        if !numeric || gfx.ui_layer.wants_keyboard_input() {
            return None;
        }
        let ctrl = self.input.modifiers.control_key() || self.input.modifiers.super_key();
        let alt = self.input.modifiers.alt_key();
        let key = key_code_of(&ke.logical_key);
        if ctrl && !alt && key == core_document::KeyCode::V {
            return gfx.ui_layer.clipboard_text();
        }
        if ctrl || alt {
            return None;
        }
        let text = ke.text.as_ref()?.to_string();
        if text.is_empty() || text.chars().any(char::is_control) {
            return None;
        }
        let chord = core_document::Chord {
            ctrl: false,
            shift: self.input.modifiers.shift_key(),
            alt: false,
            key,
        };
        let shortcut =
            !crate::keymap::types_number(chord) && gfx.ui_layer.is_shortcut(chord, &wb_id);
        (mid_value || !shortcut).then_some(text)
    }

    fn convert_to_wb_event(&self, event: &WindowEvent) -> Option<WorkbenchInputEvent> {
        match event {
            WindowEvent::MouseInput { state, button, .. } => {
                let wb_button = match button {
                    MouseButton::Left => WbMouseButton::Left,
                    MouseButton::Middle => WbMouseButton::Middle,
                    MouseButton::Right => WbMouseButton::Right,
                    MouseButton::Other(n) => WbMouseButton::Other(*n),
                    _ => return None,
                };
                let viewport_pos = self.input.cursor_in_viewport.unwrap_or((0.0, 0.0));
                match state {
                    ElementState::Pressed => Some(WorkbenchInputEvent::MousePress {
                        button: wb_button,
                        viewport_pos,
                    }),
                    ElementState::Released => Some(WorkbenchInputEvent::MouseRelease {
                        button: wb_button,
                        viewport_pos,
                    }),
                }
            }
            WindowEvent::CursorMoved { .. } => {
                let viewport_pos = self.input.cursor_in_viewport?;
                Some(WorkbenchInputEvent::MouseMove { viewport_pos })
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let key = key_code_of(&event.logical_key);
                match event.state {
                    ElementState::Pressed => Some(WorkbenchInputEvent::KeyPress { key }),
                    ElementState::Released => Some(WorkbenchInputEvent::KeyRelease { key }),
                }
            }
            _ => None,
        }
    }

    /// The unit the measure tool reads in.
    pub(crate) fn measure_unit(&self) -> core_document::Unit {
        crate::app::measure::readout_unit(&self.session.document)
    }

    /// A click with the measure tool armed: the edge under the cursor, else
    /// a datum, else the face, else the point, joins the chain of picks; a
    /// click on nothing starts over.
    fn measure_click(&mut self) -> bool {
        let reading = self.measure_candidate();
        if self.try_pin_pick(reading.as_ref()) {
            return true;
        }
        let unit = self.measure_unit();
        let Some(chain) = &mut self.session.tools.measure else {
            return false;
        };
        let Some(reading) = reading else {
            if self.session.hover.body.is_some() || self.session.hover.edge.is_some() {
                return false;
            }
            let had = !chain.picks.is_empty();
            self.clear_measure();
            return had;
        };
        chain.push(reading);
        app_log::info(format!("Measured {}", chain.lines(unit).join(", ")));
        self.measure_changed();
        true
    }

    pub(crate) fn stop_measuring(&mut self) {
        self.session.tools.measure = None;
        self.session.tools.measurements.reset_active();
        self.session.hover.edge = None;
        self.session.hover.vertex = None;
    }

    /// The datum under the cursor, placed in the world, as a measure pick.
    pub(crate) fn datum_under_cursor(&self) -> Option<crate::app::measure::MeasurePick> {
        let id = self.session.hover.feature?;
        let document = &self.session.document;
        let placed = document.placed_datum(id)?;
        let (eye, ray) = self.cursor_ray()?;
        let (datum, point) =
            crate::app::measure::DatumPick::of(&placed.feature, placed.placement, eye, ray);
        Some(crate::app::measure::MeasurePick::Datum {
            name: placed.name,
            datum,
            point,
        })
    }

    /// The status bar's quick measure of the selection, a line each: asked
    /// again of the kernel only when the selection changes. Empty while it
    /// is turned off or nothing is picked.
    pub(crate) fn drive_quick_measure(&mut self) -> Vec<String> {
        if !self.user_settings.status_bar.quick_measure || self.display_placements_active() {
            self.session.tools.quick_measure = None;
            return Vec::new();
        }
        let picks = self.selection_picks();
        if picks.is_empty() {
            self.session.tools.quick_measure = None;
            return Vec::new();
        }
        if self
            .session
            .tools
            .quick_measure
            .as_ref()
            .is_none_or(|q| q.picks != picks)
        {
            let gap = self.ask_gap(&picks);
            self.session.tools.quick_measure =
                Some(crate::app::measure::QuickMeasure { picks, gap });
        }
        let unit = self.session.document.display_unit();
        self.session
            .tools
            .quick_measure
            .as_ref()
            .map(|q| q.lines(unit))
            .unwrap_or_default()
    }

    /// The faces and edges picked in the view as measure picks, in world
    /// space: the faces of the selected body in the order picked, then the
    /// edges.
    fn selection_picks(&self) -> Vec<crate::app::measure::MeasurePick> {
        use crate::app::measure::{MeasurePick, mesh_area};
        let body_id = core_document::BodyId;
        let mut picks = Vec::new();
        if let Some((body, _)) = self
            .session
            .selection
            .last_face_hit
            .filter(|(body, _)| self.session.selection.body == Some(*body))
        {
            let last = self
                .session
                .selection
                .last_face_hit
                .zip(self.session.selection.face_highlight.as_ref())
                .map(|((_, face), highlight)| (face, highlight));
            let faces = self
                .session
                .selection
                .earlier_faces
                .iter()
                .filter(|p| p.highlight.body == body)
                .map(|p| (p.face, &p.highlight))
                .chain(last);
            for (face, highlight) in faces {
                let area = highlight
                    .face
                    .and_then(|id| self.solid_face_area(body_id(highlight.body), id))
                    .unwrap_or_else(|| mesh_area(&highlight.mesh));
                picks.push(MeasurePick::Face {
                    point: face.point,
                    normal: face.normal,
                    surface: face.surface,
                    area,
                    body: Some(core_document::BodyId(body)),
                });
            }
        }
        for edge in &self.session.selection.edges {
            picks.push(MeasurePick::Edge {
                point: edge.point,
                direction: edge.direction,
                length: edge.length_mm,
                circle: edge.circle,
                body: Some(core_document::BodyId(edge.body)),
            });
        }
        picks
    }

    /// The area of face `face` of `body`'s drawn mesh, integrated by the
    /// kernel on the body's solid and kept for the mesh it was asked of;
    /// `None` for a body with no solid, whose faces are their triangles.
    pub(crate) fn solid_face_area(&self, body: core_document::BodyId, face: u32) -> Option<f64> {
        let document = &self.session.document;
        let geometry = document.derived().imported_geometry(body)?;
        let key = (body.0, geometry.revision, face);
        if let Some(known) = self.session.tools.face_areas.borrow().get(&key) {
            return *known;
        }
        let area = crate::app::measure::solid_face_area(document, body, face);
        let mut known = self.session.tools.face_areas.borrow_mut();
        // Faces of meshes since replaced are asked no more.
        known.retain(|(b, revision, _), _| *b != body.0 || *revision == geometry.revision);
        known.insert(key, area);
        area
    }

    /// With the last two of `picks` faces or edges of solids, ask the
    /// kernel for the least distance between them, under a token of its
    /// own.
    fn ask_gap(
        &mut self,
        picks: &[crate::app::measure::MeasurePick],
    ) -> Option<crate::app::measure::MeasureGap> {
        use crate::app::measure::{Part, gap_operands};
        let [(a, part_a, pa), (b, part_b, pb)] = gap_operands(picks)?;
        let first = Part::brep(&self.session.document, a, part_a, pa)?;
        let second = Part::brep(&self.session.document, b, part_b, pb)?;
        Some(Self::submit_gap(
            &mut self.kernel_worker,
            &mut self.session.tools.gap_token,
            self.session.tab,
            a,
            &first,
            &second,
        ))
    }

    pub(crate) fn submit_gap(
        worker: &mut kernel_worker::KernelWorker,
        token: &mut u64,
        tab: uuid::Uuid,
        body: core_document::BodyId,
        first: &crate::app::measure::Part,
        second: &crate::app::measure::Part,
    ) -> crate::app::measure::MeasureGap {
        *token += 1;
        let relative = first.placement.inverse().after(&second.placement);
        worker.request_min_distance(kernel_worker::KernelRequest::MinDistance {
            body_id: crate::app::tabs::worker_key(tab, body.0),
            token: *token,
            first: first.geometry.clone(),
            second: second.geometry.clone(),
            second_in_first: relative.rows(),
        });
        crate::app::measure::MeasureGap {
            token: *token,
            first_placement: first.placement,
            found: None,
        }
    }

    /// Where the pointer is over the window, in points: where a menu opened
    /// by it stands.
    pub(crate) fn pointer_in_points(&self) -> Option<[f32; 2]> {
        let gfx = self.gfx.as_ref()?;
        let (cx, cy) = self.input.cursor_in_viewport?;
        let vp = self.session.view.camera.viewport_info();
        let scale = gfx.ui_layer.pixels_per_point();
        Some([(vp.0 + cx) / scale, (vp.1 + cy) / scale])
    }

    /// A right click that did not pan: over a body, the menu for that body
    /// opens where the pointer is; anywhere else it closes whatever was open.
    fn open_viewport_menu(&mut self) -> bool {
        let Some(gfx) = self.gfx.as_ref() else {
            return false;
        };
        let body = self.session.hover.body.filter(|id| {
            // Sketch feature meshes pick as bodies too; they have no body menu.
            self.session
                .document
                .get_feature_meta(core_document::FeatureId(*id))
                .is_none()
        });
        let Some((cx, cy)) = self.input.cursor_in_viewport else {
            self.session.viewport_menu = None;
            return true;
        };
        let vp = self.session.view.camera.viewport_info();
        let scale = gfx.ui_layer.pixels_per_point();
        let face = self
            .session
            .hover
            .face
            .as_ref()
            .filter(|hover| Some(hover.body) == body)
            .map(|hover| hover.face);
        let repeat = self.last_tool_label();
        let point = self
            .session
            .hover
            .world_pos
            .filter(|_| body.is_some() && !self.display_placements_active());
        let others = self.menu_candidates(body.is_some());
        let face_target = body.and_then(|body| {
            let pick = self.face_hit_under_cursor(body)?;
            crate::contract::ViewportFaceTarget::capture(
                &self.session.document,
                core_document::BodyId(body),
                pick,
            )
        });
        if let Some(target) = face_target
            && !self.session.task_open
            && !self.registry.is_modal(&self.session.active_workbench.0)
        {
            self.select_viewport_menu_face(target);
        }
        self.session.viewport_menu = body.map(|body| crate::contract::ViewportMenu {
            similar: self.similar_seed(core_document::BodyId(body)),
            body: core_document::BodyId(body),
            at: [(vp.0 + cx) / scale, (vp.1 + cy) / scale],
            face: face_target.map(|target| target.face).or(face),
            face_target,
            point,
            repeat,
            others,
            preview: None,
        });
        true
    }

    /// A menu action replaces every previous pick with its captured face.
    pub(crate) fn select_viewport_menu_face(
        &mut self,
        target: crate::contract::ViewportFaceTarget,
    ) -> bool {
        if !target.is_current(&self.session.document) {
            return false;
        }
        let Some(highlight) = self.face_highlight_of(target.body.0, target.pick) else {
            return false;
        };
        replace_with_menu_face(&mut self.session.selection, target, highlight);
        self.session.active_document_object = None;
        self.session.active_body_id = Some(target.body);
        self.session.tools.similar = None;
        true
    }

    /// The ray from the eye through the cursor on the viewport, in world
    /// space: its origin and unit direction. `None` off the viewport.
    pub(crate) fn cursor_ray(&self) -> Option<(Vec3, Vec3)> {
        let cursor = self.input.cursor_in_viewport?;
        let camera = &self.session.view.camera;
        let vp = camera.viewport_info();
        let (origin, direction) = core_document::runtime::viewport_to_ray(
            camera.view_projection(),
            (vp.0 as u32, vp.1 as u32, vp.2, vp.3),
            cursor,
        )?;
        Some((Vec3::from_array(origin), Vec3::from_array(direction)))
    }

    pub(crate) fn toggle_body_under_cursor_selection(&mut self) -> bool {
        if self.display_placements_active() {
            let body = self.session.hover.body.filter(|id| {
                self.session
                    .document
                    .body(core_document::BodyId(*id))
                    .is_some()
            });
            let ctrl = self.input.modifiers.control_key();
            self.box_bodies(body.into_iter(), ctrl);
            return true;
        }
        // A click picks one body at most; the others a box took go.
        self.session.selection.earlier_bodies.clear();
        // A region of a closed sketch takes the click on its own, and Ctrl
        // takes a curve of one beside the regions.
        let ctrl = self.input.modifiers.control_key();
        if let Some((feature_id, part)) = self.part_under_cursor()
            && (ctrl || matches!(part, core_document::FeaturePart::Region(_)))
        {
            self.pick_part(feature_id, part, ctrl);
            return true;
        }
        // Sketch curves and datums first: their lines are far too thin for
        // the 1-pixel GPU pick to hit reliably, so clicks are matched
        // against them on the CPU with a proper pixel tolerance.
        if let Some(feature_id) = self.feature_under_cursor() {
            self.apply_tree_selection(crate::contract::TreeItemId::Feature(feature_id));
            self.session.selection.last_face_hit = None;
            self.session.selection.face_highlight = None;
            app_log::info(format!("Selected feature {feature_id:?}"));
            return true;
        }

        // An edge under the cursor takes the click before the face it
        // borders; Ctrl adds it to the picked edges, a plain click replaces
        // them.
        if let Some(hit) = self.session.hover.edge {
            let ctrl = self.input.modifiers.control_key();
            // A double click on an edge takes the edges a fillet or chamfer
            // following tangent edges runs on to from it: a round outline
            // in one go.
            let now = Instant::now();
            let double = self
                .session
                .selection
                .last_edge_click
                .is_some_and(|(t, body, edge)| {
                    body == hit.body && edge == hit.edge && now.duration_since(t).as_millis() < 400
                });
            self.session.selection.last_edge_click = Some((now, hit.body, hit.edge));
            if double
                && let Some(geometry) = self
                    .session
                    .document
                    .derived()
                    .imported_geometry(core_document::BodyId(hit.body))
            {
                self.session.selection.manual_picks = Default::default();
                let mesh = &geometry.mesh;
                let chain: Vec<crate::app::edges::EdgeHit> =
                    crate::app::edges::tangent_chain(&self.session.document, hit.body, hit.edge)
                        .into_iter()
                        .filter_map(|edge| crate::app::edges::edge_hit(mesh, hit.body, edge))
                        .collect();
                if !ctrl {
                    self.session.selection.edges.clear();
                }
                for edge in chain {
                    if !self
                        .session
                        .selection
                        .edges
                        .iter()
                        .any(|s| s.body == edge.body && s.edge == edge.edge)
                    {
                        self.session.selection.edges.push(edge);
                    }
                }
                if !ctrl || self.session.selection.body != Some(hit.body) {
                    self.session.selection.face_highlight = None;
                    self.session.selection.last_face_hit = None;
                }
                self.session.selection.body = Some(hit.body);
                app_log::info(format!(
                    "Selected {} edge(s) along the chain",
                    self.session.selection.edges.len()
                ));
                return true;
            }
            self.pick_edge(hit, ctrl);
            return true;
        }

        let filter = self.session.view.pick_filter;
        if let Some(hovered) = self.session.hover.body {
            // Picking only edges, a click on a body away from them takes
            // nothing.
            if filter == crate::contract::PickFilter::Edges {
                return true;
            }
            // A feature's own geometry is occasionally GPU-picked too (e.g.
            // clicking exactly on a sketch line): same selection path.
            let feature_id = core_document::FeatureId(hovered);
            if self.session.document.get_feature_meta(feature_id).is_some() {
                self.apply_tree_selection(crate::contract::TreeItemId::Feature(feature_id));
                self.session.selection.last_face_hit = None;
                return true;
            }

            // Face-first selection: the first click selects the FACE under the
            // cursor; a double click promotes to the whole body. A mesh has
            // no faces to pick, so a click on one takes the whole body.
            let now = Instant::now();
            let previous = self.session.selection.last_select_click;
            // Ctrl picks faces one after another, however quick.
            let is_double = !self.input.modifiers.control_key()
                && previous
                    .map(|(t, target)| target == hovered && now.duration_since(t).as_millis() < 400)
                    .unwrap_or(false);
            // Whether the last viewport click also landed on this body: a
            // selection made from the tree or by an import is not something
            // the next click should undo.
            let clicked_before = previous.is_some_and(|(_, target)| target == hovered);
            self.session.selection.last_select_click = Some((now, hovered));
            let already_whole = self.session.selection.body == Some(hovered)
                && self.session.selection.face_highlight.is_none()
                && clicked_before;
            let whole_mesh = self
                .session
                .document
                .is_mesh_body(core_document::BodyId(hovered))
                && !already_whole;

            let whole_only = filter == crate::contract::PickFilter::Bodies;
            // A double click on a face of a body built from features opens
            // the feature that made it, as a double click on its row would.
            let maker = (is_double
                && !whole_only
                && !self.registry.is_modal(&self.session.active_workbench.0))
            .then(|| self.face_hit_under_cursor(hovered))
            .flatten()
            .and_then(|face| {
                self.session
                    .document
                    .face_maker(core_document::BodyId(hovered), face.name)
            });
            if let Some(feature) = maker {
                self.apply_tree_activation(crate::contract::TreeItemId::Feature(feature));
                app_log::info("Editing the feature that made the face");
            } else if is_double || whole_mesh || (whole_only && !already_whole) {
                // The whole body the face belongs to: one part of an
                // assembly, not the assembly. A modelling bench works from
                // the tree, so there the body's row opens and scrolls into
                // view; an edit session keeps the tree still.
                self.session.selection.face_highlight = None;
                self.session.selection.body = Some(hovered);
                if !self.registry.is_modal(&self.session.active_workbench.0) {
                    self.session.selection.reveal_body = Some(core_document::BodyId(hovered));
                }
                app_log::info(format!("Selected body: {hovered:?}"));
            } else if self.session.selection.body == Some(hovered)
                && self.session.selection.face_highlight.is_none()
                && clicked_before
            {
                // Clicking an already fully-selected body deselects it.
                self.session.selection.body = None;
                self.session.selection.last_face_hit = None;
                app_log::info("Deselected body");
            } else {
                let ctrl = self.input.modifiers.control_key();
                // A face pick without Ctrl lets the edges go.
                if !ctrl {
                    self.session.selection.edges.clear();
                }
                let hit = self.face_hit_under_cursor(hovered);
                let highlight = hit.and_then(|face| self.face_highlight_of(hovered, face));
                self.pick_face(hovered, hit, highlight, ctrl);
            }
        } else if self.session.selection.body.is_some()
            || !self.session.selection.edges.is_empty()
            || self.session.selection.parts.is_some()
        {
            self.session.selection.clear_view();
            app_log::info("Deselected (clicked empty space)");
        }
        true
    }

    fn pick_edge(&mut self, hit: crate::app::edges::EdgeHit, ctrl: bool) {
        let already = self
            .session
            .selection
            .edges
            .iter()
            .position(|s| s.body == hit.body && s.edge == hit.edge);
        match (ctrl, already) {
            (true, Some(i)) => {
                self.session.selection.edges.remove(i);
            }
            (true, None) => self.session.selection.edges.push(hit),
            (false, _) => self.session.selection.edges = vec![hit],
        }
        // Ctrl keeps the faces picked on the same body beside the edges.
        if !ctrl || self.session.selection.body != Some(hit.body) {
            self.session.selection.face_highlight = None;
            self.session.selection.last_face_hit = None;
        }
        self.session.selection.body = Some(hit.body);
        self.manual_pick(hit.body, true, self.session.selection.edges.len());
        app_log::info(format!(
            "Selected {} edge(s)",
            self.session.selection.edges.len()
        ));
    }

    fn pick_face(
        &mut self,
        hovered: Uuid,
        hit: Option<core_document::FaceRef>,
        highlight: Option<FaceHighlight>,
        ctrl: bool,
    ) {
        // Ctrl adds a face of the body already picked on, or takes
        // a picked one out; otherwise the pick starts again.
        let adding = ctrl
            && self.session.selection.body == Some(hovered)
            && self
                .session
                .selection
                .last_face_hit
                .is_some_and(|(b, _)| b == hovered)
            && self.session.selection.face_highlight.is_some();
        self.session.selection.body = Some(hovered);
        match (adding, hit, highlight) {
            (true, Some(face), Some(highlight)) => self.toggle_face(face, highlight),
            (_, hit, highlight) => {
                self.session.selection.earlier_faces.clear();
                self.session.selection.last_face_hit = hit.map(|face| (hovered, face));
                self.session.selection.face_highlight = highlight;
            }
        }
        self.session.selection.reveal_face_maker =
            !self.registry.is_modal(&self.session.active_workbench.0);
        let picked = self.session.selection.face_refs().len();
        self.manual_pick(hovered, false, picked);
        if picked > 1 {
            app_log::info(format!("Selected {picked} faces"));
        } else {
            app_log::info(
                "Selected face (Ctrl adds more; double-click edits the feature that made it, or takes the whole body)",
            );
        }
    }

    /// The highlight of `face` of `body`: the triangles it is drawn with.
    pub(crate) fn face_highlight_of(
        &self,
        body: Uuid,
        face: core_document::FaceRef,
    ) -> Option<FaceHighlight> {
        let geometry = self
            .session
            .document
            .derived()
            .imported_geometry(core_document::BodyId(body))?;
        let (id, submesh) = face_submesh(
            &geometry.mesh,
            geometry.revision,
            self.hovered_triangle_of(body),
            face.point,
            face.normal,
        )?;
        let revision = self
            .session
            .selection
            .face_highlight
            .as_ref()
            .map(|f| f.revision.wrapping_add(1))
            .unwrap_or(0);
        Some(FaceHighlight {
            body,
            face: id,
            mesh: std::sync::Arc::new(submesh),
            revision,
        })
    }

    /// Ctrl's face pick: a face already picked is taken out, any other is
    /// added as the last ([`toggled`]).
    fn toggle_face(&mut self, face: core_document::FaceRef, highlight: FaceHighlight) {
        let mut picked: Vec<PickedFace> = std::mem::take(&mut self.session.selection.earlier_faces);
        if let (Some((_, last)), Some(last_highlight)) = (
            self.session.selection.last_face_hit,
            self.session.selection.face_highlight.take(),
        ) {
            picked.push(PickedFace {
                face: last,
                highlight: last_highlight,
            });
        }
        let mut picked = toggled(picked, PickedFace { face, highlight });
        let last = picked.pop();
        self.session.selection.earlier_faces = picked;
        self.session.selection.last_face_hit = last.as_ref().map(|p| (p.highlight.body, p.face));
        self.session.selection.face_highlight = last.map(|p| p.highlight);
    }

    /// The visible feature whose geometry passes within a few pixels of the
    /// cursor, as its bench measures it (a sketch: unprojected onto its
    /// plane and hit-tested in sketch coordinates). Hidden features are
    /// skipped; the nearest hit wins.
    pub(crate) fn feature_under_cursor(&self) -> Option<core_document::FeatureId> {
        let pick = self.viewport_pick()?;
        self.registry
            .pick_feature(&self.session.document, &pick, FEATURE_PICK_PX)
    }

    /// The cursor and the view it sits in, for picking features.
    pub(crate) fn viewport_pick(&self) -> Option<core_document::ViewportPick> {
        if self.display_placements_active() {
            return None;
        }
        let cursor = self.input.cursor_in_viewport?;
        let vp = self.session.view.camera.viewport_info();
        Some(core_document::ViewportPick {
            view_proj: self.session.view.camera.view_projection(),
            viewport: (vp.0 as u32, vp.1 as u32, vp.2, vp.3),
            cursor,
        })
    }

    /// The part of a visible feature under the cursor while no task or
    /// edit session is open: a curve within reach before a region, then
    /// the nearest the view, unless a body the pick found stands in front.
    pub(crate) fn part_under_cursor(
        &self,
    ) -> Option<(core_document::FeatureId, core_document::FeaturePart)> {
        if self.session.task_open || self.sketch_editing_active() {
            return None;
        }
        let pick = self.viewport_pick()?;
        let eye = Vec3::from_array(self.session.view.camera.position());
        let forward =
            (Vec3::from_array(self.session.view.camera.target()) - eye).normalize_or_zero();
        let depth = |p: [f32; 3]| (Vec3::from_array(p) - eye).dot(forward);
        let document = &self.session.document;
        // The body's depth read on the face under the cursor, its plane
        // there met by the cursor's ray: the pick's point is only as exact
        // as the depth buffer.
        let ray =
            core_document::runtime::viewport_to_ray(pick.view_proj, pick.viewport, pick.cursor);
        let body_depth =
            self.session
                .hover
                .body
                .filter(|b| {
                    document
                        .get_feature_meta(core_document::FeatureId(*b))
                        .is_none()
                })
                .and_then(|body| {
                    let on_face = self.face_ref_under_cursor(body).zip(ray).and_then(
                        |(face, (origin, dir))| {
                            let (point, normal) =
                                (Vec3::from_array(face.point), Vec3::from_array(face.normal));
                            let (origin, dir) = (Vec3::from_array(origin), Vec3::from_array(dir));
                            let facing = dir.dot(normal);
                            (facing.abs() > 1e-6)
                                .then(|| origin + dir * ((point - origin).dot(normal) / facing))
                        },
                    );
                    on_face
                        .map(|p| p.to_array())
                        .or(self.session.hover.world_pos)
                })
                .map(depth);
        let curve_last = |part: &core_document::FeaturePart| {
            !matches!(part, core_document::FeaturePart::Edge(_))
        };
        self.registry
            .parts_under_cursor(document, &pick, FEATURE_PICK_PX)
            .into_iter()
            .filter(|(_, hit)| body_depth.is_none_or(|d| depth(hit.point) <= d + PART_IN_FRONT_MM))
            .min_by(|(_, a), (_, b)| {
                curve_last(&a.part)
                    .cmp(&curve_last(&b.part))
                    .then(depth(a.point).total_cmp(&depth(b.point)))
            })
            .map(|(id, hit)| (id, hit.part))
    }

    /// Pick `part` of `feature` on its own: alone, or with `adding` beside
    /// the parts of it picked already, or taken out when it is one.
    /// Taking out the last leaves the whole feature selected.
    fn pick_part(
        &mut self,
        feature: core_document::FeatureId,
        part: core_document::FeaturePart,
        adding: bool,
    ) {
        let mut parts = self
            .session
            .selection
            .parts
            .take()
            .filter(|(f, _)| adding && *f == feature)
            .filter(|_| self.session.active_document_object == Some(feature))
            .map(|(_, parts)| parts)
            .unwrap_or_default();
        match parts.iter().position(|p| *p == part) {
            Some(i) if adding => {
                parts.remove(i);
            }
            Some(_) => {}
            None => parts.push(part),
        }
        if self.session.active_document_object != Some(feature)
            || self.session.selection.tree != Some(crate::contract::TreeItemId::Feature(feature))
        {
            self.apply_tree_selection(crate::contract::TreeItemId::Feature(feature));
        }
        self.session.selection.last_face_hit = None;
        self.session.selection.face_highlight = None;
        let regions = parts
            .iter()
            .filter(|p| matches!(p, core_document::FeaturePart::Region(_)))
            .count();
        let curves = parts.len() - regions;
        app_log::info(match (regions, curves) {
            (0, 0) => "Selected the whole feature".to_string(),
            (r, 0) => format!("Selected {r} region(s) (Ctrl adds more)"),
            (0, c) => format!("Selected {c} curve(s)"),
            (r, c) => format!("Selected {r} region(s), {c} curve(s)"),
        });
        self.session.selection.parts = (!parts.is_empty()).then_some((feature, parts));
    }

    /// Derive the face (surface point + normal) under the cursor from the
    /// picked body's mesh: the triangle the pick pass drew there, else the
    /// one nearest the picked point.
    fn face_hit_under_cursor(&self, body: Uuid) -> Option<core_document::FaceRef> {
        if self.display_placements_active() {
            return None;
        }
        let point = glam::Vec3::from_array(self.session.hover.world_pos?);
        let geometry = self
            .session
            .document
            .derived()
            .imported_geometry(core_document::BodyId(body))?;
        face_ref_at_pick(
            &geometry.mesh,
            geometry.revision,
            self.hovered_triangle_of(body),
            point,
        )
    }

    /// The face under the cursor on `body`, as benches are told of it:
    /// from the triangle the pick drew there, or, on a mesh small enough to
    /// search every frame, the triangle nearest the picked point.
    pub(crate) fn face_ref_under_cursor(&self, body: Uuid) -> Option<core_document::FaceRef> {
        if self.display_placements_active() {
            return None;
        }
        let point = glam::Vec3::from_array(self.session.hover.world_pos?);
        let geometry = self
            .session
            .document
            .derived()
            .imported_geometry(core_document::BodyId(body))?;
        let pick = self.hovered_triangle_of(body);
        if pick.is_none_or(|p| p.revision != geometry.revision)
            && geometry.mesh.indices.len() / 3 > HOVER_SEARCH_TRIANGLES
        {
            return None;
        }
        face_ref_at_pick(&geometry.mesh, geometry.revision, pick, point)
    }

    /// The triangle the pick drew under the cursor, when `body` is the one
    /// it found there.
    pub(crate) fn hovered_triangle_of(&self, body: Uuid) -> Option<HoveredTriangle> {
        self.session
            .hover
            .triangle
            .filter(|_| self.session.hover.body == Some(body))
    }
}

/// How near, in pixels, the cursor must come to a feature's lines to be
/// over it.
const FEATURE_PICK_PX: f32 = 8.0;

/// How far, in mm, a region may lie behind the face the pick found and
/// still take the cursor: a sketch drawn on a face lies on it.
const PART_IN_FRONT_MM: f32 = 0.05;

/// The most triangles a body may have for the face under the cursor to be
/// searched for each frame when the pick pass names no triangle.
const HOVER_SEARCH_TRIANGLES: usize = 50_000;

/// Maximum number of alternatives collected at a single cursor position.
const OTHER_PICKS: usize = 12;

/// The keys egui pastes with: Paste, Ctrl+V (Cmd+V on macOS, also by the
/// key's place for layouts without a V), Shift+Insert on Windows.
fn is_paste_key(modifiers: winit::keyboard::ModifiersState, key: &winit::event::KeyEvent) -> bool {
    use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
    let command = match cfg!(target_os = "macos") {
        true => modifiers.super_key(),
        false => modifiers.control_key(),
    };
    let v = match &key.logical_key {
        Key::Character(c) => c.eq_ignore_ascii_case("v"),
        _ => key.physical_key == PhysicalKey::Code(KeyCode::KeyV),
    };
    key.logical_key == Key::Named(NamedKey::Paste)
        || (command && v)
        || (cfg!(windows)
            && modifiers.shift_key()
            && key.logical_key == Key::Named(NamedKey::Insert))
}

fn surface_word(surface: kernel_api::FaceSurface) -> &'static str {
    use kernel_api::FaceSurface as S;
    match surface {
        S::Plane { .. } => "plane",
        S::Cylinder { .. } => "cylinder",
        S::Cone { .. } => "cone",
        S::Sphere { .. } => "sphere",
        S::Torus { .. } => "torus",
        _ => "face",
    }
}

/// Whether the ray from `origin` in `direction` meets the box `lo`..`hi`.
fn ray_meets_box(origin: Vec3, direction: Vec3, lo: [f32; 3], hi: [f32; 3]) -> bool {
    let (mut near, mut far) = (0.0f32, f32::MAX);
    for axis in 0..3 {
        let d = direction[axis];
        if d.abs() < 1e-12 {
            if origin[axis] < lo[axis] || origin[axis] > hi[axis] {
                return false;
            }
            continue;
        }
        let (a, b) = ((lo[axis] - origin[axis]) / d, (hi[axis] - origin[axis]) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    near <= far
}

/// The key a workbench is told of for a key the keyboard sent.
fn key_code_of(key: &winit::keyboard::Key) -> core_document::KeyCode {
    use winit::keyboard::{Key, NamedKey};
    match key {
        Key::Named(NamedKey::Escape) => core_document::KeyCode::Escape,
        Key::Named(NamedKey::Enter) => core_document::KeyCode::Enter,
        Key::Named(NamedKey::Space) => core_document::KeyCode::Space,
        Key::Named(NamedKey::Delete) => core_document::KeyCode::Delete,
        Key::Named(NamedKey::Backspace) => core_document::KeyCode::Backspace,
        Key::Named(NamedKey::Tab) => core_document::KeyCode::Tab,
        Key::Character(c) => match c.as_str() {
            "a" | "A" => core_document::KeyCode::A,
            "b" | "B" => core_document::KeyCode::B,
            "c" | "C" => core_document::KeyCode::C,
            "d" | "D" => core_document::KeyCode::D,
            "e" | "E" => core_document::KeyCode::E,
            "f" | "F" => core_document::KeyCode::F,
            "g" | "G" => core_document::KeyCode::G,
            "h" | "H" => core_document::KeyCode::H,
            "i" | "I" => core_document::KeyCode::I,
            "j" | "J" => core_document::KeyCode::J,
            "k" | "K" => core_document::KeyCode::K,
            "l" | "L" => core_document::KeyCode::L,
            "m" | "M" => core_document::KeyCode::M,
            "n" | "N" => core_document::KeyCode::N,
            "o" | "O" => core_document::KeyCode::O,
            "p" | "P" => core_document::KeyCode::P,
            "q" | "Q" => core_document::KeyCode::Q,
            "r" | "R" => core_document::KeyCode::R,
            "s" | "S" => core_document::KeyCode::S,
            "t" | "T" => core_document::KeyCode::T,
            "u" | "U" => core_document::KeyCode::U,
            "v" | "V" => core_document::KeyCode::V,
            "w" | "W" => core_document::KeyCode::W,
            "x" | "X" => core_document::KeyCode::X,
            "y" | "Y" => core_document::KeyCode::Y,
            "z" | "Z" => core_document::KeyCode::Z,
            "0" => core_document::KeyCode::Key0,
            "1" => core_document::KeyCode::Key1,
            "2" => core_document::KeyCode::Key2,
            "3" => core_document::KeyCode::Key3,
            "4" => core_document::KeyCode::Key4,
            "5" => core_document::KeyCode::Key5,
            "6" => core_document::KeyCode::Key6,
            "7" => core_document::KeyCode::Key7,
            "8" => core_document::KeyCode::Key8,
            "9" => core_document::KeyCode::Key9,
            "." => core_document::KeyCode::Period,
            "," => core_document::KeyCode::Comma,
            "-" => core_document::KeyCode::Minus,
            _ => core_document::KeyCode::Unknown,
        },
        _ => core_document::KeyCode::Unknown,
    }
}

fn replace_with_menu_face(
    selection: &mut super::session_state::Selection,
    target: crate::contract::ViewportFaceTarget,
    highlight: FaceHighlight,
) {
    selection.clear_view();
    selection.tree = None;
    selection.tree_also = None;
    selection.body = Some(target.body.0);
    selection.last_face_hit = Some((target.body.0, target.pick));
    selection.face_highlight = Some(highlight);
    selection.reveal_face_maker = true;
}

#[cfg(test)]
mod picking_faces {
    use super::*;

    /// The ray Select other casts finds a triangle in front of it at its
    /// distance, misses one beside it or behind it, and passes a box it
    /// does not meet.
    #[test]
    fn select_other_s_ray_meets_what_lies_across_it() {
        let tri = [
            Vec3::new(-1.0, -1.0, 5.0),
            Vec3::new(1.0, -1.0, 5.0),
            Vec3::new(0.0, 1.0, 5.0),
        ];
        let ahead = Vec3::Z;
        assert_eq!(ray_triangle(Vec3::ZERO, ahead, tri), Some(5.0));
        assert_eq!(
            ray_triangle(Vec3::new(3.0, 0.0, 0.0), ahead, tri),
            None,
            "beside it"
        );
        assert_eq!(ray_triangle(Vec3::ZERO, -ahead, tri), None, "behind");
        assert!(ray_meets_box(
            Vec3::ZERO,
            ahead,
            [-1.0, -1.0, 4.0],
            [1.0, 1.0, 6.0]
        ));
        assert!(!ray_meets_box(
            Vec3::new(3.0, 0.0, 0.0),
            ahead,
            [-1.0, -1.0, 4.0],
            [1.0, 1.0, 6.0]
        ));
    }

    fn face(body: Uuid, id: u32) -> PickedFace {
        PickedFace {
            face: core_document::FaceRef {
                point: [id as f32, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                surface: None,
                name: 0,
            },
            highlight: FaceHighlight {
                body,
                face: Some(id),
                mesh: Default::default(),
                revision: 0,
            },
        }
    }

    fn ids(picked: &[PickedFace]) -> Vec<u32> {
        picked.iter().filter_map(|p| p.highlight.face).collect()
    }

    #[test]
    fn ctrl_adds_new_faces_in_order_and_takes_a_picked_one_out() {
        let body = Uuid::new_v4();
        let picked = toggled(vec![face(body, 1)], face(body, 2));
        let picked = toggled(picked, face(body, 3));
        assert_eq!(ids(&picked), [1, 2, 3]);
        let picked = toggled(picked, face(body, 2));
        assert_eq!(ids(&picked), [1, 3], "picked again, it goes");
        let picked = toggled(picked, face(body, 3));
        assert_eq!(
            ids(&picked),
            [1],
            "the last going leaves the one before it last"
        );
    }

    #[test]
    fn a_face_with_no_kernel_id_is_always_added() {
        let body = Uuid::new_v4();
        let mut bare = face(body, 7);
        bare.highlight.face = None;
        let picked = toggled(vec![bare.clone()], bare);
        assert_eq!(picked.len(), 2);
    }

    #[test]
    fn right_click_face_replaces_previous_body_faces_and_tree_selection() {
        let previous = Uuid::new_v4();
        let clicked = Uuid::new_v4();
        let old = face(previous, 3);
        let new = face(clicked, 8);
        let row = crate::contract::TreeItemId::Body(core_document::BodyId(previous));
        let mut selection = super::super::session_state::Selection {
            body: Some(previous),
            last_face_hit: Some((previous, old.face)),
            face_highlight: Some(old.highlight.clone()),
            earlier_faces: vec![old],
            earlier_bodies: vec![previous],
            tree: Some(row),
            tree_also: Some((row, vec![core_document::FeatureId::new()])),
            ..Default::default()
        };
        let target = crate::contract::ViewportFaceTarget {
            body: core_document::BodyId(clicked),
            face: 8,
            pick: new.face,
            geometry_revision: 0,
            mutation_seq: 0,
        };
        replace_with_menu_face(&mut selection, target, new.highlight);
        assert_eq!(selection.body, Some(clicked));
        assert_eq!(selection.last_face_hit, Some((clicked, target.pick)));
        assert_eq!(
            selection
                .face_highlight
                .as_ref()
                .and_then(|highlight| highlight.face),
            Some(8)
        );
        assert!(selection.earlier_faces.is_empty());
        assert!(selection.earlier_bodies.is_empty());
        assert!(selection.tree.is_none());
        assert!(selection.tree_also.is_none());
    }
}
