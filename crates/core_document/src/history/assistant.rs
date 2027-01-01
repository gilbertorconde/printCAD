//! Selective assistant reverts are new gestures, not history rewinds.

use std::collections::{HashMap, HashSet};

use super::{Entry, JournalEntryId, OpJournal, apply_back, entry_touches, touches};
use crate::op::DocumentOp;
use crate::{BodyId, Document, FeatureId};

impl OpJournal {
    /// Take back one applied assistant gesture beneath later independent
    /// edits. The inverse is a new ordinary gesture: undo restores it and
    /// peers receive its operations. A conflict refuses the entire revert,
    /// leaving the document and journal boundaries untouched.
    ///
    /// The host must check the document identity, checkpoint eligibility
    /// and changes received from peers; this journal tracks local gestures.
    pub fn revert_assistant(
        &mut self,
        document: &mut Document,
        id: JournalEntryId,
    ) -> Result<(), String> {
        if self.run.is_some() || self.task {
            return Err("Finish the open run or task before reverting assistant edits.".into());
        }
        if document.journal_pending().crossed_barrier() {
            return Err("A non-invertible edit prevents reverting these assistant edits.".into());
        }
        let Some(at) = self.undo.iter().position(|entry| entry.id == id) else {
            return Err(if self.redo.iter().any(|entry| entry.id == id) {
                "These assistant edits are already undone."
            } else {
                "These assistant edits are no longer available in undo history."
            }
            .into());
        };
        let mut protected = entry_touches(&self.undo[at]);
        protected.include_dependents(document);
        for entry in &self.undo[at + 1..] {
            if entry_touches(entry).meets(&protected) {
                return Err(format!(
                    "Later edits ({}) depend on or conflict with these assistant edits.",
                    entry.label
                ));
            }
        }
        for (op, inverse, _) in document.journal_pending().tagged() {
            if touches::of_pair(op, inverse).meets(&protected) {
                return Err(
                    "Pending edits depend on or conflict with these assistant edits.".into(),
                );
            }
        }

        // Keep the entry alive if closing pending independent edits trims it.
        let entry = self.undo[at].clone();
        self.close(document);
        apply_back(document, &mut self.packer, &entry);
        self.undo.push(Entry {
            id: JournalEntryId(uuid::Uuid::new_v4()),
            label: format!("Revert assistant: {}", entry.label),
            forward: entry.inverse.into_iter().rev().collect(),
            inverse: entry.forward.into_iter().rev().collect(),
        });
        self.redo.clear();
        self.trim();
        Ok(())
    }

    /// A deterministic list of affected features and bodies. Current
    /// names take precedence; captured operations supply names and owning
    /// bodies for deleted objects. An unavailable entry has no summary.
    /// Payloads stay compressed while their operation metadata is read.
    pub fn assistant_summary(&mut self, document: &Document, id: JournalEntryId) -> Vec<String> {
        let Some(entry) = self
            .undo
            .iter()
            .chain(&self.redo)
            .find(|entry| entry.id == id)
        else {
            return Vec::new();
        };
        let touched = entry_touches(entry);
        let mut features: HashSet<_> = touched.features().collect();
        let mut bodies: HashSet<_> = touched.bodies().collect();
        let mut feature_names = HashMap::<FeatureId, &str>::new();
        let mut feature_bodies = HashMap::<FeatureId, BodyId>::new();
        let mut body_names = HashMap::<BodyId, &str>::new();
        let mut summary = Vec::new();
        // Inverses describe the old objects; forward ops then supply the
        // latest names within the gesture.
        for kept in entry.inverse.iter().chain(&entry.forward) {
            match kept.op() {
                DocumentOp::AddFeature { id, name, body, .. } => {
                    feature_names.insert(*id, name);
                    if let Some(body) = body {
                        feature_bodies.insert(*id, *body);
                    }
                }
                DocumentOp::RenameFeature { id, name } => {
                    feature_names.insert(*id, name);
                }
                DocumentOp::SetFeatureBody {
                    id,
                    body: Some(body),
                    ..
                } => {
                    feature_bodies.insert(*id, *body);
                }
                DocumentOp::CreateBody { id, name, .. }
                | DocumentOp::CreateLinkedCopy { id, name, .. }
                | DocumentOp::CreateMeshBody { id, name, .. }
                | DocumentOp::CreateLinkedBody { id, name, .. }
                | DocumentOp::RenameBody { id, name } => {
                    body_names.insert(*id, name);
                }
                DocumentOp::SetCopyArray {
                    array, restored, ..
                } => {
                    for body in restored {
                        bodies.insert(body.id);
                        body_names.insert(body.id, &body.name);
                    }
                    if let Some(array) = array {
                        bodies.insert(array.source);
                        for instance in &array.instances {
                            bodies.insert(instance.body);
                            body_names.insert(instance.body, &instance.name);
                            for member in &instance.members {
                                bodies.extend([member.of, member.body]);
                                body_names.insert(member.body, &member.name);
                            }
                        }
                    }
                }
                DocumentOp::SetDocumentName { .. } => summary.push("Document name".into()),
                DocumentOp::SetDisplayUnit { .. } => summary.push("Display unit".into()),
                DocumentOp::SetMeasureUnit { .. } => summary.push("Measure unit".into()),
                DocumentOp::SetAgentRules { .. } => summary.push("Assistant rules".into()),
                DocumentOp::SetSavedSections { .. } => summary.push("Saved sections".into()),
                _ => {}
            }
        }
        for (id, node) in document.feature_tree().all_nodes() {
            if node.body.is_some_and(|body| bodies.contains(&body)) {
                features.insert(*id);
            }
        }
        for id in features {
            let node = document.get_feature_meta(id);
            if let Some(body) = node
                .and_then(|node| node.body)
                .or(feature_bodies.get(&id).copied())
            {
                bodies.insert(body);
            }
            let name = node
                .map(|node| node.name.as_str())
                .or(feature_names.get(&id).copied());
            let deleted = if node.is_none() { " (deleted)" } else { "" };
            summary.push(match name {
                Some(name) => format!("Feature: {name}{deleted}"),
                None => format!("Feature: {}{deleted}", id.0),
            });
        }
        for id in bodies {
            let body = document.body(id);
            let name = body
                .map(|body| body.name.as_str())
                .or(body_names.get(&id).copied());
            let deleted = if body.is_none() { " (deleted)" } else { "" };
            summary.push(match name {
                Some(name) => format!("Body: {name}{deleted}"),
                None => format!("Body: {}{deleted}", id.0),
            });
        }
        summary.sort();
        summary.dedup();
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FeatureOrigin, WorkbenchId};

    fn feature(
        document: &mut Document,
        name: &str,
        body: Option<BodyId>,
        deps: Vec<FeatureId>,
    ) -> FeatureId {
        document.add_feature_of_kind(
            WorkbenchId::new("test.thing"),
            name.into(),
            body,
            deps,
            serde_json::json!({"value": 1}),
            FeatureOrigin::default(),
        )
    }

    fn relay(document: &mut Document, peer: &mut Document) {
        let ops = document.take_pending_ops();
        assert!(!ops.is_empty(), "the peer must receive the gesture");
        for op in ops {
            peer.apply_remote_op(&op);
        }
        assert_eq!(
            document.replicated_projection(),
            peer.replicated_projection()
        );
    }

    #[test]
    fn assistant_revert_preserves_later_independent_edits_and_is_undoable_and_relayed() {
        let mut doc = Document::new("Selective");
        let mut journal = OpJournal::new(16);
        let body = doc.create_body(Some("Bracket".into()));
        let first = feature(&mut doc, "Width", Some(body), vec![]);
        let second = feature(&mut doc, "Height", Some(body), vec![]);
        journal.note(&mut doc);
        doc.update_feature_data(first, serde_json::json!({"value": 2}))
            .unwrap();
        journal.label_next("Adjust width");
        let assistant = journal.note(&mut doc).unwrap();
        doc.update_feature_data(second, serde_json::json!({"value": 3}))
            .unwrap();
        journal.label_next("Adjust height");
        journal.note(&mut doc);
        doc.set_name("User title");
        doc.take_pending_ops();
        let mut peer = doc.clone();
        let before = doc.replicated_projection();

        journal.revert_assistant(&mut doc, assistant).unwrap();
        assert_eq!(doc.get_feature_data(first).unwrap()["value"], 1);
        assert_eq!(doc.get_feature_data(second).unwrap()["value"], 3);
        assert_eq!(doc.name(), "User title");
        let reverted = doc.replicated_projection();
        relay(&mut doc, &mut peer);
        assert_eq!(
            journal.undo(&mut doc).as_deref(),
            Some("Revert assistant: Adjust width")
        );
        assert_eq!(doc.replicated_projection(), before);
        relay(&mut doc, &mut peer);
        journal.redo(&mut doc).unwrap();
        assert_eq!(doc.replicated_projection(), reverted);
        relay(&mut doc, &mut peer);
        assert!(
            journal.revert_assistant(&mut doc, assistant).is_err(),
            "cannot apply the inverse twice"
        );
    }

    #[test]
    fn assistant_revert_takes_back_a_complete_creation_gesture_in_reverse_order() {
        let mut doc = Document::new("Creation");
        let mut journal = OpJournal::new(16);
        let body = doc.create_body(Some("Assistant body".into()));
        let id = feature(&mut doc, "Assistant feature", Some(body), vec![]);
        let mut patch = crate::patch::DataPatch::new();
        patch.set(
            vec![crate::patch::PathStep::key("value")],
            serde_json::json!(7),
        );
        doc.patch_feature_data(id, patch).unwrap();
        let assistant = journal.note(&mut doc).unwrap();
        doc.create_body(Some("User body".into()));
        journal.note(&mut doc);
        doc.take_pending_ops();
        let mut peer = doc.clone();
        journal.revert_assistant(&mut doc, assistant).unwrap();
        assert!(doc.body(body).is_none());
        assert!(doc.get_feature_meta(id).is_none());
        assert_eq!(doc.bodies().len(), 1);
        assert_eq!(doc.bodies()[0].name, "User body");
        relay(&mut doc, &mut peer);
        journal.undo(&mut doc).unwrap();
        assert!(doc.body(body).is_some());
        assert_eq!(doc.get_feature_data(id).unwrap()["value"], 7);
        relay(&mut doc, &mut peer);
        journal.redo(&mut doc).unwrap();
        assert!(doc.body(body).is_none());
        assert!(doc.get_feature_meta(id).is_none());
        relay(&mut doc, &mut peer);
    }

    #[test]
    fn assistant_revert_refuses_closed_and_pending_touching_or_transitively_dependent_edits() {
        for pending in [false, true] {
            for dependent in [false, true] {
                let mut doc = Document::new("Conflict");
                let mut journal = OpJournal::new(16);
                let source = feature(&mut doc, "Source", None, vec![]);
                let middle = feature(&mut doc, "Middle", None, vec![source]);
                let last = feature(&mut doc, "Last", None, vec![middle]);
                journal.note(&mut doc);
                doc.update_feature_data(source, serde_json::json!({"value": 2}))
                    .unwrap();
                let assistant = journal.note(&mut doc).unwrap();
                let edited = if dependent { last } else { source };
                doc.update_feature_data(edited, serde_json::json!({"value": 9}))
                    .unwrap();
                if !pending {
                    journal.note(&mut doc);
                }
                doc.take_pending_ops();
                let before = doc.replicated_projection();
                let newest = journal.undo_entry_id();
                assert!(journal.revert_assistant(&mut doc, assistant).is_err());
                assert_eq!(doc.replicated_projection(), before);
                assert_eq!(journal.undo_entry_id(), newest, "refusal closes no gesture");
                assert_eq!(!doc.journal_pending().is_empty(), pending);
                assert!(doc.take_pending_ops().is_empty());
            }
        }
    }

    #[test]
    fn assistant_revert_protects_later_edits_to_existing_linked_copies() {
        let mut doc = Document::new("Copies");
        let mut journal = OpJournal::new(16);
        let body = doc.create_body(Some("Source body".into()));
        let source = feature(&mut doc, "Source feature", Some(body), vec![]);
        let copy = doc.create_linked_copy(body, Some("Copy".into())).unwrap();
        journal.note(&mut doc);
        doc.update_feature_data(source, serde_json::json!({"value": 2}))
            .unwrap();
        let assistant = journal.note(&mut doc).unwrap();
        doc.rename_body(copy, "User copy");
        journal.note(&mut doc);
        let before = doc.replicated_projection();
        assert!(journal.revert_assistant(&mut doc, assistant).is_err());
        assert_eq!(doc.replicated_projection(), before);
    }

    #[test]
    fn assistant_revert_refuses_unavailable_entries_barriers_runs_and_tasks() {
        for state in [
            "missing",
            "undone",
            "barrier",
            "closed barrier",
            "run",
            "task",
        ] {
            let mut doc = Document::new("Eligibility");
            let mut journal = OpJournal::new(16);
            doc.create_body(Some("Assistant body".into()));
            let mut assistant = journal.note(&mut doc).unwrap();
            match state {
                "missing" => assistant = JournalEntryId(uuid::Uuid::new_v4()),
                "undone" => {
                    journal.undo(&mut doc);
                }
                "barrier" | "closed barrier" => {
                    doc.apply_reviewed_ops(vec![DocumentOp::AddAsset {
                        asset: crate::AssetReference::new(
                            "assets/scan.step",
                            crate::AssetType::Step,
                            serde_json::json!({}),
                        ),
                        bytes: None,
                    }]);
                    if state == "closed barrier" {
                        journal.note(&mut doc);
                    }
                }
                "run" => journal.begin_run(&mut doc),
                "task" => journal.begin_task(),
                _ => unreachable!(),
            }
            doc.take_pending_ops();
            let before = doc.replicated_projection();
            let newest = journal.undo_entry_id();
            assert!(
                journal.revert_assistant(&mut doc, assistant).is_err(),
                "{state}"
            );
            assert_eq!(doc.replicated_projection(), before, "{state}");
            assert_eq!(journal.undo_entry_id(), newest, "{state}");
            assert!(doc.take_pending_ops().is_empty(), "{state}");
        }
    }

    #[test]
    fn assistant_summary_names_modified_and_deleted_features_and_bodies() {
        let mut doc = Document::new("Summary");
        let mut journal = OpJournal::new(16);
        let body = doc.create_body(Some("Bracket".into()));
        let live = feature(&mut doc, "Width", Some(body), vec![]);
        let deleted = feature(&mut doc, "Old hole", Some(body), vec![]);
        let empty = doc.create_body(Some("Spare".into()));
        journal.note(&mut doc);
        doc.update_feature_data(live, serde_json::json!({"value": 2}))
            .unwrap();
        doc.remove_feature(deleted).unwrap();
        doc.remove_body(empty);
        let assistant = journal.note(&mut doc).unwrap();
        assert_eq!(
            journal.assistant_summary(&doc, assistant),
            [
                "Body: Bracket",
                "Body: Spare (deleted)",
                "Feature: Old hole (deleted)",
                "Feature: Width"
            ]
        );
        journal.revert_assistant(&mut doc, assistant).unwrap();
        assert!(doc.get_feature_meta(deleted).is_some());
        assert!(doc.body(empty).is_some());
        journal.undo(&mut doc).unwrap();
        assert!(doc.get_feature_meta(deleted).is_none());
        assert!(doc.body(empty).is_none());
        assert!(
            journal
                .assistant_summary(&doc, JournalEntryId(uuid::Uuid::new_v4()))
                .is_empty()
        );
    }
}
