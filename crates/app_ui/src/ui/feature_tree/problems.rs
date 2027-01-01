//! A live view of the tree's diagnostics, grouped by the failed input or build step.
use super::{Document, DocumentTree, TreeItemId, TreeNode};
use std::collections::HashMap;

pub(super) struct Group<'a> {
    pub root: &'a TreeNode,
    pub blocked: Vec<&'a TreeNode>,
}

pub(super) fn groups<'a>(model: &'a DocumentTree, doc: &Document) -> Vec<Group<'a>> {
    fn visit<'a>(nodes: &'a [TreeNode], rows: &mut Vec<&'a TreeNode>) {
        for node in nodes {
            if node.problem.is_some() {
                rows.push(node);
            }
            visit(&node.children, rows);
        }
    }
    let mut rows = Vec::new();
    visit(model.nodes(), &mut rows);
    let by_id: HashMap<_, _> = rows.iter().map(|&row| (row.id, row)).collect();
    let mut indices = HashMap::new();
    let mut groups = Vec::<Group>::new();
    for row in rows {
        let mut root = row;
        for _ in 0..by_id.len() {
            let TreeItemId::Feature(id) = root.id else {
                break;
            };
            let blocker = doc
                .derived()
                .status(id)
                .and_then(|s| s.blocked_by)
                .or_else(|| {
                    if root.problem.as_ref()?.tone != ui_kit::widgets::Note::Error {
                        return None;
                    }
                    doc.feature_tree()
                        .dependencies(id)
                        .into_iter()
                        .filter(|dep| doc.derived().error(*dep).is_some())
                        .min_by_key(|dep| doc.get_feature_meta(*dep).map(|n| n.seq))
                });
            let Some(&next) = blocker.and_then(|dep| by_id.get(&TreeItemId::Feature(dep))) else {
                break;
            };
            root = next;
        }
        let index = *indices.entry(root.id).or_insert_with(|| {
            groups.push(Group {
                root,
                blocked: Vec::new(),
            });
            groups.len() - 1
        });
        if row.id != root.id {
            groups[index].blocked.push(row);
        }
    }
    groups
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Panel {
    pub open: bool,
    pub focus: Option<TreeItemId>,
    pub jump: Option<TreeItemId>,
}

impl Panel {
    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        model: &DocumentTree,
        doc: &Document,
        activation: &mut Option<TreeItemId>,
    ) {
        use std::fmt::Write;
        let groups = groups(model, doc);
        ui.horizontal(|ui| {
            ui.strong("Problems");
            let copy = ui.add_enabled(!groups.is_empty(), egui::Button::new("Copy diagnostics"));
            super::super::widget_map::note(ui.ctx(), || "problems-copy".into(), copy.rect);
            if copy.clicked() {
                let mut text = String::new();
                for group in &groups {
                    for row in std::iter::once(group.root).chain(group.blocked.iter().copied()) {
                        let prefix = if row.id == group.root.id {
                            ""
                        } else {
                            "  Blocked: "
                        };
                        if let Some(problem) = &row.problem {
                            let _ = writeln!(
                                text,
                                "{prefix}{} · {}: {}",
                                row.label, problem.word, problem.why
                            );
                        }
                    }
                }
                ui.ctx().copy_text(text);
            }
            if ui.button("Close").clicked() {
                self.open = false;
            }
        });
        if groups.is_empty() {
            ui.label("No problems");
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("problems")
            .show(ui, |ui| {
                for group in groups {
                    let row = group.root;
                    let Some(problem) = &row.problem else {
                        continue;
                    };
                    ui.separator();
                    let response = ui.horizontal_wrapped(|ui| {
                        let show = ui.link(&row.label);
                        super::super::widget_map::note(
                            ui.ctx(),
                            || format!("problem-show:{}", row.label),
                            show.rect,
                        );
                        if show.clicked() {
                            self.jump = Some(row.id);
                        }
                        ui.strong(problem.word);
                        if matches!(row.id, TreeItemId::Feature(_)) && ui.button("Edit").clicked() {
                            self.jump = Some(row.id);
                            *activation = Some(row.id);
                        }
                    });
                    if self.focus == Some(row.id)
                        || group.blocked.iter().any(|b| Some(b.id) == self.focus)
                    {
                        response.response.scroll_to_me(Some(egui::Align::Min));
                    }
                    ui.label(&problem.why);
                    if !group.blocked.is_empty() {
                        ui.indent(row.id, |ui| {
                            ui.label(format!("Blocked ({})", group.blocked.len()));
                            for blocked in group.blocked {
                                let link = ui.link(&blocked.label);
                                if link.clicked() {
                                    self.jump = Some(blocked.id);
                                }
                                if let Some(problem) = &blocked.problem {
                                    link.on_hover_text(&problem.why);
                                }
                            }
                        });
                    }
                }
            });
        self.focus = None;
    }
}
