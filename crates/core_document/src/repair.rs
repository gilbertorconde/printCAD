//! An explicit replacement is tried on a private document. Only the edits
//! that produced the preview cross back, never its derived geometry.

use crate::{
    BodyId, Document, DocumentService, EdgeRef, FaceRef, FeatureId, WorkbenchRuntimeContext,
};

#[derive(Debug)]
pub struct Target {
    pub key: String,
    pub label: String,
    pub previous: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick {
    Face {
        body: BodyId,
        index: u32,
        face: FaceRef,
    },
    Edge {
        body: BodyId,
        index: u32,
        edge: EdgeRef,
    },
    Feature(FeatureId),
}

#[derive(Debug)]
pub struct Candidate {
    pub reason: String,
    pub point: Option<[f32; 3]>,
}

pub fn targets(registry: &DocumentService, doc: &Document, id: FeatureId) -> Vec<Target> {
    let Some(node) = doc.get_feature_meta(id) else {
        return Vec::new();
    };
    if node.workbench_id.as_str() == crate::reference::REFERENCE_KIND {
        return crate::reference::targets(doc, node);
    }
    registry
        .owner_of(&node.workbench_id)
        .map_or_else(Vec::new, |wb| wb.repair_targets(doc, id))
}

pub struct Plan {
    document: uuid::Uuid,
    seq: u64,
    operations: Vec<crate::op::DocumentOp>,
}

impl Plan {
    /// The context must hold an isolated clone with an empty outbox. Capture
    /// the input changes before evaluating formulas or rebuilding the trial.
    pub fn prepare(
        registry: &DocumentService,
        ctx: &mut WorkbenchRuntimeContext,
        id: FeatureId,
        key: &str,
        pick: Pick,
    ) -> Result<(Self, Candidate), String> {
        let document = ctx.document.id();
        let seq = ctx.document.mutation_seq();
        let node = ctx
            .document
            .get_feature_meta(id)
            .ok_or("The feature was removed")?;
        let candidate = if node.workbench_id.as_str() == crate::reference::REFERENCE_KIND {
            crate::reference::reconnect(ctx.document, id, key, pick)?
        } else {
            registry
                .owner_of(&node.workbench_id)
                .ok_or("The owning workbench is unavailable")?
                .reconnect(ctx, id, key, pick)?
        };
        let operations = ctx.document.take_pending_ops();
        if operations.is_empty() {
            return Err("That input is unchanged".into());
        }
        Ok((
            Self {
                document,
                seq,
                operations,
            },
            candidate,
        ))
    }

    pub fn apply(self, doc: &mut Document) -> Result<(), String> {
        if self.document != doc.id() || self.seq != doc.mutation_seq() {
            return Err("The document changed. Preview the replacement again.".into());
        }
        for op in self.operations {
            doc.record_and_apply(op);
        }
        Ok(())
    }
}
