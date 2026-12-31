//! A one-hop graph, centered on the selection. Links are inspection targets,
//! not commands to change the build history.
use crate::contract::TreeItemId as Row;
use core_document::{Document, DocumentService, WorkbenchFeature};
use egui::{RichText, Ui};
use std::{collections::HashMap, sync::Arc};
use ui_kit::tokens::*;

#[derive(Default)]
struct Graph {
    inputs: Vec<Link>,
    consumers: Vec<Link>,
}
struct Link {
    row: Row,
    reason: String,
}

impl Graph {
    fn build(doc: &Document, registry: &DocumentService, selected: Row) -> Self {
        let mut graph = Self::default();
        let mut edge = |from: Row, to: Row, reason: &str| {
            if from == to {
                return;
            }
            let (links, row) = if from == selected {
                (&mut graph.consumers, to)
            } else if to == selected {
                (&mut graph.inputs, from)
            } else {
                return;
            };
            if !links
                .iter()
                .any(|link| link.row == row && link.reason == reason)
            {
                links.push(Link {
                    row,
                    reason: reason.into(),
                });
            }
        };
        let tree = doc.feature_tree();
        let mut names = HashMap::new();
        for (&id, node) in tree.all_nodes() {
            names
                .entry(node.name.as_str())
                .and_modify(|target| *target = None)
                .or_insert(Some(id));
        }
        let mut sources = Vec::new();
        let mut bodies = Vec::new();
        let mut last = HashMap::new();
        for (&id, node) in tree.ordered_nodes(|_| true) {
            let row = Row::Feature(id);
            for input in tree.dependencies(id) {
                edge(Row::Feature(input), row, "Input");
            }
            if let Some(owner) = registry.owner_of(&node.workbench_id) {
                owner.geometry_inputs(doc, node, &mut sources, &mut bodies);
                for source in sources.drain(..) {
                    edge(Row::Feature(source), row, "External geometry");
                }
                for body in bodies.drain(..) {
                    edge(Row::Body(body), row, "External geometry");
                }
                if let Some(body) = node.body
                    && !node.suppressed
                    && owner.feature_info(node).builds_solid
                    && let Some(prior) = last.insert(body, id)
                {
                    edge(Row::Feature(prior), row, "Previous solid");
                }
            }
            let mut formula = |field: &str, text: &str| {
                for reference in core_document::expr::references(text).unwrap_or_default() {
                    let Some(Some(target)) = names.get(reference.object.as_str()) else {
                        continue;
                    };
                    if row != selected && Row::Feature(*target) != selected {
                        continue;
                    }
                    edge(Row::Feature(*target), row, &format!("{field} = {text}"));
                }
            };
            for (field, text) in &node.formulas {
                formula(field, text);
            }
            if node.workbench_id.as_str() == core_document::VARIABLES_KIND
                && let Ok(set) = core_document::VariableSet::from_json(&node.data)
            {
                for var in set.variables {
                    formula(&var.name, &var.formula);
                }
            }
        }
        for body in doc.bodies() {
            let row = Row::Body(body.id);
            if let Some(source) = body.copy_of {
                edge(Row::Body(source), row, "Linked copy");
            }
            if let Some(&feature) = last.get(&body.id) {
                edge(Row::Feature(feature), row, "Body result");
            }
        }
        if let Row::Feature(id) = selected
            && let Some(body) = doc.get_feature_meta(id).and_then(|n| n.body)
        {
            for linked in doc.bodies().iter().filter(|b| b.copy_of == Some(body)) {
                edge(selected, Row::Body(linked.id), "Linked body");
            }
        }
        graph
    }
}

fn name(doc: &Document, row: Row) -> Option<&str> {
    match row {
        Row::Feature(id) => Some(&doc.get_feature_meta(id)?.name),
        Row::Body(id) => Some(&doc.body(id)?.name),
        Row::ImportedObject(id) => Some(&doc.body(doc.body_of_imported_object(id)?)?.name),
        _ => None,
    }
}

fn links(ui: &mut Ui, doc: &Document, title: &str, links: &[Link], target: &mut Option<Row>) {
    ui.colored_label(TEXT2, format!("{title} ({})", links.len()));
    for link in links {
        let Some(label) = name(doc, link.row) else {
            continue;
        };
        let response = ui.add_sized(
            [ui.available_width(), 24.],
            egui::Button::new(label).truncate(),
        );
        super::super::widget_map::note(
            ui.ctx(),
            || format!("graph:{title}:{label}"),
            response.rect,
        );
        if response.on_hover_text(format!("Go to {label}")).clicked() {
            *target = Some(link.row);
        }
        ui.add(egui::Label::new(RichText::new(&link.reason).size(FONT_XS).color(TEXT2)).wrap());
    }
}

pub(super) fn show(
    ui: &mut Ui,
    doc: &Document,
    registry: &DocumentService,
    selected: Row,
) -> Option<Row> {
    let selected = match selected {
        Row::ImportedObject(id) => Row::Body(doc.body_of_imported_object(id)?),
        other => other,
    };
    let Some(label) = name(doc, selected) else {
        ui.label("Select a feature or body to explore its links.");
        return None;
    };
    let id = egui::Id::new("feature_dependency_graph");
    let key = (doc.id(), doc.mutation_seq(), selected);
    type Entry = ((uuid::Uuid, u64, Row), Arc<Graph>);
    let graph = ui
        .data(|d| d.get_temp::<Entry>(id))
        .filter(|(k, _)| *k == key)
        .map(|(_, g)| g)
        .unwrap_or_else(|| {
            let graph = Arc::new(Graph::build(doc, registry, selected));
            ui.data_mut(|d| d.insert_temp(id, (key, graph.clone())));
            graph
        });
    let mut target = None;
    egui::Frame::new().inner_margin(8).show(ui, |ui| {
        links(ui, doc, "Inputs", &graph.inputs, &mut target);
        ui.vertical_centered(|ui| {
            if !graph.inputs.is_empty() {
                ui.colored_label(ACCENT, "↓");
            }
            ui.colored_label(ACCENT, RichText::new(label).strong());
            if !graph.consumers.is_empty() {
                ui.colored_label(ACCENT, "↓");
            }
        });
        links(ui, doc, "Consumers", &graph.consumers, &mut target);
    });
    target
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formula_and_geometry_links_navigate_in_both_directions() {
        let mut doc = Document::new("Bracket");
        let body = doc.create_body(None);
        let vars = doc.add_variable_set("Printer").unwrap();
        doc.set_variable(vars, "wall", "2 mm", None).unwrap();
        let add = |d: &mut Document, name: &str, deps: Vec<core_document::FeatureId>| {
            d.add_feature_of_kind(
                core_document::WorkbenchId::new("test.shape"),
                name.into(),
                Some(body),
                deps,
                serde_json::json!({}),
                Default::default(),
            )
        };
        let sketch = add(&mut doc, "Outline", vec![]);
        let pad = add(&mut doc, "Plate", vec![sketch]);
        doc.set_feature_formula(pad, "length", Some("Printer.wall * 3".into()))
            .unwrap();
        let copy = doc.create_linked_copy(body, None).unwrap();
        let registry = DocumentService::default();
        let graph = Graph::build(&doc, &registry, Row::Feature(pad));
        assert!(graph.inputs.iter().any(|l| l.row == Row::Feature(sketch)));
        assert!(graph.inputs.iter().any(|l| l.row == Row::Feature(vars)));
        assert!(graph.consumers.iter().any(|l| l.row == Row::Body(copy)));
        let reverse = Graph::build(&doc, &registry, Row::Feature(vars));
        assert!(reverse.consumers.iter().any(|l| l.row == Row::Feature(pad)));
        doc.set_feature_formula(pad, "length", None).unwrap();
        assert!(
            Graph::build(&doc, &registry, Row::Feature(vars))
                .consumers
                .is_empty()
        );
    }
}
