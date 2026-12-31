//! Keep the short label until a deliberate hover or help key. The diagram
//! is static, including when the user requests reduced motion.

mod examples;
mod picture;

use core_document::{Chord, ToolDescriptor};
use egui::Response;
use ui_kit::tokens::*;

const DELAY: f64 = 1.25;

pub(super) struct Help<'a> {
    pub key: Option<&'a Chord>,
    pub expanded: bool,
}

#[derive(Clone, Copy)]
enum Trigger {
    Hover(f64),
    Keyboard,
}

impl Help<'_> {
    pub fn show(
        &self,
        response: &Response,
        tool: &ToolDescriptor,
        label: &str,
        planned: Option<&str>,
    ) {
        if let Some(note) = planned {
            response
                .clone()
                .on_hover_text(format!("{label} (planned)\n{note}"));
            return;
        }
        if !self.expanded {
            response.clone().on_hover_text(label);
            return;
        }
        let ctx = &response.ctx;
        let id = response.id.with(&tool.id);
        let prior = ctx.data(|d| d.get_temp::<Trigger>(id));
        let keyboard = (response.has_focus() || response.hovered())
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1));
        let visible = egui::Tooltip::should_show_tooltip(response, true);
        let keep_key = response.has_focus() && matches!(prior, Some(Trigger::Keyboard));
        if (!keyboard && !visible && !response.hovered() && !keep_key)
            || response.clicked()
            || ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            if prior.is_some() {
                ctx.data_mut(|d| d.remove::<Trigger>(id));
            }
            return;
        }
        let Some(tip) = examples::lookup(&tool.id) else {
            response.clone().on_hover_text(label);
            return;
        };
        let now = ctx.input(|i| i.time);
        let trigger = if keyboard {
            Trigger::Keyboard
        } else {
            prior.unwrap_or(Trigger::Hover(now))
        };
        if prior.is_none() || keyboard {
            ctx.data_mut(|d| d.insert_temp(id, trigger));
        }
        if let Trigger::Hover(start) = trigger {
            if !visible {
                return;
            }
            let remaining = DELAY - (now - start);
            if remaining > 0.0 {
                ctx.request_repaint_after_secs(remaining as f32);
                response.clone().on_hover_text(label);
                return;
            }
        }
        egui::Tooltip::for_widget(response).width(290.0).show(|ui| {
            ui.label(label);
            ui.separator();
            picture::pair(ui, tip.picture);
            ui.label(tip.purpose);
            ui.label(format!("Pick: {}", tip.pick));
            ui.label(format!("Example: {}", tip.example));
            if self.key.is_none() {
                ui.colored_label(TEXT2, "No shortcut assigned");
            }
            let guide = ui.hyperlink_to(
                "Open guide",
                format!("{}{}", super::menu_bar::GUIDES, tip.guide),
            );
            super::widget_map::note(ui.ctx(), || "expanded-tip-guide".into(), guide.rect);
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliberate_help_keeps_the_current_key_and_reason_and_can_be_disabled() {
        let ctx = egui::Context::default();
        let tool = ToolDescriptor::new_action("design.pad", "Pad", None::<String>);
        let frame = |time: f64, expanded: bool, key: bool, pos: egui::Pos2| {
            let mut events = Vec::new();
            if ctx.pointer_hover_pos() != Some(pos) {
                events.push(egui::Event::PointerMoved(pos));
            }
            if key {
                events.push(egui::Event::Key {
                    key: egui::Key::F1,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut center = egui::Pos2::ZERO;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let button = ui.button("Tool");
                    center = button.rect.center();
                    let chord = core_document::Chord::parse("Shift+P").unwrap();
                    Help {
                        key: Some(&chord),
                        expanded,
                    }
                    .show(
                        &button,
                        &tool,
                        "Pad (Shift+P)\nSelect a sketch.",
                        None,
                    );
                },
            );
            output.textures_delta.clear();
            let text = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            (center, text)
        };
        let pos = frame(0., true, false, egui::pos2(500., 500.)).0;
        frame(1., true, false, pos);
        frame(1.05, true, false, pos);
        frame(1.65, true, false, pos);
        let short = frame(1.8, true, false, pos).1;
        assert!(
            short.contains("Shift+P")
                && short.contains("Select a sketch.")
                && !short.contains("Open guide"),
            "{short}"
        );
        frame(2.5, true, false, pos);
        let full = frame(2.7, true, false, pos).1;
        assert!(
            full.contains("Open guide") && full.contains("Example:") && full.contains("Shift+P"),
            "{full}"
        );
        frame(2.8, true, false, egui::pos2(500., 500.));
        frame(2.9, true, true, pos);
        let requested = frame(2.95, true, false, pos).1;
        assert!(requested.contains("Open guide"), "{requested}");
        let off = frame(3., false, false, pos).1;
        let short_again = frame(4., false, false, pos).1;
        assert!(
            !off.contains("Open guide")
                && short_again.contains("Pad")
                && !short_again.contains("Open guide"),
            "{short_again}"
        );
    }
}
