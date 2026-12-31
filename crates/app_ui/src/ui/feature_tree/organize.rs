//! Filing and batch edits over the same feature ids as the history tree.
use super::*;
use crate::contract::UiCommand;
use core_document::TreeMarks;
use ui_kit::widgets::small_secondary_button;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::ui) enum Filter {
    #[default]
    All,
    Failed,
    Hidden,
    Suppressed,
    Frozen,
    External,
    Favorites,
    Folder(String),
    Group(String),
}
impl Filter {
    fn label(&self) -> &str {
        match self {
            Self::All => "All objects",
            Self::Failed => "Failed",
            Self::Hidden => "Hidden",
            Self::Suppressed => "Suppressed",
            Self::Frozen => "Frozen",
            Self::External => "External references",
            Self::Favorites => "Favorites",
            Self::Folder(name) | Self::Group(name) => name,
        }
    }
    pub(super) fn matches(&self, node: &TreeNode, doc: Option<&Document>) -> bool {
        let feature = match node.id {
            TreeItemId::Feature(id) => doc.and_then(|d| d.get_feature_meta(id)),
            _ => None,
        };
        let marks = feature.and_then(|n| n.marks.as_deref());
        match self {
            Self::All => true,
            Self::Failed => {
                node.error.is_some()
                    || node
                        .status
                        .as_ref()
                        .is_some_and(|s| s.state == core_document::FeatureState::Failed)
                    || node.defect
                    || node
                        .problem
                        .as_ref()
                        .is_some_and(|p| p.tone == ui_kit::widgets::Note::Error)
            }
            Self::Hidden => !node.visible,
            Self::Suppressed => node.suppressed,
            Self::Frozen => {
                node.frozen
                    || feature
                        .and_then(|n| n.body)
                        .and_then(|id| doc?.body(id))
                        .is_some_and(|b| b.frozen)
            }
            Self::External => {
                node.linked
                    || node.linked_file
                    || node
                        .body
                        .and_then(|id| doc?.body(id))
                        .is_some_and(|b| b.copy_of.is_some())
                    || feature.is_some_and(|n| {
                        doc.is_some_and(|d| {
                            d.feature_tree().dependencies(n.id).iter().any(|&id| {
                                d.get_feature_meta(id)
                                    .is_some_and(|other| other.body != n.body)
                            })
                        })
                    })
            }
            Self::Favorites => marks.is_some_and(|m| m.favorite),
            Self::Folder(name) => marks.is_some_and(|m| m.folder == *name),
            Self::Group(name) => marks.is_some_and(|m| m.group == *name),
        }
    }
}

#[derive(Clone, Default)]
struct Editor {
    selection: Vec<FeatureId>,
    folder: String,
    group: String,
    pattern: String,
}
fn action(ui: &mut Ui, label: &str) -> bool {
    let response = small_secondary_button(ui, label);
    super::super::widget_map::note(ui.ctx(), || format!("organize:{label}"), response.rect);
    response.clicked()
}

fn assign(doc: &Document, ids: &[FeatureId], edit: impl Fn(&mut TreeMarks)) -> UiCommand {
    UiCommand::OrganizeFeatures(
        ids.iter()
            .filter_map(|&id| {
                let mut marks = doc
                    .get_feature_meta(id)?
                    .marks
                    .as_deref()
                    .cloned()
                    .unwrap_or_default();
                edit(&mut marks);
                Some((id, marks))
            })
            .collect(),
    )
}

fn rename_rows(doc: &Document, ids: &[FeatureId], pattern: &str) -> Vec<(FeatureId, String)> {
    ids.iter()
        .enumerate()
        .filter_map(|(i, &id)| {
            let old = &doc.get_feature_meta(id)?.name;
            Some((
                id,
                pattern
                    .trim()
                    .replace("{n}", &(i + 1).to_string())
                    .replace("{name}", old),
            ))
        })
        .collect()
}

pub(in crate::ui) fn controls(
    ui: &mut Ui,
    doc: &Document,
    selected: TreeItemId,
    also: &[FeatureId],
    commands: &mut Vec<UiCommand>,
) -> Filter {
    let key = egui::Id::new(("row_filter", doc.id()));
    let mut filter = ui.data(|d| d.get_temp::<Filter>(key)).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add_space(4.);
        egui::ComboBox::from_id_salt("tree_scope")
            .width(135.)
            .selected_text(filter.label())
            .show_ui(ui, |ui| {
                for scope in [
                    Filter::All,
                    Filter::Favorites,
                    Filter::Failed,
                    Filter::Hidden,
                    Filter::Suppressed,
                    Filter::Frozen,
                    Filter::External,
                ] {
                    let label = scope.label();
                    if ui.selectable_label(filter == scope, label).clicked() {
                        filter = scope;
                    }
                }
                let mut folders = std::collections::BTreeSet::new();
                let mut groups = std::collections::BTreeSet::new();
                for marks in doc
                    .feature_tree()
                    .all_nodes()
                    .filter_map(|(_, n)| n.marks.as_deref())
                {
                    if !marks.folder.is_empty() {
                        folders.insert(&marks.folder);
                    }
                    if !marks.group.is_empty() {
                        groups.insert(&marks.group);
                    }
                }
                for (title, items) in [("Folders", folders), ("Groups", groups)] {
                    if items.is_empty() {
                        continue;
                    }
                    ui.separator();
                    ui.strong(title);
                    for name in items {
                        let scope = if title == "Folders" {
                            Filter::Folder(name.clone())
                        } else {
                            Filter::Group(name.clone())
                        };
                        ui.selectable_value(&mut filter, scope, name.as_str());
                    }
                }
            });
        let button = ui.button("Organize");
        egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let TreeItemId::Feature(primary) = selected else {
                    ui.label("Select features in the tree. Ctrl-click adds rows.");
                    return;
                };
                ui.set_width(254.);
                let mut ids: Vec<_> = std::iter::once(primary)
                    .chain(also.iter().copied())
                    .filter(|id| doc.get_feature_meta(*id).is_some())
                    .collect();
                ids.sort_by_key(|id| doc.get_feature_meta(*id).map(|n| (n.seq, *id)));
                ids.dedup();
                if ids.is_empty() {
                    return;
                }
                let key = key.with("draft");
                let mut edit = ui
                    .data_mut(|d| d.remove_temp::<Editor>(key))
                    .unwrap_or_default();
                if edit.selection != ids {
                    let marks = doc
                        .get_feature_meta(primary)
                        .and_then(|n| n.marks.as_deref());
                    edit = Editor {
                        selection: ids.clone(),
                        folder: marks.map(|m| m.folder.clone()).unwrap_or_default(),
                        group: marks.map(|m| m.group.clone()).unwrap_or_default(),
                        pattern: "Part {n}".into(),
                    };
                }
                ui.strong(format!("{} selected", ids.len()));
                let favorite = ids.iter().all(|id| {
                    doc.get_feature_meta(*id)
                        .and_then(|n| n.marks.as_ref())
                        .is_some_and(|m| m.favorite)
                });
                if action(
                    ui,
                    if favorite {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    },
                ) {
                    commands.push(assign(doc, &ids, |m| m.favorite = !favorite));
                    ui.close();
                }
                ui.horizontal(|ui| {
                    ui.label("Label");
                    for (label, color) in [
                        ("Blue", [78, 158, 245]),
                        ("Green", [64, 193, 139]),
                        ("Gold", [231, 179, 56]),
                        ("Rose", [239, 105, 129]),
                    ] {
                        let [r, g, b] = color;
                        if ui
                            .add(egui::Button::new("  ").fill(egui::Color32::from_rgb(r, g, b)))
                            .on_hover_text(label)
                            .clicked()
                        {
                            commands.push(assign(doc, &ids, |m| m.color = Some(color)));
                            ui.close();
                        }
                    }
                    if action(ui, "Clear") {
                        commands.push(assign(doc, &ids, |m| m.color = None));
                        ui.close();
                    }
                });
                for (folder, text) in [(true, &mut edit.folder), (false, &mut edit.group)] {
                    let name = if folder { "Folder" } else { "Group" };
                    ui.horizontal(|ui| {
                        let field = ui.add(
                            egui::TextEdit::singleline(text)
                                .hint_text(name)
                                .desired_width(138.),
                        );
                        super::super::widget_map::note(
                            ui.ctx(),
                            || format!("organize:{name}"),
                            field.rect,
                        );
                        if action(ui, &format!("Set {name}")) {
                            commands.push(assign(doc, &ids, |m| {
                                let slot = if folder { &mut m.folder } else { &mut m.group };
                                *slot = text.trim().into();
                            }));
                            ui.close();
                        }
                    });
                }
                ui.weak("Leave a name blank to remove membership.");
                ui.separator();
                ui.strong("Batch rename");
                ui.weak("{name} = current name, {n} = history number in this selection");
                let field = ui.text_edit_singleline(&mut edit.pattern);
                super::super::widget_map::note(ui.ctx(), || "organize:Pattern".into(), field.rect);
                let rows = rename_rows(doc, &ids, &edit.pattern);
                egui::ScrollArea::vertical()
                    .max_height(116.)
                    .show(ui, |ui| {
                        for (id, name) in &rows {
                            if let Some(old) = doc.get_feature_meta(*id) {
                                ui.label(format!("{} → {name}", old.name));
                            }
                        }
                    });
                if let Some(why) = doc.rename_conflict(&rows) {
                    ui.colored_label(DANGER, why);
                } else if action(ui, "Apply names") {
                    commands.push(UiCommand::RenameFeatures(rows));
                    ui.close();
                }
                ui.data_mut(|d| d.insert_temp(key, edit));
            });
        super::super::widget_map::note(ui.ctx(), || "organize:open".into(), button.rect);
    });
    ui.data_mut(|d| d.insert_temp(key, filter.clone()));
    filter
}
