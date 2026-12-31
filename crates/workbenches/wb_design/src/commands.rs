//! Design's commands: add a feature, or change one, by numbers, for
//! scripts and other callers that are not a click.
//!
//! A feature is made the way its toolbar button makes it, from the sketch
//! and body the call names instead of the selection, with the defaults the
//! button gives; any field of the feature named in the call replaces its
//! default. `pc.doc.feature{id = ...}` shows a feature's fields.

mod bodies;
mod described;
mod features;
mod history;
mod measure;
mod scan;

#[cfg(feature = "egui")]
use features::FEATURES;
pub(crate) use history::{duplicate, move_feature};
pub(crate) use scan::{SYMMETRY_ACCEPT, SYMMETRY_NAME, scan_symmetry};

use core_document::{
    BodyId, CommandArgs, CommandError, CommandResult, CommandTable, FeatureId, WorkbenchContext,
    WorkbenchFeature, WorkbenchRuntimeContext,
};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

use core_document::{DatumFeature, DatumShape};

use crate::DesignWorkbench;
use crate::feature::DesignFeature;

/// Every command this module runs, in the order the reference lists them.
fn table() -> &'static CommandTable<DesignWorkbench> {
    static TABLE: OnceLock<CommandTable<DesignWorkbench>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = CommandTable::default();
        features::table(&mut t);
        scan::table(&mut t);
        bodies::table(&mut t);
        history::table(&mut t);
        measure::table(&mut t);
        t
    })
}

/// Register every command this module runs.
pub fn register(context: &mut WorkbenchContext) {
    table().register(context);
}

/// Run command `id` with `bench` making the features.
pub fn run(
    bench: &mut DesignWorkbench,
    id: &str,
    args: &CommandArgs,
    ctx: &mut WorkbenchRuntimeContext,
) -> CommandResult {
    table().run_on(bench, id, args, ctx)
}

/// A point or vector as Design's features keep it, in singles.
pub(crate) fn vector3(value: Option<&Value>, name: &str) -> Result<[f32; 3], CommandError> {
    Ok(core_document::command::vec3_of(value, name)?.map(|c| c as f32))
}

/// What a task accepted, as a recording says it: a feature a tool made as
/// the command that makes it, with the fields that differ from what that
/// command would make alone; a datum a tool made as `design.datum`; an edit
/// of an existing one as `design.set` with the fields it changed.
#[cfg(feature = "egui")]
pub(crate) fn record_task(
    bench: &DesignWorkbench,
    ctx: &mut WorkbenchRuntimeContext,
    task: &crate::task::TaskState,
) {
    let Some(node) = ctx.document.get_feature_meta(task.feature).cloned() else {
        return;
    };
    let id = json!(task.feature.0.to_string());
    if let Ok(DesignFeature::Borrow {
        source,
        frozen,
        options,
    }) = DesignFeature::from_json(&node.data)
    {
        record_borrow(ctx, task, &node.name, source, frozen.is_some(), options);
        return;
    }
    match (&task.made_by, &task.kind) {
        (Some((tool, body)), crate::task::TaskKind::Part) if tool == "design.split" => {
            let made = DesignFeature::from_json(&node.data)
                .ok()
                .and_then(|f| crate::split::recorded_args(ctx.document, *body, &f));
            if let Some(args) = made {
                let pieces = Value::from(
                    task.pieces
                        .iter()
                        .map(|b| b.0.to_string())
                        .collect::<Vec<_>>(),
                );
                ctx.record("design.split", args, pieces);
            }
        }
        (Some((tool, body)), crate::task::TaskKind::Part) => {
            let command = core_document::base_tool_id(tool);
            if !FEATURES.iter().any(|(f, _)| *f == command) {
                return;
            }
            let fields = inner(&node.data);
            let sketch_field = match command {
                "design.two_rail" | "design.pipe" | "design.subtractive_pipe" => "profile",
                _ => "sketch",
            };
            let sketch = fields
                .get(sketch_field)
                .and_then(Value::as_str)
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .map(FeatureId);
            // A profile face goes as the face the command takes for one.
            let profile_face = fields
                .get("profile_face")
                .and_then(|v| serde_json::from_value::<crate::FacePick>(v.clone()).ok());
            let placement = ctx.document.body_placement(*body);
            let picked = profile_face.map(|face| core_document::FaceRef {
                name: face.name,
                point: placement.point(face.point),
                normal: placement.direction(face.normal),
                surface: None,
            });
            let default = default_feature(bench, ctx, tool, *body, sketch, picked);
            let mut args = Map::new();
            if let Some(sketch) = sketch {
                args.insert("sketch".into(), json!(sketch.0.to_string()));
            }
            if let Some(face) = profile_face {
                args.insert("face_point".into(), json!(face.point));
                args.insert("face_normal".into(), json!(face.normal));
            }
            args.insert("body".into(), json!(body.0.to_string()));
            args.insert("name".into(), json!(node.name));
            if let Some(variant) = core_document::tool_variant(tool) {
                args.insert("variant".into(), json!(variant));
            }
            let default_fields = default.as_ref().map(inner).unwrap_or_default();
            for (name, value) in fields {
                let own_arg = name == sketch_field || (name == "profile_face" && picked.is_some());
                if !own_arg && default_fields.get(&name) != Some(&value) {
                    args.insert(name, value);
                }
            }
            ctx.record(command, args, id);
        }
        (Some((_, body)), crate::task::TaskKind::Datum) => {
            let Ok(datum) = DatumFeature::from_json(&node.data) else {
                return;
            };
            let (kind, size) = match datum.shape {
                DatumShape::Plane { size } => ("plane", Some(size)),
                DatumShape::Line { length } => ("line", Some(length)),
                DatumShape::Point => ("point", None),
                DatumShape::CoordinateSystem { size } => ("coordinate_system", Some(size)),
            };
            let mut args = json!({
                "kind": kind,
                "body": body.0.to_string(),
                "name": node.name,
                "offset": datum.offset.translation,
                "rotation": datum.offset.rotation_deg,
                "flip": datum.offset.flip,
            });
            if datum.offset.tilt != [0.0; 2] {
                args["tilt"] = json!(datum.offset.tilt);
            }
            if let Some(size) = size {
                args["size"] = json!(size);
            }
            for (name, value) in crate::datum_refs::attachment_args(&datum.attachment) {
                args[name] = value;
            }
            ctx.record("design.datum", crate::commands::object(args), id);
        }
        (None, kind) => {
            let (before, after) = match kind {
                crate::task::TaskKind::Part => (inner(&task.snapshot), inner(&node.data)),
                crate::task::TaskKind::Datum => (
                    task.snapshot.as_object().cloned().unwrap_or_default(),
                    node.data.as_object().cloned().unwrap_or_default(),
                ),
            };
            let mut args = Map::new();
            args.insert("feature".into(), id.clone());
            for (name, value) in after {
                if before.get(&name) != Some(&value) {
                    let value = if matches!(kind, crate::task::TaskKind::Part)
                        && node.data.get("Pipe").is_some()
                        && name == "certification"
                        && value.is_null()
                    {
                        Value::Bool(false)
                    } else {
                        value
                    };
                    args.insert(name, value);
                }
            }
            if args.len() > 1 {
                ctx.record("design.set", args, Value::Null);
            }
        }
    }
}

/// A borrow's task as a recording says it: made, as `design.borrow` with
/// what it borrows; edited, as `design.set` of its source and `design.freeze`
/// when it was frozen, taken again or let go.
#[cfg(feature = "egui")]
fn record_borrow(
    ctx: &mut WorkbenchRuntimeContext,
    task: &crate::task::TaskState,
    name: &str,
    source: crate::feature::BorrowSource,
    frozen: bool,
    options: crate::feature::BorrowOptions,
) {
    use crate::feature::BorrowSource;
    let id = json!(task.feature.0.to_string());
    if let Some((_, body)) = &task.made_by {
        let mut args = Map::new();
        args.insert("body".into(), json!(body.0.to_string()));
        args.insert("name".into(), json!(name));
        match &source {
            BorrowSource::Sketch(sketch) => {
                args.insert("sketch".into(), json!(sketch.0.to_string()));
            }
            BorrowSource::Solid { body, faces, edges } => {
                args.insert("from".into(), json!(body.0.to_string()));
                args.insert("faces".into(), json!(faces));
                args.insert("edges".into(), json!(edges));
            }
        }
        if frozen {
            args.insert("frozen".into(), json!(true));
        }
        if !options.is_plain() {
            args.insert("options".into(), json!(options));
        }
        ctx.record("design.borrow", args, id);
        return;
    }
    let Ok(DesignFeature::Borrow {
        source: source_before,
        frozen: frozen_before,
        options: options_before,
    }) = DesignFeature::from_json(&task.snapshot)
    else {
        return;
    };
    if source_before != source || options_before != options {
        let mut args = Map::new();
        args.insert("feature".into(), id.clone());
        if source_before != source {
            args.insert("source".into(), json!(source));
        }
        if options_before != options {
            args.insert("options".into(), json!(options));
        }
        ctx.record("design.set", args, Value::Null);
    }
    let now = ctx.document.get_feature_data(task.feature).and_then(|d| {
        match DesignFeature::from_json(d).ok()? {
            DesignFeature::Borrow { frozen, .. } => Some(frozen),
            _ => None,
        }
    });
    if now.is_some_and(|now| now != frozen_before) {
        let mut args = Map::new();
        args.insert("feature".into(), id);
        args.insert("frozen".into(), json!(frozen));
        ctx.record("design.freeze", args, Value::Null);
    }
}

/// The fields of a feature's JSON, inside its kind: `{"Pad": {...}}` gives
/// the `{...}`.
fn inner(value: &Value) -> Map<String, Value> {
    value
        .as_object()
        .and_then(|m| m.values().next())
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

pub(crate) use core_document::command::object;

/// The feature `tool` makes for `body` from `sketch` (or the world-space
/// `face` picked) alone, nothing else selected: what the command makes
/// before any field is named.
#[cfg(feature = "egui")]
fn default_feature(
    bench: &DesignWorkbench,
    ctx: &mut WorkbenchRuntimeContext,
    tool: &str,
    body: BodyId,
    sketch: Option<FeatureId>,
    face: Option<core_document::FaceRef>,
) -> Option<Value> {
    let saved = (
        ctx.active_document_object,
        std::mem::replace(&mut ctx.selected_face, face),
        std::mem::take(&mut ctx.selected_edges),
        ctx.selected_body_id.take(),
        std::mem::take(&mut ctx.selected_parts),
    );
    ctx.active_document_object = sketch;
    let made = DesignWorkbench::feature_for_tool(
        core_document::base_tool_id(tool),
        core_document::tool_variant(tool),
        ctx,
        body,
        crate::Given {
            scripted: true,
            ..Default::default()
        },
    );
    ctx.active_document_object = saved.0;
    ctx.selected_face = saved.1;
    ctx.selected_edges = saved.2;
    ctx.selected_body_id = saved.3;
    ctx.selected_parts = saved.4;
    made.ok().map(|(mut feature, _)| {
        feature.set_refine(bench.options.refine_result);
        feature.to_json()
    })
}

/// Replace the named fields of the JSON object `value`, refusing a name it
/// does not have.
fn merge_fields(kind: &str, value: &mut Value, fields: &Map<String, Value>) -> Result<(), String> {
    let Value::Object(own) = value else {
        return Err(format!("{kind} has no fields to set"));
    };
    for (name, field) in fields {
        if !own.contains_key(name) {
            let mut known: Vec<&str> = own.keys().map(String::as_str).collect();
            known.sort_unstable();
            return Err(format!(
                "{kind} has no field `{name}`; it has {}",
                known.join(", ")
            ));
        }
        own.insert(name.clone(), as_field(&own[name], field));
    }
    Ok(())
}

/// What to write for a field given as a bare name (`cut = "Counterbore"`)
/// whose kind takes values: the form it is written in, its values named
/// as the feature reads them (`cut = {Counterbore = {diameter = …,
/// depth = …}}`). `value` is the feature as `{kind: fields}` with the
/// given fields in.
fn form_hint(value: &Value, kind: &str, fields: &Map<String, Value>) -> Option<String> {
    for (name, given) in fields {
        let Value::String(variant) = given else {
            continue;
        };
        let mut trial = value.clone();
        let mut named: Vec<String> = Vec::new();
        // Each read names the next value the kind is missing.
        for _ in 0..16 {
            let mut inner = Map::new();
            for field in &named {
                inner.insert(field.clone(), json!(0));
            }
            trial[kind][name] = json!({ variant.as_str(): inner });
            let Err(e) = serde_json::from_value::<DesignFeature>(trial.clone()) else {
                break;
            };
            let e = e.to_string();
            match e
                .strip_prefix("missing field `")
                .and_then(|rest| rest.split('`').next())
            {
                Some(field) if !named.iter().any(|n| n == field) => named.push(field.into()),
                _ => break,
            }
        }
        if named.is_empty() {
            continue;
        }
        let values: Vec<String> = named.iter().map(|n| format!("{n} = …")).collect();
        return Some(format!(
            "; `{variant}` takes values, written {name} = {{{variant} = {{{}}}}}",
            values.join(", ")
        ));
    }
    None
}

/// `given` for a field holding `current`: an empty table set on a list is
/// the empty list, since a script's `{}` cannot say which it means.
fn as_field(current: &Value, given: &Value) -> Value {
    match (current, given) {
        (Value::Array(_), Value::Object(map)) if map.is_empty() => Value::Array(Vec::new()),
        _ => given.clone(),
    }
}

/// A feature from its fields as a script gives them, which may say a
/// thing more than one way: `{}` comes as an empty list where a table is
/// wanted, and a datum is `{Datum = id}` or `{Datum = {datum = id}}`
/// wherever a feature takes one. Each way is tried; the first error is the
/// one told.
fn read_fields(value: Value) -> Result<DesignFeature, serde_json::Error> {
    let first = match serde_json::from_value(value.clone()) {
        Ok(read) => return Ok(read),
        Err(first) => first,
    };
    let mut tables = value.clone();
    core_document::command::empty_lists_as_tables(&mut tables);
    if let Ok(read) = serde_json::from_value(tables.clone()) {
        return Ok(read);
    }
    for written in [&value, &tables] {
        for to_table in [true, false] {
            let mut again = written.clone();
            datum_forms(&mut again, to_table);
            if let Ok(read) = serde_json::from_value(again) {
                return Ok(read);
            }
        }
    }
    Err(first)
}

/// Every `{Datum = ...}` in `value` said the other way: an id alone as
/// `{datum = id}` (`to_table`), or `{datum = id}` alone as the id.
fn datum_forms(value: &mut Value, to_table: bool) {
    match value {
        Value::Object(map) => {
            if map.len() == 1
                && let Some(datum) = map.get_mut("Datum")
            {
                match datum {
                    Value::String(id) if to_table => {
                        *datum = json!({"datum": id.clone()});
                        return;
                    }
                    Value::Object(inner) if !to_table && inner.keys().all(|k| k == "datum") => {
                        if let Some(id) = inner.get("datum").cloned() {
                            *datum = id;
                        }
                        return;
                    }
                    _ => {}
                }
            }
            map.values_mut().for_each(|v| datum_forms(v, to_table));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| datum_forms(v, to_table)),
        _ => {}
    }
}

/// Replace fields of `feature` with `fields`, refusing a name the feature
/// does not have or a value of the wrong kind.
fn apply_fields(feature: &mut DesignFeature, fields: &Map<String, Value>) -> Result<(), String> {
    if fields.is_empty() {
        return Ok(());
    }
    let mut value = serde_json::to_value(&*feature).map_err(|e| e.to_string())?;
    let Some((kind, Value::Object(own))) = value.as_object_mut().and_then(|m| m.iter_mut().next())
    else {
        return Err("this feature has no fields to set".to_string());
    };
    for (name, field) in fields {
        if !own.contains_key(name) {
            let mut known: Vec<&str> = own.keys().map(String::as_str).collect();
            known.sort_unstable();
            return Err(format!(
                "{kind} has no field `{name}`; it has {}",
                known.join(", ")
            ));
        }
        let value = if kind == "Pipe" && name == "certification" && field == &Value::Bool(false) {
            Value::Null
        } else {
            as_field(&own[name], field)
        };
        own.insert(name.clone(), value);
    }
    let kind = kind.clone();
    *feature = read_fields(value.clone()).map_err(|first| {
        let hint = form_hint(&value, &kind, fields).unwrap_or_default();
        format!("{kind}: {first}{hint}")
    })?;
    // A Pocket's flag and its ThroughAll mode are one setting: a flag given
    // moves the mode (true to ThroughAll, false back to a plain depth), and
    // the flag then reads what the mode is.
    if let DesignFeature::Pocket {
        through_all, mode, ..
    } = feature
    {
        use crate::feature::ExtrudeMode;
        match fields.get("through_all").and_then(Value::as_bool) {
            Some(true) => *mode = ExtrudeMode::ThroughAll,
            Some(false) if *mode == ExtrudeMode::ThroughAll => *mode = ExtrudeMode::Dimension,
            _ => {}
        }
        *through_all = *mode == ExtrudeMode::ThroughAll;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::made_id;
    use core_document::{BenchFeatures, BenchPanels, BenchTools, Document};

    fn call(
        bench: &mut DesignWorkbench,
        doc: &mut Document,
        id: &str,
        args: Value,
    ) -> CommandResult {
        core_document::testing::call_checked(bench, doc, id, args)
    }

    /// A document and the bench its commands run on.
    struct Session {
        doc: Document,
        bench: DesignWorkbench,
    }

    impl Session {
        fn new() -> Self {
            Session {
                doc: Document::new("t"),
                bench: DesignWorkbench::default(),
            }
        }

        fn run(&mut self, id: &str, args: Value) -> CommandResult {
            call(&mut self.bench, &mut self.doc, id, args)
        }

        /// A new body with an empty sketch in it.
        fn sketch(&mut self) -> (BodyId, FeatureId) {
            let body = self.doc.create_body(None);
            (body, self.sketch_in(body, "sketch"))
        }

        fn sketch_in(&mut self, body: BodyId, name: &str) -> FeatureId {
            let sketch = sketch_model::SketchFeature::new(
                sketch_model::sketch::Sketch::new(name),
                sketch_model::sketch::SketchPlane::default(),
            );
            self.doc
                .add_feature_in_body(sketch, name.to_string(), Some(body))
                .unwrap()
        }

        /// The data of the feature a command answered with.
        fn fields(&self, made: &Value) -> Value {
            self.doc.get_feature_data(made_id(made)).unwrap().clone()
        }
    }

    /// A mirror made from the toolbar copies what the tree has picked: one
    /// feature, several, or with the body picked the whole body (no
    /// originals); with nothing picked, the last feature.
    #[test]
    fn a_new_mirror_copies_what_the_tree_picked() {
        let mut s = Session::new();
        let (body, profile) = s.sketch();
        let first = made_id(
            &s.run("design.pad", json!({"sketch": profile, "length": 10.0}))
                .unwrap(),
        );
        let other = s.sketch_in(body, "other");
        let second = made_id(
            &s.run("design.pad", json!({"sketch": other, "length": 5.0}))
                .unwrap(),
        );
        let mut ctx = core_document::testing::ctx(&mut s.doc);
        let mut picked = |active: Option<FeatureId>, several: Vec<FeatureId>, on_body: bool| {
            ctx.active_document_object = active;
            ctx.selected_features = several;
            ctx.selected_body_id = on_body.then_some(body.0);
            DesignWorkbench::mirror_originals(&ctx, body)
        };
        assert_eq!(picked(Some(first), vec![], true), [first]);
        assert_eq!(
            picked(Some(second), vec![second, first], true),
            [first, second]
        );
        assert!(picked(None, vec![], true).is_empty(), "the whole body");
        assert_eq!(picked(None, vec![], false), [second]);
    }

    /// A mirror whose originals are set to none (the whole body) reads no
    /// feature any more, so it moves back past them in the history.
    #[test]
    fn a_mirror_set_to_the_whole_body_moves_earlier() {
        let mut s = Session::new();
        let (body, profile) = s.sketch();
        let first = made_id(
            &s.run("design.pad", json!({"sketch": profile, "length": 10.0}))
                .unwrap(),
        );
        let other = s.sketch_in(body, "other");
        s.run("design.pad", json!({"sketch": other, "length": 5.0}))
            .unwrap();
        let mirror = made_id(
            &s.run("design.mirror", json!({"body": body.0.to_string()}))
                .unwrap(),
        );
        assert!(
            s.doc.move_feature_after(mirror, Some(first)).is_err(),
            "it reads the last pad"
        );
        s.run(
            "design.set",
            json!({"feature": mirror.0.to_string(), "originals": []}),
        )
        .unwrap();
        assert!(s.doc.feature_tree().dependencies(mirror).is_empty());
        s.doc.move_feature_after(mirror, Some(first)).unwrap();
    }

    /// A projection takes its sketch and the faces named, as a point and
    /// normal or as a list, and is refused with neither.
    #[test]
    fn a_projection_takes_its_sketch_and_faces() {
        let mut s = Session::new();
        let (body, profile) = s.sketch();
        s.run("design.pad", json!({"sketch": profile, "length": 10.0}))
            .unwrap();
        let label = s.sketch_in(body, "label");
        let err = s
            .run("design.project", json!({"sketch": label}))
            .unwrap_err();
        assert!(err.to_string().contains("face_point"), "{err}");
        let made = s
            .run(
                "design.project",
                json!({"sketch": label, "face_point": [5.0, 2.5, 10.0],
                       "face_normal": [0.0, 0.0, 1.0]}),
            )
            .unwrap();
        let project = &s.fields(&made)["Project"];
        assert_eq!(project["sketch"], json!(label));
        assert_eq!(project["mode"], "Emboss");
        assert_eq!(project["height"], 1.0);
        assert_eq!(project["faces"].as_array().unwrap().len(), 1);
        let made = s
            .run(
                "design.project",
                json!({"sketch": label, "mode": "Deboss", "height": 0.5,
                       "faces": [{"point": [5.0, 2.5, 10.0], "normal": [0.0, 0.0, 1.0]},
                                 {"point": [10.0, 2.5, 5.0], "normal": [1.0, 0.0, 0.0]}]}),
            )
            .unwrap();
        let project = &s.fields(&made)["Project"];
        assert_eq!(project["mode"], "Deboss");
        assert_eq!(project["faces"].as_array().unwrap().len(), 2);
        assert_eq!(project["wrap"], false);
        let made = s
            .run(
                "design.project",
                json!({"sketch": label, "wrap": true,
                       "face_point": [5.0, 2.5, 10.0], "face_normal": [0.0, 0.0, 1.0]}),
            )
            .unwrap();
        assert_eq!(s.fields(&made)["Project"]["wrap"], true);
    }

    /// Text on a face writes in a hidden sketch of its own, standing off
    /// the face and facing out, which its fields keep in step and which
    /// goes with it.
    #[test]
    fn text_on_a_face_keeps_its_own_sketch() {
        let mut s = Session::new();
        let (body, profile) = s.sketch();
        s.run("design.pad", json!({"sketch": profile, "length": 10.0}))
            .unwrap();
        let err = s
            .run("design.text", json!({"body": body.0.to_string()}))
            .unwrap_err();
        assert!(err.to_string().contains("face_point"), "{err}");
        let made = s
            .run(
                "design.text",
                json!({"body": body.0.to_string(), "text": "OK", "size": 8.0,
                       "face_point": [5.0, 2.5, 10.0], "face_normal": [0.0, 0.0, 1.0]}),
            )
            .unwrap();
        let id = made_id(&made);
        let text = &s.fields(&made)["Text"];
        let sketch = FeatureId(text["sketch"].as_str().unwrap().parse().unwrap());
        assert!(
            !s.doc.get_feature_meta(sketch).unwrap().visible,
            "its sketch is hidden"
        );
        assert_eq!(s.doc.feature_tree().dependencies(id), vec![sketch]);
        let read = |s: &Session| {
            sketch_model::SketchFeature::from_json(s.doc.get_feature_data(sketch).unwrap()).unwrap()
        };
        let own = read(&s);
        assert_eq!(own.plane.origin, [5.0, 2.5, 12.0], "2 mm off the face");
        assert_eq!(own.plane.normal, [0.0, 0.0, 1.0]);
        assert_eq!(own.plane.x_axis, [1.0, 0.0, 0.0], "reading along +X");
        assert_eq!(own.sketch.texts[0].text, "OK");
        assert_eq!(own.sketch.texts[0].size, 8.0);

        s.run(
            "design.set",
            json!({"feature": id.0.to_string(), "text": "HI", "across": 3.0, "angle": 10.0}),
        )
        .unwrap();
        let own = read(&s);
        let block = &own.sketch.texts[0];
        assert_eq!((block.text.as_str(), block.angle), ("HI", 10.0));
        let at = own.sketch.point_position(block.anchor).unwrap();
        assert_eq!((at.x, at.y), (3.0, 0.0));

        assert!(crate::build::delete_feature(&mut s.doc, id));
        assert!(
            s.doc.get_feature_meta(sketch).is_none(),
            "its sketch goes with it"
        );
    }

    /// Text's size takes a formula, which the build writes into its
    /// sketch as a plain size would be; a size not above zero does not
    /// build.
    #[test]
    fn text_size_takes_a_formula_and_zero_is_refused() {
        let text_at = |size: f64| {
            let mut s = Session::new();
            let body = s.doc.create_body(None);
            let block = json!({"Box": {"length": 10.0, "width": 5.0, "height": 10.0}});
            s.run("design.primitive", json!({"body": body, "kind": block}))
                .unwrap();
            let made = s
                .run(
                    "design.text",
                    json!({"body": body.0.to_string(), "text": "I", "size": size,
                           "face_point": [5.0, 2.5, 10.0], "face_normal": [0.0, 0.0, 1.0]}),
                )
                .unwrap();
            (s, body, made_id(&made))
        };
        let profile = |s: &Session, body: BodyId| {
            let ops = crate::build::body_build_ops(&s.doc, body).unwrap().ops;
            match ops.last() {
                Some(kernel_api::SolidOp::Project { profile, .. }) => {
                    let wires = profile.wires.iter();
                    wires.map(|w| w.segments.clone()).collect::<Vec<_>>()
                }
                other => panic!("{other:?}"),
            }
        };
        let (mut s, body, id) = text_at(8.0);
        s.doc
            .set_feature_formula(id, "/Text/size", Some("1.5 * 2 mm".into()))
            .unwrap();
        let mut registry = core_document::DocumentService::default();
        registry
            .register_workbench(Box::new(DesignWorkbench::default()))
            .unwrap();
        registry.evaluate(&mut s.doc);
        let (plain, plain_body, _) = text_at(3.0);
        assert_eq!(profile(&s, body), profile(&plain, plain_body));
        // The formula, set from outside the task, reaches the hidden
        // sketch as the host settles the formulas.
        let sketch = s.doc.get_feature_data(id).unwrap()["Text"]["sketch"].clone();
        let sketch = FeatureId(sketch.as_str().unwrap().parse().unwrap());
        let moved = s.doc.take_moved_values();
        let mut ctx = core_document::testing::ctx(&mut s.doc);
        core_document::BenchParameters::values_moved(&mut s.bench, &mut ctx, &moved);
        let formulas = &s.doc.get_feature_meta(sketch).unwrap().formulas;
        assert!(
            formulas.values().any(|f| f.ends_with(".size")),
            "{formulas:?}"
        );

        // Across takes a formula too; the hidden sketch shows the size the
        // formula gives while it has one, and its own once it has none.
        s.doc
            .set_feature_formula(id, "/Text/across", Some("1 mm + 1 mm".into()))
            .unwrap();
        let shown = |s: &mut Session, registry: &core_document::DocumentService| {
            crate::text_feature::sync(&mut s.doc, id).unwrap();
            registry.evaluate(&mut s.doc);
            let read = s.doc.read_feature::<sketch_model::SketchFeature>(sketch);
            read.unwrap().sketch.texts[0].size
        };
        registry
            .register_workbench(Box::new(wb_sketch::SketchWorkbench::default()))
            .unwrap();
        assert_eq!(shown(&mut s, &registry), 3.0);
        let (mut moved, moved_body, moved_id) = text_at(3.0);
        let set = json!({"feature": moved_id.0.to_string(), "across": 2.0});
        moved.run("design.set", set).unwrap();
        assert_eq!(profile(&s, body), profile(&moved, moved_body));
        s.doc.set_feature_formula(id, "/Text/size", None).unwrap();
        assert_eq!(
            shown(&mut s, &registry),
            3.0,
            "the formula's last value kept"
        );
        let formulas = &s.doc.get_feature_meta(sketch).unwrap().formulas;
        assert!(formulas.is_empty(), "{formulas:?}");

        let (mut s, body, id) = text_at(8.0);
        s.run(
            "design.set",
            json!({"feature": id.0.to_string(), "size": 0.0}),
        )
        .unwrap();
        let error = crate::build::body_build_ops(&s.doc, body).unwrap_err();
        assert!(
            error.message.contains("size must be above zero"),
            "{error:?}"
        );
    }

    /// A pipe takes the path it is given, from any body; given none it
    /// needs a second sketch in the profile's body, and says so in the
    /// arguments' terms.
    #[test]
    fn a_pipe_takes_a_spine_from_another_body() {
        let mut s = Session::new();
        let (_, profile) = s.sketch();
        let (_, path) = s.sketch();
        let err = s
            .run("design.pipe", json!({"sketch": profile}))
            .unwrap_err();
        assert!(err.to_string().contains("`spine`"), "{err}");
        let made = s
            .run("design.pipe", json!({"sketch": profile, "spine": path}))
            .unwrap();
        assert_eq!(s.fields(&made)["Pipe"]["spine"], json!(path));
        assert_eq!(s.fields(&made)["Pipe"]["placed_edge_start"], true);
        assert_eq!(s.fields(&made)["Pipe"]["certification"], Value::Null);
    }

    #[test]
    fn a_pipe_certification_is_a_number_in_mm_and_false_explicitly_clears_it() {
        let mut s = Session::new();
        let (_, profile) = s.sketch();
        let (_, path) = s.sketch();
        let pipe = s
            .run(
                "design.pipe",
                json!({"sketch": profile, "spine": path, "certification": 0.001}),
            )
            .unwrap();
        assert_eq!(s.fields(&pipe)["Pipe"]["certification"], json!(0.001));
        for request in [0.000_000_000_123_456_789, 0.0, -0.001] {
            s.run(
                "design.set",
                json!({"feature": pipe, "certification": request}),
            )
            .unwrap();
            assert_eq!(s.fields(&pipe)["Pipe"]["certification"], json!(request));
        }
        s.run("design.set", json!({"feature": pipe})).unwrap();
        assert_eq!(s.fields(&pipe)["Pipe"]["certification"], json!(-0.001));
        s.run(
            "design.set",
            json!({"feature": pipe, "certification": false}),
        )
        .unwrap();
        assert_eq!(s.fields(&pipe)["Pipe"]["certification"], Value::Null);
        s.run(
            "design.set",
            json!({"feature": pipe, "certification": 0.002}),
        )
        .unwrap();
        s.run(
            "design.set",
            json!({"feature": pipe, "certification": null}),
        )
        .unwrap();
        assert_eq!(s.fields(&pipe)["Pipe"]["certification"], Value::Null);
    }

    #[test]
    fn pipe_support_commands_preserve_the_request_and_require_explicit_certification() {
        for kind in ["SurfaceNormal", "FaceNormal"] {
            let mut s = Session::new();
            let (_, profile) = s.sketch();
            let (_, path) = s.sketch();
            let orientation = json!({kind: {"support": {
                "point": [1.0, 2.0, 3.0], "normal": [0.0, 0.0, 1.0]
            }}});
            let pipe = s
                .run(
                    "design.pipe",
                    json!({
                        "sketch": profile, "spine": path, "orientation": orientation
                    }),
                )
                .unwrap();
            assert_eq!(s.fields(&pipe)["Pipe"]["orientation"], orientation);
            assert!(s.fields(&pipe)["Pipe"]["certification"].is_null());
            s.run(
                "design.set",
                json!({
                    "feature": pipe, "certification": 0.000_000_000_123_456_789
                }),
            )
            .unwrap();
            assert_eq!(
                s.fields(&pipe)["Pipe"]["certification"],
                json!(0.000_000_000_123_456_789)
            );
            s.run("design.set", json!({
                "feature": pipe, "orientation": {kind: {"support": null}}, "certification": false
            })).unwrap();
            assert!(s.fields(&pipe)["Pipe"]["orientation"][kind]["support"].is_null());
            assert!(s.fields(&pipe)["Pipe"]["certification"].is_null());
            assert!(
                s.run(
                    "design.set",
                    json!({
                        "feature": pipe, "orientation": "UnknownSupport"
                    })
                )
                .is_err()
            );
        }
    }

    #[cfg(feature = "egui")]
    #[test]
    fn pipe_support_creation_and_repick_record_and_replay_exactly() {
        for kind in ["SurfaceNormal", "FaceNormal"] {
            let mut s = Session::new();
            let (body, profile) = s.sketch();
            s.sketch_in(body, "path");
            let before = s.doc.clone();
            let id = {
                let mut ctx = core_document::testing::ctx(&mut s.doc);
                ctx.active_document_object = Some(profile);
                ctx.selected_body_id = Some(body.0);
                s.bench.insert_feature(&mut ctx, "design.pipe");
                ctx.active_document_object.unwrap()
            };
            assert_ne!(id, profile);
            let recorded = open_and_accept(&mut s.bench, &mut s.doc, id, |doc| {
                let mut data = doc.get_feature_data(id).unwrap().clone();
                data["Pipe"]["orientation"] = json!({kind: {"support": {
                    "point": [1.0, 2.0, 3.0], "normal": [0.0, 1.0, 0.0], "name": 901
                }}});
                data["Pipe"]["certification"] = json!(0.000_000_000_123_456_789);
                data["Pipe"]["twist"] = json!({"Through": [[0.25, -30.5], [1.0, 90.0]]});
                doc.update_feature_data(id, data).unwrap();
            });
            let [call] = &recorded[..] else {
                panic!("{recorded:?}")
            };
            assert_eq!(call.id, "design.pipe");
            assert_eq!(call.args["orientation"][kind]["support"]["name"], 901);
            replays_as(&mut before.clone(), call, &s.doc, id);
            let opened = s.doc.clone();
            let mut bench = DesignWorkbench::default();
            bench.edit_feature(&mut core_document::testing::ctx(&mut s.doc), id);
            let recorded = open_and_accept(&mut bench, &mut s.doc, id, |doc| {
                let mut data = doc.get_feature_data(id).unwrap().clone();
                data["Pipe"]["orientation"][kind]["support"]["point"] = json!([4.0, 5.0, 6.0]);
                data["Pipe"]["orientation"][kind]["support"]["name"] = json!(902);
                data["Pipe"]["twist"] = json!({"Linear": -45.0});
                doc.update_feature_data(id, data).unwrap();
            });
            let [call] = &recorded[..] else {
                panic!("{recorded:?}")
            };
            assert_eq!(call.id, "design.set");
            let mut replay = opened;
            call_on(&mut replay, &call.id, Value::Object(call.args.clone())).unwrap();
            assert_eq!(replay.get_feature_data(id), s.doc.get_feature_data(id));
        }
    }

    /// A shape the primitive tools do not offer is refused, naming the
    /// ones they do.
    #[test]
    fn an_unknown_primitive_variant_is_refused() {
        let mut s = Session::new();
        let body = s.doc.create_body(None);
        let err = s
            .run("design.primitive", json!({"body": body, "variant": "blob"}))
            .unwrap_err();
        assert!(
            err.to_string().contains("variant") && err.to_string().contains("cylinder"),
            "{err}"
        );
        assert!(s.doc.feature_tree().all_nodes().next().is_none());
    }

    /// A command missing its profile is told which arguments to give, a
    /// sketch or a face, not what to select in the window.
    #[test]
    fn a_command_refusal_names_the_argument() {
        let mut s = Session::new();
        let body = s.doc.create_body(None);
        for (id, wanted) in [
            ("design.revolve", "a flat face of the solid as `face_point`"),
            ("design.pipe", "a flat face of the solid as `face_point`"),
            ("design.helix", "a flat face of the solid as `face_point`"),
            (
                "design.loft",
                "It needs sections: give `sections`, `sketch`",
            ),
        ] {
            let err = s.run(id, json!({"body": body})).unwrap_err().to_string();
            assert!(err.contains(wanted), "{id}: {err}");
        }
    }

    /// A loft's sketch is its first section: given with more sections it
    /// goes before them, and sections alone take the first as the sketch.
    #[test]
    fn a_loft_s_sketch_leads_its_sections() {
        let mut s = Session::new();
        let (body, a) = s.sketch();
        let b = s.sketch_in(body, "b");
        for args in [
            json!({"sketch": a, "sections": [b]}),
            json!({"sections": [a, b]}),
            json!({"sketch": a, "sections": [a, b]}),
        ] {
            let made = s.run("design.loft", args.clone()).unwrap();
            let sections = s.fields(&made)["Loft"]["sections"].clone();
            assert_eq!(sections, json!([a, b]), "{args}");
        }
    }

    /// Faces alone are a loft's sections: it needs no sketch, and goes in
    /// the body given.
    #[test]
    fn a_loft_takes_faces_alone() {
        let mut s = Session::new();
        let body = s.doc.create_body(None);
        let faces = json!([
            {"point": [0.0, 0.0, 5.0], "normal": [0.0, 0.0, 1.0]},
            {"point": [0.0, 0.0, 40.0], "normal": [0.0, 0.0, -1.0]},
        ]);
        let made = s
            .run("design.loft", json!({"body": body, "sections": faces}))
            .unwrap();
        let fields = s.fields(&made);
        assert_eq!(
            fields["Loft"]["sections"][1]["point"],
            json!([0.0, 0.0, 40.0])
        );
        assert_eq!(fields["Loft"]["sections"].as_array().map(Vec::len), Some(2));
    }

    /// A kind that takes values, given by its name alone, is refused with
    /// the form it is written in.
    #[test]
    fn a_bare_name_for_a_kind_with_values_says_how_to_write_it() {
        let mut hole: DesignFeature = serde_json::from_value(json!({"Hole": {
            "sketch": FeatureId::new(), "diameter": 5.0, "depth": 10.0, "through_all": false
        }}))
        .unwrap();
        let error = apply_fields(
            &mut hole,
            json!({"cut": "Counterbore"}).as_object().unwrap(),
        )
        .unwrap_err();
        assert!(
            error.contains("cut = {Counterbore = {diameter = …, depth = …}}"),
            "{error}"
        );
        apply_fields(
            &mut hole,
            json!({"cut": {"Counterbore": {"diameter": 11.0, "depth": 6.0}}})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            hole,
            DesignFeature::Hole {
                cut: crate::feature::HoleCut::Counterbore { .. },
                ..
            }
        ));
    }

    /// A script names a datum either way, and writes `{}` for an empty
    /// table: the fields read all the same.
    #[test]
    fn fields_read_whichever_way_a_script_writes_them() {
        let datum = FeatureId::new();
        let id = datum.0.to_string();
        let mut revolve = DesignFeature::Revolution {
            regions: Vec::new(),
            sketch: Some(FeatureId::new()),
            profile_face: None,
            angle_deg: 360.0,
            axis: crate::feature::RevolveAxis::default(),
            project_axis: false,
            reversed: false,
            midplane: false,
            second_angle_deg: None,
            start_angle_deg: 0.0,
            refine: false,
            boolean_tolerance: None,
            mode: Default::default(),
            up_to_face: None,
        };
        for axis in [json!({"Datum": id}), json!({"Datum": {"datum": id}})] {
            apply_fields(&mut revolve, json!({"axis": axis}).as_object().unwrap()).unwrap();
            assert!(matches!(
                &revolve,
                DesignFeature::Revolution { axis: crate::feature::RevolveAxis::Datum(d), .. } if *d == datum
            ));
        }
        // A mirror's plane is a table: a bare id reads as one too.
        let mut value = json!({"Mirrored": {"originals": [], "plane": {"Datum": id}}});
        datum_forms(&mut value, true);
        assert_eq!(value["Mirrored"]["plane"], json!({"Datum": {"datum": id}}));
        // `{Angled = {}}`: the drill's usual point.
        let point: crate::feature::DrillPoint = {
            let mut v = json!({"Angled": []});
            core_document::command::empty_lists_as_tables(&mut v);
            serde_json::from_value(v).unwrap()
        };
        assert_eq!(
            point,
            crate::feature::DrillPoint::Angled { angle_deg: 118.0 }
        );
    }

    /// A thread is a size alone, or whole; a wrong one says what is taken.
    #[test]
    fn a_thread_reads_as_a_size_or_whole_and_says_what_it_takes() {
        use crate::feature::ThreadSpec;
        use crate::hole_tables::ThreadStandard;
        let m6: ThreadSpec = serde_json::from_value(json!("M6")).unwrap();
        assert_eq!(m6.standard, ThreadStandard::IsoMetricCoarse);
        let unc: ThreadSpec = serde_json::from_value(json!("1/4-20")).unwrap();
        assert_eq!(unc.standard, ThreadStandard::Unc);
        let whole: ThreadSpec =
            serde_json::from_value(json!({"standard": "Unf", "size": "1/4-28"})).unwrap();
        assert_eq!(whole.size, "1/4-28");
        let old: ThreadSpec = serde_json::from_value(json!(5)).unwrap();
        assert_eq!(old.size, "M6");
        let wrong = serde_json::from_value::<ThreadSpec>(json!("M7.3")).unwrap_err();
        assert!(wrong.to_string().contains("IsoMetricCoarse"), "{wrong}");
    }

    #[test]
    fn a_pad_takes_its_sketch_and_the_fields_named() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        let pad = s
            .run(
                "design.pad",
                json!({"sketch": sketch, "length": 25.0, "name": "Base"}),
            )
            .unwrap();
        let data = s.fields(&pad);
        assert_eq!(data["Pad"]["length"], json!(25.0));
        assert_eq!(data["Pad"]["sketch"], json!(sketch));
        let node = s.doc.get_feature_meta(made_id(&pad)).unwrap();
        assert_eq!(node.name, "Base");
        assert_eq!(node.body, Some(body));

        s.run(
            "design.set",
            json!({"feature": pad, "length": 40.0, "reversed": true}),
        )
        .unwrap();
        let data = s.fields(&pad);
        assert_eq!(data["Pad"]["length"], json!(40.0));
        assert_eq!(data["Pad"]["reversed"], json!(true));
    }

    /// A script states a feature's boolean tolerance by its field name,
    /// which then lists as a parameter, and zero puts it back to automatic.
    #[test]
    fn a_script_states_and_clears_a_boolean_tolerance() {
        let mut s = Session::new();
        let (_, sketch) = s.sketch();
        let pad = s
            .run(
                "design.pad",
                json!({"sketch": sketch, "length": 5.0, "boolean_tolerance": 0.05}),
            )
            .unwrap();
        let id = made_id(&pad);
        let read = |doc: &Document| {
            DesignFeature::from_json(doc.get_feature_data(id).unwrap())
                .unwrap()
                .boolean_tolerance()
        };
        assert_eq!(read(&s.doc), Some(0.05));
        let listed = |doc: &Document| {
            crate::params::feature_parameters(doc.get_feature_meta(id).unwrap())
                .iter()
                .any(|p| p.name.as_deref() == Some("boolean_tolerance"))
        };
        assert!(listed(&s.doc), "a stated tolerance is a parameter");

        s.run(
            "design.set",
            json!({"feature": pad, "boolean_tolerance": 0}),
        )
        .unwrap();
        assert_eq!(read(&s.doc), None);
        assert!(!listed(&s.doc), "an automatic tolerance is no parameter");
    }

    /// A pad moved to another body takes its sketch along, and the tree
    /// offers the move for each other body.
    #[test]
    fn a_pad_moves_to_another_body_with_its_sketch() {
        let mut s = Session::new();
        let (from, sketch) = s.sketch();
        let pad = s.run("design.pad", json!({"sketch": sketch})).unwrap();
        let pad_id = made_id(&pad);
        let to = s.doc.create_body(Some("Other".into()));
        let items = s
            .bench
            .menu_items(&core_document::MenuScope::TreeFeature(pad_id), &s.doc);
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["Duplicate", "Move to Other"]);

        let moved = s
            .run("design.move_to_body", json!({"feature": pad, "body": to}))
            .unwrap();
        assert_eq!(moved, json!([sketch, pad]));
        assert_eq!(s.doc.get_feature_meta(pad_id).unwrap().body, Some(to));
        assert_eq!(s.doc.get_feature_meta(sketch).unwrap().body, Some(to));
        assert!(crate::design_feature_ids(&s.doc, from).is_empty());
    }

    /// A duplicate reads a copy of its sketch, named as a new feature is,
    /// and the original is untouched.
    #[test]
    fn a_duplicated_pad_reads_its_own_copy_of_the_sketch() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        let pad = s
            .run(
                "design.pad",
                json!({"sketch": sketch, "length": 7.0, "name": "Pad"}),
            )
            .unwrap();
        let made = s.run("design.duplicate", json!({"feature": pad})).unwrap();
        let made: Vec<FeatureId> = made.as_array().unwrap().iter().map(made_id).collect();
        assert_eq!(made.len(), 2, "the sketch and the pad");
        let (new_sketch, new_pad) = (made[0], made[1]);
        let Session { doc, bench } = &mut s;
        assert_ne!(new_sketch, sketch);
        let data = doc.get_feature_data(new_pad).unwrap();
        assert_eq!(data["Pad"]["sketch"], json!(new_sketch));
        assert_eq!(data["Pad"]["length"], json!(7.0));
        assert_eq!(doc.feature_tree().dependencies(new_pad), [new_sketch]);
        assert_eq!(doc.get_feature_meta(new_pad).unwrap().name, "Pad_2");
        assert_eq!(doc.get_feature_meta(new_pad).unwrap().body, Some(body));
        assert_eq!(
            doc.get_feature_meta(new_sketch).unwrap().visible,
            doc.get_feature_meta(sketch).unwrap().visible
        );
        assert_eq!(
            doc.get_feature_data(made_id(&pad)).unwrap()["Pad"]["sketch"],
            json!(sketch)
        );

        // Cut and paste puts it back, in the body selected.
        let other = doc.create_body(None);
        let pad_id = made_id(&pad);
        let mut ctx = core_document::testing::ctx(doc);
        ctx.active_document_object = Some(pad_id);
        assert!(bench.on_command("edit.cut", &core_document::MenuScope::EditMenu, &mut ctx));
        ctx.active_document_object = None;
        ctx.selected_body_id = Some(other.0);
        assert!(bench.on_command("edit.paste", &core_document::MenuScope::EditMenu, &mut ctx));
        let pasted = ctx.active_document_object.expect("the paste is selected");
        drop(ctx);
        assert!(doc.get_feature_meta(pad_id).is_none(), "cut");
        assert!(doc.get_feature_meta(sketch).is_none(), "with its sketch");
        assert_eq!(doc.get_feature_meta(pasted).unwrap().body, Some(other));
    }

    /// A boolean starts with the body made last, the one just built to
    /// combine, as its tool.
    #[test]
    fn a_boolean_starts_on_the_latest_other_body() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        s.run("design.pad", json!({"sketch": sketch})).unwrap();
        s.doc.create_body(None);
        let latest = s.doc.create_body(None);
        let boolean = s.run("design.boolean", json!({"body": body})).unwrap();
        assert_eq!(
            s.fields(&boolean)["BodyBoolean"]["tool_body"],
            json!(latest)
        );
    }

    /// A datum moves by the same arguments whether it is made or set.
    #[test]
    fn a_datum_is_set_by_the_offset_it_was_made_with() {
        let mut s = Session::new();
        let body = s.doc.create_body(None);
        let datum = s
            .run(
                "design.datum",
                json!({"body": body, "kind": "plane", "offset": [0, 0, 5]}),
            )
            .unwrap();
        s.run(
            "design.set",
            json!({"feature": datum, "offset": {"x": 1, "y": 2, "z": 8}, "rotation": 30}),
        )
        .unwrap();
        let offset = &s.fields(&datum)["offset"];
        assert_eq!(offset["translation"], json!([1.0, 2.0, 8.0]));
        assert_eq!(offset["rotation_deg"], json!(30.0));

        s.run(
            "design.set",
            json!({"feature": datum, "offset":
                {"translation": [0, 0, 3], "rotation_deg": 0, "flip": true}}),
        )
        .unwrap();
        let offset = &s.fields(&datum)["offset"];
        assert_eq!(offset["translation"], json!([0.0, 0.0, 3.0]));
        assert_eq!(offset["flip"], json!(true));
    }

    /// A script's `{}` cannot say it is a list; set on a list field, it is
    /// the empty one.
    #[test]
    fn an_empty_table_empties_a_list_field() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        s.run("design.pad", json!({"sketch": sketch})).unwrap();
        let mirror = s
            .run("design.mirror", json!({"body": body, "originals": {}}))
            .unwrap();
        assert_eq!(s.fields(&mirror)["Mirrored"]["originals"], json!([]));
    }

    /// `through_all` and the ThroughAll mode are one setting: either
    /// spelling sets it, and each reads what the other says.
    #[test]
    fn a_pocket_through_all_reads_back_as_its_mode() {
        let mut s = Session::new();
        let (_, sketch) = s.sketch();
        s.run("design.pad", json!({"sketch": sketch})).unwrap();
        let pocket = s
            .run(
                "design.pocket",
                json!({"sketch": sketch, "through_all": true}),
            )
            .unwrap();
        let data = s.fields(&pocket);
        assert_eq!(data["Pocket"]["mode"], json!("ThroughAll"));
        assert_eq!(data["Pocket"]["through_all"], json!(true));

        s.run(
            "design.set",
            json!({"feature": pocket, "through_all": false}),
        )
        .unwrap();
        let data = s.fields(&pocket);
        assert_eq!(data["Pocket"]["mode"], json!("Dimension"));
        assert_eq!(data["Pocket"]["through_all"], json!(false));
        s.run(
            "design.set",
            json!({"feature": pocket, "mode": "ThroughAll"}),
        )
        .unwrap();
        assert_eq!(s.fields(&pocket)["Pocket"]["through_all"], json!(true));

        s.run(
            "design.set",
            json!({"feature": pocket, "mode": "Dimension", "symmetric": true}),
        )
        .unwrap();
        let data = s.fields(&pocket);
        assert_eq!(data["Pocket"]["mode"], json!("Dimension"));
        assert_eq!(data["Pocket"]["symmetric"], json!(true));
    }

    /// Draft and thickness read their face from the viewport's pick; a
    /// script passes it instead, in the body's own frame, wherever the body
    /// has been moved to. A thickness given none opens no face (a sealed
    /// shell); a draft given none is refused.
    #[test]
    fn a_script_gives_a_thickness_or_a_draft_its_face() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        s.doc.set_body_placement(
            body,
            core_document::BodyPlacement {
                translation: [30.0, -5.0, 2.0],
                rotation: [0.0, 0.0, 0.35f32.sin(), 0.35f32.cos()],
            },
        );
        s.run("design.pad", json!({"sketch": sketch, "length": 10.0}))
            .unwrap();
        let sealed = s.run("design.thickness", json!({"body": body})).unwrap();
        let sealed = s.fields(&sealed);
        assert_eq!(sealed["Thickness"]["faces"], json!([]), "{sealed}");
        let without = s.run("design.draft", json!({"body": body}));
        assert!(without.is_err(), "no face, no draft");
        let near = |pick: &Value, want: [f64; 3]| {
            let point: Vec<f64> = pick["point"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            point.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-3)
        };
        let mut args = json!({"body": body, "face_point": [5.0, 2.5, 10.0],
                              "face_normal": [0.0, 0.0, 1.0]});
        let made = s.run("design.thickness", args.clone()).unwrap();
        let thickness = s.fields(&made);
        let opened = thickness["Thickness"]["faces"].as_array().expect("faces");
        assert_eq!(opened.len(), 1);
        assert!(near(&opened[0], [5.0, 2.5, 10.0]), "{opened:?}");
        // A draft's face is its neutral plane; the faces to tilt are a field.
        args["faces"] = json!([{"point": [10.0, 2.5, 5.0], "normal": [1.0, 0.0, 0.0]}]);
        let made = s.run("design.draft", args).unwrap();
        let draft = s.fields(&made);
        assert!(
            near(&draft["Draft"]["neutral"], [5.0, 2.5, 10.0]),
            "{draft}"
        );
        assert!(
            near(&draft["Draft"]["faces"][0], [10.0, 2.5, 5.0]),
            "{draft}"
        );
    }

    /// A hole given a flat face and no sketch drills where the face was
    /// picked: from a hidden sketch of its own on the face, one point at
    /// the pick, starting on that face. Given neither, it asks for one.
    #[test]
    fn a_hole_on_a_face_makes_its_own_sketch_at_the_pick() {
        let mut s = Session::new();
        let (body, profile) = s.sketch();
        s.run("design.pad", json!({"sketch": profile, "length": 10.0}))
            .unwrap();
        let made = s
            .run(
                "design.hole",
                json!({"body": body, "face_point": [3.0, 4.0, 10.0], "face_normal": [0.0, 0.0, 1.0]}),
            )
            .unwrap();
        let fields = s.fields(&made);
        let hole = &fields["Hole"];
        assert_eq!(hole["start"]["face"]["normal"], json!([0.0, 0.0, 1.0]));
        let sketch = FeatureId(hole["sketch"].as_str().unwrap().parse().unwrap());
        assert!(
            !s.doc.get_feature_meta(sketch).unwrap().visible,
            "its sketch is hidden"
        );
        let own = crate::build::load_sketch(&s.doc, sketch).unwrap();
        let plane = sketch_model::profile::plane_of(&own.plane);
        let centres = crate::build::hole_centers(&own.sketch);
        assert_eq!(centres.len(), 1, "{centres:?}");
        let at: Vec<f64> = (0..3)
            .map(|k| {
                plane.origin[k] + plane.x_axis[k] * centres[0][0] + plane.y_axis[k] * centres[0][1]
            })
            .collect();
        let want = [3.0, 4.0, 10.0];
        assert!((0..3).all(|k| (at[k] - want[k]).abs() < 1e-6), "{at:?}");
        assert_eq!(hole["diameter"], json!(5.0));

        let refused = s
            .run("design.hole", json!({"body": body}))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("face"), "{refused}");
    }

    /// A hole takes its diameter from its sketch's circles: theirs when
    /// they are one size, the most common when they differ (the log
    /// saying so), 5 mm for points alone; a diameter given stands.
    #[test]
    fn a_hole_is_sized_from_its_sketchs_circles() {
        use sketch_model::sketch::{Circle, GeometryElement, Point, Sketch, SketchPlane, Vec2D};
        let mut s = Session::new();
        let (body, profile) = s.sketch();
        s.run("design.pad", json!({"sketch": profile, "length": 10.0}))
            .unwrap();
        // A sketch of circles `radii` across X, and `points` lone points.
        let mut positions = |name: &str, radii: &[f64], points: usize| {
            let mut sketch = Sketch::new(name);
            for (i, r) in radii.iter().enumerate() {
                let x = 10.0 * i as f64;
                let c = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, 0.0))));
                sketch.add_geometry(GeometryElement::Circle(Circle::new(c, *r)));
            }
            for i in 0..points {
                let at = Vec2D::new(10.0 * i as f64, 20.0);
                sketch.add_geometry(GeometryElement::Point(Point::new(at)));
            }
            let feature = sketch_model::SketchFeature::new(sketch, SketchPlane::default());
            s.doc
                .add_feature_in_body(feature, name.to_string(), Some(body))
                .unwrap()
        };
        let alike = positions("alike", &[1.6, 1.6], 1);
        let mixed = positions("mixed", &[3.0, 1.6, 1.6, 2.5], 0);
        let points = positions("points", &[], 2);
        let diameter = |s: &mut Session, args: Value| {
            let made = s.run("design.hole", args).unwrap();
            s.fields(&made)["Hole"]["diameter"].as_f64().unwrap()
        };
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(near(diameter(&mut s, json!({"sketch": alike})), 3.2));
        assert!(near(diameter(&mut s, json!({"sketch": mixed})), 3.2));
        assert!(near(diameter(&mut s, json!({"sketch": points})), 5.0));
        let given = json!({"sketch": mixed, "diameter": 7.0});
        assert!(near(diameter(&mut s, given), 7.0));

        // Made from the toolbar on circles of mixed sizes, the log names
        // the size taken; of one size, it says nothing of it.
        for (sketch, says) in [(mixed, true), (alike, false)] {
            let mut ctx = core_document::testing::ctx(&mut s.doc);
            ctx.active_document_object = Some(sketch);
            s.bench
                .create_feature(
                    &mut ctx,
                    "design.hole",
                    body,
                    crate::Given::default(),
                    |_| Ok(()),
                )
                .unwrap();
            let logs: Vec<String> = ctx.drain_logs().into_iter().map(|l| l.message).collect();
            let told = logs.iter().any(|l| l.contains("most common"));
            assert_eq!(told, says, "{logs:?}");
            if says {
                assert!(logs.iter().any(|l| l.contains("3.2")), "{logs:?}");
            }
        }
    }

    /// Fillet and chamfer from the toolbar with nothing picked ask for a
    /// pick rather than taking every edge; a script still rounds every
    /// edge, by default or asked for by name.
    #[test]
    fn a_dress_up_from_the_toolbar_asks_for_edges_and_a_script_may_take_all() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        s.run("design.pad", json!({"sketch": sketch, "length": 10.0}))
            .unwrap();
        for tool in ["design.fillet", "design.chamfer"] {
            let ctx = core_document::testing::ctx(&mut s.doc);
            let refused =
                DesignWorkbench::feature_for_tool(tool, None, &ctx, body, crate::Given::default())
                    .unwrap_err();
            assert!(refused.contains("Click the edges"), "{tool}: {refused}");
        }
        let made = s.run("design.fillet", json!({"body": body})).unwrap();
        assert_eq!(s.fields(&made)["Fillet"]["edges"], json!("All"));
        let made = s
            .run("design.chamfer", json!({"body": body, "edges": "All"}))
            .unwrap();
        assert_eq!(s.fields(&made)["Chamfer"]["edges"], json!("All"));
    }

    /// One frame of the task panel, as the host runs it; what it recorded
    /// and the active object it left.
    #[cfg(feature = "egui")]
    fn task_frame(
        bench: &mut DesignWorkbench,
        doc: &mut Document,
        active: FeatureId,
        request: core_document::TaskRequest,
    ) -> Vec<core_document::Recorded> {
        use bench_panel::BenchUi;
        let egui_ctx = egui::Context::default();
        ui_kit::apply_theme(&egui_ctx);
        let mut recorded = Vec::new();
        let mut output = egui_ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut ctx = core_document::testing::ctx(doc);
            ctx.active_document_object = Some(active);
            bench.ui_task_panel(ui, &mut ctx, request);
            recorded = core_document::HookOutcome::take(&mut ctx).recorded;
        });
        output.textures_delta.clear();
        recorded
    }

    /// A frame that opens the task, then one that accepts it: what the
    /// accepting one recorded.
    #[cfg(feature = "egui")]
    fn open_and_accept(
        bench: &mut DesignWorkbench,
        doc: &mut Document,
        active: FeatureId,
        edit: impl FnOnce(&mut Document),
    ) -> Vec<core_document::Recorded> {
        task_frame(bench, doc, active, Default::default());
        edit(doc);
        let accept = core_document::TaskRequest {
            accept: true,
            cancel: false,
        };
        task_frame(bench, doc, active, accept)
    }

    /// The tool's key pressed with `select` setting what is selected: the
    /// feature it made.
    #[cfg(feature = "egui")]
    fn pad_tool(
        bench: &mut DesignWorkbench,
        doc: &mut Document,
        select: impl FnOnce(&mut WorkbenchRuntimeContext),
    ) -> FeatureId {
        let mut ctx = core_document::testing::ctx(doc);
        select(&mut ctx);
        bench.on_input(
            &core_document::WorkbenchInputEvent::KeyPress {
                key: core_document::KeyCode::A,
            },
            Some("design.pad"),
            &mut ctx,
        );
        ctx.active_document_object.unwrap()
    }

    /// `call` run on `replay` makes the feature `made` is in `doc`.
    #[cfg(feature = "egui")]
    fn replays_as(
        replay: &mut Document,
        call: &core_document::Recorded,
        doc: &Document,
        made: FeatureId,
    ) {
        let again = call_on(replay, &call.id, Value::Object(call.args.clone())).unwrap();
        let again = made_id(&again);
        assert_eq!(
            replay.get_feature_data(again),
            doc.get_feature_data(made),
            "the same fields"
        );
        assert_eq!(
            replay.get_feature_meta(again).unwrap().name,
            doc.get_feature_meta(made).unwrap().name
        );
    }

    #[cfg(feature = "egui")]
    #[test]
    fn a_pad_made_with_the_tool_records_as_the_command_that_makes_it() {
        let mut s = Session::new();
        let (_, sketch) = s.sketch();
        let before = s.doc.clone();
        let Session { doc, bench } = &mut s;
        let pad = pad_tool(bench, doc, |ctx| ctx.active_document_object = Some(sketch));
        // The panel's length field, as a person types into it.
        let recorded = open_and_accept(bench, doc, pad, |doc| {
            let mut data = doc.get_feature_data(pad).unwrap().clone();
            data["Pad"]["length"] = json!(25.0);
            doc.update_feature_data(pad, data).unwrap();
        });
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        let call = &recorded[0];
        assert_eq!(call.id, "design.pad");
        assert_eq!(call.args["length"], json!(25.0));
        assert!(
            !call.args.contains_key("reversed"),
            "only what differs from the command's own: {:?}",
            call.args
        );
        // The call makes the same pad on the document as it was.
        replays_as(&mut before.clone(), call, doc, pad);

        // Editing it again records the change alone.
        {
            let mut ctx = core_document::testing::ctx(doc);
            ctx.active_document_object = Some(pad);
            core_document::BenchFeatures::edit_feature(bench, &mut ctx, pad);
        }
        let edit = open_and_accept(bench, doc, pad, |doc| {
            let mut data = doc.get_feature_data(pad).unwrap().clone();
            data["Pad"]["reversed"] = json!(true);
            doc.update_feature_data(pad, data).unwrap();
        });
        assert_eq!(edit.len(), 1);
        assert_eq!(edit[0].id, "design.set");
        assert_eq!(
            edit[0].args.len(),
            2,
            "the feature and the one field: {:?}",
            edit[0].args
        );
    }

    #[cfg(feature = "egui")]
    #[test]
    fn editing_a_pipe_records_the_request_and_an_explicit_disable() {
        let mut s = Session::new();
        let (_, profile) = s.sketch();
        let (_, path) = s.sketch();
        let pipe = made_id(
            &s.run("design.pipe", json!({"sketch": profile, "spine": path}))
                .unwrap(),
        );
        for request in [Some(0.000_000_000_123_456_789), None] {
            let mut replay = s.doc.clone();
            {
                let mut ctx = core_document::testing::ctx(&mut s.doc);
                s.bench.edit_feature(&mut ctx, pipe);
            }
            let recorded = open_and_accept(&mut s.bench, &mut s.doc, pipe, |doc| {
                let mut data = doc.get_feature_data(pipe).unwrap().clone();
                data["Pipe"]["certification"] = json!(request);
                doc.update_feature_data(pipe, data).unwrap();
            });
            let [call] = &recorded[..] else {
                panic!("{recorded:?}");
            };
            assert_eq!(call.id, "design.set");
            assert_eq!(
                call.args["certification"],
                request.map_or(Value::Bool(false), |value| json!(value))
            );
            call_on(&mut replay, &call.id, Value::Object(call.args.clone())).unwrap();
            assert_eq!(replay.get_feature_data(pipe), s.doc.get_feature_data(pipe));
        }
    }

    /// A held edge pick changed in a fillet's task: the plan built while
    /// the task is open is the one OK keeps, recorded as the `design.set`
    /// that makes the same fillet again; Cancel puts the pick and the plan
    /// back.
    #[cfg(feature = "egui")]
    #[test]
    fn a_held_edge_edited_in_a_task_is_kept_by_ok_and_put_back_by_cancel() {
        use crate::feature::{EdgePick, EdgeSel};
        let mut s = Session::new();
        let body = s.doc.create_body(None);
        let rect = crate::test_support::rect_sketch(10.0, 10.0);
        let sketch = s
            .doc
            .add_feature_in_body(rect, "s".into(), Some(body))
            .unwrap();
        s.run("design.pad", json!({"sketch": sketch, "length": 5.0}))
            .unwrap();
        let fillet = |x: f32, faces| DesignFeature::Fillet {
            radius: 1.0,
            edges: EdgeSel::Edges(vec![EdgePick {
                faces,
                point: [x, 0.0, 5.0],
                direction: [1.0, 0.0, 0.0],
            }]),
            follow_tangent: false,
            corner: Default::default(),
            overflow: Default::default(),
            refine: false,
            mode: Default::default(),
            radius2: 0.0,
            flip: false,
            profile: Default::default(),
            rho: 0.5,
            points: Vec::new(),
        };
        let id = s
            .doc
            .add_feature_in_body(fillet(5.0, [3, 4]), "Fillet".into(), Some(body))
            .unwrap();
        let plan = |doc: &Document| crate::body_build_ops(doc, body).unwrap().ops;
        let opened = s.doc.clone();
        for accept in [false, true] {
            let mut doc = opened.clone();
            let bench = &mut DesignWorkbench::default();
            let mut live = Vec::new();
            let mut recorded = Vec::new();
            let mut task = |doc: &mut Document| {
                {
                    let mut ctx = core_document::testing::ctx(doc);
                    bench.edit_feature(&mut ctx, id);
                }
                task_frame(bench, doc, id, Default::default());
                doc.update_feature_data(id, fillet(2.0, [5, 6]).to_json())
                    .unwrap();
                live = plan(doc);
                assert_ne!(live, plan(&opened), "the task builds the new pick");
                let close = core_document::TaskRequest {
                    accept,
                    cancel: !accept,
                };
                recorded = task_frame(bench, doc, id, close);
            };
            if !accept {
                core_document::history::assert_cancel_takes_back(&mut doc, task);
                assert!(recorded.is_empty(), "{recorded:?}");
                assert_eq!(plan(&doc), plan(&opened));
                continue;
            }
            task(&mut doc);
            assert_eq!(plan(&doc), live, "OK keeps what the task built");
            let [call] = &recorded[..] else {
                panic!("{recorded:?}")
            };
            assert_eq!(call.id, "design.set");
            let mut replay = opened.clone();
            call_on(&mut replay, &call.id, Value::Object(call.args.clone())).unwrap();
            assert_eq!(replay.get_feature_data(id), doc.get_feature_data(id));
        }
    }

    fn call_on(doc: &mut Document, id: &str, args: Value) -> CommandResult {
        call(&mut DesignWorkbench::default(), doc, id, args)
    }

    /// A pad with no sketch takes the face given as its profile, and a pad
    /// the tool made of a picked face records as the call that gives it.
    #[cfg(feature = "egui")]
    #[test]
    fn a_face_profile_pad_is_made_and_recorded_with_its_face() {
        let mut s = Session::new();
        let (body, sketch) = s.sketch();
        s.run("design.pad", json!({"sketch": sketch, "length": 10.0}))
            .unwrap();
        let before = s.doc.clone();
        let made = s
            .run(
                "design.pad",
                json!({"body": body, "face_point": [5.0, 2.5, 10.0],
                    "face_normal": [0.0, 0.0, 1.0], "length": 4.0}),
            )
            .unwrap();
        let data = s.fields(&made);
        assert_eq!(data["Pad"]["sketch"], Value::Null);
        assert_eq!(
            data["Pad"]["profile_face"]["point"],
            json!([5.0, 2.5, 10.0])
        );

        let mut doc = before.clone();
        let pad = pad_tool(&mut s.bench, &mut doc, |ctx| {
            ctx.selected_body_id = Some(body.0);
            ctx.selected_face = Some(core_document::FaceRef {
                name: 0,
                point: [5.0, 2.5, 10.0],
                normal: [0.0, 0.0, 1.0],
                surface: None,
            });
        });
        let recorded = open_and_accept(&mut s.bench, &mut doc, pad, |_| {});
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        let call = &recorded[0];
        assert_eq!(call.args["face_point"], json!([5.0, 2.5, 10.0]));
        assert!(!call.args.contains_key("profile_face"), "{:?}", call.args);
        replays_as(&mut before.clone(), call, &doc, pad);
    }

    #[test]
    fn two_rail_commands_rewire_inputs_through_undo() {
        let (mut doc, body, inputs) = crate::test_support::two_rail_inputs();
        let replacement = doc
            .add_feature_in_body(
                crate::test_support::rail_sketch(2.0, 0.0, 20.0),
                "replacement".into(),
                Some(body),
            )
            .unwrap();
        let mut bench = DesignWorkbench::default();
        let mut journal = core_document::history::OpJournal::new(10);
        journal.note_call(&mut doc, "inputs");
        let made = call(
            &mut bench,
            &mut doc,
            "design.two_rail",
            json!({
                "sketch": inputs[0], "first_rail": inputs[2], "second_rail": inputs[1],
                "refine": true,
            }),
        )
        .unwrap();
        let id = made_id(&made);
        journal.note_call(&mut doc, "sweep");
        let original = doc.get_feature_data(id).unwrap().clone();
        let saved = DesignFeature::from_json(&original).unwrap();
        assert_eq!(saved.sketches(), [inputs[0], inputs[2], inputs[1]]);
        assert_eq!(doc.feature_tree().dependencies(id), saved.dependencies());
        assert!(
            inputs
                .iter()
                .all(|id| !doc.get_feature_meta(*id).unwrap().visible)
        );
        call(
            &mut bench,
            &mut doc,
            "design.set",
            json!({"feature": id, "first_rail": replacement}),
        )
        .unwrap();
        journal.note_call(&mut doc, "edit sweep");
        assert_eq!(
            doc.feature_tree().dependencies(id),
            [inputs[0], replacement, inputs[1]]
        );
        assert_eq!(journal.undo(&mut doc).as_deref(), Some("edit sweep"));
        assert_eq!(doc.get_feature_data(id), Some(&original));
        assert_eq!(
            doc.feature_tree().dependencies(id),
            [inputs[0], inputs[2], inputs[1]]
        );
        assert_eq!(journal.redo(&mut doc).as_deref(), Some("edit sweep"));
        assert_eq!(
            doc.feature_tree().dependencies(id),
            [inputs[0], replacement, inputs[1]]
        );
        journal.undo(&mut doc);
        assert_eq!(journal.undo(&mut doc).as_deref(), Some("sweep"));
        assert!(doc.get_feature_meta(id).is_none());
        assert!(
            inputs
                .iter()
                .all(|id| doc.get_feature_meta(*id).unwrap().visible)
        );
        let nodes = doc.feature_tree().all_nodes().count();
        let error = call(
            &mut bench,
            &mut doc,
            "design.two_rail",
            json!({
                "sketch": inputs[0], "first_rail": inputs[1],
            }),
        )
        .unwrap_err();
        assert!(error.to_string().contains("second_rail"), "{error}");
        assert_eq!(doc.feature_tree().all_nodes().count(), nodes);
    }

    #[cfg(feature = "egui")]
    #[test]
    fn two_rail_tool_records_explicit_ordered_rails_and_replays() {
        let (mut doc, body, inputs) = crate::test_support::two_rail_inputs();
        let before = doc.clone();
        let mut bench = DesignWorkbench::default();
        let made = {
            let mut ctx = core_document::testing::ctx(&mut doc);
            ctx.active_document_object = Some(inputs[0]);
            ctx.selected_features = vec![inputs[0], inputs[2], inputs[1]];
            assert!(bench.tool_state("design.two_rail", &ctx).reason.is_none());
            bench.insert_feature(&mut ctx, "design.two_rail");
            ctx.active_document_object.unwrap()
        };
        assert_ne!(made, inputs[0]);
        let recorded = open_and_accept(&mut bench, &mut doc, made, |_| {});
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        let recorded = &recorded[0];
        assert_eq!(recorded.id, "design.two_rail");
        assert_eq!(recorded.args["sketch"], json!(inputs[0]));
        assert_eq!(recorded.args["first_rail"], json!(inputs[2]));
        assert_eq!(recorded.args["second_rail"], json!(inputs[1]));
        assert!(!recorded.args.contains_key("profile"));
        replays_as(&mut before.clone(), recorded, &doc, made);
        assert!(crate::build::body_build_ops(&doc, body).is_ok());
    }

    #[test]
    fn an_unknown_field_or_a_wrong_kind_is_refused_and_says_what_there_is() {
        let mut s = Session::new();
        let (_, sketch) = s.sketch();
        let err = s
            .run("design.pad", json!({"sketch": sketch, "colour": "red"}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("no field `colour`") && err.contains("length"),
            "{err}"
        );
        let err = s.run("design.pad", json!({"sketch": sketch, "length": "long"}));
        assert!(err.is_err());
        assert_eq!(
            s.doc.feature_tree().all_nodes().count(),
            1,
            "a refused command adds nothing"
        );
    }
    #[test]
    fn every_section_of_the_design_prose_names_a_command() {
        let bench = &mut DesignWorkbench::default();
        for prose in [
            features::prose(),
            bodies::prose(),
            history::prose(),
            measure::prose(),
            scan::prose(),
            crate::generators::prose(),
        ] {
            core_document::testing::assert_prose_names_commands(bench, prose);
        }
    }
}
