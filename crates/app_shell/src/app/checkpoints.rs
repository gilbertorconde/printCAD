//! Checkpoints are local files, not edits. Only a completed write may
//! release the operation waiting for a recovery point.
use crate::{
    PrintCadApp,
    contract::{CheckpointAction as Action, Checkpoints, TreeItemId, UiCommand},
};
use core_document::Document;
use file_session::checkpoint::{self, Point};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
};
use uuid::Uuid;
use winit::event_loop::ActiveEventLoop;

type WriteResult = (Uuid, u64, mpsc::Receiver<Result<(), String>>);
type Resume = Box<dyn FnOnce(&mut PrintCadApp, &ActiveEventLoop, bool)>;
struct Waiting {
    tab: Uuid,
    label: String,
    resume: Resume,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Revision {
    tab: Uuid,
    document: Uuid,
    seq: u64,
}

enum Answer {
    Listed(Vec<Point>),
    Saved(Point, Option<Revision>),
    Compared(Revision, PathBuf, Vec<String>),
    Copy(Box<Document>, String, Option<PathBuf>),
    Removed(Uuid),
}

#[derive(Default)]
pub(crate) struct Recovery {
    pub view: Checkpoints,
    waiting: VecDeque<Waiting>,
    answer: Option<Receiver<Result<Answer, String>>>,
    compared: Option<(Revision, PathBuf)>,
    pub approved: bool,
    pub writes: Vec<WriteResult>,
}

impl Recovery {
    pub fn fail(&mut self, error: String) {
        app_log::error(error.as_str());
        self.view.open = true;
        self.view.error = Some(error);
    }
    fn start(
        &mut self,
        work: impl FnOnce() -> Result<Answer, String> + Send + 'static,
    ) -> Option<app_platform::Job> {
        let (tx, rx) = mpsc::channel();
        self.view.open = true;
        self.view.message = None;
        self.view.error = None;
        match app_platform::spawn("printcad-checkpoint", move || {
            let _ = tx.send(work());
        }) {
            Ok(job) => {
                self.view.busy = true;
                self.answer = Some(rx);
                Some(job)
            }
            Err(e) => {
                self.fail(format!("Cannot start checkpoint work: {e}"));
                None
            }
        }
    }
}

impl PrintCadApp {
    fn checkpoint_revision(&self) -> Revision {
        Revision {
            tab: self.session.tab,
            document: self.session.document.id(),
            seq: self.session.document.mutation_seq(),
        }
    }

    pub(crate) fn history_at_risk(&self) -> bool {
        let journal = &self.session.journal;
        journal.can_undo()
            || journal.can_redo()
            || journal.in_task()
            || self.session.document.metadata().dirty()
    }

    pub(crate) fn deletion_clears_history(&self, item: TreeItemId) -> bool {
        let doc = &self.session.document;
        match item {
            TreeItemId::Body(id) => {
                doc.array_instance(id).is_none()
                    && doc.body(id).is_some_and(|b| {
                        !doc.body_is_bare(b) || !doc.arrays_of_source(id).is_empty()
                    })
            }
            TreeItemId::ImportedObject(_) => true,
            _ => false,
        }
    }

    pub(crate) fn barrier_command(&self, command: &UiCommand) -> Option<&'static str> {
        if self.autosave.recovery.approved || !self.history_at_risk() {
            return None;
        }
        match command {
            UiCommand::DeleteTreeItem(item) if self.deletion_clears_history(*item) => {
                Some("Delete body")
            }
            UiCommand::ConvertToSolid(_) => Some("Convert to solid"),
            UiCommand::RepairShapes(_) => Some("Repair shape"),
            UiCommand::RefineShapes(_) => Some("Refine shape"),
            _ => None,
        }
    }

    pub(crate) fn before_barrier(
        &mut self,
        label: &str,
        resume: impl FnOnce(&mut Self, &ActiveEventLoop, bool) + 'static,
    ) {
        self.autosave.recovery.waiting.push_back(Waiting {
            tab: self.session.tab,
            label: format!("{label} — {}", self.session.document.name()),
            resume: Box::new(resume),
        });
        self.redraw_needed = true;
    }

    fn finish_barrier(&mut self, proceed: bool, event_loop: &ActiveEventLoop) {
        let state = &mut self.autosave.recovery;
        let Some(w) = state.waiting.pop_front() else {
            return;
        };
        state.view = Checkpoints::default();
        let index = self.tab_index_of(w.tab);
        let allowed = proceed && index.is_some();
        if let Some(index) = index
            && proceed
        {
            self.switch_tab(index);
        }
        self.autosave.recovery.approved = allowed;
        (w.resume)(self, event_loop, allowed);
        self.autosave.recovery.approved = false;
        self.redraw_needed = true;
    }

    pub(crate) fn checkpoint_action(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        let revision = self.checkpoint_revision();
        let state = &mut self.autosave.recovery;
        if state.view.busy {
            return;
        }
        if matches!(action, Action::Close | Action::Proceed) {
            if state.view.warning.is_some() {
                self.finish_barrier(matches!(action, Action::Proceed), event_loop);
            } else {
                state.view = Checkpoints::default();
                state.compared = None;
            }
            return;
        }
        if state.view.warning.is_some() != matches!(action, Action::Protect) {
            return;
        }
        let job = match action {
            Action::Show => state.start(|| checkpoint::list().map(Answer::Listed)),
            Action::Save(_) | Action::Protect => {
                let (name, guard) = match action {
                    Action::Save(name) => (name, None),
                    _ => {
                        let Some(w) = state.waiting.front() else {
                            return;
                        };
                        if w.tab != revision.tab {
                            state.fail("The active tab changed. Cancel and try again.".into());
                            return;
                        }
                        (format!("Before {}", w.label), Some(revision))
                    }
                };
                let mut doc = self.session.document.clone();
                let path = self.session.file.path.clone();
                state.start(move || {
                    checkpoint::keep(&mut doc, path.as_deref(), &name)
                        .map(|p| Answer::Saved(p, guard))
                })
            }
            Action::Compare | Action::OpenSaved => {
                let Some(path) = self.session.file.path.clone() else {
                    state.fail("Save the document first.".into());
                    return;
                };
                let current =
                    matches!(action, Action::Compare).then(|| self.session.document.clone());
                state.start(move || {
                    let bytes = app_platform::read(&path)
                        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
                    let saved =
                        Self::parse_document_bytes(&path, bytes).map_err(|e| format!("{e:#}"))?;
                    if let Some(current) = current {
                        let changes = file_session::checkpoint_diff::compare(&saved, &current);
                        Ok(Answer::Compared(revision, path, changes))
                    } else {
                        let name = format!("{} (last save)", saved.name());
                        Ok(Answer::Copy(Box::new(saved), name, Some(path)))
                    }
                })
            }
            Action::Open(id) => {
                let Some(point) = state.view.points.iter().find(|p| p.id == id) else {
                    return;
                };
                let name = format!("{} ({})", point.document, point.name);
                let file = point.file.clone();
                state.start(move || {
                    checkpoint::load(id).map(|d| Answer::Copy(Box::new(d), name, file))
                })
            }
            Action::Remove(id) => {
                state.start(move || checkpoint::remove(id).map(|()| Answer::Removed(id)))
            }
            Action::Proceed | Action::Close => unreachable!(),
        };
        self.autosave.jobs.extend(job);
    }

    pub(crate) fn drive_checkpoints(&mut self, event_loop: &ActiveEventLoop) {
        let revision = self.checkpoint_revision();
        let state = &mut self.autosave.recovery;
        if let Some(answer) = app_platform::take_answer(&mut state.answer) {
            state.view.busy = false;
            match answer.unwrap_or_else(|_| Err("Checkpoint worker stopped".into())) {
                Err(error) => state.fail(format!("Checkpoint operation failed: {error}")),
                Ok(Answer::Listed(points)) => state.view.points = points,
                Ok(Answer::Removed(id)) => state.view.points.retain(|p| p.id != id),
                Ok(Answer::Saved(point, guard)) => {
                    let message = format!("Saved checkpoint: {}", point.name);
                    app_log::info(message.as_str());
                    if let Some(expected) = guard {
                        if expected == revision {
                            self.finish_barrier(true, event_loop);
                            return;
                        }
                        state.fail("Document changed while saving. A checkpoint was kept; create a fresh one before continuing.".into());
                    } else {
                        state.view.message = Some(message);
                        state.view.points.insert(0, point);
                    }
                }
                Ok(Answer::Compared(stamp, path, changes)) => {
                    app_log::info(format!(
                        "Compared with last save: {} changes",
                        changes.len()
                    ));
                    state.compared = Some((stamp, path));
                    state.view.changes = Some(changes);
                }
                Ok(Answer::Copy(doc, name, file)) => {
                    state.view = Checkpoints::default();
                    state.compared = None;
                    self.open_recovery_copy(*doc, &name, file.as_deref());
                    app_log::info(format!("Opened separate copy: {name}"));
                    return;
                }
            }
        }
        if state.compared.as_ref().is_some_and(|(stamp, path)| {
            *stamp != revision || Some(path) != self.session.file.path.as_ref()
        }) {
            state.view.changes = None;
            state.compared = None;
            state.view.message = Some("Document changed. Compare again.".into());
        }
        if !state.view.open
            && let Some(w) = state.waiting.front()
        {
            state.view.open = true;
            state.view.warning = Some(w.label.clone());
            let tab = w.tab;
            if let Some(index) = self.tab_index_of(tab) {
                self.switch_tab(index);
            } else {
                self.finish_barrier(false, event_loop);
            }
        }
    }
}
