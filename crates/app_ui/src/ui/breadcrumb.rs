//! A compact path in the space between the tabs and the selection actions.

use crate::contract::{SelectionLevel as Level, TreeItemId as Row, UiCommand};
use core_document::Document;
use egui::{RichText, Ui};
use std::borrow::Cow;
use ui_kit::tokens::*;

pub(super) struct Trail<'a> {
    pub doc: &'a Document,
    pub levels: &'a [Level],
    pub hovered: Option<Level>,
}

fn label(doc: &Document, level: Level) -> Option<Cow<'_, str>> {
    Some(match level {
        Level::Row(Row::Body(id)) => Cow::Borrowed(&doc.body(id)?.name),
        Level::Row(Row::Feature(id)) => Cow::Borrowed(&doc.get_feature_meta(id)?.name),
        Level::Row(Row::Component(id)) => Cow::Borrowed(&doc.component(id)?.name),
        Level::Row(Row::ImportedObject(id)) => {
            let node = doc.imported_object(id)?;
            Cow::Borrowed(
                doc.body_of_imported_object(id)
                    .and_then(|b| doc.body(b))
                    .map_or(node.name.as_str(), |b| b.name.as_str()),
            )
        }
        Level::Row(_) => return None,
        Level::Face(_, Some(id)) => Cow::Owned(format!("Face {}", u64::from(id) + 1)),
        Level::Face(_, None) => Cow::Borrowed("Face"),
        Level::Edge(_, id) => Cow::Owned(format!("Edge {}", u64::from(id) + 1)),
    })
}

impl Trail<'_> {
    pub fn show(&mut self, ui: &mut Ui, commands: &mut Vec<UiCommand>, width: f32) {
        let Some(&leaf) = self.levels.last() else {
            return;
        };
        let layout = |level| {
            let color = if level == leaf { TEXT1 } else { TEXT2 };
            let name = label(self.doc, level)?;
            Some(
                ui.painter()
                    .layout_no_wrap(name.into_owned(), ui_kit::sans(FONT_SM), color),
            )
        };
        let mut needed = 0.0;
        let mut labels = Vec::with_capacity(self.levels.len());
        for &level in self.levels {
            let Some(text) = layout(level) else { return };
            needed += text.size().x + 32.0;
            labels.push(text);
            if needed > width {
                break;
            }
        }
        let mut row = |ui: &mut Ui, level: Level, text: egui::WidgetText, compact: bool| {
            let button = egui::Button::new(text).frame(false).truncate();
            let response = ui.add(button);
            super::widget_map::note(ui.ctx(), || format!("crumb:{level:?}"), response.rect);
            if response.hovered() || response.has_focus() {
                self.hovered = Some(level);
            }
            if response.clicked() {
                commands.push(UiCommand::SelectLevel(level));
                if compact {
                    ui.close();
                }
            }
            response.on_hover_ui(|ui| {
                if let Some(name) = label(self.doc, level) {
                    ui.label(format!("Select {name} without moving the history marker"));
                }
            });
        };
        if needed > width {
            let Some(text) = label(self.doc, leaf) else {
                return;
            };
            let caption = if width < 144.0 {
                "Selection".to_owned()
            } else {
                format!("…  ›  {text}")
            };
            let button = ui.add_sized(
                [width.min(220.0), TAB_BAR - 6.0],
                egui::Button::new(caption).frame(false).truncate(),
            );
            super::widget_map::note(ui.ctx(), || "selection-path".into(), button.rect);
            egui::Popup::menu(&button).show(|ui| {
                ui_kit::widgets::fitted_menu(ui, |ui| {
                    ui.set_width(220.0);
                    for &level in self.levels {
                        if let Some(name) = label(self.doc, level) {
                            row(ui, level, name.into_owned().into(), true);
                        }
                    }
                });
            });
        } else {
            for (i, (&level, text)) in self.levels.iter().zip(labels).enumerate() {
                if i > 0 {
                    let both = matches!(
                        (self.levels[i - 1], level),
                        (Level::Row(Row::Feature(_)), Level::Row(Row::Feature(_)))
                    );
                    ui.label(RichText::new(if both { "/" } else { "›" }).color(TEXT3));
                }
                row(ui, level, text.into(), false);
            }
        }
    }
}
