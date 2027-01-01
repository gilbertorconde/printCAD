//! Keyboard ownership for the temporary held view.

use winit::event::WindowEvent;

use crate::PrintCadApp;
use crate::contract::Screen;

impl PrintCadApp {
    /// Eligible presses, including repeats that must not reach a widget.
    pub(super) fn peek_key_focus(&self, event: &WindowEvent) -> Option<bool> {
        let WindowEvent::KeyboardInput {
            event: key,
            is_synthetic: false,
            ..
        } = event
        else {
            return None;
        };
        if !key.state.is_pressed()
            || !self.input.window_focused
            || self.session.screen != Screen::Workspace
            || (self.input.cursor_in_viewport.is_none() && self.input.cursor_in_side.is_none())
            || self.peek_key().is_some()
            || self.input.mouse_buttons_down != 0
            || self.session.gestures.held.is_some()
            || self.session.card.is_some()
            || self.session.viewport_menu.is_some()
            || self.session.bench_menu.is_some()
            || self.questions.unsaved.is_some()
            || self.questions.save_over.is_some()
            || self.session.file.mesh_units_pending.is_some()
            || !self
                .gfx
                .as_ref()
                .is_some_and(|gfx| gfx.ui_layer.radial_available())
        {
            return None;
        }
        let bench = self
            .registry
            .workbench(&self.session.active_workbench.0)
            .ok()?;
        (!bench.takes_text_input()).then(|| bench.takes_numeric_input())
    }
}
