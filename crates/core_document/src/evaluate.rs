//! Working out every formula in a document.
//!
//! The slots are the variables of every variable set and the numeric
//! properties each bench lists for its features ([`Parameter`]: a key, and
//! where the number is in the feature's JSON, so this needs no bench's
//! types). A property is set by the formula its feature keeps under its
//! key (`FeatureNode::formulas`), or else stands as its number. Each
//! slot is worked out once, the ones it reads first; a slot that comes
//! back to itself is a loop, reported on every slot in it. The result is
//! derived state: each feature with a formula gets a copy of its data with
//! the values in (`Document::feature_values`), and a feature whose values
//! came out different from last time is marked for rebuilding.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::Value;

use crate::expr::{self, Context, Dim, Quantity, Resolve};
use crate::feature::{FeatureId, FeatureNode};
use crate::units::Unit;
use crate::variables::{VARIABLES_KIND, VariableSet};
use crate::{Document, WorkbenchFeature};

/// A number of a feature that a formula may set, and that formulas may
/// read when it has a name.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    /// What its formula is kept under: stable while the feature is edited
    /// (a field's path, a sketch constraint's id).
    pub key: String,
    /// What formulas call it (`length`, a named sketch dimension); `None`
    /// when formulas cannot refer to it.
    pub name: Option<String>,
    /// What the UI calls it.
    pub label: String,
    pub dim: Dim,
    /// Where it is in the feature's JSON (a JSON pointer: `/Pad/length`).
    pub pointer: String,
    /// What the JSON holds for one unit of formula value (millimetre or
    /// degree): 1, or π/180 for an angle kept in radians.
    pub scale: f64,
    /// It holds a whole number (a count, stored as `u32`): a formula's value
    /// is rounded, and one out of that range fails on the field.
    pub integer: bool,
}

impl Parameter {
    /// A property whose key is its pointer: a field that never moves.
    pub fn new(name: &str, label: &str, dim: Dim, pointer: impl Into<String>) -> Self {
        let pointer = pointer.into();
        Self {
            key: pointer.clone(),
            name: Some(name.to_string()),
            label: label.to_string(),
            dim,
            pointer,
            scale: 1.0,
            integer: false,
        }
    }

    /// A count: a plain number, rounded to a whole one.
    pub fn count(name: &str, label: &str, pointer: impl Into<String>) -> Self {
        Self {
            integer: true,
            ..Self::new(name, label, Dim::NUMBER, pointer)
        }
    }

    pub fn keyed(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn scaled(mut self, scale: f64) -> Self {
        self.scale = scale;
        self
    }

    pub fn unnamed(mut self) -> Self {
        self.name = None;
        self
    }
}

/// What one slot came to.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotValue {
    /// The key its formula is kept under; for a variable, its name.
    pub key: String,
    pub name: Option<String>,
    pub label: String,
    /// Its formula, when it has one.
    pub formula: Option<String>,
    pub result: Result<Quantity, String>,
}

/// Every formula of a document, worked out.
#[derive(Debug, Clone, Default)]
pub struct Evaluation {
    /// Each feature with a formula: its data with the values in.
    pub data: HashMap<FeatureId, Value>,
    /// Every slot of every feature that has one, in order.
    pub slots: HashMap<FeatureId, Vec<SlotValue>>,
    /// Read-only dimensions whose evaluation is also their build status.
    pub(crate) references: Vec<FeatureId>,
    /// Each feature's data as the values left it, before its bench settled
    /// it (`BenchBuild::settle`): the same input next time reuses `data`.
    pub unsettled: HashMap<FeatureId, Value>,
    /// The numbers each feature's owner listed for this evaluation, so a
    /// bench can work a draft out again with only its own list in hand
    /// ([`evaluate_with_retained_parameters`]).
    parameters: HashMap<FeatureId, Vec<Parameter>>,
    /// The features whose `data` is what the last evaluation settled to,
    /// taken from it unchanged.
    pub(crate) reused: std::collections::HashSet<FeatureId>,
}

enum Source {
    Literal(f64),
    Formula(String),
    Reference(Box<crate::reference::Reading>),
}

struct Slot {
    feature: FeatureId,
    key: String,
    name: Option<String>,
    label: String,
    /// `None` for a variable: it is whatever its formula gives.
    dim: Option<Dim>,
    source: Source,
    pointer: Option<String>,
    scale: f64,
    integer: bool,
}

#[derive(Clone)]
enum State {
    Pending,
    Busy,
    Done(Result<Quantity, String>),
}

struct Graph {
    /// What each feature's owner listed, kept with the evaluation.
    parameters: HashMap<FeatureId, Vec<Parameter>>,
    slots: Vec<Slot>,
    /// Objects by name: more than one under a name makes it ambiguous.
    objects: HashMap<String, Vec<FeatureId>>,
    index: HashMap<(FeatureId, String), usize>,
    state: RefCell<Vec<State>>,
    unit: Unit,
}

impl Graph {
    fn value(&self, i: usize) -> Result<Quantity, String> {
        match &self.state.borrow()[i] {
            State::Done(result) => return result.clone(),
            State::Busy => return Err(LOOP.to_string()),
            State::Pending => {}
        }
        self.state.borrow_mut()[i] = State::Busy;
        let slot = &self.slots[i];
        let result = match &slot.source {
            Source::Literal(v) => Ok(Quantity::new(v / slot.scale, slot.dim.unwrap_or_default())),
            Source::Reference(reading) => self
                .slots
                .iter()
                .enumerate()
                // Traverse the geometry's inputs while this slot is Busy.
                // A route back through other properties or variables is a
                // regular formula loop, even with a mesh available on disk.
                .filter(|(_, input)| {
                    matches!(&input.source, Source::Formula(_))
                        && reading.inputs.contains(&input.feature)
                })
                .try_for_each(|(j, _)| self.value(j).map(|_| ()))
                .and_then(|()| reading.result.clone()),
            Source::Formula(text) => {
                let ctx = Context {
                    length_unit: self.unit,
                    resolve: self,
                };
                match slot.dim {
                    Some(dim) => expr::evaluate_as(text, dim, &ctx).map(|v| Quantity::new(v, dim)),
                    None => expr::evaluate(text, &ctx),
                }
                .map_err(|e| e.message)
            }
        };
        let result = match result {
            Ok(q) if slot.integer => whole_number(q.value * slot.scale).map(|_| q),
            other => other,
        };
        self.state.borrow_mut()[i] = State::Done(result.clone());
        result
    }
}

/// `value` rounded to the whole number a count field holds, or why it
/// cannot be one: counts are stored as `u32`, so anything below zero or
/// past `u32::MAX` (or not a number at all) is refused rather than written
/// where the feature could no longer be read.
pub(crate) fn whole_number(value: f64) -> Result<u32, String> {
    let rounded = value.round();
    if rounded.is_finite() && (0.0..=f64::from(u32::MAX)).contains(&rounded) {
        Ok(rounded as u32)
    } else {
        Err(format!(
            "{value} is out of range for a whole number (0 to {})",
            u32::MAX
        ))
    }
}

/// What a slot says when it reads itself, however far round.
const LOOP: &str = "a loop: this depends on itself";

impl Resolve for Graph {
    fn resolve(&self, object: &str, property: &str) -> Result<Quantity, String> {
        let reference = format!(
            "{}.{}",
            expr::quote_name(object),
            expr::quote_name(property)
        );
        let ids = self
            .objects
            .get(object)
            .ok_or_else(|| format!("nothing is called {}", expr::quote_name(object)))?;
        if ids.len() > 1 {
            return Err(format!(
                "{} objects are called {}: rename all but one",
                ids.len(),
                expr::quote_name(object)
            ));
        }
        let i = *self
            .index
            .get(&(ids[0], property.to_string()))
            .ok_or_else(|| {
                format!(
                    "{} has no {}",
                    expr::quote_name(object),
                    expr::quote_name(property)
                )
            })?;
        self.value(i).map_err(|why| {
            if why == LOOP {
                why
            } else {
                format!("{reference} has an error: {why}")
            }
        })
    }
}

/// Work out every formula of `document`; `parameters` lists each
/// feature's numeric properties (the registry asks the owning bench).
pub fn evaluate_document(
    document: &Document,
    parameters: &dyn Fn(&FeatureNode) -> Vec<Parameter>,
) -> Evaluation {
    evaluate_graph(document, graph(document, parameters, None))
}

pub(crate) fn evaluate_registered(
    document: &Document,
    registry: &crate::DocumentService,
) -> Evaluation {
    evaluate_graph(
        document,
        graph(document, &|node| registry.parameters(node), Some(registry)),
    )
}

/// Work out every formula of `document`, a draft of a document the
/// registry has evaluated, with only one owner's lists in hand: `own`
/// answers `Some` for the features whose numbers it lists (an empty list
/// included) and `None` for the rest, which take the lists the last
/// evaluation applied to `document` kept for them. Every formula and
/// variable is worked out afresh, so a draft's loops, unknown names and
/// what its change moves in other features come out as a full evaluation
/// would give them. A feature made since that evaluation and not `own`'s
/// has no numbers.
pub fn evaluate_with_retained_parameters(
    document: &Document,
    own: &dyn Fn(&FeatureNode) -> Option<Vec<Parameter>>,
) -> Evaluation {
    let kept = &document.evaluated.evaluation.parameters;
    let parameters = |node: &FeatureNode| {
        own(node).unwrap_or_else(|| kept.get(&node.id).cloned().unwrap_or_default())
    };
    evaluate_graph(document, graph(document, &parameters, None))
}

fn evaluate_graph(document: &Document, graph: Graph) -> Evaluation {
    let mut out = Evaluation {
        parameters: graph.parameters.clone(),
        ..Default::default()
    };
    for i in 0..graph.slots.len() {
        let result = graph.value(i);
        let slot = &graph.slots[i];
        let formula = match &slot.source {
            Source::Formula(text) => Some(text.clone()),
            Source::Literal(_) => None,
            Source::Reference(_) => {
                out.references.push(slot.feature);
                None
            }
        };
        if let (Some(pointer), Some(_), Ok(q)) = (&slot.pointer, &formula, &result) {
            let data = out.data.entry(slot.feature).or_insert_with(|| {
                document
                    .get_feature_data(slot.feature)
                    .cloned()
                    .unwrap_or_default()
            });
            if let Some(target) = data.pointer_mut(pointer) {
                *target = if slot.integer {
                    serde_json::json!((q.value * slot.scale).round() as u32)
                } else {
                    serde_json::json!(q.value * slot.scale)
                };
            }
        }
        out.slots.entry(slot.feature).or_default().push(SlotValue {
            key: slot.key.clone(),
            name: slot.name.clone(),
            label: slot.label.clone(),
            formula,
            result,
        });
    }
    out
}

/// What `text` comes to in `document`, as a field holding `want` would
/// take it, or as it is.
pub fn evaluate_formula(
    document: &Document,
    parameters: &dyn Fn(&FeatureNode) -> Vec<Parameter>,
    text: &str,
    want: Option<Dim>,
) -> Result<Quantity, String> {
    formula_with_registry(document, parameters, text, want, None)
}

pub(crate) fn formula_with_registry(
    document: &Document,
    parameters: &dyn Fn(&FeatureNode) -> Vec<Parameter>,
    text: &str,
    want: Option<Dim>,
    registry: Option<&crate::DocumentService>,
) -> Result<Quantity, String> {
    let graph = graph(document, parameters, registry);
    let ctx = Context {
        length_unit: graph.unit,
        resolve: &graph,
    };
    match want {
        Some(dim) => expr::evaluate_as(text, dim, &ctx).map(|v| Quantity::new(v, dim)),
        None => expr::evaluate(text, &ctx),
    }
    .map_err(|e| e.message)
}

/// Every slot of `document`, ready to be worked out.
fn graph(
    document: &Document,
    parameters: &dyn Fn(&FeatureNode) -> Vec<Parameter>,
    registry: Option<&crate::DocumentService>,
) -> Graph {
    let mut slots = Vec::new();
    let mut listed = HashMap::new();
    let mut objects: HashMap<String, Vec<FeatureId>> = HashMap::new();
    // The active configuration's values stand in for variables' own.
    let overrides: HashMap<(String, String), String> = document
        .configurations()
        .map(|(_, table)| table.overrides().into_iter().collect())
        .unwrap_or_default();
    let mut nodes: Vec<(&FeatureId, &FeatureNode)> = document.feature_tree().all_nodes().collect();
    nodes.sort_by_key(|(_, n)| n.seq);
    for (id, node) in nodes {
        objects.entry(node.name.clone()).or_default().push(*id);
        if node.workbench_id.as_str() == crate::reference::REFERENCE_KIND {
            let reading = crate::reference::reading(document, node, registry);
            slots.push(Slot {
                feature: *id,
                key: "value".into(),
                name: Some("value".into()),
                label: "Reference dimension".into(),
                dim: None,
                source: Source::Reference(Box::new(reading)),
                pointer: None,
                scale: 1.0,
                integer: false,
            });
            continue;
        }
        if node.workbench_id.as_str() == VARIABLES_KIND {
            let Ok(set) = VariableSet::from_json(&node.data) else {
                continue;
            };
            for variable in set.variables {
                let formula = overrides
                    .get(&(node.name.clone(), variable.name.clone()))
                    .cloned()
                    .unwrap_or(variable.formula);
                slots.push(Slot {
                    feature: *id,
                    key: variable.name.clone(),
                    name: Some(variable.name.clone()),
                    label: variable.name,
                    dim: None,
                    source: Source::Formula(formula),
                    pointer: None,
                    scale: 1.0,
                    integer: false,
                });
            }
            continue;
        }
        let list = parameters(node);
        listed.insert(*id, list.clone());
        for p in list {
            let Some(value) = node.data.pointer(&p.pointer).and_then(Value::as_f64) else {
                continue;
            };
            let formula = node.formulas.get(&p.key);
            slots.push(Slot {
                feature: *id,
                key: p.key,
                name: p.name,
                label: p.label,
                dim: Some(p.dim),
                source: match formula {
                    Some(text) => Source::Formula(text.to_string()),
                    None => Source::Literal(value),
                },
                pointer: Some(p.pointer),
                scale: p.scale,
                integer: p.integer,
            });
        }
    }
    let index = slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some(((s.feature, s.name.clone()?), i)))
        .collect();
    Graph {
        parameters: listed,
        state: RefCell::new(vec![State::Pending; slots.len()]),
        slots,
        objects,
        index,
        unit: document.display_unit(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::variables::Variable;
    use serde_json::json;

    /// A feature kind with a length at `/length` and an angle kept in
    /// radians at `/turn`.
    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    #[serde(transparent)]
    struct Block(Value);

    impl WorkbenchFeature for Block {
        fn workbench_id() -> crate::WorkbenchId {
            crate::WorkbenchId::from("test.block")
        }
        fn dependencies(&self) -> Vec<FeatureId> {
            Vec::new()
        }
        fn name(&self) -> &str {
            "Block"
        }
    }

    fn parameters(node: &FeatureNode) -> Vec<Parameter> {
        if node.workbench_id.as_str() != "test.block" {
            return Vec::new();
        }
        vec![
            Parameter::new("length", "Length", Dim::LENGTH, "/length"),
            Parameter::new("turn", "Turn", Dim::ANGLE, "/turn")
                .scaled(std::f64::consts::PI / 180.0),
            Parameter::count("teeth", "Teeth", "/teeth"),
        ]
    }

    fn set(document: &mut Document, name: &str, vars: &[(&str, &str)]) -> FeatureId {
        let set = VariableSet {
            variables: vars
                .iter()
                .map(|(n, f)| Variable {
                    name: n.to_string(),
                    formula: f.to_string(),
                    comment: String::new(),
                })
                .collect(),
        };
        document.add_feature(set, name.to_string()).unwrap()
    }

    /// A block with a length of 10 and a turn of 0, and these formulas on
    /// its `length` and `turn`.
    fn block(
        document: &mut Document,
        name: &str,
        length: Option<&str>,
        turn: Option<&str>,
    ) -> FeatureId {
        let id = document
            .add_feature(
                Block(json!({"length": 10.0, "turn": 0.0})),
                name.to_string(),
            )
            .unwrap();
        for (key, formula) in [("/length", length), ("/turn", turn)] {
            if let Some(formula) = formula {
                document
                    .set_feature_formula(id, key, Some(formula.to_string()))
                    .unwrap();
            }
        }
        id
    }

    fn slot<'a>(e: &'a Evaluation, id: FeatureId, name: &str) -> &'a SlotValue {
        e.slots[&id]
            .iter()
            .find(|s| s.name.as_deref() == Some(name))
            .unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// A count's formula that comes to less than nothing, or to more than a
    /// count holds, fails on that field: the feature keeps the number it
    /// had instead of a value its type cannot read.
    #[test]
    fn a_count_formula_out_of_whole_number_range_fails_on_its_field() {
        let mut doc = Document::new("t");
        set(&mut doc, "Gear", &[("n", "10")]);
        let wheel = doc
            .add_feature(
                Block(json!({"length": 10.0, "turn": 0.0, "teeth": 12})),
                "Wheel".to_string(),
            )
            .unwrap();
        for formula in ["Gear.n - 20", "Gear.n * 1e12"] {
            doc.set_feature_formula(wheel, "/teeth", Some(formula.to_string()))
                .unwrap();
            let e = evaluate_document(&doc, &parameters);
            let why = slot(&e, wheel, "teeth").result.clone().unwrap_err();
            assert!(
                why.contains("out of range for a whole number"),
                "{formula}: {why}"
            );
            let teeth = e.data.get(&wheel).map(|d| d["teeth"].clone());
            assert!(teeth.is_none() || teeth == Some(json!(12)), "{teeth:?}");
            doc.apply_evaluation(e);
            let build = doc
                .build_formula_error(wheel)
                .expect("the build is refused");
            assert!(build.contains("Teeth"), "{build}");
        }
        doc.set_feature_formula(wheel, "/teeth", Some("Gear.n + 0.4".to_string()))
            .unwrap();
        let e = evaluate_document(&doc, &parameters);
        assert_eq!(e.data[&wheel]["teeth"], json!(10));
    }

    /// A typed read is of the evaluated values and of the type's kind only.
    #[test]
    fn a_typed_read_takes_the_evaluated_values_of_its_kind() {
        let mut doc = Document::new("t");
        let printer = set(&mut doc, "Printer", &[("wall", "2 mm")]);
        let plain = block(&mut doc, "Plain", None, None);
        let bound = block(&mut doc, "Bound", Some("Printer.wall * 3"), None);
        let e = evaluate_document(&doc, &parameters);
        doc.apply_evaluation(e);
        let length = |b: Block| b.0["length"].as_f64().unwrap();
        assert!(close(length(doc.feature_as::<Block>(bound).unwrap()), 6.0));
        assert!(close(length(doc.feature_as::<Block>(plain).unwrap()), 10.0));
        assert!(doc.feature_as::<Block>(printer).is_none(), "another kind");
        let all: Vec<FeatureId> = doc
            .features_of::<Block>()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(all, [plain, bound], "build order, this kind only");
    }

    #[test]
    fn formulas_read_variables_and_other_features_and_fill_in_the_data() {
        let mut doc = Document::new("t");
        let printer = set(
            &mut doc,
            "Printer",
            &[
                ("nozzle", "0.4 mm"),
                ("wall", "3 * Printer.nozzle"),
                ("walls", "3"),
            ],
        );
        let base = block(&mut doc, "Base", None, None);
        let top = block(
            &mut doc,
            "Top plate",
            Some("Base.length + Printer.wall"),
            Some("atan2(Printer.nozzle, Printer.nozzle)"),
        );
        let probe = block(
            &mut doc,
            "Probe",
            Some("`Top plate`.turn * 1 mm / 1 deg"),
            None,
        );
        let e = evaluate_document(&doc, &parameters);
        assert!(close(
            slot(&e, printer, "wall").result.clone().unwrap().value,
            1.2
        ));
        assert_eq!(slot(&e, printer, "walls").result, Ok(Quantity::number(3.0)));
        let data = &e.data[&top];
        assert!(close(data["length"].as_f64().unwrap(), 11.2));
        assert!(close(
            data["turn"].as_f64().unwrap(),
            std::f64::consts::FRAC_PI_4
        ));
        assert!(!e.data.contains_key(&base), "no formula, no copy");
        // The turn kept in radians reads back in degrees.
        assert!(close(
            slot(&e, probe, "length").result.clone().unwrap().value,
            45.0
        ));
        assert_eq!(slot(&e, top, "length").key, "/length");
    }

    #[test]
    fn loops_unknown_names_and_wrong_kinds_are_reported_where_they_are() {
        let mut doc = Document::new("t");
        let s = set(
            &mut doc,
            "S",
            &[
                ("a", "S.b + 1 mm"),
                ("b", "S.a"),
                ("c", "S.nope"),
                ("d", "Other.x"),
                ("e", "S.c * 2"),
            ],
        );
        let blk = block(&mut doc, "B", Some("30 deg"), None);
        let e = evaluate_document(&doc, &parameters);
        let err = |name: &str| slot(&e, s, name).result.clone().unwrap_err();
        assert!(err("a").contains("loop"), "{}", err("a"));
        assert!(err("b").contains("loop"), "{}", err("b"));
        assert_eq!(err("c"), "S has no nope");
        assert_eq!(err("d"), "nothing is called Other");
        assert!(err("e").starts_with("S.c has an error"), "{}", err("e"));
        let wrong = slot(&e, blk, "length").result.clone().unwrap_err();
        assert!(wrong.contains("an angle where a length"), "{wrong}");
        assert!(
            !e.data.contains_key(&blk),
            "a failed formula leaves the stored value"
        );
    }

    #[test]
    fn two_objects_with_one_name_are_ambiguous() {
        let mut doc = Document::new("t");
        set(&mut doc, "Dup", &[("x", "1 mm")]);
        set(&mut doc, "Dup", &[("x", "2 mm")]);
        let b = block(&mut doc, "B", Some("Dup.x"), None);
        let e = evaluate_document(&doc, &parameters);
        let why = slot(&e, b, "length").result.clone().unwrap_err();
        assert!(why.contains("2 objects are called Dup"), "{why}");
    }

    fn settle(doc: &mut Document) -> Vec<FeatureId> {
        let e = evaluate_document(doc, &parameters);
        let marked = doc.apply_evaluation(e);
        let ids: Vec<FeatureId> = doc.feature_tree().all_nodes().map(|(i, _)| *i).collect();
        for id in ids {
            doc.clear_feature_dirty(id);
        }
        marked
    }

    /// A draft worked out with one owner's lists agrees with a full
    /// evaluation: a feature of another owner reads its lists as the last
    /// evaluation kept them and follows a variable changed since, a loop
    /// the draft makes is one, and an empty own list leaves no slots.
    #[test]
    fn a_draft_evaluates_as_the_document_would_with_one_owners_lists() {
        let mut doc = Document::new("t");
        let sizes = set(&mut doc, "S", &[("a", "2 mm")]);
        let foreign = block(&mut doc, "A", Some("S.a * 2"), None);
        let own = block(&mut doc, "B", Some("A.length + S.a"), None);
        settle(&mut doc);
        let draft = |doc: &Document| {
            evaluate_with_retained_parameters(doc, &|node| {
                (node.id == own).then(|| parameters(node))
            })
        };
        // Nothing changed: the same answers as a full evaluation.
        let (full, part) = (evaluate_document(&doc, &parameters), draft(&doc));
        for id in [sizes, foreign, own] {
            let results = |e: &Evaluation| -> Vec<_> {
                e.slots[&id].iter().map(|s| s.result.clone()).collect()
            };
            assert_eq!(results(&part), results(&full));
        }
        // A variable changed since: the other owner's feature follows it,
        // and so what reads that feature.
        doc.set_variable(sizes, "a", "3 mm", None).unwrap();
        let e = draft(&doc);
        assert_eq!(
            slot(&e, foreign, "length").result,
            Ok(Quantity::length(6.0))
        );
        assert_eq!(slot(&e, own, "length").result, Ok(Quantity::length(9.0)));
        // A loop through the other owner's feature.
        doc.set_feature_formula(foreign, "/length", Some("B.length".into()))
            .unwrap();
        let looped = draft(&doc);
        let why = slot(&looped, own, "length").result.clone().unwrap_err();
        assert!(why.contains("loop"), "{why}");
        let none = evaluate_with_retained_parameters(&doc, &|_| Some(Vec::new()));
        assert!(!none.slots.contains_key(&own), "an empty own list");
    }

    #[test]
    fn a_changed_variable_marks_only_what_reads_it_and_leaves_the_document_unedited() {
        let mut doc = Document::new("t");
        let s = set(&mut doc, "S", &[("a", "2 mm"), ("b", "5 mm")]);
        let reads_a = block(&mut doc, "A", Some("S.a * 2"), None);
        let reads_b = block(&mut doc, "B", Some("S.b"), None);
        let plain = block(&mut doc, "C", None, None);
        let first = settle(&mut doc);
        assert!(first.contains(&reads_a) && first.contains(&reads_b));
        assert!(!first.contains(&plain));
        assert_eq!(doc.feature_values(reads_a).unwrap()["length"], 4.0);
        assert_eq!(
            doc.feature_values(plain).unwrap()["length"],
            10.0,
            "raw data"
        );
        assert!(!doc.needs_evaluation());

        // Change `a`: only A moves.
        let mut data = VariableSet::from_json(doc.get_feature_data(s).unwrap()).unwrap();
        data.variables[0].formula = "3 mm".into();
        doc.update_feature_data(s, data.to_json()).unwrap();
        doc.mark_clean();
        assert!(doc.needs_evaluation());
        assert_eq!(settle(&mut doc), [reads_a]);
        assert_eq!(doc.feature_values(reads_a).unwrap()["length"], 6.0);
        assert!(!doc.metadata().dirty(), "evaluating is not an edit");
        assert_eq!(settle(&mut doc), [], "nothing moved since");

        // A snapshot carries what was worked out.
        let copy = doc.clone();
        assert_eq!(copy.feature_values(reads_a).unwrap()["length"], 6.0);
        assert!(!copy.needs_evaluation());

        // Taking the formula away leaves the number as set.
        doc.set_feature_formula(reads_a, "/length", None).unwrap();
        assert_eq!(settle(&mut doc), [reads_a]);
        assert_eq!(doc.feature_values(reads_a).unwrap()["length"], 10.0);
    }

    #[test]
    fn a_bare_number_in_a_length_takes_the_documents_unit() {
        let mut doc = Document::new("t");
        doc.set_display_unit(Unit::In);
        let b = block(&mut doc, "B", Some("2"), None);
        let e = evaluate_document(&doc, &parameters);
        assert_eq!(slot(&e, b, "length").result, Ok(Quantity::length(50.8)));
    }

    #[test]
    fn formulas_undo_and_come_back_with_a_deleted_feature() {
        let mut doc = Document::new("t");
        let b = block(&mut doc, "B", Some("2 mm"), None);
        assert_eq!(doc.feature_formula(b, "/length"), Some("2 mm"));
        let set_op = crate::op::DocumentOp::SetFeatureFormula {
            id: b,
            key: "/length".into(),
            formula: Some("3 mm".into()),
        };
        let undo = doc.invert_op(&set_op).unwrap();
        doc.apply_op(&set_op);
        assert_eq!(doc.feature_formula(b, "/length"), Some("3 mm"));
        doc.apply_op(&undo);
        assert_eq!(doc.feature_formula(b, "/length"), Some("2 mm"));

        let remove = crate::op::DocumentOp::RemoveFeature { id: b };
        let restore = doc.invert_op(&remove).unwrap();
        doc.apply_op(&remove);
        doc.apply_op(&restore);
        assert_eq!(doc.feature_formula(b, "/length"), Some("2 mm"));
    }
}
