//! Workbench registry used by the application shell.

use std::collections::HashMap;

use crate::Document;
use crate::feature::FeatureId;
use crate::feature::{BodyId, FeatureNode};
use crate::rebuild::RebuildJob;
use crate::workbench::{
    FeatureInfo, FileImport, MenuItem, MenuScope, PassiveGeometry, PropertyHints, ToolDescriptor,
    ViewportPick, Workbench, WorkbenchContext, WorkbenchDescriptor, WorkbenchId,
};
use crate::{DocumentError, DocumentResult};

/// Central registry tracking workbenches and their declared capabilities.
#[derive(Default)]
pub struct DocumentService {
    workbenches: HashMap<String, WorkbenchEntry>,
    /// Bench ids in registration order: the order the Preferences rail
    /// lists them in, and the order the first non-modal bench is found in.
    order: Vec<WorkbenchId>,
    /// Feature kind → the bench that claimed it.
    owners: HashMap<String, WorkbenchId>,
    /// The kernel evaluation asks of solids (`BenchBuild::derive_on_geometry`).
    kernel: Option<&'static dyn kernel_api::KernelQueries>,
}

impl std::fmt::Debug for DocumentService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentService")
            .field("workbenches", &self.order)
            .finish()
    }
}

struct WorkbenchEntry {
    descriptor: WorkbenchDescriptor,
    workbench: Box<dyn Workbench>,
    context: WorkbenchContext,
    /// What a drawing host keeps for the bench ([`DocumentService::set_drawing_side`]).
    drawing_side: Option<Box<dyn std::any::Any + Send>>,
}

impl DocumentService {
    /// The kernel evaluation asks of solids. Without one, geometry projected
    /// from a solid's edges keeps its stored position until it is edited.
    pub fn set_kernel(&mut self, kernel: &'static dyn kernel_api::KernelQueries) {
        self.kernel = Some(kernel);
    }

    pub fn register_workbench(&mut self, workbench: Box<dyn Workbench>) -> DocumentResult<()> {
        let descriptor = workbench.descriptor();
        if self.workbenches.contains_key(descriptor.id.as_str()) {
            return Err(DocumentError::WorkbenchExists(
                descriptor.id.as_str().to_owned(),
            ));
        }
        for kind in &descriptor.feature_kinds {
            if let Some(by) = self.owners.get(kind.as_str()) {
                return Err(DocumentError::FeatureKindClaimed {
                    kind: kind.as_str().to_owned(),
                    by: by.as_str().to_owned(),
                });
            }
        }

        let mut context = WorkbenchContext::default();
        workbench.configure(&mut context);
        for command in context.commands() {
            if let Some((by, _)) = self.command(&command.id) {
                return Err(DocumentError::CommandClaimed {
                    id: command.id.clone(),
                    by: by.as_str().to_owned(),
                });
            }
        }
        for import in context.imports() {
            if !context.commands().iter().any(|c| c.id == import.command) {
                return Err(DocumentError::ImportWithoutCommand(import.command.clone()));
            }
        }

        for kind in &descriptor.feature_kinds {
            self.owners
                .insert(kind.as_str().to_owned(), descriptor.id.clone());
        }
        self.order.push(descriptor.id.clone());
        self.workbenches.insert(
            descriptor.id.as_str().to_owned(),
            WorkbenchEntry {
                descriptor,
                workbench,
                context,
                drawing_side: None,
            },
        );

        Ok(())
    }

    /// Take workbench `id` out of the registry, with its feature kinds,
    /// tools and commands: a package being removed or replaced while the
    /// app runs. Features of its kinds stay in documents, unowned until a
    /// bench claims them again. The caller moves any session off it first.
    pub fn unregister_workbench(&mut self, id: &WorkbenchId) -> Option<Box<dyn Workbench>> {
        let entry = self.workbenches.remove(id.as_str())?;
        self.order.retain(|o| o != id);
        self.owners.retain(|_, owner| owner != id);
        Some(entry.workbench)
    }

    /// Keep `side` for bench `id`: what a host that draws needs to reach
    /// the bench's drawing (a cast to its own drawing trait). The registry
    /// never reads it and drops it with the bench; a bench that is not
    /// registered keeps nothing.
    pub fn set_drawing_side(&mut self, id: &WorkbenchId, side: Box<dyn std::any::Any + Send>) {
        if let Some(entry) = self.workbenches.get_mut(id.as_str()) {
            entry.drawing_side = Some(side);
        }
    }

    /// What [`Self::set_drawing_side`] keeps for bench `id`.
    pub fn drawing_side(&self, id: &WorkbenchId) -> Option<&(dyn std::any::Any + Send)> {
        self.workbenches.get(id.as_str())?.drawing_side.as_deref()
    }

    pub fn workbench_descriptors(&self) -> impl Iterator<Item = &WorkbenchDescriptor> {
        self.workbenches.values().map(|entry| &entry.descriptor)
    }

    /// Bench ids in registration order.
    pub fn ids(&self) -> &[WorkbenchId] {
        &self.order
    }

    pub fn descriptor(&self, id: &WorkbenchId) -> Option<&WorkbenchDescriptor> {
        self.workbenches.get(id.as_str()).map(|e| &e.descriptor)
    }

    /// The bench a new document lands in: the first registered bench that
    /// is not an edit-session bench.
    pub fn landing_workbench(&self) -> Option<WorkbenchId> {
        self.order
            .iter()
            .find(|id| self.descriptor(id).is_some_and(|d| !d.modal))
            .cloned()
    }

    /// Whether entering `id` is an edit-session excursion to return from.
    pub fn is_modal(&self, id: &WorkbenchId) -> bool {
        self.descriptor(id).is_some_and(|d| d.modal)
    }

    /// The bench that claimed feature kind `kind`.
    pub fn owner_id_of(&self, kind: &WorkbenchId) -> Option<&WorkbenchId> {
        self.owners.get(kind.as_str())
    }

    pub fn owner_of(&self, kind: &WorkbenchId) -> Option<&dyn Workbench> {
        let id = self.owner_id_of(kind)?;
        self.workbenches
            .get(id.as_str())
            .map(|e| e.workbench.as_ref())
    }

    /// How `node` presents, asked of the bench that claimed its kind;
    /// `None` when no bench did.
    pub fn feature_info(&self, node: &FeatureNode) -> Option<FeatureInfo> {
        if node.workbench_id.as_str() == crate::reference::REFERENCE_KIND {
            return Some(FeatureInfo {
                icon: "expression",
                kind_label: "Reference dimension".into(),
                family_label: "Variables".into(),
                builds_solid: false,
            });
        }
        if node.workbench_id.as_str() == crate::configurations::CONFIGURATIONS_KIND {
            return Some(FeatureInfo {
                icon: "expression",
                kind_label: "Configurations".to_string(),
                family_label: "Variables".to_string(),
                builds_solid: false,
            });
        }
        if node.workbench_id.as_str() == crate::variables::VARIABLES_KIND {
            return Some(FeatureInfo {
                icon: "expression",
                kind_label: "Variable set".to_string(),
                family_label: "Variables".to_string(),
                builds_solid: false,
            });
        }
        self.owner_of(&node.workbench_id)
            .map(|wb| wb.feature_info(node))
    }

    /// The feature `node` consumes, asked of the bench that claimed its
    /// kind; a kind no bench claims consumes its one dependency.
    pub fn consumed_feature(
        &self,
        document: &Document,
        node: &FeatureNode,
    ) -> Option<crate::FeatureId> {
        match self.owner_of(&node.workbench_id) {
            Some(wb) => wb.consumed_feature(document, node),
            None => crate::workbench::sole_dependency(document, node),
        }
    }

    /// How a feature's work stands, asked of the bench that claimed its
    /// kind.
    pub fn feature_status(&self, node: &FeatureNode) -> Option<crate::FeatureStatus> {
        self.owner_of(&node.workbench_id)?.feature_status(node)
    }

    /// The curves and points feature `id` lays out, asked of the bench
    /// that claimed its kind.
    pub fn feature_paths(
        &self,
        document: &Document,
        id: crate::FeatureId,
    ) -> Option<crate::FeaturePaths> {
        let node = document.get_feature_meta(id)?;
        self.owner_of(&node.workbench_id)?
            .feature_paths(document, id, node)
    }

    /// Every bench's part of a printed report.
    pub fn reports(&self, document: &Document) -> Vec<crate::BenchReport> {
        self.benches()
            .filter_map(|wb| wb.report(document))
            .collect()
    }

    /// Every bench's mesh histories.
    pub fn mesh_plans(&self, document: &Document) -> Vec<crate::MeshPlan> {
        self.benches()
            .flat_map(|wb| wb.mesh_plans(document))
            .collect()
    }

    /// Mesh histories to evaluate, including an empty plan restoring each
    /// mesh start that no workbench currently uses.
    pub fn mesh_build_plans(&self, document: &Document) -> Vec<crate::MeshPlan> {
        let mut plans = self.mesh_plans(document);
        for body in document.bodies() {
            if document.mesh_start(body.id).is_some() && !plans.iter().any(|p| p.body == body.id) {
                plans.push(crate::MeshPlan {
                    body: body.id,
                    ops: Vec::new(),
                    features: Vec::new(),
                });
            }
        }
        plans
    }

    /// The plane feature `id` offers to sketch on, asked of the bench
    /// that claimed its kind.
    pub fn feature_plane(
        &self,
        document: &Document,
        id: crate::FeatureId,
    ) -> Option<kernel_api::ProfilePlane> {
        let node = document.get_feature_meta(id)?;
        self.owner_of(&node.workbench_id)?
            .feature_plane(document, id, node)
    }

    fn benches(&self) -> impl Iterator<Item = &dyn Workbench> {
        self.order
            .iter()
            .filter_map(|id| self.workbenches.get(id.as_str()))
            .map(|e| e.workbench.as_ref())
    }

    /// Only the bench with an inspection open supplies display poses.
    pub fn display_placements(&self, document: &Document) -> Vec<(BodyId, crate::BodyPlacement)> {
        self.benches()
            .map(|bench| bench.display_placements(document))
            .find(|poses| !poses.is_empty())
            .unwrap_or_default()
    }

    /// Whether any bench has work running away from the window.
    pub fn any_busy(&self) -> bool {
        self.benches().any(|wb| wb.busy())
    }

    /// Every bench's settings, keyed by bench id.
    pub fn collect_settings(&self) -> HashMap<String, serde_json::Value> {
        self.order
            .iter()
            .filter_map(|id| {
                let value = self
                    .workbenches
                    .get(id.as_str())?
                    .workbench
                    .settings_json()?;
                Some((id.as_str().to_owned(), value))
            })
            .collect()
    }

    /// Give every bench its settings back.
    pub fn apply_settings(&mut self, settings: &HashMap<String, serde_json::Value>) {
        for (id, value) in settings {
            if let Some(entry) = self.workbenches.get_mut(id.as_str()) {
                entry.workbench.apply_settings_json(value);
            }
        }
    }

    /// Every bench's editing state for the document on screen, keyed by
    /// bench id; the benches are left as if no document were open.
    pub fn suspend_sessions(&mut self) -> HashMap<String, Box<dyn std::any::Any + Send>> {
        let mut states = HashMap::new();
        for id in &self.order {
            if let Some(entry) = self.workbenches.get_mut(id.as_str())
                && let Some(state) = entry.workbench.suspend_session()
            {
                states.insert(id.as_str().to_owned(), state);
            }
        }
        states
    }

    /// Give every bench its state back for the tab coming on screen; a
    /// bench with nothing stored starts from nothing.
    pub fn resume_sessions(&mut self, mut states: HashMap<String, Box<dyn std::any::Any + Send>>) {
        for id in &self.order {
            if let Some(entry) = self.workbenches.get_mut(id.as_str()) {
                entry.workbench.resume_session(states.remove(id.as_str()));
            }
        }
    }

    /// The numeric properties of `node`, from the bench that claimed its
    /// kind.
    pub fn parameters(&self, node: &FeatureNode) -> Vec<crate::evaluate::Parameter> {
        self.owner_of(&node.workbench_id)
            .map(|wb| wb.parameters(node))
            .unwrap_or_default()
    }

    /// What a drag of `parameter` of feature `id` may set, from the bench
    /// that claimed its kind (see `BenchParameters::parameter_drag_range`).
    pub fn parameter_drag_range(
        &self,
        document: &Document,
        id: FeatureId,
        parameter: &crate::evaluate::Parameter,
    ) -> (Option<f64>, Option<f64>) {
        document
            .get_feature_meta(id)
            .and_then(|node| self.owner_of(&node.workbench_id))
            .map_or((None, None), |wb| {
                wb.parameter_drag_range(document, id, parameter)
            })
    }

    /// The swappable inputs of feature `id`, from the bench that claimed
    /// its kind.
    pub fn references(
        &self,
        document: &Document,
        id: FeatureId,
    ) -> Vec<crate::workbench::FeatureReference> {
        let Some(node) = document.get_feature_meta(id) else {
            return Vec::new();
        };
        self.owner_of(&node.workbench_id)
            .map(|wb| wb.references(document, id, node))
            .unwrap_or_default()
    }

    pub(crate) fn reference_inputs(
        &self,
        document: &Document,
        body: BodyId,
        bodies: &mut Vec<BodyId>,
        features: &mut Vec<FeatureId>,
    ) {
        for bench in self.benches() {
            bodies.extend(bench.followed_bodies(document, body));
            features.extend(bench.linked_features(document, body));
        }
    }

    /// Work out the document's formulas when it changed since they last
    /// were; features whose values moved are marked for rebuilding.
    pub fn evaluate(&self, document: &mut Document) {
        if !document.needs_evaluation() {
            // A build landed: the threads look at the solid it made.
            if document.derived().cosmetic_threads_stale() {
                let threads = self.cosmetic_threads(document);
                document.derived_mut().set_cosmetic_threads(threads);
            }
            return;
        }
        let mut evaluation = crate::evaluate::evaluate_registered(document, self);
        // What features take from the ones they follow, in history order so
        // a follower sees its leader's working data.
        let mut nodes: Vec<&FeatureNode> = document
            .feature_tree()
            .all_nodes()
            .map(|(_, n)| n)
            .collect();
        nodes.sort_by_key(|n| n.seq);
        for node in nodes {
            let Some(owner) = self.owner_of(&node.workbench_id) else {
                continue;
            };
            // Its own values are taken out while it derives (no feature reads
            // itself) and put back after. Without them it derives from its
            // data as stored, copied only by a step that changes it.
            let taken = evaluation.data.remove(&node.id);
            let had = taken.is_some();
            let mut values = match taken {
                Some(values) => std::borrow::Cow::Owned(values),
                None => std::borrow::Cow::Borrowed(&*node.data),
            };
            let values_of = |id: FeatureId| {
                evaluation
                    .data
                    .get(&id)
                    .cloned()
                    .or_else(|| document.get_feature_data(id).cloned())
            };
            let mut moved = owner.derive(node, &mut values, &values_of, document);
            if node.workbench_id.as_str() != crate::datum::DATUM_KIND
                && let Some(probed) = document.derived().probed_references(node.id)
            {
                moved |= owner.derive_on_solid(node, &mut values, probed);
            }
            moved |= owner.derive_on_geometry(node, &mut values, document, self.kernel);
            // A datum takes what the last build found of what it stands on.
            if node.workbench_id.as_str() == crate::datum::DATUM_KIND {
                let own = node.body;
                moved |= crate::datum::derive(
                    &mut values,
                    document.derived().probed_references(node.id),
                    &values_of,
                    &|other, plane| crate::datum::body_plane_in(document, own?, other, plane),
                );
            }
            if moved || had {
                evaluation.data.insert(node.id, values.into_owned());
            }
        }
        let ids: Vec<FeatureId> = evaluation.data.keys().copied().collect();
        for id in ids {
            let data = evaluation.data.get_mut(&id).expect("listed");
            // The same values as last time settle the same way.
            if let Some(settled) = document.take_settled_values(id, data) {
                let unsettled = std::mem::replace(data, settled);
                evaluation.unsettled.insert(id, unsettled);
                evaluation.reused.insert(id);
                continue;
            }
            let unsettled = data.clone();
            if let Some(node) = document.get_feature_meta(id)
                && let Some(owner) = self.owner_of(&node.workbench_id)
            {
                owner.settle(node, data);
            }
            evaluation.unsettled.insert(id, unsettled);
        }
        document.apply_evaluation(evaluation);
        let threads = self.cosmetic_threads(document);
        document.derived_mut().set_cosmetic_threads(threads);
        let solids = document
            .feature_tree()
            .all_nodes()
            .filter(|(_, node)| !node.suppressed)
            .filter_map(|(id, node)| {
                Some((
                    *id,
                    self.owner_of(&node.workbench_id)?
                        .feature_solid(document, *id)?,
                ))
            })
            .collect();
        document.derived_mut().set_feature_solids(solids);
        let spots = self.sketch_note_spots(document);
        document.derived_mut().set_sketch_note_spots(spots);
    }

    /// Where every note on a sketch stands, asked of the sketch's bench.
    /// A note whose sketch is gone stays where it last stood, lost; one
    /// never placed, where it was stored.
    fn sketch_note_spots(
        &self,
        document: &Document,
    ) -> HashMap<crate::NoteId, crate::derived::SketchNotePlaced> {
        document
            .notes()
            .filter(|(_, note)| note.sketch.is_some())
            .map(|(_, note)| {
                let placed = self.sketch_note_placed(document, note).unwrap_or_else(|| {
                    let last = document.derived().sketch_note_spot(note.id);
                    let placed = last.map_or_else(|| note.placed(None), |(placed, _)| placed);
                    (
                        crate::NotePlaced {
                            lost: true,
                            ..placed
                        },
                        None,
                    )
                });
                (note.id, placed)
            })
            .collect()
    }

    /// Where a note on a sketch stands now, in its body's own frame, and
    /// the sketch's plane there, asked of the sketch's bench; `None` when
    /// the note is on no sketch or its sketch is gone or takes no notes.
    pub fn sketch_note_placed(
        &self,
        document: &Document,
        note: &crate::Note,
    ) -> Option<crate::derived::SketchNotePlaced> {
        let anchor = note.sketch?;
        let node = document.get_feature_meta(anchor.feature)?;
        let spot = self.owner_of(&node.workbench_id)?.note_spot(
            document,
            anchor.feature,
            anchor.item,
            note.at,
            note.label,
        )?;
        Some((
            crate::NotePlaced {
                at: spot.plane.point(spot.at),
                label: spot.plane.point(spot.label),
                lost: spot.lost,
                face: None,
                edge: None,
            },
            Some(spot.plane),
        ))
    }

    /// Where `note` stands, given where its body sits: a note on a sketch
    /// asked of the sketch's bench as the document is now (a note not yet
    /// added, which evaluation has not placed), any other as
    /// [`Document::note_placed`] has it.
    pub fn note_placed(
        &self,
        document: &Document,
        body: BodyId,
        note: &crate::Note,
    ) -> crate::NotePlaced {
        match self.sketch_note_placed(document, note) {
            Some((placed, _)) => {
                let placement = document.body_placement(body);
                crate::NotePlaced {
                    at: placement.point(placed.at),
                    label: placement.point(placed.label),
                    ..placed
                }
            }
            None => document.note_placed(body, note),
        }
    }

    /// Where a note on sketch `id` would stand: on `item` (or the plane)
    /// near `at`, its label `label`, both in the sketch's plane. `None`
    /// when the feature takes no notes.
    pub fn sketch_note_spot(
        &self,
        document: &Document,
        id: FeatureId,
        item: Option<uuid::Uuid>,
        at: [f32; 3],
        label: [f32; 3],
    ) -> Option<crate::SketchNoteSpot> {
        let node = document.get_feature_meta(id)?;
        self.owner_of(&node.workbench_id)?
            .note_spot(document, id, item, at, label)
    }

    /// What a click with the note tool lands on in feature `id`, asked of
    /// the bench that claimed its kind. The cursor's view is the
    /// document's: it is taken into the feature's body frame first.
    pub fn sketch_note_pick(
        &self,
        document: &Document,
        id: FeatureId,
        pick: &ViewportPick,
        tolerance_px: f32,
        plane_points: bool,
    ) -> Option<crate::SketchNotePick> {
        let node = document.get_feature_meta(id)?;
        let pick = placed_pick(document, node, pick);
        self.owner_of(&node.workbench_id)?.note_pick(
            document,
            id,
            &pick,
            tolerance_px,
            plane_points,
        )
    }

    /// The cosmetic threads of every feature in its body's build, in
    /// history order, asked of the bench that claimed each feature's kind.
    fn cosmetic_threads(&self, document: &Document) -> Vec<crate::ThreadCallout> {
        let mut nodes: Vec<(&FeatureId, &FeatureNode)> = document
            .feature_tree()
            .all_nodes()
            .filter(|(id, node)| node.body.is_some() && document.feature_in_build(**id))
            .collect();
        nodes.sort_by_key(|(id, node)| (node.seq, **id));
        nodes
            .into_iter()
            .filter_map(|(id, node)| {
                Some(
                    self.owner_of(&node.workbench_id)?
                        .cosmetic_threads(document, *id, node),
                )
            })
            .flatten()
            .collect()
    }

    /// The parameter of `feature` that formulas call `name`, or whose key
    /// is `name`.
    pub fn parameter_named(
        &self,
        document: &Document,
        feature: FeatureId,
        name: &str,
    ) -> Result<crate::evaluate::Parameter, String> {
        let node = document
            .get_feature_meta(feature)
            .ok_or("no such feature")?;
        let params = self.parameters(node);
        params
            .iter()
            .find(|p| p.name.as_deref() == Some(name) || p.key == name)
            .cloned()
            .ok_or_else(|| {
                let names: Vec<String> = params
                    .iter()
                    .map(|p| p.name.clone().unwrap_or_else(|| p.key.clone()))
                    .collect();
                format!(
                    "{} has no number {name}; it has {}",
                    node.name,
                    names.join(", ")
                )
            })
    }

    /// Set `parameter` of `feature` to `value` (millimetres or degrees):
    /// any formula on it goes, the number goes into the feature's data,
    /// settled by its bench (a sketch solves), and what depends on it is
    /// marked, as are the benches' follow-ups (`values_moved`).
    pub fn set_parameter_value(
        &self,
        document: &mut Document,
        feature: FeatureId,
        parameter: &crate::evaluate::Parameter,
        value: f64,
    ) -> Result<(), String> {
        let node = document
            .get_feature_meta(feature)
            .cloned()
            .ok_or("no such feature")?;
        let stored = value * parameter.scale;
        let whole = if parameter.integer {
            Some(
                crate::evaluate::whole_number(stored)
                    .map_err(|why| format!("{}: {why}", parameter.label))?,
            )
        } else {
            None
        };
        let mut data = serde_json::Value::clone(&node.data);
        let slot = data
            .pointer_mut(&parameter.pointer)
            .ok_or_else(|| format!("{} has no {} now", node.name, parameter.label))?;
        *slot = match whole {
            Some(whole) => serde_json::json!(whole),
            None => serde_json::json!(stored),
        };
        if let Some(owner) = self.owner_of(&node.workbench_id) {
            owner.settle(&node, &mut data);
        }
        document
            .set_feature_formula(feature, parameter.key.clone(), None)
            .map_err(|e| e.to_string())?;
        document
            .update_feature_data(feature, data)
            .map_err(|e| e.to_string())?;
        document.mark_feature_dirty(feature);
        document.note_value_moved(feature);
        Ok(())
    }

    /// What `text` comes to in `document`: for a field holding `want`, or
    /// as it is.
    pub fn evaluate_formula(
        &self,
        document: &Document,
        text: &str,
        want: Option<crate::expr::Dim>,
    ) -> Result<crate::expr::Quantity, String> {
        crate::evaluate::formula_with_registry(
            document,
            &|node| self.parameters(node),
            text,
            want,
            Some(self),
        )
    }

    /// Every bench's rebuilds, in registration order, after the formulas
    /// are worked out. A bench that panics while planning costs only its own
    /// rebuilds: its dirty features are settled, carrying the panic as their
    /// error, so it does not panic again every frame and the app keeps
    /// running.
    pub fn rebuild_jobs(&self, document: &mut Document) -> Vec<RebuildJob> {
        self.evaluate(document);
        let mut jobs = Vec::new();
        for id in &self.order {
            let Some(entry) = self.workbenches.get(id.as_str()) else {
                continue;
            };
            let planned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                entry.workbench.rebuild_jobs(document)
            }));
            match planned {
                Ok(planned) => jobs.extend(planned),
                Err(panic) => {
                    let why = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "an unknown failure".into());
                    let message = format!(
                        "{} failed planning this rebuild: {why}",
                        entry.descriptor.label
                    );
                    tracing::error!(target: "printcad.bench", "{message}");
                    let kinds = &entry.descriptor.feature_kinds;
                    let dirty: Vec<FeatureId> = document
                        .feature_tree()
                        .all_nodes()
                        .filter(|(_, n)| n.dirty && kinds.contains(&n.workbench_id))
                        .map(|(id, _)| *id)
                        .collect();
                    for feature in dirty {
                        document.clear_feature_dirty(feature);
                        document
                            .derived_mut()
                            .set_feature_error(feature, Some(message.clone()));
                    }
                }
            }
        }
        // A frozen body keeps what it has.
        jobs.retain(|job| !document.body_frozen(job.body));
        for job in &mut jobs {
            if let Ok(plan) = &mut job.plan {
                plan.stop_at_failing_formulas(document);
            }
        }
        jobs
    }

    /// Every bench's derived solid of `body` is stale. A frozen body keeps
    /// what it has: nothing would build it again until it thaws.
    pub fn invalidate_body(&self, document: &mut Document, body: BodyId) {
        if document.body_frozen(body) {
            return;
        }
        for wb in self.benches() {
            wb.invalidate_body(document, body);
        }
        // A body none of whose features builds solid has no history left to
        // make its shape; an imported shape outlives that.
        let builds = document
            .feature_tree()
            .all_nodes()
            .filter(|(_, n)| n.body == Some(body))
            .any(|(_, n)| self.feature_info(n).is_some_and(|info| info.builds_solid));
        if !builds && !document.body_solid_is_imported(body) {
            document.remove_imported_geometry(body);
        }
    }

    pub fn invalidate_all(&self, document: &mut Document) {
        for wb in self.benches() {
            wb.invalidate_all(document);
        }
    }

    /// The 3D presence of every visible feature not under edit, asked of
    /// the bench that claimed its kind.
    pub fn passive_geometries(
        &self,
        document: &Document,
        editing: Option<FeatureId>,
    ) -> Vec<(FeatureId, PassiveGeometry)> {
        document
            .feature_tree()
            .all_nodes()
            .filter(|(id, node)| node.visible && Some(**id) != editing)
            .filter_map(|(id, node)| Some((*id, self.placed_geometry(document, *id, node)?)))
            .collect()
    }

    /// A feature's 3D presence where its body sits, visible or not and
    /// under edit or not: what framing the feature measures.
    pub fn feature_geometry(&self, document: &Document, id: FeatureId) -> Option<PassiveGeometry> {
        let node = document.feature_tree().get_node(id)?;
        self.placed_geometry(document, id, node)
    }

    fn placed_geometry(
        &self,
        document: &Document,
        id: FeatureId,
        node: &FeatureNode,
    ) -> Option<PassiveGeometry> {
        let mut geometry = self
            .owner_of(&node.workbench_id)?
            .passive_geometry(document, id, node)?;
        // A bench draws in its body's frame; the scene has it where the
        // body sits.
        let placement = node
            .body
            .map(|body| document.body_placement(body))
            .unwrap_or_default();
        if !placement.is_identity() {
            geometry.mesh = placement.mesh(&geometry.mesh);
            geometry.revision = mix_placement(geometry.revision, &placement);
            for region in &mut geometry.regions {
                let plane = &mut region.profile.plane;
                let point = |p: [f64; 3]| placement.point(p.map(|c| c as f32)).map(f64::from);
                let turn = |d: [f64; 3]| placement.direction(d.map(|c| c as f32)).map(f64::from);
                plane.origin = point(plane.origin);
                plane.x_axis = turn(plane.x_axis);
                plane.y_axis = turn(plane.y_axis);
                plane.normal = turn(plane.normal);
            }
        }
        Some(geometry)
    }

    /// What the bench that claimed `node`'s kind warns of on it and what
    /// its last build warned of, if anything: a build that found it changed
    /// nothing says so by its kind ("this pocket removes nothing: ...").
    pub fn feature_warning(
        &self,
        document: &Document,
        kernel: Option<&dyn kernel_api::KernelQueries>,
        id: FeatureId,
        node: &FeatureNode,
    ) -> Option<String> {
        let bench = self.owner_of(&node.workbench_id);
        let said = bench.and_then(|bench| bench.feature_warning(document, kernel, id));
        let built = document.derived();
        let unchanged = built.unchanged(id).map(|what| {
            let kind = bench.map(|bench| bench.feature_info(node).kind_label);
            // A kind's label may carry a detail after a dot ("Hole · M6
            // thread"); the kind is what comes before it.
            let kind = kind
                .as_deref()
                .and_then(|k| k.split(" · ").next())
                .filter(|k| !k.is_empty())
                .unwrap_or("feature")
                .to_lowercase();
            format!("this {kind} {what}")
        });
        let parts: Vec<String> = [said, unchanged, built.warning(id).map(str::to_string)]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// The visible feature nearest the cursor within `tolerance_px`, asked
    /// of the bench that claimed each feature's kind.
    pub fn pick_feature(
        &self,
        document: &Document,
        pick: &ViewportPick,
        tolerance_px: f32,
    ) -> Option<FeatureId> {
        document
            .feature_tree()
            .all_nodes()
            .filter(|(_, node)| node.visible)
            .filter_map(|(id, node)| {
                let pick = placed_pick(document, node, pick);
                let distance = self
                    .owner_of(&node.workbench_id)?
                    .pick_feature(document, *id, node, &pick)?;
                (distance <= tolerance_px).then_some((*id, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Every visible feature's part under the cursor
    /// ([`crate::BenchFeatures::pick_part`]), each with where it lies in the
    /// document's frame, in no particular order.
    pub fn parts_under_cursor(
        &self,
        document: &Document,
        pick: &ViewportPick,
        tolerance_px: f32,
    ) -> Vec<(FeatureId, crate::PartPick)> {
        document
            .feature_tree()
            .all_nodes()
            .filter(|(_, node)| node.visible)
            .filter_map(|(id, node)| {
                let placed = placed_pick(document, node, pick);
                let mut hit = self.owner_of(&node.workbench_id)?.pick_part(
                    document,
                    *id,
                    node,
                    &placed,
                    tolerance_px,
                )?;
                if let Some(body) = node.body {
                    hit.point = document.body_placement(body).point(hit.point);
                }
                Some((*id, hit))
            })
            .collect()
    }

    /// The lines part `part` of feature `id` draws, where its body sits.
    pub fn part_lines(
        &self,
        document: &Document,
        id: FeatureId,
        part: &crate::FeaturePart,
    ) -> Option<kernel_api::TriMesh> {
        let node = document.get_feature_meta(id)?;
        let lines = self
            .owner_of(&node.workbench_id)?
            .part_lines(document, id, part)?;
        Some(match node.body {
            Some(body) => document.body_placement(body).mesh(&lines),
            None => lines,
        })
    }

    /// Every bench's entries for a contextual menu, in registration order,
    /// each with the bench that offers it.
    pub fn menu_items(
        &self,
        scope: &MenuScope,
        document: &Document,
    ) -> Vec<(WorkbenchId, MenuItem)> {
        self.order
            .iter()
            .filter_map(|id| self.workbenches.get(id.as_str()).map(|e| (id, e)))
            .flat_map(|(id, entry)| {
                entry
                    .workbench
                    .menu_items(scope, document)
                    .into_iter()
                    .map(move |item| (id.clone(), item))
            })
            .collect()
    }

    /// The feature kinds benches declare bought
    /// (`WorkbenchDescriptor::bought_kinds`), each only where the bench
    /// claims it.
    pub fn bought_kinds(&self) -> Vec<WorkbenchId> {
        self.order
            .iter()
            .filter_map(|id| self.descriptor(id))
            .flat_map(|d| {
                d.bought_kinds
                    .iter()
                    .filter(|kind| d.feature_kinds.contains(kind))
                    .cloned()
            })
            .collect()
    }

    /// Every bench's semantic annotations of `body`, in world coordinates.
    pub fn semantic_pmi(&self, document: &Document, body: BodyId) -> crate::SemanticPmi {
        let mut out = crate::SemanticPmi::default();
        for bench in self.benches() {
            let pmi = bench.semantic_pmi(document, body);
            out.tolerances.extend(pmi.tolerances);
            out.datums.extend(pmi.datums);
            out.dimensions.extend(pmi.dimensions);
        }
        out
    }

    /// The bodies any bench says are not made.
    pub fn not_printed(&self, document: &Document) -> Vec<BodyId> {
        let bought = self.bought_kinds();
        self.benches()
            .flat_map(|wb| wb.not_printed(document, &bought))
            .collect()
    }

    /// The parts to print and how many of each, from the first bench that
    /// keeps a parts list.
    pub fn print_parts(&self, document: &Document) -> Option<Vec<crate::PrintPart>> {
        let bought = self.bought_kinds();
        self.benches()
            .find_map(|wb| wb.print_parts(document, &bought))
    }

    /// The features every bench links to `body` from other bodies.
    pub fn linked_features(&self, document: &Document, body: BodyId) -> Vec<FeatureId> {
        self.benches()
            .flat_map(|wb| wb.linked_features(document, body))
            .collect()
    }

    /// Existing seeds and every body connected to them by a bench's active
    /// relationships, in document body order. Missing seeds are ignored;
    /// visibility and document state are unchanged.
    pub fn connected_bodies(&self, document: &Document, seeds: &[BodyId]) -> Vec<BodyId> {
        if seeds.is_empty() {
            return Vec::new();
        }
        let bodies = document.bodies();
        let indices: HashMap<_, _> = bodies
            .iter()
            .enumerate()
            .map(|(index, body)| (body.id, index))
            .collect();
        let mut edges = Vec::new();
        for bench in self.benches() {
            bench.body_connections(document, &mut edges);
        }
        let mut neighbors = vec![Vec::new(); bodies.len()];
        for (a, b) in edges {
            if a != b
                && let (Some(&a), Some(&b)) = (indices.get(&a), indices.get(&b))
            {
                neighbors[a].push(b);
                neighbors[b].push(a);
            }
        }
        let mut connected = vec![false; bodies.len()];
        let mut pending = Vec::new();
        for seed in seeds {
            if let Some(&index) = indices.get(seed)
                && !connected[index]
            {
                connected[index] = true;
                pending.push(index);
            }
        }
        while let Some(index) = pending.pop() {
            for &neighbor in &neighbors[index] {
                if !connected[neighbor] {
                    connected[neighbor] = true;
                    pending.push(neighbor);
                }
            }
        }
        bodies
            .iter()
            .zip(connected)
            .filter_map(|(body, connected)| connected.then_some(body.id))
            .collect()
    }

    /// Every bench's property hints, merged.
    pub fn property_hints(&self) -> PropertyHints {
        let mut hints = PropertyHints::default();
        for wb in self.benches() {
            hints.merge(wb.property_hints());
        }
        hints
    }

    pub fn tools_for(&self, id: &WorkbenchId) -> DocumentResult<&[ToolDescriptor]> {
        let entry = self
            .workbenches
            .get(id.as_str())
            .ok_or_else(|| DocumentError::WorkbenchMissing(id.as_str().to_owned()))?;
        Ok(entry.context.tools())
    }

    /// Every workbench's commands, in registration order, each with the
    /// workbench that runs it.
    pub fn commands(&self) -> Vec<(WorkbenchId, &crate::CommandSpec)> {
        let mut out = Vec::new();
        for id in self.ids() {
            if let Some(entry) = self.workbenches.get(id.as_str()) {
                out.extend(entry.context.commands().iter().map(|c| (id.clone(), c)));
            }
        }
        out
    }

    /// The command `id` and the workbench that runs it.
    /// An id a command was called by before it was renamed finds it too.
    pub fn command(&self, id: &str) -> Option<(WorkbenchId, &crate::CommandSpec)> {
        let id = crate::renamed::command(id);
        self.ids().iter().find_map(|bench| {
            let entry = self.workbenches.get(bench.as_str())?;
            let spec = entry.context.commands().iter().find(|c| c.id == *id)?;
            Some((bench.clone(), spec))
        })
    }

    /// Every kind of file the workbenches import, in registration order,
    /// each with the workbench that imports it.
    pub fn file_imports(&self) -> Vec<(WorkbenchId, &FileImport)> {
        let mut out = Vec::new();
        for id in self.ids() {
            if let Some(entry) = self.workbenches.get(id.as_str()) {
                out.extend(entry.context.imports().iter().map(|i| (id.clone(), i)));
            }
        }
        out
    }

    /// The workbench that imports `path`, by its extension, and how; the
    /// first registered wins.
    pub fn file_import_for(&self, path: &std::path::Path) -> Option<(WorkbenchId, &FileImport)> {
        self.file_imports().into_iter().find(|(_, i)| i.takes(path))
    }

    /// Tell every workbench the keys in effect, by tool or action id.
    pub fn notify_shortcuts(
        &mut self,
        keys: &std::collections::HashMap<String, Vec<crate::shortcut::Chord>>,
    ) {
        for entry in self.workbenches.values_mut() {
            entry.workbench.shortcuts_changed(keys);
        }
    }

    /// The keyboard actions a workbench registered beside its tools.
    pub fn actions_for(
        &self,
        id: &WorkbenchId,
    ) -> DocumentResult<&[crate::shortcut::ActionDescriptor]> {
        let entry = self
            .workbenches
            .get(id.as_str())
            .ok_or_else(|| DocumentError::WorkbenchMissing(id.as_str().to_owned()))?;
        Ok(entry.context.actions())
    }

    pub fn workbench(&self, id: &WorkbenchId) -> DocumentResult<&dyn Workbench> {
        let entry = self
            .workbenches
            .get(id.as_str())
            .ok_or_else(|| DocumentError::WorkbenchMissing(id.as_str().to_owned()))?;
        Ok(entry.workbench.as_ref())
    }

    pub fn workbench_mut(&mut self, id: &WorkbenchId) -> DocumentResult<&mut Box<dyn Workbench>> {
        let entry = self
            .workbenches
            .get_mut(id.as_str())
            .ok_or_else(|| DocumentError::WorkbenchMissing(id.as_str().to_owned()))?;
        Ok(&mut entry.workbench)
    }
}

/// A passive geometry revision that also changes when its body moves.
fn mix_placement(revision: u64, placement: &crate::BodyPlacement) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    revision.hash(&mut h);
    for v in placement.translation.iter().chain(&placement.rotation) {
        v.to_bits().hash(&mut h);
    }
    h.finish()
}

/// `pick` as the bench owning `node` measures it: in its body's frame, the
/// view placing that frame where the body sits.
fn placed_pick(document: &Document, node: &FeatureNode, pick: &ViewportPick) -> ViewportPick {
    let placement = node
        .body
        .map(|body| document.body_placement(body))
        .unwrap_or_default();
    if placement.is_identity() {
        return *pick;
    }
    let view_proj = glam::Mat4::from_cols_array_2d(&pick.view_proj)
        * glam::Mat4::from_cols_array_2d(&placement.matrix());
    ViewportPick {
        view_proj: view_proj.to_cols_array_2d(),
        ..*pick
    }
}
