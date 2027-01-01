//! Impact belongs to the open edit. The baseline is taken before its first
//! preview replaces a body, and only completed histories are measured.
use super::session::Builds;
use crate::PrintCadApp;
use core_document::{BodyId, Document, DocumentService, FeatureId, jobs::Job};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

type Blob = Arc<Vec<u8>>;
type Bounds = ([f32; 3], [f32; 3]);
#[derive(Default)]
struct Shape {
    blob: Option<Blob>,
    bounds: Option<Bounds>,
}

impl Shape {
    fn of(doc: &Document, id: BodyId) -> Self {
        Self {
            blob: doc.derived().imported_brep_blob_arc(id),
            bounds: doc.derived().imported_geometry(id).and_then(|g| g.bounds()),
        }
    }
    fn size(&self) -> String {
        let Some((lo, hi)) = self.bounds else {
            return "unavailable".into();
        };
        let [x, y, z] = (glam::Vec3::from(hi) - glam::Vec3::from(lo)).to_array();
        format!("{x:.2} × {y:.2} × {z:.2} mm")
    }
}

struct Baseline {
    features: Vec<FeatureId>,
    dimensions: HashMap<(FeatureId, String), f64>,
    bodies: Vec<(BodyId, Shape)>,
    problems: HashMap<FeatureId, String>,
}

fn affected(
    doc: &Document,
    registry: &DocumentService,
    edit: FeatureId,
) -> (Vec<FeatureId>, Vec<BodyId>) {
    let tree = doc.feature_tree();
    let mut downstream: HashMap<FeatureId, Vec<FeatureId>> = HashMap::new();
    let mut readers: HashMap<BodyId, Vec<FeatureId>> = HashMap::new();
    let mut previous = HashMap::new();
    let mut inputs = Vec::new();
    let mut bodies = Vec::new();
    let nodes: Vec<_> = tree.ordered_nodes(|n| !n.suppressed).collect();
    for &(id, node) in &nodes {
        if let Some(owner) = registry.owner_of(&node.workbench_id) {
            owner.geometry_inputs(doc, node, &mut inputs, &mut bodies);
            if let Some(body) = node.body
                && owner.feature_info(node).builds_solid
                && let Some(before) = previous.insert(body, *id)
            {
                inputs.push(before);
            }
        }
        for body in bodies.drain(..) {
            readers.entry(body).or_default().push(*id);
        }
        for formula in node.formulas.values() {
            for reference in core_document::expr::references(formula).unwrap_or_default() {
                if let Some(input) = doc.object_named(&reference.object) {
                    inputs.push(input);
                }
            }
        }
        for input in inputs.drain(..).chain(tree.dependencies(*id)) {
            downstream.entry(input).or_default().push(*id);
        }
    }
    let mut touched = HashSet::new();
    let mut parts = HashSet::new();
    let mut queue = vec![edit];
    while let Some(id) = queue.pop() {
        if !touched.insert(id) {
            continue;
        }
        if let Some(next) = downstream.get(&id) {
            queue.extend(next);
        }
        if let Some(body) = doc.get_feature_meta(id).and_then(|n| n.body)
            && parts.insert(body)
        {
            if let Some(next) = readers.get(&body) {
                queue.extend(next);
            }
            for copy in doc.bodies().iter().filter(|b| b.copy_of == Some(body)) {
                parts.insert(copy.id);
            }
        }
    }
    (
        nodes
            .into_iter()
            .filter_map(|(id, _)| touched.contains(id).then_some(*id))
            .collect(),
        doc.bodies()
            .iter()
            .filter_map(|b| parts.contains(&b.id).then_some(b.id))
            .collect(),
    )
}

fn problem(doc: &Document, id: FeatureId) -> Option<String> {
    let derived = doc.derived();
    derived
        .error(id)
        .map(str::to_owned)
        .or_else(|| doc.formula_error(id))
        .or_else(|| {
            derived
                .warning(id)
                .or_else(|| derived.unchanged(id))
                .map(str::to_owned)
        })
}

fn dimensions(
    doc: &Document,
    registry: &DocumentService,
    id: FeatureId,
) -> impl Iterator<Item = (core_document::Parameter, f64)> {
    let params = doc
        .get_feature_meta(id)
        .map(|n| registry.parameters(n))
        .unwrap_or_default();
    let values = doc.feature_values(id);
    params.into_iter().filter_map(move |p| {
        let value = values?.pointer(&p.pointer)?.as_f64()? / p.scale;
        Some((p, value))
    })
}

pub(super) struct Impact {
    baseline: Baseline,
    key: Option<(u64, u64)>,
    pending: Option<Job<String>>,
    report: String,
}

impl Impact {
    pub(super) fn begin(doc: &Document, registry: &DocumentService, id: FeatureId) -> Box<Self> {
        let (features, bodies) = affected(doc, registry, id);
        let mut before = HashMap::new();
        let mut problems = HashMap::new();
        for &id in &features {
            for (p, v) in dimensions(doc, registry, id) {
                before.insert((id, p.key), v);
            }
            if let Some(why) = problem(doc, id) {
                problems.insert(id, why);
            }
        }
        let bodies = bodies
            .into_iter()
            .map(|id| (id, Shape::of(doc, id)))
            .collect();
        Box::new(Self {
            baseline: Baseline {
                features,
                dimensions: before,
                bodies,
                problems,
            },
            key: None,
            pending: None,
            report: String::new(),
        })
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn view(&self) -> &str {
        if self.key.is_none() {
            "Pending · waiting for the complete preview"
        } else if self.busy() {
            "Pending · measuring volume"
        } else {
            &self.report
        }
    }
    fn update(&mut self, doc: &Document, registry: &DocumentService, builds: &Builds) {
        use std::hash::{Hash, Hasher};
        if !builds.quiet()
            || builds.previews.values().any(|p| !p.complete)
            || doc.needs_evaluation()
        {
            self.key = None;
            self.pending = None;
            return;
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        for (body, _) in &self.baseline.bodies {
            if let Some(preview) = builds.previews.get(body) {
                (preview.id, preview.revision).hash(&mut hash);
            } else {
                doc.derived()
                    .imported_geometry(*body)
                    .map(|g| g.revision)
                    .hash(&mut hash);
            }
        }
        for &id in &self.baseline.features {
            doc.derived().error(id).hash(&mut hash);
            doc.derived().warning(id).hash(&mut hash);
        }
        let key = (doc.mutation_seq(), hash.finish());
        if self.key != Some(key) {
            self.pending = None;
            self.key = Some(key);
            self.start(doc, registry, builds);
        }
        if let Some(answer) = self
            .pending
            .as_ref()
            .and_then(|job| job.answer("Measurement stopped"))
        {
            self.report = answer.unwrap_or_else(|why| why);
            self.pending = None;
        }
    }
    fn start(&mut self, doc: &Document, registry: &DocumentService, builds: &Builds) {
        let mut text = String::from("Affected features");
        let mut failures = HashSet::new();
        let mut problems = String::new();
        for &id in &self.baseline.features {
            let Some(node) = doc.get_feature_meta(id) else {
                continue;
            };
            let _ = write!(text, "\n{}", node.name);
            for (param, now) in dimensions(doc, registry, id) {
                if let Some(&before) = self.baseline.dimensions.get(&(id, param.key))
                    && before != now
                {
                    let _ = write!(
                        text,
                        "\n  {}: {:.4} → {:.4} {}",
                        param.label,
                        before,
                        now,
                        param.dim.unit_text("mm")
                    );
                }
            }
            if let Some(why) = problem(doc, id) {
                if let Some(body) = node.body
                    && (doc.derived().error(id).is_some() || doc.formula_error(id).is_some())
                {
                    failures.insert(body);
                }
                if self.baseline.problems.get(&id) != Some(&why) {
                    let _ = write!(problems, "\n{}: {why}", node.name);
                }
            }
        }
        if problems.is_empty() {
            text.push_str("\nNo new problems");
        } else {
            let _ = write!(text, "\nNew problems{problems}");
        }
        let mut parts = Vec::new();
        for (id, old) in &self.baseline.bodies {
            let Some(body) = doc.body(*id) else { continue };
            let new = if failures.contains(id) {
                Shape::default()
            } else if let Some(preview) = builds.previews.get(id) {
                Shape {
                    bounds: preview.full.bounds_mm.map(|b| body.placement.bounds(b)),
                    blob: Some(Arc::new(preview.full.brep_blob.clone())),
                }
            } else {
                Shape::of(doc, *id)
            };
            parts.push((
                body.name.clone(),
                old.size(),
                new.size(),
                old.blob.clone(),
                new.blob,
            ));
        }
        match Job::spawn("edit-impact", parts.len(), move |_, stop| {
            let mut kernel = kernel_ogeom::OgeomKernel::new();
            for (name, old_size, new_size, before, after) in parts {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err("Preview changed".into());
                }
                let _ = write!(text, "\n\n{name} · bounds\n{old_size} → {new_size}");
                let mut volume = |blob: Option<Blob>| {
                    let props = kernel.physical_properties(&blob?).ok()?;
                    Some((props.volume_mm3?, props.approximate))
                };
                match (volume(before), volume(after)) {
                    (Some((old, a)), Some((new, b))) => {
                        let prefix = if a || b { "Approx. volume" } else { "Volume" };
                        let _ = write!(
                            text,
                            "\n{prefix}: {old:.2} → {new:.2} mm³ ({:+.2} mm³)",
                            new - old
                        );
                    }
                    _ => text.push_str("\nVolume change unavailable"),
                }
            }
            Ok(text)
        }) {
            Ok(job) => self.pending = Some(job),
            Err(e) => self.report = e.to_string(),
        }
    }
}

impl PrintCadApp {
    pub(super) fn drive_impact(&mut self) {
        let tab = &mut self.session;
        if let Some(mut impact) = tab.builds.impact.take() {
            impact.update(&tab.document, &self.registry, &tab.builds);
            tab.builds.impact = Some(impact);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn impact_follows_readers_across_bodies_and_excludes_independent_features() {
        let mut doc = Document::new("Impact");
        let first = doc.create_body(None);
        let second = doc.create_body(None);
        let mut add = |body, name: &str, deps| {
            doc.add_feature_of_kind(
                core_document::WorkbenchId::new("test.step"),
                name.into(),
                Some(body),
                deps,
                serde_json::json!({}),
                core_document::FeatureOrigin::default(),
            )
        };
        let source = add(first, "Plate", vec![]);
        add(first, "Independent", vec![]);
        let other = add(second, "Reader", vec![source]);
        let end = add(second, "Finish", vec![other]);
        let (features, parts) = affected(&doc, &DocumentService::default(), source);
        assert_eq!(features, [source, other, end]);
        assert_eq!(parts, [first, second]);
    }
}
