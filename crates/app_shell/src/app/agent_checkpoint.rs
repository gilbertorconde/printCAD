//! Tab-local recovery points for assistant edits. The journal owns undo;
//! the snapshot is only for comparing a separate pre-edit copy.
use super::comparison::{self, Snapshot};
use crate::{PrintCadApp, contract::AssistantCheckpoint};
use core_document::JournalEntryId;
use uuid::Uuid;

pub(super) struct Start {
    document: Uuid,
    seq: u64,
    before: Snapshot,
    foreign: bool,
}
pub(super) struct Point {
    pub view: AssistantCheckpoint,
    document: Uuid,
    before: Snapshot,
    entry: Option<JournalEntryId>,
}
impl Point {
    pub(super) fn before_id(&self) -> Uuid {
        self.document
    }
}
#[derive(Default)]
pub(super) struct Points {
    pending: Option<Start>,
    pub saved: Vec<Point>,
}
impl Points {
    pub(super) fn foreign_edit(&mut self) {
        if let Some(start) = self.pending.as_mut() {
            start.foreign = true;
        }
        for p in &mut self.saved {
            p.view.conflict = Some(
                "Another client edited this document. Compare the earlier copy instead.".into(),
            );
        }
    }
}
impl PrintCadApp {
    pub(super) fn begin_agent_checkpoint(&mut self) {
        if self.session.tools.agent_points.pending.is_none() {
            let s = &self.session;
            self.session.tools.agent_points.pending = Some(Start {
                document: s.document.id(),
                seq: s.document.mutation_seq(),
                before: comparison::snapshot(&s.document, &s.builds),
                foreign: false,
            });
        }
    }
    pub(super) fn finish_agent_checkpoint(&mut self, entry: Option<JournalEntryId>, kept: bool) {
        let Some(start) = self.session.tools.agent_points.pending.take() else {
            return;
        };
        let s = &mut self.session;
        if !kept || start.document != s.document.id() || start.seq == s.document.mutation_seq() {
            return;
        }
        let summary = entry
            .map(|id| s.journal.assistant_summary(&s.document, id))
            .unwrap_or_default();
        let conflict = if start.foreign {
            Some("Another client edited this document during the run.".into())
        } else if entry.is_none() {
            Some("There is no separate undo step for this change.".into())
        } else {
            None
        };
        let view = AssistantCheckpoint {
            id: Uuid::new_v4(),
            summary,
            conflict,
        };
        let points = &mut s.tools.agent_points.saved;
        points.retain(|p| p.document == s.document.id());
        points.insert(
            0,
            Point {
                view,
                document: start.document,
                before: start.before,
                entry,
            },
        );
        points.truncate(5);
    }
    pub(super) fn use_agent_checkpoint(&mut self, id: Uuid, compare: bool) {
        if self.session.journal.in_task()
            || !self.scripting.runs.is_empty()
            || !self.session.builds.quiet()
        {
            app_log::warn("Finish the task or rebuild before using a checkpoint");
            return;
        }
        self.close_gesture();
        let s = &mut self.session;
        let points = &mut s.tools.agent_points.saved;
        let Some(i) = points
            .iter()
            .position(|p| p.view.id == id && p.document == s.document.id())
        else {
            return;
        };
        if compare {
            s.tools.comparison = Some(Box::new(comparison::Comparison::from_snapshot(
                points[i].document,
                points[i].before.clone(),
            )));
            self.compare_action(crate::contract::CompareAction::Overlay);
            return;
        }
        let Some(entry) = points[i]
            .entry
            .filter(|_| points[i].view.conflict.is_none())
        else {
            return;
        };
        match s.journal.revert_assistant(&mut s.document, entry) {
            Ok(()) => {
                points.remove(i);
                self.after_history_jump();
                app_log::info("Reverted assistant changes");
            }
            Err(why) => points[i].view.conflict = Some(why),
        }
    }
}
