//! Recording, inverting and applying document ops.

use super::*;

impl Document {
    /// Record a resolved op into the outbox and apply it. The single path
    /// every user-edit mutator funnels through; replay and live edits run
    /// the same `apply_op` code. The inverse is computed from the state the
    /// op is ABOUT to change, so per-user undo can restore it later without
    /// ever snapshotting the document.
    pub(crate) fn record_and_apply(&mut self, operation: op::DocumentOp) {
        debug_assert!(!self.deriving, "derived state recorded an op");
        match self.invert_and_apply(&operation) {
            Ok(inverse) => self.record_applied(operation, inverse),
            Err(error) => tracing::warn!("a patch of feature data did not apply: {error}"),
        }
    }

    /// Record `operation`, applied already, with the op that undoes it,
    /// into the journal and the outbox.
    pub(crate) fn record_applied(
        &mut self,
        operation: op::DocumentOp,
        inverse: Option<op::DocumentOp>,
    ) {
        if !self.history_suppressed {
            self.journal_pending.record(&operation, inverse.clone());
        }
        self.pending_ops.record(operation, inverse);
    }

    /// Apply `operation`, answering the op that undoes it, worked out from
    /// the state it changed ([`Self::invert_op`]), or for a patch while
    /// applying it; or why a patch did not fit, nothing changed then.
    pub(crate) fn invert_and_apply(
        &mut self,
        operation: &op::DocumentOp,
    ) -> Result<Option<op::DocumentOp>, crate::patch::PatchError> {
        let inverse = match operation {
            op::DocumentOp::PatchFeatureData { .. } => None,
            _ => self.invert_op(operation),
        };
        let worked = self.apply_op_inverting(operation)?;
        Ok(inverse.or(worked))
    }

    /// [`Self::invert_and_apply`] with a peer's op's consequences here
    /// ([`Self::apply_remote_op`]).
    fn invert_and_apply_remote(
        &mut self,
        operation: &op::DocumentOp,
    ) -> Result<Option<op::DocumentOp>, crate::patch::PatchError> {
        let inverse = self.invert_and_apply(operation)?;
        self.remote_consequences(operation);
        Ok(inverse)
    }

    /// Apply this replica's unconfirmed ops again, each with its inverse
    /// worked out anew. A sent one that no longer fits (a patch whose
    /// item went) stays, undone by an empty patch: the server orders it
    /// all the same and every replica passes over it. An unsent one that
    /// no longer fits is dropped, so no later patch joins it.
    fn reapply_unconfirmed(
        &mut self,
        in_flight: &mut [op::SentBatch],
        pending: &mut Vec<op::Unconfirmed>,
    ) {
        for unconfirmed in in_flight.iter_mut().flat_map(|batch| batch.ops.iter_mut()) {
            unconfirmed.inverse = match self.invert_and_apply_remote(&unconfirmed.op) {
                Ok(inverse) => inverse,
                Err(error) => {
                    tracing::warn!("a sent patch of feature data no longer applies: {error}");
                    match &unconfirmed.op {
                        op::DocumentOp::PatchFeatureData { id, .. } => {
                            Some(op::DocumentOp::PatchFeatureData {
                                id: *id,
                                patch: Default::default(),
                            })
                        }
                        _ => None,
                    }
                }
            };
        }
        pending.retain_mut(
            |unconfirmed| match self.invert_and_apply_remote(&unconfirmed.op) {
                Ok(inverse) => {
                    unconfirmed.inverse = inverse;
                    true
                }
                Err(error) => {
                    tracing::warn!("an unsent patch of feature data no longer applies: {error}");
                    false
                }
            },
        );
    }

    /// Apply an op produced by history traversal (undo/redo): the effect,
    /// this replica's dirty-marking consequences, and the outbox (peers
    /// hear an undo as ordinary ops), but never the journal, which is being
    /// walked, not written.
    pub(crate) fn apply_history_op(&mut self, operation: &op::DocumentOp) {
        debug_assert!(!self.deriving, "derived state recorded an op");
        match self.invert_and_apply_remote(operation) {
            Ok(inverse) => self.pending_ops.record(operation.clone(), inverse),
            Err(error) => tracing::warn!("a patch of feature data did not apply: {error}"),
        }
    }

    /// The op that would restore the state `operation` is about to change.
    /// `None` marks a history barrier: the op is not invertible (imports,
    /// asset registration) and undo history clears rather than lie.
    pub(crate) fn invert_op(&self, operation: &op::DocumentOp) -> Option<op::DocumentOp> {
        use op::DocumentOp as Op;
        Some(match operation {
            Op::SetDocumentName { .. } => Op::SetDocumentName {
                name: self.metadata.name.clone(),
            },
            Op::SetDisplayUnit { .. } => Op::SetDisplayUnit {
                unit: self.display_unit,
            },
            Op::SetMeasureUnit { .. } => Op::SetMeasureUnit {
                unit: self.measure_unit,
            },
            Op::SetAgentRules { .. } => Op::SetAgentRules {
                rules: self.agent_rules.clone(),
            },
            Op::SetSavedSections { .. } => Op::SetSavedSections {
                sections: self.saved_sections.clone(),
            },
            Op::CreateBody { id, .. } => Op::RemoveBody { id: *id },
            Op::CreateLinkedCopy { id, .. } => Op::RemoveBody { id: *id },
            Op::CreateMeshBody { id, .. } => Op::RemoveBody { id: *id },
            Op::CreateLinkedBody { id, .. } => Op::RemoveBody { id: *id },
            Op::SetBodyLink { id, .. } => Op::SetBodyLink {
                id: *id,
                link: self.body(*id)?.link.clone()?,
            },
            // A body as it was made, with nothing on it, comes back as it
            // was made; one that carried anything cannot.
            Op::RemoveBody { id } => {
                let body = self.body(*id)?;
                if !self.body_is_bare(body) || !self.arrays_of_source(*id).is_empty() {
                    return None;
                }
                Op::CreateBody {
                    id: *id,
                    name: body.name.clone(),
                    created_at: body.created_at,
                }
            }
            Op::SetCopyArray { id, array, .. } => Op::SetCopyArray {
                id: *id,
                array: self.copy_array(*id).cloned(),
                restored: self.copies_dropped_by(*id, array.as_ref()),
            },
            Op::SetComponent { id, .. } => Op::SetComponent {
                id: *id,
                component: self.component(*id).cloned(),
            },
            Op::SetBodyBase { id, .. } => Op::SetBodyBase {
                id: *id,
                on: self.base_solids.contains_key(id),
            },
            Op::SetMeshStart { id, .. } => Op::SetMeshStart {
                id: *id,
                on: self.mesh_starts.contains_key(id),
            },
            Op::SetBodyShading { id, .. } => Op::SetBodyShading {
                id: *id,
                shading: self.body(*id)?.shading,
            },
            Op::SetBodyFrozen { id, .. } => Op::SetBodyFrozen {
                id: *id,
                frozen: self.body(*id)?.frozen,
            },
            Op::SetBodyScan { id, .. } => Op::SetBodyScan {
                id: *id,
                scan: self.body(*id)?.scan,
            },
            Op::SetBodySelectable { id, .. } => Op::SetBodySelectable {
                id: *id,
                selectable: !self.body(*id)?.unselectable,
            },
            Op::SetBodyTextures { id, .. } => Op::SetBodyTextures {
                id: *id,
                textures: self.body(*id)?.textures.clone(),
            },
            Op::SetBodyNotes { id, .. } => Op::SetBodyNotes {
                id: *id,
                notes: self.body(*id)?.notes.clone(),
                numbered: self.notes_numbered,
            },
            Op::SetBodyMaterial { id, .. } => Op::SetBodyMaterial {
                id: *id,
                material: self.body(*id)?.material.clone(),
            },
            Op::SetBodyPrintRest { id, .. } => Op::SetBodyPrintRest {
                id: *id,
                rest: self.body(*id)?.print_rest,
            },
            Op::SetFaceColor { id, face, .. } => Op::SetFaceColor {
                id: *id,
                face: *face,
                color: self
                    .body(*id)?
                    .face_colors
                    .iter()
                    .find(|c| c.face == *face)
                    .map(|c| c.color),
            },
            Op::SetBodyComponent { id, .. } => Op::SetBodyComponent {
                id: *id,
                component: self.body(*id)?.component,
            },
            Op::RenameBody { id, .. } => Op::RenameBody {
                id: *id,
                name: self.body(*id)?.name.clone(),
            },
            Op::SetBodyDisplay { id, .. } => Op::SetBodyDisplay {
                id: *id,
                display: self.body(*id)?.display,
            },
            Op::SetBodyVisible { id, .. } => Op::SetBodyVisible {
                id: *id,
                visible: !self.body(*id)?.hidden,
            },
            Op::SetBodyPlacement { id, .. } => Op::SetBodyPlacement {
                id: *id,
                placement: self.body(*id)?.placement,
            },
            Op::SetBodyTip { id, .. } => Op::SetBodyTip {
                id: *id,
                tip: self.body(*id)?.tip,
            },
            Op::AddFeature { id, .. } => Op::RemoveFeature { id: *id },
            Op::UpdateFeatureData { id, .. } => Op::UpdateFeatureData {
                id: *id,
                data: std::sync::Arc::clone(&self.feature_tree.get_node(*id)?.data),
            },
            // Worked out on a copy: applying the patch answers its inverse
            // without one ([`Self::invert_and_apply`]).
            Op::PatchFeatureData { id, patch } => Op::PatchFeatureData {
                id: *id,
                patch: patch
                    .apply(&mut serde_json::Value::clone(
                        &self.feature_tree.get_node(*id)?.data,
                    ))
                    .unwrap_or_default(),
            },
            Op::RenameFeature { id, .. } => Op::RenameFeature {
                id: *id,
                name: self.feature_tree.get_node(*id)?.name.clone(),
            },
            Op::SetFeatureOrigin { id, .. } => {
                let node = self.feature_tree.get_node(*id)?;
                Op::SetFeatureOrigin {
                    id: *id,
                    made_by: node.made_by.clone(),
                    package_source: node.package_source.clone(),
                }
            }
            Op::SetFeatureFormula { id, key, .. } => Op::SetFeatureFormula {
                id: *id,
                key: key.clone(),
                formula: self.feature_tree.get_node(*id)?.formulas.get(key).cloned(),
            },
            Op::SetTreeMarks { id, .. } => Op::SetTreeMarks {
                id: *id,
                marks: self.feature_tree.get_node(*id)?.marks.clone(),
            },
            Op::SetFeatureVisible { id, .. } => Op::SetFeatureVisible {
                id: *id,
                visible: self.feature_tree.get_node(*id)?.visible,
            },
            Op::SetFeatureSuppressed { id, .. } => Op::SetFeatureSuppressed {
                id: *id,
                suppressed: self.feature_tree.get_node(*id)?.suppressed,
            },
            Op::SetFeatureDependencies { id, .. } => Op::SetFeatureDependencies {
                id: *id,
                deps: self.feature_tree.dependencies(*id),
            },
            Op::SwapFeatureSeq { a, b } => Op::SwapFeatureSeq { a: *a, b: *b },
            Op::SetFeatureBody { id, .. } => {
                let node = self.feature_tree.get_node(*id)?;
                Op::SetFeatureBody {
                    id: *id,
                    body: node.body,
                    seq: node.seq,
                }
            }
            Op::RemoveFeature { id } => {
                let node = self.feature_tree.get_node(*id)?;
                Op::AddFeature {
                    id: node.id,
                    workbench_id: node.workbench_id.clone(),
                    name: node.name.clone(),
                    marks: node.marks.clone(),
                    body: node.body,
                    deps: self.feature_tree.dependencies(*id),
                    data: serde_json::Value::clone(&node.data),
                    seq: node.seq,
                    created_at: node.created_at,
                    formulas: node.formulas.clone(),
                    made_by: node.made_by.clone(),
                    package_source: node.package_source.clone(),
                    dependents: self.feature_tree.dependent_slots(*id),
                    hidden: !node.visible,
                    suppressed: node.suppressed,
                }
            }
            Op::SetImportedObjectVisibility { id, .. } => Op::SetImportedObjectVisibility {
                id: *id,
                visible: self.imported_objects.get(id)?.visible,
            },
            // History barriers: an import (or raw graph write) is not worth
            // lying about: clearing undo beats a wrong inverse.
            Op::AddAsset { .. }
            | Op::RequestBodyRepair { .. }
            | Op::ReplaceBodyShape { .. }
            | Op::SetBodyStandIn { .. }
            | Op::RequestMeshSolid { .. }
            | Op::RequestBodyRefine { .. }
            | Op::ImportModel { .. }
            | Op::AppendImportedObjectGraph { .. }
            | Op::ClearImportedObjectGraph => return None,
        })
    }

    /// Apply reviewed edits captured by [`Self::take_pending_ops`] from a
    /// clone of this document, as ordinary local edits.
    ///
    /// The caller must authorize the edits and verify that the source
    /// document and tab are still the same and unchanged since cloning.
    /// `ops` must be the clone's complete captured stream, in order, not
    /// reconstructed intents or operations from a different baseline.
    /// This method does not validate permissions or detect a stale source.
    ///
    /// Resolved ids, timestamps and payloads are replayed as captured;
    /// inverses are computed against the live state and recorded through
    /// the normal journal and outbox paths, including coalescing and
    /// non-invertible history barriers. Existing pending and unconfirmed
    /// ops stay in place. Build inputs are marked dirty for local recompute;
    /// the clone's derived geometry and history are not copied.
    ///
    /// No journal boundary is closed here: the host closes the preceding
    /// gesture and the reviewed gesture separately. This is not a general
    /// transaction API; invalid patches follow the ordinary replay path
    /// (warn and skip), without rolling back earlier operations.
    pub fn apply_reviewed_ops(&mut self, ops: Vec<op::DocumentOp>) {
        debug_assert!(!self.deriving, "derived state recorded an op");
        for operation in ops {
            match self.invert_and_apply_remote(&operation) {
                Ok(inverse) => self.record_applied(operation, inverse),
                Err(error) => tracing::warn!("a patch of feature data did not apply: {error}"),
            }
        }
    }

    /// Ops captured since the last take. Drained once per frame by the host
    /// and handed to the document server as one batch, which stays
    /// unconfirmed until [`Self::confirm_sent_ops`].
    pub fn take_pending_ops(&mut self) -> Vec<op::DocumentOp> {
        self.pending_ops.take()
    }

    /// [`Self::take_pending_ops`] with the id the batch goes to the server
    /// under; `None` when nothing was recorded.
    pub fn take_pending_batch(&mut self) -> Option<(uuid::Uuid, Vec<op::DocumentOp>)> {
        self.pending_ops.take_batch()
    }

    /// The batches sent and not yet confirmed, oldest first, with their
    /// ids: what goes to a new connection when the old one was lost, so
    /// the server orders what it never received and knows again what it
    /// did.
    pub fn sent_batches(&self) -> Vec<(uuid::Uuid, Vec<op::DocumentOp>)> {
        self.pending_ops.sent()
    }

    /// Hand this replica's edits the server has not confirmed over to
    /// `next`, the server's copy of the document read again: the batches
    /// in flight and the outbox are applied to it on top, each with its
    /// inverse worked out there, and stay unconfirmed in it under the same
    /// ids; the journal's open pairs go with them, so the gesture under way
    /// closes in `next`. Answers the ops handed over, oldest first.
    ///
    /// `next` must be this document as the server holds it (the file and
    /// its unsaved tail), so the user's undo history, whose inverses touch
    /// only what the user's own edits touched, stays good on it.
    pub fn carry_unconfirmed_to(&mut self, next: &mut Document) -> Vec<op::DocumentOp> {
        let (mut in_flight, mut pending) = self.pending_ops.take_unconfirmed();
        next.reapply_unconfirmed(&mut in_flight, &mut pending);
        let carried = (in_flight.iter().flat_map(|batch| &batch.ops))
            .chain(&pending)
            .map(|unconfirmed| unconfirmed.op.clone())
            .collect();
        next.pending_ops.restore(in_flight, pending);
        next.journal_pending = std::mem::take(&mut self.journal_pending);
        carried
    }

    /// The server placed the oldest batch [`Self::take_pending_ops`] gave
    /// in the document's order.
    pub fn confirm_sent_ops(&mut self) {
        self.pending_ops.confirm();
    }

    /// Forget the batches sent on a connection that is gone: no server
    /// will order them now.
    pub fn forget_sent_ops(&mut self) {
        self.pending_ops.forget_in_flight();
    }

    /// Batches sent and not yet confirmed.
    pub fn sent_ops_unconfirmed(&self) -> usize {
        self.pending_ops.in_flight()
    }

    /// Apply another editor's ops, which the server ordered before every op
    /// of this replica it has not confirmed (the batches in flight and the
    /// outbox): those are rolled back by their inverses, the server's ops
    /// applied, and they are applied again on top, each with its inverse
    /// worked out anew. Every replica then holds the state the server's
    /// order gives: of two writes to one field, the later in that order
    /// wins on all of them.
    ///
    /// Returns false when an unconfirmed op has no inverse (an import, a
    /// body removed with what was on it): the server's ops are then applied
    /// over the local ones, which agrees with the server's order unless both
    /// touched the same thing.
    pub fn apply_server_ops(&mut self, operations: &[op::DocumentOp]) -> bool {
        let (mut in_flight, mut pending) = self.pending_ops.take_unconfirmed();
        let exact = in_flight
            .iter()
            .flat_map(|batch| &batch.ops)
            .chain(&pending)
            .all(|u| u.inverse.is_some());
        let local = !pending.is_empty() || !in_flight.is_empty();
        if exact && local {
            for unconfirmed in in_flight
                .iter()
                .flat_map(|batch| &batch.ops)
                .chain(&pending)
                .rev()
            {
                if let Some(inverse) = &unconfirmed.inverse {
                    self.apply_remote_op(inverse);
                }
            }
        }
        for operation in operations {
            self.apply_remote_op(operation);
        }
        if exact && local {
            self.reapply_unconfirmed(&mut in_flight, &mut pending);
        }
        self.pending_ops.restore(in_flight, pending);
        exact
    }

    /// Journal material since the last boundary: (op, inverse) pairs and
    /// whether a non-invertible op crossed. Consumed by the op journal at
    /// gesture boundaries (mouse-up, explicit commits).
    pub fn take_journal_pairs(&mut self) -> (Vec<(op::DocumentOp, op::DocumentOp)>, bool) {
        self.journal_pending.take()
    }

    /// Journal material since the last boundary, as the journal reads it.
    pub(crate) fn journal_pending(&self) -> &op::JournalBuffer {
        &self.journal_pending
    }

    /// Journal material since the last boundary, as the journal sorts it
    /// (a run's pairs from the person's).
    pub(crate) fn journal_pending_mut(&mut self) -> &mut op::JournalBuffer {
        &mut self.journal_pending
    }

    /// Run `f` with journal capture off: history traversal and remote
    /// application drive the document without journaling themselves.
    pub(crate) fn without_journal<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.history_suppressed;
        self.history_suppressed = true;
        let result = f(self);
        self.history_suppressed = previous;
        result
    }

    /// Apply a resolved op **without recording it**: the path a remote or
    /// replayed op takes. Every effect here must be a pure function of
    /// (current state, op); anything nondeterministic was resolved into the
    /// op at capture. Dirty-marking is apply-side policy: applying an op
    /// that changes build inputs marks the affected features dirty, which is
    /// what triggers this replica's own recompute.
    pub fn apply_op(&mut self, operation: &op::DocumentOp) {
        if let Err(error) = self.apply_op_inverting(operation) {
            tracing::warn!("a patch of feature data did not apply: {error}");
        }
    }

    /// [`Self::apply_op`], answering the inverse a patch works out as it
    /// applies (`None` for any other op), or why the patch did not fit:
    /// nothing changed then.
    fn apply_op_inverting(
        &mut self,
        operation: &op::DocumentOp,
    ) -> Result<Option<op::DocumentOp>, crate::patch::PatchError> {
        let worked = self.apply_op_itself(operation)?;
        // The bodies the configuration in effect leaves out follow its
        // table.
        let touches_table = match operation {
            op::DocumentOp::AddFeature { workbench_id, .. } => {
                workbench_id.as_str() == configurations::CONFIGURATIONS_KIND
            }
            op::DocumentOp::UpdateFeatureData { id, .. }
            | op::DocumentOp::PatchFeatureData { id, .. } => self
                .feature_tree
                .get_node(*id)
                .is_some_and(|n| n.workbench_id.as_str() == configurations::CONFIGURATIONS_KIND),
            op::DocumentOp::RemoveFeature { .. } | op::DocumentOp::RemoveBody { .. } => true,
            _ => false,
        };
        if touches_table {
            self.refresh_left_out();
        }
        Ok(worked)
    }

    /// The bodies the configuration in effect leaves out, read again.
    pub(crate) fn refresh_left_out(&mut self) {
        self.left_out = self
            .configurations()
            .map(|(_, t)| t.left_out())
            .unwrap_or_default();
    }

    fn apply_op_itself(
        &mut self,
        operation: &op::DocumentOp,
    ) -> Result<Option<op::DocumentOp>, crate::patch::PatchError> {
        use op::DocumentOp as Op;
        let mut worked = None;
        match operation {
            Op::AddFeature { id, body, .. } | Op::SetFeatureBody { id, body, .. } => {
                self.invalidate_feature_pipe_errors(*id);
                if let Some(body) = body {
                    self.derived.invalidate_pipe_errors(*body);
                }
            }
            Op::UpdateFeatureData { id, .. }
            | Op::PatchFeatureData { id, .. }
            | Op::SetFeatureFormula { id, .. }
            | Op::SetFeatureSuppressed { id, .. }
            | Op::SetFeatureDependencies { id, .. }
            | Op::RemoveFeature { id } => self.invalidate_feature_pipe_errors(*id),
            Op::SwapFeatureSeq { a, b } => {
                self.invalidate_feature_pipe_errors(*a);
                self.invalidate_feature_pipe_errors(*b);
            }
            Op::SetBodyTip { id, .. }
            | Op::SetBodyBase { id, .. }
            | Op::SetBodyLink { id, .. }
            | Op::ReplaceBodyShape { id, .. }
            | Op::RequestBodyRepair { id } => self.derived.invalidate_pipe_errors(*id),
            _ => {}
        }
        match operation {
            Op::SetDocumentName { name } => {
                self.metadata.name.clone_from(name);
            }
            Op::SetDisplayUnit { unit } => {
                self.display_unit = *unit;
            }
            Op::SetMeasureUnit { unit } => {
                self.measure_unit = *unit;
            }
            Op::SetAgentRules { rules } => {
                self.agent_rules.clone_from(rules);
            }
            Op::SetSavedSections { sections } => {
                self.saved_sections.clone_from(sections);
            }
            Op::CreateBody {
                id,
                name,
                created_at,
            } => {
                self.bodies.push(Body::new(*id, name.clone(), *created_at));
            }
            Op::CreateLinkedCopy {
                id,
                name,
                created_at,
                source,
                mirror,
            } => {
                self.bodies.push(Body {
                    copy_of: Some(*source),
                    mirror: *mirror,
                    ..Body::new(*id, name.clone(), *created_at)
                });
                self.refresh_copy(*id);
            }
            Op::CreateMeshBody {
                id,
                name,
                created_at,
                asset,
                mesh,
            } => {
                self.assets.insert(asset.id, asset.clone());
                self.bodies.push(Body::new(*id, name.clone(), *created_at));
                match rmp_serde::from_slice::<TriMesh>(mesh.as_slice()) {
                    Ok(mesh) => self.set_imported_geometry(
                        *id,
                        ImportedGeometry {
                            bounds_mm: mesh.bounds(),
                            mesh: std::sync::Arc::new(mesh),
                            mesh_path: None,
                            source_asset: Some(asset.id),
                            revision: 0,
                            brep_blob_path: None,
                            face_colors_path: None,
                            health: None,
                        },
                    ),
                    Err(e) => tracing::warn!("the mesh of body {name} did not read: {e}"),
                }
            }
            Op::CreateLinkedBody {
                id,
                name,
                created_at,
                link,
            } => {
                self.bodies.push(Body {
                    link: Some(link.clone()),
                    ..Body::new(*id, name.clone(), *created_at)
                });
            }
            Op::SetBodyLink { id, link } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.link = Some(link.clone());
                }
                // Read again from the file as it stands now.
                self.derived.imported_meshes.remove(id);
                self.derived.local_meshes.remove(id);
                self.derived.imported_brep_blobs.remove(id);
                self.derived.imported_brep_face_colors.remove(id);
                self.link_stale.remove(id);
                self.refresh_copies_of(*id);
            }
            Op::SetComponent { id, component } => {
                self.apply_set_component(*id, component.as_ref());
            }
            Op::SetCopyArray {
                id,
                array,
                restored,
            } => {
                self.apply_set_copy_array(*id, array.as_ref(), restored);
            }
            Op::SetBodyFrozen { id, frozen } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.frozen = *frozen;
                }
            }
            Op::SetBodyShading { id, shading } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.shading = *shading;
                }
            }
            Op::SetBodyScan { id, scan } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.scan = *scan;
                }
            }
            Op::SetBodyBase { id, on } => self.apply_set_body_base(*id, *on),
            Op::SetMeshStart { id, on } => self.apply_set_mesh_start(*id, *on),
            Op::SetBodySelectable { id, selectable } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.unselectable = !selectable;
                }
            }
            Op::SetBodyTextures { id, textures } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.textures.clone_from(textures);
                }
            }
            Op::SetBodyNotes {
                id,
                notes,
                numbered,
            } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.notes.clone_from(notes);
                }
                let highest = notes.iter().map(|n| n.number).max().unwrap_or(0);
                self.notes_numbered = (*numbered).max(highest);
            }
            Op::SetBodyMaterial { id, material } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.material.clone_from(material);
                }
            }
            Op::SetBodyPrintRest { id, rest } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.print_rest = *rest;
                }
            }
            Op::SetFaceColor { id, face, color } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.face_colors.retain(|c| c.face != *face);
                    if let Some(color) = color {
                        entry.face_colors.push(FaceColor {
                            face: *face,
                            color: *color,
                        });
                    }
                }
            }
            Op::SetBodyComponent { id, component } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.component = *component;
                }
            }
            Op::RenameBody { id, name } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.name.clone_from(name);
                }
            }
            Op::SetBodyDisplay { id, display } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.display = *display;
                }
            }
            Op::RequestBodyRepair { id } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.repair_requested = true;
                }
            }
            Op::ReplaceBodyShape { id, asset, bytes } => {
                self.assets.insert(asset.id, asset.clone());
                self.asset_blobs
                    .insert(asset.id, std::sync::Arc::clone(&bytes.0));
                if let Some(entry) = self.body_mut(*id) {
                    entry.shape_asset = Some(asset.id);
                    // A new shape is checked, repaired and refined afresh.
                    entry.repair_requested = false;
                    entry.refine_requested = false;
                }
            }
            Op::SetBodyStandIn {
                id,
                feature,
                asset,
                bytes,
            } => {
                self.assets.insert(asset.id, asset.clone());
                self.asset_blobs
                    .insert(asset.id, std::sync::Arc::clone(&bytes.0));
                if let Some(entry) = self.body_mut(*id) {
                    entry.stand_in = Some(StandIn {
                        feature: *feature,
                        asset: asset.id,
                    });
                }
            }
            Op::SetBodyVisible { id, visible } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.hidden = !visible;
                }
            }
            Op::SetBodyPlacement { id, placement } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.placement = *placement;
                }
                self.place_geometry(*id);
                // An array's copies stand where it puts them from its
                // source.
                for array in self.arrays_of_source(*id) {
                    self.place_array(array);
                }
            }
            Op::RequestMeshSolid { id } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.solid_requested = true;
                }
            }
            Op::RequestBodyRefine { id } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.refine_requested = true;
                }
            }
            Op::RemoveBody { id } => {
                self.drop_body(*id);
                self.arrays_lose_body(*id);
            }
            Op::SetBodyTip { id, tip } => {
                if let Some(entry) = self.body_mut(*id) {
                    entry.tip = *tip;
                }
            }
            Op::AddFeature {
                id,
                workbench_id,
                name,
                marks,
                body,
                deps,
                data,
                seq,
                created_at,
                formulas,
                made_by,
                package_source,
                dependents,
                hidden,
                suppressed,
            } => {
                let seq = self.feature_tree.unclaimed_seq(*id, *seq);
                self.derived.clear_status(*id);
                self.feature_tree.add_node(FeatureNode {
                    id: *id,
                    workbench_id: workbench_id.clone(),
                    name: name.clone(),
                    marks: marks.clone(),
                    body: *body,
                    visible: !*hidden,
                    suppressed: *suppressed,
                    dirty: false,
                    created_at: *created_at,
                    seq,
                    data: data.clone().into(),
                    data_revision: Default::default(),
                    formulas: formulas.clone(),
                    made_by: made_by.clone(),
                    package_source: package_source.clone(),
                });
                for dep in deps {
                    self.feature_tree.add_dependency(*id, *dep);
                }
                for (dependent, at) in dependents {
                    self.feature_tree.insert_dependency(*dependent, *id, *at);
                }
            }
            Op::UpdateFeatureData { id, data } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.data = std::sync::Arc::clone(data);
                    node.data_revision = Default::default();
                }
            }
            Op::PatchFeatureData { id, patch } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    // In place: the data is copied only while something
                    // else still holds it.
                    let undo = patch.apply(std::sync::Arc::make_mut(&mut node.data))?;
                    node.data_revision = Default::default();
                    worked = Some(Op::PatchFeatureData {
                        id: *id,
                        patch: undo,
                    });
                }
            }
            Op::RenameFeature { id, name } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.name.clone_from(name);
                }
            }
            Op::SetFeatureOrigin {
                id,
                made_by,
                package_source,
            } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.made_by.clone_from(made_by);
                    node.package_source.clone_from(package_source);
                }
            }
            Op::SetFeatureFormula { id, key, formula } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    match formula {
                        Some(formula) => {
                            node.formulas.insert(key.clone(), formula.clone());
                        }
                        None => {
                            node.formulas.remove(key);
                        }
                    }
                }
            }
            Op::SetTreeMarks { id, marks } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.marks.clone_from(marks);
                }
            }
            Op::SetFeatureVisible { id, visible } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.visible = *visible;
                }
            }
            Op::SetFeatureSuppressed { id, suppressed } => {
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.suppressed = *suppressed;
                }
            }
            Op::SetFeatureDependencies { id, deps } => {
                self.feature_tree.set_dependencies(*id, deps.clone());
                self.feature_tree.mark_dirty(*id);
            }
            Op::SwapFeatureSeq { a, b } => {
                let (Some(seq_a), Some(seq_b)) = (
                    self.feature_tree.get_node(*a).map(|n| n.seq),
                    self.feature_tree.get_node(*b).map(|n| n.seq),
                ) else {
                    return Ok(None);
                };
                if let Some(n) = self.feature_tree.get_node_mut(*a) {
                    n.seq = seq_b;
                }
                if let Some(n) = self.feature_tree.get_node_mut(*b) {
                    n.seq = seq_a;
                }
                // Order changes results: rebuild the whole history.
                self.feature_tree.mark_dirty(*a);
                self.feature_tree.mark_dirty(*b);
            }
            Op::SetFeatureBody { id, body, seq } => {
                let Some(from) = self.feature_tree.get_node(*id).map(|n| n.body) else {
                    return Ok(None);
                };
                let seq = self.feature_tree.unclaimed_seq(*id, *seq);
                if let Some(node) = self.feature_tree.get_node_mut(*id) {
                    node.body = *body;
                    node.seq = seq;
                }
                // Both histories change: rebuild every feature of either.
                let touched: Vec<FeatureId> = self
                    .feature_tree
                    .all_nodes()
                    .filter(|(_, n)| n.body.is_some() && (n.body == from || n.body == *body))
                    .map(|(fid, _)| *fid)
                    .collect();
                for fid in touched {
                    self.feature_tree.mark_dirty(fid);
                }
            }
            Op::RemoveFeature { id } => {
                for dep in self.feature_tree.dependents(*id) {
                    self.feature_tree.mark_dirty(dep);
                }
                self.feature_tree.remove_node(*id);
                self.derived.clear_status(*id);
            }
            Op::AddAsset { asset, bytes } => {
                self.assets.insert(asset.id, asset.clone());
                if let Some(payload) = bytes {
                    self.asset_blobs
                        .insert(asset.id, std::sync::Arc::clone(&payload.0));
                }
            }
            Op::ImportModel {
                asset,
                bytes,
                detail: _,
                bodies,
                roots,
                nodes,
                display_unit,
            } => {
                self.assets.insert(asset.id, asset.clone());
                self.asset_blobs
                    .insert(asset.id, std::sync::Arc::clone(&bytes.0));
                for init in bodies {
                    self.bodies
                        .push(Body::new(init.id, init.name.clone(), init.created_at));
                }
                self.imported_object_roots.extend(roots.iter().copied());
                for node in nodes {
                    self.imported_objects.insert(node.id, node.clone());
                }
                self.rebuild_imported_body_index();
                if let Some(unit) = display_unit {
                    self.display_unit = *unit;
                }
            }
            Op::AppendImportedObjectGraph { roots, nodes } => {
                self.imported_object_roots.extend(roots.iter().copied());
                for node in nodes {
                    self.imported_objects.insert(node.id, node.clone());
                }
                self.rebuild_imported_body_index();
            }
            Op::SetImportedObjectVisibility { id, visible } => {
                if let Some(node) = self.imported_objects.get_mut(id) {
                    node.visible = *visible;
                }
            }
            Op::ClearImportedObjectGraph => {
                self.imported_object_roots.clear();
                self.imported_objects.clear();
                self.imported_body_to_object.clear();
            }
        }
        self.mark_dirty();
        Ok(worked)
    }

    /// Apply a peer's op: the effect plus this replica's own consequences.
    ///
    /// `apply_op` is the pure effect; on top of it, a foreign edit that
    /// changes build inputs must mark the affected features dirty HERE,
    /// because this replica is the one that has to re-derive the geometry
    /// the peer's edit invalidated. (The peer marked its own copy dirty at
    /// capture; dirty flags are per-replica, never part of the op.)
    pub fn apply_remote_op(&mut self, operation: &op::DocumentOp) {
        self.apply_op(operation);
        self.remote_consequences(operation);
    }

    /// What a peer's op means here, beyond its effect: the features whose
    /// build inputs it changed are marked dirty.
    fn remote_consequences(&mut self, operation: &op::DocumentOp) {
        use op::DocumentOp as Op;
        match operation {
            Op::AddFeature { id, .. }
            | Op::UpdateFeatureData { id, .. }
            | Op::PatchFeatureData { id, .. }
            | Op::SetFeatureSuppressed { id, .. } => {
                self.mark_feature_dirty(*id);
            }
            Op::SetBodyTip { tip: Some(tip), .. } => {
                self.mark_feature_dirty(*tip);
            }
            _ => {}
        }
    }

    /// The state that must converge across replicas: the serialized document
    /// minus per-replica derivations: dirty flags, revision history, and
    /// the derived build state as a whole (written under
    /// `imported_meshes`: the bodies' meshes, re-derived from asset bytes
    /// and builds on each replica). Determinism tests compare projections,
    /// not raw serializations.
    pub fn replicated_projection(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).expect("document serializes");
        fn strip_key_recursively(value: &mut serde_json::Value, key: &str) {
            match value {
                serde_json::Value::Object(map) => {
                    map.remove(key);
                    for child in map.values_mut() {
                        strip_key_recursively(child, key);
                    }
                }
                serde_json::Value::Array(items) => {
                    for child in items.iter_mut() {
                        strip_key_recursively(child, key);
                    }
                }
                _ => {}
            }
        }
        strip_key_recursively(&mut value, "dirty");
        if let Some(map) = value.as_object_mut() {
            map.remove("history");
            map.remove("imported_meshes");
            if let Some(meta) = map.get_mut("metadata").and_then(|m| m.as_object_mut()) {
                meta.remove("revision");
            }
        }
        value
    }
}
