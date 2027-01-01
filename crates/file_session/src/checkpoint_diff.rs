//! A scoped, content-based comparison with a saved document. Build results,
//! meshes, asset bytes, file provenance and replica-local state are not compared.

use std::collections::BTreeMap;

use core_document::{Body, Document, FeatureNode, ImportedObjectNode, Note, VARIABLES_KIND};
use serde_json::Value;

/// Describe editable bodies, features, variables and document settings relative
/// to `saved`. An empty list means no differences in this scope, not byte equality.
/// Matching uses persistent ids; names are labels, never object identity.
pub fn compare(saved: &Document, current: &Document) -> Vec<String> {
    let mut rows = Vec::new();
    let settings = fields(&[
        (
            saved.display_unit() != current.display_unit(),
            "display units",
        ),
        (
            saved.measure_unit() != current.measure_unit(),
            "measure units",
        ),
        (saved.agent_rules() != current.agent_rules(), "agent rules"),
    ]);
    changed_row("Document".into(), settings, &mut rows);

    compare_items(
        saved.bodies().iter().map(|b| (b.id, b)).collect(),
        current.bodies().iter().map(|b| (b.id, b)).collect(),
        |b| named("Body", &b.name),
        body_changes,
        &mut rows,
    );
    compare_items(
        saved
            .feature_tree()
            .all_nodes()
            .map(|(id, n)| (*id, n))
            .collect(),
        current
            .feature_tree()
            .all_nodes()
            .map(|(id, n)| (*id, n))
            .collect(),
        |n| {
            named(
                if n.workbench_id.as_str() == VARIABLES_KIND {
                    "Variable set"
                } else {
                    "Feature"
                },
                &n.name,
            )
        },
        |a, b| {
            let mut changes = feature_changes(a, b);
            if saved.feature_tree().dependencies(a.id) != current.feature_tree().dependencies(b.id)
            {
                changes.push("dependencies".into());
            }
            changes
        },
        &mut rows,
    );
    compare_items(
        saved.components().iter().map(|c| (c.id, c)).collect(),
        current.components().iter().map(|c| (c.id, c)).collect(),
        |c| named("Component", &c.name),
        |a, b| {
            let mut changes = fields(&[
                (a.parent != b.parent, "parent"),
                (a.flexible != b.flexible, "flexibility"),
            ]);
            rename(&a.name, &b.name, &mut changes);
            changes
        },
        &mut rows,
    );
    compare_items(
        saved.copy_arrays().iter().map(|a| (a.id, a)).collect(),
        current.copy_arrays().iter().map(|a| (a.id, a)).collect(),
        |a| named("Copy array", &a.name),
        |a, b| {
            let mut changes = fields(&[
                (a.source != b.source || a.component != b.component, "source"),
                (a.pattern != b.pattern, "pattern"),
                (a.count != b.count, "count"),
                (a.skipped != b.skipped, "skipped occurrences"),
                (a.instances != b.instances, "copies"),
            ]);
            rename(&a.name, &b.name, &mut changes);
            changes
        },
        &mut rows,
    );
    compare_items(
        saved
            .saved_sections()
            .iter()
            .map(|s| (s.name.as_str(), s))
            .collect(),
        current
            .saved_sections()
            .iter()
            .map(|s| (s.name.as_str(), s))
            .collect(),
        |s| named("Saved section", &s.name),
        |a, b| fields(&[(a != b, "plane or section settings")]),
        &mut rows,
    );
    compare_items(
        saved.assets().map(|a| (a.id, a)).collect(),
        current.assets().map(|a| (a.id, a)).collect(),
        |a| named("Asset reference", &a.path),
        |a, b| {
            fields(&[
                (a.path != b.path, "archive path"),
                (a.asset_type != b.asset_type, "file type"),
                (a.metadata != b.metadata, "metadata"),
            ])
        },
        &mut rows,
    );
    compare_items(
        imported_nodes(saved),
        imported_nodes(current),
        |n| named("Imported object", &n.name),
        |a, b| {
            let mut changes = fields(&[
                (
                    a.visible != b.visible,
                    if b.visible { "shown" } else { "hidden" },
                ),
                (
                    a.parent_id != b.parent_id || a.children != b.children,
                    "hierarchy",
                ),
                (
                    a.body_id != b.body_id || a.kind != b.kind,
                    "body or object type",
                ),
                (a.local_transform != b.local_transform, "placement"),
                (a.annotation != b.annotation, "annotation"),
                (a.layers != b.layers, "layers"),
            ]);
            rename(&a.name, &b.name, &mut changes);
            changes
        },
        &mut rows,
    );
    rows
}

fn body_changes(a: &Body, b: &Body) -> Vec<String> {
    let placement_changed =
        a.placement != b.placement && !(a.placement.is_identity() && b.placement.is_identity());
    let mut changes = fields(&[
        (
            a.hidden != b.hidden,
            if b.hidden { "hidden" } else { "shown" },
        ),
        (placement_changed, "placement"),
        (a.tip != b.tip, "history tip"),
        (a.display != b.display, "appearance"),
        (a.material != b.material, "material"),
        (a.face_colors != b.face_colors, "face colours"),
        (a.textures != b.textures, "textures"),
        (
            a.copy_of != b.copy_of || a.mirror != b.mirror,
            "linked copy",
        ),
        (link_target(a) != link_target(b), "linked file"),
        (a.component != b.component, "component"),
        (
            a.frozen != b.frozen,
            if b.frozen { "frozen" } else { "thawed" },
        ),
        (a.unselectable != b.unselectable, "selectability"),
        (a.shading != b.shading, "shading"),
        (a.scan != b.scan, "scan settings"),
        (
            a.shape_asset != b.shape_asset || a.stand_in != b.stand_in,
            "shape source",
        ),
        (a.repair_requested != b.repair_requested, "repair request"),
        (
            a.solid_requested != b.solid_requested,
            "solid conversion request",
        ),
        (
            a.refine_requested != b.refine_requested,
            "refinement request",
        ),
        (a.print_rest != b.print_rest, "print orientation"),
        (!notes_equal(&a.notes, &b.notes), "notes"),
    ]);
    rename(&a.name, &b.name, &mut changes);
    changes
}

fn link_target(body: &Body) -> Option<(core_document::BodyId, &str)> {
    body.link
        .as_ref()
        .map(|link| (link.body, link.path.as_str()))
}

fn feature_changes(a: &FeatureNode, b: &FeatureNode) -> Vec<String> {
    let default_marks = core_document::TreeMarks::default();
    let mut changes = fields(&[
        (
            a.visible != b.visible,
            if b.visible { "shown" } else { "hidden" },
        ),
        (
            a.suppressed != b.suppressed,
            if b.suppressed {
                "suppressed"
            } else {
                "unsuppressed"
            },
        ),
        (a.body != b.body, "owning body"),
        (a.seq != b.seq, "history order"),
        (a.workbench_id != b.workbench_id, "feature type"),
        (
            a.marks.as_deref().unwrap_or(&default_marks)
                != b.marks.as_deref().unwrap_or(&default_marks),
            "tree organization",
        ),
        (
            a.made_by != b.made_by || a.package_source != b.package_source,
            "workbench package",
        ),
    ]);
    rename(&a.name, &b.name, &mut changes);
    if a.formulas != b.formulas {
        for key in a.formulas.keys().chain(
            b.formulas
                .keys()
                .filter(|key| !a.formulas.contains_key(*key)),
        ) {
            if a.formulas.get(key) != b.formulas.get(key) {
                changes.push(format!("formula {}", short(key)));
            }
        }
    }
    if a.data != b.data {
        if a.workbench_id.as_str() == VARIABLES_KIND && b.workbench_id.as_str() == VARIABLES_KIND {
            variable_changes(&a.data, &b.data, &mut changes);
        } else {
            parameter_changes(&a.data, &b.data, "parameters", &mut changes, 5);
        }
    }
    changes
}

fn variables(data: &Value) -> Option<BTreeMap<&str, &Value>> {
    data.get("variables")?
        .as_array()?
        .iter()
        .map(|v| Some((v.get("name")?.as_str()?, v)))
        .collect()
}

fn variable_changes(a: &Value, b: &Value, changes: &mut Vec<String>) {
    let before = changes.len();
    let (Some(old), Some(new)) = (variables(a), variables(b)) else {
        changes.push("variable data".into());
        return;
    };
    for (name, value) in &old {
        let label = format!("variable {}", short(name));
        match new.get(name) {
            None => changes.push(format!("{label} removed")),
            Some(current) => parameter_changes(value, current, &label, changes, before + 5),
        }
    }
    for name in new.keys().filter(|name| !old.contains_key(*name)) {
        changes.push(format!("variable {} added", short(name)));
    }
    if changes.len() == before {
        changes.push("variable data".into());
    }
}

fn parameter_changes(a: &Value, b: &Value, path: &str, changes: &mut Vec<String>, limit: usize) {
    if a == b {
        return;
    }
    if changes.len() >= limit {
        if changes.last().is_none_or(|s| s != "other parameters") {
            changes.push("other parameters".into());
        }
        return;
    }
    match (a, b) {
        (Value::Object(old), Value::Object(new)) => {
            for (key, value) in old {
                let next = format!("{path}.{}", short(key));
                match new.get(key) {
                    Some(current) => parameter_changes(value, current, &next, changes, limit),
                    None => changes.push(format!("{next} removed")),
                }
                if changes.len() >= limit {
                    changes.push("other parameters may differ".into());
                    return;
                }
            }
            for key in new.keys().filter(|key| !old.contains_key(*key)) {
                changes.push(format!("{path}.{} added", short(key)));
                if changes.len() >= limit {
                    changes.push("other parameters may differ".into());
                    return;
                }
            }
        }
        (Value::Array(old), Value::Array(new)) => changes.push(if old.len() == new.len() {
            format!("{path} changed ({} items)", new.len())
        } else {
            format!("{path}: {} → {} items", old.len(), new.len())
        }),
        _ => changes.push(format!("{path}: {} → {}", preview(a), preview(b))),
    }
}

fn notes_equal(a: &[Note], b: &[Note]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let old: BTreeMap<_, _> = a.iter().map(|n| (n.id, n)).collect();
    b.iter()
        .all(|n| old.get(&n.id).is_some_and(|before| note_equal(before, n)))
}

fn note_equal(a: &Note, b: &Note) -> bool {
    a.text == b.text
        && a.at == b.at
        && a.label == b.label
        && a.face == b.face
        && a.edge == b.edge
        && a.sketch == b.sketch
        && a.author == b.author
        && a.hidden == b.hidden
        && a.asks == b.asks
        && a.resolved == b.resolved
}

fn imported_nodes(doc: &Document) -> BTreeMap<uuid::Uuid, &ImportedObjectNode> {
    let mut nodes = BTreeMap::new();
    let mut pending = doc.imported_object_roots().to_vec();
    while let Some(id) = pending.pop() {
        if nodes.contains_key(&id) {
            continue;
        }
        if let Some(node) = doc.imported_object(id) {
            nodes.insert(id, node);
            pending.extend(node.children.iter().copied());
        }
    }
    nodes
}

fn compare_items<'a, K: Ord, T: 'a>(
    old: BTreeMap<K, &'a T>,
    new: BTreeMap<K, &'a T>,
    label: impl Fn(&T) -> String,
    changes: impl Fn(&T, &T) -> Vec<String>,
    rows: &mut Vec<String>,
) {
    for (id, item) in &old {
        match new.get(id) {
            None => rows.push(format!("{}: removed", label(item))),
            Some(now) => {
                let differences = changes(item, now);
                if !differences.is_empty() {
                    changed_row(label(now), differences, rows);
                }
            }
        }
    }
    for (id, item) in &new {
        if !old.contains_key(id) {
            rows.push(format!("{}: added", label(item)));
        }
    }
}

fn fields(candidates: &[(bool, &str)]) -> Vec<String> {
    candidates
        .iter()
        .filter(|(changed, _)| *changed)
        .map(|(_, text)| (*text).into())
        .collect()
}

fn changed_row(label: String, mut changes: Vec<String>, rows: &mut Vec<String>) {
    if changes.is_empty() {
        return;
    }
    if changes.len() > 5 {
        let remaining = changes.len() - 5;
        changes.truncate(5);
        changes.push(format!("+{remaining} more"));
    }
    rows.push(format!("{label}: changed ({})", changes.join("; ")));
}

fn rename(old: &str, new: &str, changes: &mut Vec<String>) {
    if old != new {
        changes.insert(0, format!("name: “{}” → “{}”", short(old), short(new)));
    }
}

fn named(kind: &str, name: &str) -> String {
    format!("{kind} “{}”", short(name))
}

fn short(text: &str) -> String {
    let mut chars = text.chars();
    let mut result: String = chars
        .by_ref()
        .take(64)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

fn preview(value: &Value) -> String {
    match value {
        Value::String(s) => format!("“{}”", short(s)),
        Value::Array(items) => format!("{} items", items.len()),
        Value::Object(_) => "object".into(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{BodyPlacement, Compression, FeatureId, FeatureOrigin, Unit};
    use serde_json::json;

    fn fixture() -> (Document, core_document::BodyId, FeatureId) {
        let mut doc = Document::new("Bracket");
        let body = doc.create_body(Some("Plate".into()));
        let feature = doc.add_feature_of_kind(
            "test.pad".into(),
            "Pad".into(),
            Some(body),
            Vec::new(),
            json!({"length": 10.125, "profile": {"width": 6.5}, "points": [[0, 0], [1, 1]]}),
            FeatureOrigin::default(),
        );
        let set = doc.add_variable_set("Printer").unwrap();
        doc.set_variable(set, "wall", "2 mm", Some("Wall thickness"))
            .unwrap();
        doc.set_body_notes(
            body,
            vec![Note::pinned(
                "Check clearance".into(),
                [0.0; 3],
                [1.0; 3],
                None,
            )],
        );
        (doc, body, feature)
    }

    #[test]
    fn saved_roundtrip_and_derived_changes_do_not_report_edits() {
        let (mut current, body, feature) = fixture();
        let saved =
            Document::load_from_bytes(current.save_to_bytes(Compression::None).unwrap()).unwrap();
        assert_eq!(compare(&saved, &current), Vec::<String>::new());
        current.clear_feature_dirty(feature);
        current.mark_dirty();
        current.set_isolation(Some(vec![body]));
        current.set_thumbnail(Some(vec![1, 2, 3]));
        current
            .derived_mut()
            .set_feature_error(feature, Some("Build refused".into()));
        let mut notes = current.body_notes(body).to_vec();
        notes[0].created_at = 1234;
        notes[0].from_file = !notes[0].from_file;
        current.set_body_notes(body, notes);
        assert_eq!(compare(&saved, &current), Vec::<String>::new());
    }

    #[test]
    fn user_edits_report_names_parameters_visibility_and_placement() {
        let (saved, body, feature) = fixture();
        let mut current = saved.clone();
        current.rename_body(body, "Base plate");
        current.set_body_visible(body, false);
        current.set_body_placement(
            body,
            BodyPlacement {
                translation: [5.0, 0.0, 0.0],
                ..BodyPlacement::IDENTITY
            },
        );
        current.rename_feature(feature, "Extrusion").unwrap();
        current.set_feature_visible(feature, false);
        current.set_feature_suppressed(feature, true);
        current
            .update_feature_data(
                feature,
                json!({"length": 12.5, "profile": {"width": 6.5}, "points": [[0, 0], [1, 1]]}),
            )
            .unwrap();
        let rows = compare(&saved, &current);
        let body_row = rows
            .iter()
            .find(|r| r.starts_with("Body “Base plate”"))
            .unwrap();
        assert!(body_row.contains("name: “Plate” → “Base plate”"));
        assert!(body_row.contains("hidden") && body_row.contains("placement"));
        let feature_row = rows
            .iter()
            .find(|r| r.starts_with("Feature “Extrusion”"))
            .unwrap();
        assert!(
            feature_row.contains("Pad")
                && feature_row.contains("suppressed")
                && feature_row.contains("hidden")
        );
        assert!(feature_row.contains("length: 10.125 → 12.5"));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn identity_is_not_the_name_and_removed_objects_keep_saved_labels() {
        let (saved, body, feature) = fixture();
        let mut current = saved.clone();
        current.remove_feature(feature).unwrap();
        current.add_feature_of_kind(
            "test.pad".into(),
            "Pad".into(),
            Some(body),
            Vec::new(),
            json!({"length": 10.125}),
            FeatureOrigin::default(),
        );
        let rows = compare(&saved, &current);
        assert!(rows.iter().any(|r| r == "Feature “Pad”: removed"));
        assert!(rows.iter().any(|r| r == "Feature “Pad”: added"));
        current.remove_body(body);
        assert!(
            compare(&saved, &current)
                .iter()
                .any(|r| r == "Body “Plate”: removed")
        );
    }

    #[test]
    fn variables_notes_and_document_settings_are_editable_content() {
        let (saved, body, _) = fixture();
        let mut current = saved.clone();
        let set = current.object_named("Printer").unwrap();
        current.set_variable(set, "wall", "3 mm", None).unwrap();
        current.set_variable(set, "nozzle", "0.4 mm", None).unwrap();
        let mut notes = current.body_notes(body).to_vec();
        notes[0].text = "Clearance approved".into();
        current.set_body_notes(body, notes);
        current.set_display_unit(Unit::In);
        current.set_agent_rules("Keep dimensions parametric");
        let rows = compare(&saved, &current);
        assert!(rows.iter().any(|r| r.contains("Variable set “Printer”")
            && r.contains("wall.formula: “2 mm” → “3 mm”")
            && r.contains("nozzle added")));
        assert!(
            rows.iter()
                .any(|r| r.starts_with("Body “Plate”") && r.contains("notes"))
        );
        assert!(rows.iter().any(|r| r.starts_with("Document:")
            && r.contains("display units")
            && r.contains("agent rules")));
        current = saved.clone();
        current.remove_variable(set, "wall").unwrap();
        assert!(
            compare(&saved, &current)
                .iter()
                .any(|r| r.contains("variable wall removed"))
        );
    }
}
