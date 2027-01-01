//! A held request can be inspected on a private document. Only its recorded
//! model operations cross back, never a second run of the script.
mod report;
use super::{comparison, session::DocumentSession};
use crate::PrintCadApp;
use agents::mcp::ToolAnswer;
use assistant::{Approval, Review, ToolRequest};
use core_document::{Document, jobs::Job, op::DocumentOp};
use uuid::Uuid;

pub(super) struct Proposal {
    id: Uuid,
    source: Source,
    work: Option<Job<Prepared>>,
    ready: Option<Prepared>,
}
struct Prepared {
    ops: Vec<DocumentOp>,
    output: scripting::RunOutput,
    commands: Vec<String>,
    report: Vec<String>,
    ghost: Vec<comparison::Layer>,
}
#[derive(PartialEq)]
struct Source {
    tab: Uuid,
    document: Uuid,
    seq: u64,
    geometry: u64,
}
impl Source {
    fn of(s: &DocumentSession) -> Self {
        Self {
            tab: s.tab,
            document: s.document.id(),
            seq: s.document.mutation_seq(),
            geometry: comparison::stamp(&s.document, &s.builds),
        }
    }
}
fn prepare(
    before: Document,
    job: scripting::Job,
    printing: settings::PrintingSettings,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Prepared, String> {
    let (mut after, registry, output, commands) =
        crate::headless::propose(before.clone(), &printing, job, stop)?;
    let mut report = report::report(&before, &after, &registry, &printing);
    if let Some(why) = &output.error {
        if report.is_empty() {
            return Err(why.clone());
        }
        report.insert(0, format!("Preview stopped: {why}"));
    }
    if after.take_journal_pairs().1 {
        report.insert(0, "Warning: this change clears undo history.".into());
    }
    let ghost = comparison::proposal_layers(&before, &after, stop)?;
    Ok(Prepared {
        ops: after.take_pending_ops(),
        output,
        commands,
        report,
        ghost,
    })
}
impl Proposal {
    pub(super) fn busy(&self) -> bool {
        self.work.is_some()
    }
    pub(super) fn draw(
        &self,
        s: &DocumentSession,
        bodies: &mut Vec<render_wgpu::BodySubmission>,
        mode: settings::VisualMode,
    ) -> bool {
        let Some(ready) = &self.ready else {
            return false;
        };
        if self.source != Source::of(s) || ready.ghost.is_empty() {
            return false;
        }
        bodies.clear();
        bodies.extend(ready.ghost.iter().map(|layer| layer.draw(mode)));
        true
    }
}
impl PrintCadApp {
    fn proposal_source(&self, a: &Approval) -> Result<Source, String> {
        let (tab, elsewhere) = self.target_tab(a.request.chat.as_deref(), &a.request.args)?;
        if elsewhere || tab != a.tab || tab != self.session.tab {
            return Err("Switch to the original document tab to inspect this request.".into());
        }
        let s = &self.session;
        if !s.builds.quiet()
            || !s.builds.previews.is_empty()
            || s.journal.in_task()
            || !self.scripting.runs.is_empty()
            || s.tools.print_layout.is_some()
        {
            return Err(
                "Close the current task or layout and wait for the model to settle.".into(),
            );
        }
        Ok(Source::of(s))
    }
    pub(super) fn inspect_proposal(&mut self, id: Uuid) {
        let Some(index) = self.agents.approvals.iter().position(|a| a.id == id) else {
            return;
        };
        let a = &self.agents.approvals[index];
        let source = match self.proposal_source(a) {
            Ok(s) => s,
            Err(why) => {
                self.agents.approvals[index].review = Review::Stale(why);
                return;
            }
        };
        let job = super::mcp::agent_job(&a.request);
        let original = self.session.document.clone();
        let printing = self.user_settings.printing.clone();
        if let Some(previous) = self.agents.proposal.take()
            && let Some(a) = self
                .agents
                .approvals
                .iter_mut()
                .find(|a| a.id == previous.id)
        {
            a.review = Review::Stale("Inspect again to apply.".into());
        }
        match Job::spawn("Review proposed changes", 1, move |_, stop| {
            prepare(original, job, printing, stop)
        }) {
            Ok(work) => {
                self.agents.proposal = Some(Proposal {
                    id,
                    source,
                    work: Some(work),
                    ready: None,
                });
                self.agents.approvals[index].review = Review::Working;
            }
            Err(e) => self.agents.approvals[index].review = Review::Stale(e.to_string()),
        }
        self.redraw_needed = true;
    }
    pub(super) fn drive_proposal(&mut self) {
        let Some(mut proposal) = self.agents.proposal.take() else {
            return;
        };
        let Some(index) = self
            .agents
            .approvals
            .iter()
            .position(|a| a.id == proposal.id)
        else {
            return;
        };
        if self
            .proposal_source(&self.agents.approvals[index])
            .ok()
            .as_ref()
            != Some(&proposal.source)
        {
            self.agents.approvals[index].review =
                Review::Stale("Source changed. Inspect again before applying.".into());
            self.redraw_needed = true;
            return;
        }
        if let Some(result) = proposal
            .work
            .as_ref()
            .and_then(|job| job.answer("Preview worker stopped"))
        {
            proposal.work = None;
            self.redraw_needed = true;
            match result {
                Ok(mut ready) => {
                    let rows = std::mem::take(&mut ready.report);
                    self.agents.approvals[index].review = if ready.output.error.is_some() {
                        Review::Incomplete(rows)
                    } else {
                        Review::Ready(rows)
                    };
                    proposal.ready = Some(ready);
                }
                Err(why) => {
                    self.agents.approvals[index].review = Review::Unavailable(why);
                    return;
                }
            }
        }
        self.agents.proposal = Some(proposal);
    }
    pub(super) fn decide_proposal(&mut self, id: Uuid, allow: bool) {
        let Some(index) = self.agents.approvals.iter().position(|a| a.id == id) else {
            return;
        };
        self.settle_approval(index, allow);
    }
    pub(super) fn settle_approval(&mut self, index: usize, allow: bool) {
        let Some(approval) = self.agents.approvals.get(index) else {
            return;
        };
        let current = self
            .agents
            .proposal
            .as_ref()
            .is_some_and(|p| p.id == approval.id);
        if !allow {
            if current {
                self.agents.proposal = None;
            }
            let request = self.agents.approvals.remove(index).request;
            let _ = request
                .reply
                .send(ToolAnswer::error("The user did not allow this change."));
            return;
        }
        if matches!(approval.review, Review::Working | Review::Stale(_)) {
            return;
        }
        if matches!(approval.review, Review::Ready(_)) {
            if !current {
                return;
            }
            self.close_gesture();
            self.drive_proposal();
            let Some(mut ready) = self.agents.proposal.take().and_then(|p| p.ready) else {
                return;
            };
            if ready.output.error.is_some() {
                return;
            }
            let request = self.agents.approvals.remove(index).request;
            if let Err(why) = self.check_reviewed(&request, &ready.commands) {
                let _ = request.reply.send(ToolAnswer::error(why));
                return;
            }
            if !ready.ops.is_empty() {
                self.begin_agent_checkpoint();
                self.session
                    .document
                    .apply_reviewed_ops(std::mem::take(&mut ready.ops));
                self.session.journal.label_next("Assistant changes");
                let step = self.close_gesture();
                self.finish_agent_checkpoint(step, true);
                self.after_history_jump();
            }
            let _ = request.reply.send(super::scripts::tool_answer(
                request.tool == "call",
                ready.output,
            ));
            self.redraw_needed = true;
        } else {
            if current {
                self.agents.proposal = None;
            }
            let a = self.agents.approvals.remove(index);
            if self
                .target_tab(a.request.chat.as_deref(), &a.request.args)
                .is_ok_and(|(tab, _)| tab == a.tab)
            {
                self.run_tool(a.request);
            } else {
                let _ = a
                    .request
                    .reply
                    .send(ToolAnswer::error("The original target tab changed."));
            }
        }
    }
    fn check_reviewed(&self, request: &ToolRequest, commands: &[String]) -> Result<(), String> {
        for id in commands {
            self.agent_may_run(id, request.tool == "call")?;
        }
        Ok(())
    }
}
