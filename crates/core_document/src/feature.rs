//! Feature tree and parametric model structures.
//!
//! This module provides a generic, extensible feature tree that allows workbenches
//! to define their own feature types without modifying the core document structure.

use serde::{Deserialize, Serialize};
use serde_json;
use std::collections::{HashMap, HashSet, VecDeque};
use thiserror::Error;
use uuid::Uuid;

use crate::{DocumentResult, WorkbenchId};

/// Unique identifier for a feature in the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub struct FeatureId(pub Uuid);

impl FeatureId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for FeatureId {
    fn default() -> Self {
        Self::new()
    }
}

/// Unique identifier for a body in the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub struct BodyId(pub Uuid);

impl BodyId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for BodyId {
    fn default() -> Self {
        Self::new()
    }
}

/// Trait for workbench-specific feature types.
///
/// Workbenches implement this trait to define their own feature types that can be
/// stored in the document's feature tree. The document stores features as type-erased
/// JSON, written and read through the type's serde implementation.
pub trait WorkbenchFeature: Serialize + serde::de::DeserializeOwned + Send + Sync {
    /// The workbench this feature belongs to.
    fn workbench_id() -> WorkbenchId;

    /// The feature as the document stores it. A feature is plain data
    /// with string-keyed maps, which always serializes; a type that does
    /// not is a bug, stopped here rather than stored as null.
    fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("a feature serializes to JSON")
    }

    /// The feature read back from what the document stores.
    fn from_json(value: &serde_json::Value) -> DocumentResult<Self> {
        Self::deserialize(value).map_err(|e| {
            crate::DocumentError::Feature(FeatureError::Deserialization(e.to_string()))
        })
    }

    /// Get dependencies (other feature IDs this feature depends on).
    fn dependencies(&self) -> Vec<FeatureId>;

    /// Get the feature name.
    fn name(&self) -> &str;
}

/// Organization belongs to the row, not to the build DAG.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreeMarks {
    pub folder: String,
    pub group: String,
    pub favorite: bool,
    pub color: Option<[u8; 3]>,
}

/// A feature node in the tree (type-erased).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureNode {
    pub id: FeatureId,
    pub workbench_id: WorkbenchId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks: Option<Box<TreeMarks>>,
    /// Owning body for this feature (if any). Used for tree hierarchy / grouping.
    #[serde(default)]
    pub body: Option<BodyId>,
    pub visible: bool,
    pub suppressed: bool,
    pub dirty: bool,
    pub created_at: i64,
    /// Monotonic insertion sequence within the document. THE ordering key
    /// for build histories: `created_at` has millisecond resolution and its
    /// ties order nondeterministically.
    #[serde(default)]
    pub seq: u64,
    /// Type-erased feature data (serialized JSON), shared with the ops
    /// that wrote it and the inverses that restore it.
    pub data: std::sync::Arc<serde_json::Value>,
    /// Which `data` this is: a new one each time it is written.
    #[serde(skip)]
    pub data_revision: DataRevision,
    /// The formulas that set its numbers, by the key its bench gives each
    /// (`BenchParameters::parameters`). The number in `data` is what the user
    /// last set; what a formula comes to now is derived
    /// (`Document::feature_values`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub formulas: std::collections::BTreeMap<String, String>,
    /// The workbench package and version that made it (`acme.cam 0.3.0`),
    /// when a loaded package did: what a document opened without that
    /// package names as missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<String>,
    /// Where that package is published (`owner/repo` on GitHub), when it
    /// was installed from there: what a document opened without it offers
    /// to install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_source: Option<String>,
}

/// The workbench package that wrote a feature: `made_by` its id and
/// version (`acme.cam 0.3.0`), `package_source` where it is published
/// (`owner/repo` on GitHub) when it was installed from there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureOrigin {
    pub made_by: Option<String>,
    pub package_source: Option<String>,
}

impl FeatureOrigin {
    pub fn new(made_by: impl Into<String>, package_source: Option<String>) -> Self {
        Self {
            made_by: Some(made_by.into()),
            package_source,
        }
    }
}

/// A revision for a node's payload: the same JSON hashes the same, so a
/// mesh cache keyed on it re-uploads only when the feature changed.
pub fn node_revision(node: &FeatureNode) -> u64 {
    data_revision(&node.data)
}

/// A revision for any feature payload: the evaluated data a feature builds
/// from (`Document::feature_values`) hashes the same while it is the same.
pub fn data_revision(data: &serde_json::Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let bytes = serde_json::to_vec(data).unwrap_or_default();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Which payload a node holds: a number no other write of feature data in
/// this run has, kept by a copy of the node along with the data. What is
/// read from a node's data can be kept under it ([`FeatureNode::read`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DataRevision(u64);

impl DataRevision {
    /// The number, spread over the whole range like
    /// [`crate::workbench::fresh_revision`]'s, so it stays apart from
    /// content hashes used as revisions.
    pub fn get(self) -> u64 {
        self.0
    }
}

impl Default for DataRevision {
    /// A revision no other has.
    fn default() -> Self {
        Self(crate::workbench::fresh_revision())
    }
}

/// What [`FeatureNode::read`] keeps: each node's data read as a type, with
/// the revision it was read from.
type Kept = HashMap<(FeatureId, std::any::TypeId), (DataRevision, Box<dyn std::any::Any>)>;

thread_local! {
    static READ: std::cell::RefCell<Kept> = Default::default();
}

impl FeatureNode {
    /// The node's data read as `F`, decoded once per [`DataRevision`]: the
    /// tree and the toolbar ask every frame of every feature.
    pub fn read<F: WorkbenchFeature + Clone + 'static>(&self) -> Option<F> {
        let key = (self.id, std::any::TypeId::of::<F>());
        let kept = READ.with_borrow(|kept| {
            kept.get(&key)
                .filter(|(revision, _)| *revision == self.data_revision)
                .and_then(|(_, read)| read.downcast_ref::<F>().cloned())
        });
        if kept.is_some() {
            return kept;
        }
        let read = F::from_json(&self.data).ok()?;
        self.keep_read(read.clone());
        Some(read)
    }

    /// `look` at the node's data read as `F`, as [`Self::read`] reads it,
    /// without a copy of what is kept.
    pub fn read_with<F: WorkbenchFeature + 'static, R>(
        &self,
        look: impl FnOnce(&F) -> R,
    ) -> Option<R> {
        let key = (self.id, std::any::TypeId::of::<F>());
        let mut look = Some(look);
        let seen = READ.with_borrow(|kept| {
            kept.get(&key)
                .filter(|(revision, _)| *revision == self.data_revision)
                .and_then(|(_, read)| read.downcast_ref::<F>())
                .map(|read| (look.take().expect("looked once"))(read))
        });
        if seen.is_some() {
            return seen;
        }
        let read = F::from_json(&self.data).ok()?;
        let seen = (look.take().expect("looked once"))(&read);
        self.keep_read(read);
        Some(seen)
    }

    /// Keep `read` as what [`Self::read`] gives for the node's data as it
    /// is: for the feature that data was just written from, when it reads
    /// back as itself, so the next read need not decode it.
    pub fn keep_read<F: WorkbenchFeature + 'static>(&self, read: F) {
        self.keep_beside(read);
    }

    /// The node's data read as `F`, as [`Self::read`] reads it, taken out
    /// of what is kept rather than copied: for a caller that edits it and
    /// keeps what it writes. Decoded when nothing is kept.
    pub fn take_read<F: WorkbenchFeature + 'static>(&self) -> Option<F> {
        self.take_beside::<F>()
            .or_else(|| F::from_json(&self.data).ok())
    }

    /// Keep `value` beside the node's data as it is, found again by
    /// [`Self::take_beside`] while the data is not written again: what a
    /// caller works out from the data and wants at its next edit.
    pub fn keep_beside<T: 'static>(&self, value: T) {
        /// Entries past which the cache starts over: a run that opens many
        /// documents does not keep each one's features for good.
        const KEPT: usize = 8192;
        let key = (self.id, std::any::TypeId::of::<T>());
        READ.with_borrow_mut(|kept| {
            if kept.len() >= KEPT {
                kept.clear();
            }
            kept.insert(key, (self.data_revision, Box::new(value)));
        });
    }

    /// The value [`Self::keep_beside`] kept beside the node's data as it
    /// is now, taken out; `None` once the data was written since.
    pub fn take_beside<T: 'static>(&self) -> Option<T> {
        let key = (self.id, std::any::TypeId::of::<T>());
        READ.with_borrow_mut(|kept| {
            let (revision, _) = kept.get(&key)?;
            if *revision != self.data_revision {
                return None;
            }
            let (_, value) = kept.remove(&key)?;
            value.downcast::<T>().ok().map(|v| *v)
        })
    }
}

impl FeatureNode {
    pub fn new<F: WorkbenchFeature>(id: FeatureId, feature: &F) -> Self {
        Self {
            id,
            workbench_id: F::workbench_id(),
            name: feature.name().to_string(),
            marks: None,
            body: None,
            visible: true,
            suppressed: false,
            dirty: false,
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64,
            seq: 0,
            data: feature.to_json().into(),
            data_revision: DataRevision::default(),
            formulas: Default::default(),
            made_by: None,
            package_source: None,
        }
    }
}

/// Directed acyclic graph representing the feature tree.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FeatureTree {
    /// Root features (no dependencies).
    roots: Vec<FeatureId>,
    /// All features indexed by ID (type-erased).
    features: HashMap<FeatureId, FeatureNode>,
    /// Dependency graph: feature -> list of dependencies.
    dependencies: HashMap<FeatureId, Vec<FeatureId>>,
    /// Reverse dependencies: feature -> list of dependents.
    dependents: HashMap<FeatureId, Vec<FeatureId>>,
}

impl FeatureTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Next insertion sequence number (max existing + 1).
    pub fn next_seq(&self) -> u64 {
        self.features
            .values()
            .map(|n| n.seq)
            .max()
            .map_or(0, |m| m + 1)
    }

    /// `seq` for feature `id` when no other feature holds it, the next
    /// number when one does. Two editors inserting at once both take the
    /// same next number; every replica applies their inserts in the
    /// server's order, so the one ordered later moves after the other on
    /// all of them.
    pub fn unclaimed_seq(&self, id: FeatureId, seq: u64) -> u64 {
        let taken = self
            .features
            .iter()
            .any(|(other, node)| *other != id && node.seq == seq);
        if taken { self.next_seq() } else { seq }
    }

    /// Add a feature node to the tree: a root unless dependencies were
    /// already recorded for its id.
    pub fn add_node(&mut self, node: FeatureNode) -> FeatureId {
        let id = node.id;

        if !self.dependencies.contains_key(&id) {
            self.roots.push(id);
        }

        self.features.insert(id, node);
        id
    }

    pub fn get_node(&self, id: FeatureId) -> Option<&FeatureNode> {
        self.features.get(&id)
    }

    pub fn get_node_mut(&mut self, id: FeatureId) -> Option<&mut FeatureNode> {
        self.features.get_mut(&id)
    }

    /// Add a dependency: `dependent` depends on `dependency`.
    pub fn add_dependency(&mut self, dependent: FeatureId, dependency: FeatureId) {
        self.dependencies
            .entry(dependent)
            .or_default()
            .push(dependency);

        self.dependents
            .entry(dependency)
            .or_default()
            .push(dependent);

        self.roots.retain(|&id| id != dependent);
    }

    /// Make `dependent` read `dependency` at place `at` among what it
    /// reads (at the end when `at` is past it). Nothing happens when
    /// either is not in the tree or the edge is already there.
    pub fn insert_dependency(&mut self, dependent: FeatureId, dependency: FeatureId, at: usize) {
        if !self.features.contains_key(&dependent)
            || !self.features.contains_key(&dependency)
            || self.dependencies(dependent).contains(&dependency)
        {
            return;
        }
        let deps = self.dependencies.entry(dependent).or_default();
        deps.insert(at.min(deps.len()), dependency);
        self.dependents
            .entry(dependency)
            .or_default()
            .push(dependent);
        self.roots.retain(|&id| id != dependent);
    }

    /// The features that read `feature`, each with the place `feature`
    /// takes among what that feature reads.
    pub fn dependent_slots(&self, feature: FeatureId) -> Vec<(FeatureId, usize)> {
        self.dependents(feature)
            .into_iter()
            .filter_map(|dependent| {
                let at = self
                    .dependencies
                    .get(&dependent)?
                    .iter()
                    .position(|&d| d == feature)?;
                Some((dependent, at))
            })
            .collect()
    }

    pub fn dependencies(&self, feature: FeatureId) -> Vec<FeatureId> {
        self.dependencies.get(&feature).cloned().unwrap_or_default()
    }

    pub fn dependents(&self, feature: FeatureId) -> Vec<FeatureId> {
        self.dependents.get(&feature).cloned().unwrap_or_default()
    }

    /// Mark a feature and all its dependents as dirty.
    pub fn mark_dirty(&mut self, feature: FeatureId) {
        let mut to_mark = VecDeque::new();
        to_mark.push_back(feature);

        while let Some(id) = to_mark.pop_front() {
            if let Some(node) = self.features.get_mut(&id)
                && !node.dirty
            {
                node.dirty = true;
                to_mark.extend(self.dependents(id));
            }
        }
    }

    pub fn dirty_features(&self) -> Vec<FeatureId> {
        self.features
            .iter()
            .filter(|(_, node)| node.dirty)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Get recomputation order (topological sort) for dirty features.
    pub fn recompute_order(&self, dirty_features: &[FeatureId]) -> Vec<FeatureId> {
        if dirty_features.is_empty() {
            return Vec::new();
        }

        let dirty_set: HashSet<FeatureId> = dirty_features.iter().copied().collect();
        let mut in_degree: HashMap<FeatureId, usize> = HashMap::new();
        let mut queue = VecDeque::new();
        let mut result = Vec::new();

        for &feature_id in dirty_features {
            in_degree.insert(feature_id, 0);
            for dep in self.dependencies(feature_id) {
                if dirty_set.contains(&dep) {
                    *in_degree.entry(feature_id).or_insert(0) += 1;
                }
            }
        }

        for &feature_id in dirty_features {
            if in_degree.get(&feature_id).copied().unwrap_or(0) == 0 {
                queue.push_back(feature_id);
            }
        }

        while let Some(feature_id) = queue.pop_front() {
            result.push(feature_id);

            for dependent in self.dependents(feature_id) {
                if dirty_set.contains(&dependent) {
                    let deg = in_degree.entry(dependent).or_insert(0);
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(dependent);
                    }
                }
            }
        }

        result
    }

    /// Replace a node's dependency edges (e.g. a Pad re-targeted onto a
    /// different sketch). Fixes both edge directions and root bookkeeping.
    pub fn set_dependencies(&mut self, id: FeatureId, new_deps: Vec<FeatureId>) {
        if !self.features.contains_key(&id) {
            return;
        }
        // An edge list emptied goes, so a graph put back is the graph
        // it was.
        self.dependents.retain(|_, deps| {
            deps.retain(|&d| d != id);
            !deps.is_empty()
        });
        self.dependencies.remove(&id);
        self.roots.retain(|&r| r != id);
        if new_deps.is_empty() {
            self.roots.push(id);
        } else {
            for dep in new_deps {
                self.add_dependency(id, dep);
            }
        }
    }

    /// Remove a node and every dependency-graph edge that references it;
    /// a feature that read nothing else becomes a root. Returns false when
    /// the id is unknown.
    pub fn remove_node(&mut self, id: FeatureId) -> bool {
        if self.features.remove(&id).is_none() {
            return false;
        }
        self.roots.retain(|&r| r != id);
        self.dependencies.remove(&id);
        let readers = self.dependents.remove(&id).unwrap_or_default();
        self.dependencies.retain(|_, deps| {
            deps.retain(|&d| d != id);
            !deps.is_empty()
        });
        self.dependents.retain(|_, deps| {
            deps.retain(|&d| d != id);
            !deps.is_empty()
        });
        for reader in readers {
            if !self.dependencies.contains_key(&reader) && !self.roots.contains(&reader) {
                self.roots.push(reader);
            }
        }
        true
    }

    pub fn roots(&self) -> &[FeatureId] {
        &self.roots
    }

    pub fn all_nodes(&self) -> impl Iterator<Item = (&FeatureId, &FeatureNode)> {
        self.features.iter()
    }

    /// Matching nodes in history order, with feature ids breaking equal
    /// sequences deterministically across replicas. Filtering does not
    /// implicitly exclude suppressed nodes or steps past a body's tip.
    pub fn ordered_nodes(
        &self,
        mut includes: impl FnMut(&FeatureNode) -> bool,
    ) -> impl Iterator<Item = (&FeatureId, &FeatureNode)> {
        let mut nodes: Vec<_> = self.all_nodes().filter(|(_, n)| includes(n)).collect();
        nodes.sort_by_key(|(id, node)| (node.seq, **id));
        nodes.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_node(id: FeatureId) -> FeatureNode {
        FeatureNode {
            id,
            workbench_id: WorkbenchId::new("wb.test"),
            name: "test".into(),
            marks: None,
            body: None,
            visible: true,
            suppressed: false,
            dirty: false,
            created_at: 0,
            seq: 0,
            data: Default::default(),
            data_revision: DataRevision::default(),
            formulas: Default::default(),
            made_by: None,
            package_source: None,
        }
    }

    #[test]
    fn history_order_breaks_ties_and_keeps_filtering_explicit() {
        let ids = [1, 2, 3, 4].map(|n| FeatureId(Uuid::from_u128(n)));
        let body = BodyId::new();
        for order in [[3, 2, 1, 0], [1, 3, 0, 2]] {
            let mut tree = FeatureTree::default();
            for i in order {
                let mut node = test_node(ids[i]);
                node.seq = if i == 3 { 0 } else { 1 };
                node.body = (i != 2).then_some(body);
                node.suppressed = i == 1;
                tree.add_node(node);
            }
            let ordered = |body_only: bool| {
                tree.ordered_nodes(move |n| !body_only || n.body == Some(body))
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>()
            };
            assert_eq!(ordered(false), [ids[3], ids[0], ids[1], ids[2]]);
            assert_eq!(ordered(true), [ids[3], ids[0], ids[1]]);
        }
    }

    /// Diamond DAG: a ← b, a ← c, b ← d, c ← d (d depends on b and c).
    /// `add_dependency` is called before `add_node` for non-roots so root
    /// bookkeeping in `add_node` sees the dependency entry (the tree's
    /// root check is order-sensitive; this is the supported call order,
    /// matching `Document::add_feature`).
    fn diamond() -> (FeatureTree, FeatureId, FeatureId, FeatureId, FeatureId) {
        let (a, b, c, d) = (
            FeatureId::new(),
            FeatureId::new(),
            FeatureId::new(),
            FeatureId::new(),
        );
        let mut tree = FeatureTree::new();
        tree.add_node(test_node(a));
        for (dependent, dependency) in [(b, a), (c, a), (d, b), (d, c)] {
            tree.add_dependency(dependent, dependency);
        }
        tree.add_node(test_node(b));
        tree.add_node(test_node(c));
        tree.add_node(test_node(d));
        (tree, a, b, c, d)
    }

    /// The diamond has one root; marking a feature dirty marks it and
    /// everything downstream of it, any number of times, and leaves a
    /// sibling branch clean.
    #[test]
    fn mark_dirty_reaches_every_dependent_and_only_them() {
        let (mut tree, a, b, c, d) = diamond();
        assert_eq!(tree.roots(), &[a]);
        tree.mark_dirty(b);
        let dirty: HashSet<FeatureId> = tree.dirty_features().into_iter().collect();
        assert_eq!(dirty, HashSet::from([b, d]));
        assert!(!tree.get_node(c).unwrap().dirty);
        tree.mark_dirty(a);
        tree.mark_dirty(a);
        let dirty: HashSet<FeatureId> = tree.dirty_features().into_iter().collect();
        assert_eq!(dirty, HashSet::from([a, b, c, d]));
    }

    /// Every feature comes after what it depends on, and only the dirty
    /// ones are ordered: a clean dependency counts as up to date.
    #[test]
    fn recompute_order_respects_dependencies_within_the_dirty_set() {
        let (mut tree, a, b, c, d) = diamond();
        assert!(tree.recompute_order(&[]).is_empty());
        tree.mark_dirty(b);
        assert_eq!(tree.recompute_order(&tree.dirty_features()), vec![b, d]);
        tree.mark_dirty(a);
        let order = tree.recompute_order(&tree.dirty_features());
        assert_eq!(order.len(), 4);
        let pos = |id: FeatureId| order.iter().position(|&x| x == id).unwrap();
        assert!(pos(a) < pos(b));
        assert!(pos(a) < pos(c));
        assert!(pos(b) < pos(d));
        assert!(pos(c) < pos(d));
    }

    /// Members of a dependency cycle are silently dropped from the
    /// recompute order: Kahn's algorithm never brings their in-degree to 0.
    #[test]
    fn recompute_order_drops_cycle_members() {
        let (x, y) = (FeatureId::new(), FeatureId::new());
        let mut tree = FeatureTree::new();
        tree.add_node(test_node(x));
        tree.add_node(test_node(y));
        tree.add_dependency(x, y);
        tree.add_dependency(y, x);
        tree.mark_dirty(x);
        let order = tree.recompute_order(&tree.dirty_features());
        assert!(order.is_empty(), "cycle members are dropped, got {order:?}");
    }

    #[test]
    fn removing_a_features_only_input_makes_it_a_root() {
        let (mut tree, a, b, c, d) = diamond();
        tree.remove_node(a);
        let mut roots = tree.roots().to_vec();
        roots.sort_by_key(|id| format!("{id:?}"));
        let mut expected = vec![b, c];
        expected.sort_by_key(|id| format!("{id:?}"));
        assert_eq!(roots, expected);
        tree.remove_node(b);
        assert_eq!(tree.dependencies(d), vec![c]);
        assert!(!tree.roots().contains(&d));
    }

    #[test]
    fn add_dependency_removes_dependent_from_roots() {
        let (x, y) = (FeatureId::new(), FeatureId::new());
        let mut tree = FeatureTree::new();
        tree.add_node(test_node(x));
        tree.add_node(test_node(y));
        assert_eq!(tree.roots().len(), 2);
        tree.add_dependency(y, x);
        assert_eq!(tree.roots(), &[x]);
        assert_eq!(tree.dependencies(y), vec![x]);
        assert_eq!(tree.dependents(x), vec![y]);
    }
}

/// Errors that can occur when working with features.
#[derive(Debug, Error)]
pub enum FeatureError {
    #[error("feature deserialization failed: {0}")]
    Deserialization(String),
    #[error("feature not found: {0:?}")]
    NotFound(FeatureId),
    #[error("invalid workbench: expected {expected:?}, got {got:?}")]
    InvalidWorkbench {
        expected: WorkbenchId,
        got: WorkbenchId,
    },
}
