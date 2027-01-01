//! An area reserved beside the tabs, never over the model.

use core_document::{ToolDescriptor, WorkbenchRuntimeContext};
use egui::{Popup, Ui, Vec2};
use ui_kit::tokens::*;
use ui_kit::widgets::{ToolButtonState, fitted_menu, tool_button};

use crate::contract::{ActiveTool, context_tools};

const COMPACT: f32 = 86.0;
const FULL: f32 = 182.0;

pub(super) struct Actions<'a> {
    tools: &'a [ToolDescriptor],
    ranked: Vec<usize>,
    full_menu: Option<egui::Id>,
    trial: bool,
}

impl<'a> Actions<'a> {
    pub fn for_selection(
        registry: &'a core_document::DocumentService,
        bench: &core_document::WorkbenchId,
        settings: &settings::UserSettings,
        ctx: &WorkbenchRuntimeContext,
        selected: bool,
        trial: bool,
    ) -> Self {
        let tools = registry.tools_for(bench).unwrap_or_default();
        let ranked = if (selected || trial)
            && let Ok(owner) = registry.workbench(bench)
        {
            let states: Vec<_> = tools
                .iter()
                .map(|t| {
                    if trial {
                        core_document::workbench::ToolState::ready(
                            owner.task_suggestion(&t.id, ctx),
                        )
                    } else {
                        owner.tool_state(&t.id, ctx)
                    }
                })
                .collect();
            context_tools(tools, &states, settings)
        } else {
            Vec::new()
        };
        Self {
            tools,
            ranked,
            full_menu: None,
            trial,
        }
    }

    pub fn open_list(
        &mut self,
        popup: egui::Id,
        registry: &core_document::DocumentService,
        bench: &core_document::WorkbenchId,
        settings: &settings::UserSettings,
        ctx: &WorkbenchRuntimeContext,
    ) {
        self.full_menu = Some(popup);
        if !self.trial
            && self.ranked.is_empty()
            && let Ok(owner) = registry.workbench(bench)
        {
            let declared = registry
                .descriptor(bench)
                .map_or(&[][..], |d| d.radial.as_slice());
            for id in crate::contract::RadialView::chosen_ids(bench, declared, self.tools, settings)
            {
                if let Some(i) = self
                    .tools
                    .iter()
                    .position(|t| t.id == id && t.planned.is_none())
                    && owner.tool_state(&id, ctx).reason.is_none()
                {
                    self.ranked.push(i);
                }
            }
        }
    }

    pub fn width(available: f32, spare: f32) -> f32 {
        if available >= 760.0 && spare >= FULL {
            FULL
        } else {
            COMPACT
        }
    }

    pub fn show(&self, ui: &mut Ui, active: &mut ActiveTool, width: f32) -> Option<usize> {
        let mut requested = None;
        let mut choose = |i: usize| {
            if self.trial {
                requested = Some(i);
            } else {
                let tool = &self.tools[i];
                active.activate(self.tools, tool, &tool.id);
            }
        };
        if self.ranked.is_empty() {
            return None;
        }
        let direct = if width >= FULL && self.full_menu.is_none() {
            self.ranked.len().min(4)
        } else {
            0
        };
        let (icons, rest) = self.ranked.split_at(direct);
        ui.allocate_ui_with_layout(
            Vec2::new(width, TAB_BAR - 2.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &i in icons {
                    let tool = &self.tools[i];
                    let label = if self.trial {
                        std::borrow::Cow::Owned(format!("Preview {}", tool.label))
                    } else {
                        std::borrow::Cow::Borrowed(tool.label.as_str())
                    };
                    let button = tool_button(
                        ui,
                        tool.icon.unwrap_or("more"),
                        &label,
                        TAB_BAR - 6.0,
                        ToolButtonState {
                            enabled: true,
                            active: false,
                            planned: None,
                            menu: false,
                        },
                    );
                    super::widget_map::note(
                        ui.ctx(),
                        || format!("action:{}", tool.id),
                        button.rect,
                    );
                    if button.clicked() {
                        choose(i);
                    }
                }
                if !rest.is_empty() {
                    let button = ui.button(if direct == 0 { "Actions" } else { "More" });
                    super::widget_map::note(ui.ctx(), || "selection-actions".into(), button.rect);
                    let mut popup = Popup::menu(&button);
                    if let Some(id) = self.full_menu {
                        popup = popup.id(id);
                    }
                    popup.show(|ui| {
                        fitted_menu(ui, |ui| {
                            for &i in rest {
                                let tool = &self.tools[i];
                                let button = if self.trial {
                                    ui.button(format!("Preview {}", tool.label))
                                } else {
                                    ui.button(&tool.label)
                                };
                                super::widget_map::note(
                                    ui.ctx(),
                                    || format!("action:{}", tool.id),
                                    button.rect,
                                );
                                if button.clicked() {
                                    choose(i);
                                    ui.close();
                                }
                            }
                        })
                    });
                }
            },
        );
        requested
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::TabInfo;
    use crate::ui::tab_bar::draw_tab_bar;

    #[test]
    fn suggestions_leave_tabs_and_viewport_in_place_even_on_a_crowded_row() {
        let tools: Vec<_> = (0..5)
            .map(|i| ToolDescriptor::new_action(format!("tool{i}"), "Edit", None::<String>))
            .collect();
        for (width, count, menu) in [(1200.0, 2, "More"), (520.0, 8, "Actions")] {
            let ctx = egui::Context::default();
            ui_kit::theme::apply_theme(&ctx);
            let tabs: Vec<_> = (0..count)
                .map(|i| TabInfo {
                    tab: uuid::Uuid::from_u128(i),
                    name: format!("Part {i}"),
                    dirty: false,
                    active: i == 0,
                    blank: false,
                    read_only: false,
                    has_file: true,
                })
                .collect();
            let mut doc = core_document::Document::new("Test");
            let body = doc.create_body(Some("Bracket".into()));
            let path = [
                crate::contract::SelectionLevel::Row(crate::contract::TreeItemId::Body(body)),
                crate::contract::SelectionLevel::Face(body, Some(4)),
            ];
            let frame = |ranked: Vec<usize>| {
                let picked = !ranked.is_empty();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(width, 480.0));
                let mut view = egui::Rect::NOTHING;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        draw_tab_bar(
                            ui,
                            &tabs,
                            &mut Vec::new(),
                            Some(&Actions {
                                tools: &tools,
                                ranked: ranked.clone(),
                                full_menu: None,
                                trial: false,
                            }),
                            &mut ActiveTool::default(),
                            &mut crate::ui::breadcrumb::Trail {
                                doc: &doc,
                                levels: if picked { &path } else { &[] },
                                hovered: None,
                            },
                        );
                        view = ui.available_rect_before_wrap();
                    },
                );
                output.textures_delta.clear();
                let position = |label: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos),
                            _ => None,
                        })
                };
                if picked {
                    let step = position(if count == 8 { "Selection" } else { "Face 5" }).unwrap();
                    assert!(
                        step.x > position("+").unwrap().x && step.x < position(menu).unwrap().x
                    );
                }
                (view, position("+").unwrap(), position(menu))
            };
            let (empty, plus, _) = frame(Vec::new());
            let (selected, new_plus, button) = frame(vec![0, 1, 2, 3, 4]);
            assert_eq!(empty, selected);
            assert_eq!(plus, new_plus);
            let button = button.unwrap();
            assert!(button.x > plus.x && button.x < width && button.y < selected.top());
        }
    }
}
