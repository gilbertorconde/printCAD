//! The viewport's context menus: what a right click on a body offers, and
//! a menu a bench opened at the pointer for something of its own
//! (`HostRequest::OpenMenu`).
//!
//! The host owns the request and passes it in each frame; this draws it
//! where the click landed and answers with commands, the last of which
//! closes it. A click anywhere else, or Escape, closes it too.

use egui::{Area, Context, Order, RichText};
use ui_kit::sans;
use ui_kit::tokens::*;
use ui_kit::widgets::Card;

use super::UiCommand;
use super::keymap::Keymap;
use crate::contract::{BenchMenu, ViewportMenu};

const MENU_WIDTH: f32 = 150.0;

/// The bench's own menu: its entries, a ticked one lit, each pick sent
/// to the bench that opened it with [`MenuScope::Popup`] and its tag.
///
/// [`MenuScope::Popup`]: core_document::MenuScope::Popup
pub fn draw_bench_menu(ctx: &Context, menu: &BenchMenu, commands: &mut Vec<UiCommand>) {
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        commands.push(UiCommand::CloseViewportMenu);
        return;
    }
    let response = Area::new(egui::Id::new("bench_menu"))
        .order(Order::Foreground)
        .fixed_pos(egui::pos2(menu.at[0], menu.at[1]))
        .constrain(true)
        .interactable(true)
        .show(ctx, |ui| {
            Card::floating().padding(6.0).radius(5.0).show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                    ui.set_max_width(MENU_WIDTH);
                    ui.set_min_width(MENU_WIDTH);
                    for entry in &menu.items {
                        if entry.separator_before {
                            ui.separator();
                        }
                        let text = RichText::new(&entry.label).font(sans(FONT_SM));
                        let row = ui.add_enabled(
                            entry.enabled,
                            egui::Button::selectable(entry.checked, text),
                        );
                        let row = match &entry.hint {
                            Some(hint) => row.on_hover_text(hint),
                            None => row,
                        };
                        if row.clicked() {
                            commands.push(UiCommand::BenchCommand {
                                workbench: menu.bench.clone(),
                                id: entry.id.clone(),
                                scope: core_document::MenuScope::Popup(menu.tag.clone()),
                            });
                            commands.push(UiCommand::CloseViewportMenu);
                        }
                    }
                });
            });
        });
    let pressed_elsewhere = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !response.response.rect.contains(p))
    });
    if pressed_elsewhere {
        commands.push(UiCommand::CloseViewportMenu);
    }
}

pub fn draw(
    ctx: &Context,
    menu: &ViewportMenu,
    inputs: &crate::contract::UiFrameInputs<'_>,
    keymap: &Keymap,
    commands: &mut Vec<UiCommand>,
    local: &mut Option<super::MenuLocal>,
) {
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        commands.push(UiCommand::CloseViewportMenu);
        return;
    }
    let document = &*inputs.document;
    let registry = &*inputs.registry;
    let name = document
        .body(menu.body)
        .map(|b| b.name.clone())
        .unwrap_or_else(|| "Body".to_string());
    let imported = document.imported_object_for_body(menu.body);

    let mut preview = None;
    let response = Area::new(egui::Id::new("viewport_menu"))
        .order(Order::Foreground)
        .fixed_pos(egui::pos2(menu.at[0], menu.at[1]))
        .constrain(true)
        .interactable(true)
        .show(ctx, |ui| {
            Card::floating().padding(6.0).radius(5.0).show(ui, |ui| {
                // Taller than the window, the menu scrolls rather than
                // running off it.
                let room = ctx.content_rect().height() - 2.0 * SPACE_4;
                egui::ScrollArea::vertical()
                    .max_height(room)
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            // An area offers the rest of the screen; the menu takes a
                            // column's worth of it.
                            ui.set_max_width(MENU_WIDTH);
                            ui.set_min_width(MENU_WIDTH);
                            // Rows as the tree's menus draw them: no frame until hovered,
                            // the full width of the menu.
                            egui::containers::menu::menu_style(ui.style_mut());
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(&name).font(sans(FONT_XS)).color(TEXT3));
                            ui.separator();
                            if let Some(target) = menu.face_target {
                                draw_face_actions(ui, target, inputs, commands);
                                ui.separator();
                            }
                            if let Some(tool) = &menu.repeat {
                                if item(ui, &format!("Repeat {tool}")) {
                                    commands.push(UiCommand::RepeatLastTool);
                                }
                                ui.separator();
                            }
                            if item(ui, "Show in tree") {
                                commands.push(UiCommand::RevealInTree(menu.body));
                            }
                            if item(ui, "Select body") {
                                commands.push(UiCommand::SelectBody(menu.body));
                            }
                            if menu.similar.is_some() {
                                let open = ui.button("Select similar");
                                super::widget_map::note(
                                    ui.ctx(),
                                    || "select-similar".into(),
                                    open.rect,
                                );
                                if open.clicked() {
                                    commands.push(UiCommand::Similar(
                                        crate::contract::SimilarAction::Start,
                                    ));
                                }
                            }
                            if !menu.others.is_empty() {
                                ui.menu_button("Select other", |ui| {
                                    for (index, label) in menu.others.iter().enumerate() {
                                        let row = ui.button(label);
                                        if row.hovered() || row.has_focus() {
                                            preview = Some(index);
                                        }
                                        if row.clicked() {
                                            commands.push(UiCommand::SelectOther {
                                                index,
                                                ctrl: ui.input(|i| i.modifiers.ctrl),
                                            });
                                            commands.push(UiCommand::CloseViewportMenu);
                                        }
                                    }
                                });
                            }
                            if let Some(face) = menu.face
                                && item(ui, "Look at")
                            {
                                commands.push(UiCommand::LookAtFace {
                                    body: menu.body,
                                    face,
                                });
                            }
                            if document.can_repair(menu.body)
                                && shape_button(ui, "shape-repair", "Repair shape").clicked()
                            {
                                commands.push(UiCommand::RepairShapes(vec![menu.body]));
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            if document.can_convert(menu.body)
                                && shape_button(ui, "shape-convert", "Convert to solid").clicked()
                            {
                                commands.push(UiCommand::ConvertToSolid(vec![menu.body]));
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            if document.can_refine(menu.body)
                                && shape_button(ui, "shape-refine", "Refine shape").clicked()
                            {
                                commands.push(UiCommand::RefineShapes(vec![menu.body]));
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            if item(ui, "Hide") {
                                // An imported part hides as its row does; any other
                                // body hides itself.
                                commands.push(match imported {
                                    Some(node) => UiCommand::SetImportedVisibility {
                                        node,
                                        visible: false,
                                    },
                                    None => UiCommand::SetBodyVisible {
                                        body: menu.body,
                                        visible: false,
                                    },
                                });
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            let linked = document.body(menu.body).is_some_and(|b| b.link.is_some());
                            if linked {
                                if item(ui, "Reload from file") {
                                    commands.push(UiCommand::ReloadLink(menu.body));
                                    commands.push(UiCommand::CloseViewportMenu);
                                }
                                if item(ui, "Open the file") {
                                    commands.push(UiCommand::OpenLinkSource(menu.body));
                                    commands.push(UiCommand::CloseViewportMenu);
                                }
                                if item(ui, "Relink…") {
                                    commands.push(UiCommand::Relink(menu.body));
                                    commands.push(UiCommand::CloseViewportMenu);
                                }
                            }
                            if item(ui, "Isolate") {
                                commands.push(UiCommand::Isolate(Some(menu.body)));
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            if document.bodies().iter().any(|b| b.hidden)
                                && item(ui, "Show all bodies")
                            {
                                commands.push(UiCommand::ShowAllBodies);
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            ui.separator();
                            if super::body_menu::body_entries(
                                ui, document, menu.body, menu.face, menu.point, commands, local,
                            ) {
                                commands.push(UiCommand::CloseViewportMenu);
                            }
                            // What the benches offer for this body, after the host's
                            // own entries.
                            let scope = core_document::MenuScope::ViewportBody(menu.body);
                            let bench_items = registry.menu_items(&scope, document);
                            if !bench_items.is_empty() {
                                ui.separator();
                            }
                            for (workbench, entry) in bench_items {
                                if entry.separator_before {
                                    ui.separator();
                                }
                                let mut button = egui::Button::new(
                                    RichText::new(&entry.label).font(sans(FONT_SM)),
                                );
                                if let Some(key) = keymap.text(&entry.id) {
                                    button = button.shortcut_text(
                                        RichText::new(key).font(sans(FONT_SM)).color(TEXT3),
                                    );
                                }
                                let button = ui.add_enabled(entry.enabled, button);
                                let button = match &entry.hint {
                                    Some(hint) => button.on_hover_text(hint),
                                    None => button,
                                };
                                if button.clicked() {
                                    commands.push(UiCommand::BenchCommand {
                                        workbench: workbench.clone(),
                                        id: entry.id.clone(),
                                        scope: scope.clone(),
                                    });
                                    commands.push(UiCommand::CloseViewportMenu);
                                }
                            }
                        });
                    });
            });
        });

    if preview != menu.preview {
        commands.push(UiCommand::PreviewOther(preview));
    }

    // A press anywhere but on the menu dismisses it; the press itself still
    // reaches whatever it landed on.
    let pressed_elsewhere = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !response.response.rect.contains(p))
    }) && !ctx
        .input(|i| i.pointer.interact_pos())
        .and_then(|p| ctx.layer_id_at(p))
        // A submenu the menu opened lies outside it, above the view.
        .is_some_and(|layer| layer.order >= Order::Foreground);
    if pressed_elsewhere {
        commands.push(UiCommand::CloseViewportMenu);
    }
}

/// The first action group stays ahead of repeat, selection and body actions.
fn draw_face_actions(
    ui: &mut egui::Ui,
    target: crate::contract::ViewportFaceTarget,
    inputs: &crate::contract::UiFrameInputs<'_>,
    commands: &mut Vec<UiCommand>,
) {
    use crate::contract::ViewportFaceAction;

    let document = &*inputs.document;
    let registry = &*inputs.registry;
    let enabled = inputs.task.is_none()
        && !inputs.file.read_only
        && !inputs.file.read_only_links.contains(&target.body)
        && !registry.is_modal(&inputs.active_workbench.0)
        && target.is_current(document);
    let owner = target.editable_owner(document, registry);
    let label = owner
        .and_then(|owner| document.get_feature_meta(owner))
        .map(|node| format!("Edit {}", node.name))
        .unwrap_or_else(|| "Edit owner".into());
    let edit = ui.add_enabled(enabled && owner.is_some(), egui::Button::new(label));
    super::widget_map::note(ui.ctx(), || "viewport-face:edit-owner".into(), edit.rect);
    let edit = edit.on_hover_text(if owner.is_some() {
        "Edit the existing feature that made this face; no new feature is added"
    } else {
        "This face has no editable parametric owner"
    });
    if edit.clicked()
        && let Some(owner) = owner
    {
        commands.push(UiCommand::ViewportFaceAction {
            target,
            action: ViewportFaceAction::EditOwner(owner),
        });
        commands.push(UiCommand::CloseViewportMenu);
    }

    let scope = target.scope();
    let items = registry.menu_items(&scope, document);
    if items.is_empty() {
        return;
    }
    let disclosure = ui.add_enabled_ui(enabled, |ui| {
        ui.menu_button("New direct edit", |ui| {
            ui.label(
                RichText::new("Adds a feature; keeps the owner unchanged")
                    .font(sans(FONT_XS))
                    .color(TEXT3),
            );
            ui.separator();
            for (workbench, entry) in &items {
                let row = ui.add_enabled(entry.enabled, egui::Button::new(&entry.label));
                super::widget_map::note(
                    ui.ctx(),
                    || format!("viewport-face:new:{}", entry.id),
                    row.rect,
                );
                let row = match &entry.hint {
                    Some(hint) => row.on_hover_text(hint),
                    None => row,
                };
                if row.clicked() {
                    commands.push(UiCommand::ViewportFaceAction {
                        target,
                        action: ViewportFaceAction::NewDirectEdit {
                            workbench: workbench.clone(),
                            id: entry.id.clone(),
                        },
                    });
                    commands.push(UiCommand::CloseViewportMenu);
                }
            }
        })
    });
    super::widget_map::note(
        ui.ctx(),
        || "viewport-face:new-direct-edit".into(),
        disclosure.inner.response.rect,
    );
}

fn item(ui: &mut egui::Ui, label: &str) -> bool {
    ui.button(label).clicked()
}

pub(super) fn shape_button(ui: &mut egui::Ui, icon: &str, label: &str) -> egui::Response {
    let button = match ui_kit::icon::image(ui.ctx(), icon, 16., ICON) {
        Some(image) => egui::Button::image_and_text(image, label),
        None => egui::Button::new(label),
    };
    ui.add(button)
}
