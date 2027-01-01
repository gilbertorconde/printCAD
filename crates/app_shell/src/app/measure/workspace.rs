//! The active measurement, its hover candidate and saved readings belong to one tab.
use std::time::{Duration, Instant};

use core_document::{BodyId, Document, ScalarMap, expr::Quantity, jobs::Job};
use kernel_worker::KernelWorker;

use super::{
    MeasureChain, MeasurePick, Reading,
    inspection::{self, Target},
    picks::{Candidate, Cursor},
    smart,
};
use crate::{
    PrintCadApp,
    contract::{MeasureAction, MeasureMode as Mode, MeasureRow},
};

const HOVER_DELAY: Duration = Duration::from_millis(125);
const RECENT: usize = 24;

#[derive(Clone)]
pub(super) struct Report {
    pub row: MeasureRow,
    pub ends: [[f32; 3]; 2],
    pub status: String,
}

pub(super) struct Saved {
    pub id: u64,
    pub pinned: bool,
    pub stale: bool,
    pub(super) before_repair: Option<MeasureChain>,
    pub mode: Mode,
    pub chain: MeasureChain,
    pub rows: std::cell::OnceCell<Vec<MeasureRow>>,
    axes: [Option<[f32; 2]>; 2],
    pub offset: [f32; 2],
}

#[derive(Default)]
struct Preview {
    cursor: Option<Cursor>,
    due: Option<Instant>,
    cycle: usize,
    job: Option<Job<Reading>>,
    chain: Option<MeasureChain>,
}

struct Analysis {
    id: u64,
    job: Job<Report>,
}

#[derive(Default)]
struct Map {
    running: Option<Job<ScalarMap>>,
    answer: Option<Result<ScalarMap, String>>,
}

pub(crate) struct Book {
    pub(super) history: Vec<Saved>,
    repair: Option<PinRepair>,
    pub(super) active: Option<u64>,
    pub(super) highlight: Option<u64>,
    pub(super) offset: [f32; 2],
    axes: [Option<[f32; 2]>; 2],
    pub(super) mode: Mode,
    pub(super) precision: usize,
    pub(super) pins_visible: bool,
    pub(super) heatmap: bool,
    pub(super) threshold: f32,
    profile_wall: Option<f32>,
    pub(super) notice: String,
    serial: u64,
    hover: Preview,
    analysis: Option<Analysis>,
    map: Map,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            history: Vec::new(),
            repair: None,
            active: None,
            highlight: None,
            offset: [0., -38.],
            axes: [None; 2],
            mode: Mode::Auto,
            precision: 3,
            pins_visible: true,
            heatmap: false,
            threshold: 0.8,
            profile_wall: None,
            notice: String::new(),
            serial: 0,
            hover: Preview::default(),
            analysis: None,
            map: Map::default(),
        }
    }
}

#[cfg(test)]
#[test]
fn changing_the_printer_wall_limit_replaces_a_local_map_but_not_on_every_frame() {
    let mut book = Book::default();
    book.follow_printer(0.6);
    book.threshold = 1.5;
    book.map.answer = Some(Err("missing faces".into()));
    book.follow_printer(0.6);
    assert_eq!(book.threshold, 1.5);
    assert_eq!(book.map_message(), Some("missing faces"));
    book.follow_printer(0.9);
    assert_eq!(book.threshold, 0.9);
    assert!(book.map_message().is_none());
}

impl Book {
    fn follow_printer(&mut self, minimum: f32) {
        if self.profile_wall != Some(minimum) {
            self.profile_wall = Some(minimum);
            self.threshold = minimum;
            self.map = Map::default();
        }
    }

    pub(super) fn axis_offset(&self, slot: u64) -> Option<[f32; 2]> {
        let axis = ((slot >> 62) as usize).checked_sub(1)?;
        let id = slot & ((1 << 62) - 1);
        if id == 0 {
            self.axes[axis]
        } else {
            self.history.iter().find(|h| h.id == id)?.axes[axis]
        }
    }
    pub(crate) fn busy(&self) -> bool {
        self.hover.due.is_some()
            || self.hover.job.is_some()
            || self.analysis.is_some()
            || self.map.running.is_some()
    }
    pub(crate) fn map(&self) -> Option<&ScalarMap> {
        self.map.answer.as_ref()?.as_ref().ok()
    }
    pub(super) fn map_message(&self) -> Option<&str> {
        if self.map.running.is_some() {
            Some("Computing wall map…")
        } else {
            self.map.answer.as_ref()?.as_ref().err().map(String::as_str)
        }
    }
    pub(crate) fn preview(&self) -> Option<&MeasureChain> {
        self.hover.chain.as_ref()
    }
    pub(crate) fn reset_active(&mut self) {
        self.repair = None;
        self.active = None;
        self.offset = [0., -38.];
        self.axes = [None; 2];
        if self.analysis.as_ref().is_some_and(|a| a.id == 0) {
            self.analysis = None;
        }
        self.notice.clear();
        self.highlight = None;
        self.hover = Preview::default();
        self.map = Map::default();
    }
    pub(crate) fn receive_gap(
        &mut self,
        token: u64,
        result: &Result<kernel_worker::LeastDistance, String>,
    ) {
        let accept = |chain: &mut MeasureChain| {
            if let Some(gap) = &mut chain.gap
                && gap.token == token
            {
                gap.found = Some(result.clone());
                return true;
            }
            false
        };
        if let Some(chain) = &mut self.hover.chain
            && accept(chain)
        {
            return;
        }
        for saved in &mut self.history {
            if accept(&mut saved.chain) {
                saved.rows.take();
                break;
            }
        }
    }
    fn remember(&mut self, chain: &MeasureChain) {
        if chain.picks.is_empty() {
            return;
        }
        self.serial += 1;
        self.active = Some(self.serial);
        self.history.push(Saved {
            id: self.serial,
            chain: chain.clone(),
            rows: Default::default(),
            mode: self.mode,
            pinned: false,
            stale: false,
            before_repair: None,
            offset: self.offset,
            axes: self.axes,
        });
        if self.history.iter().filter(|h| !h.pinned).count() > RECENT
            && let Some(first) = self.history.iter().position(|h| !h.pinned)
        {
            self.history.remove(first);
        }
    }
    fn saved(&mut self, id: u64) -> Option<&mut Saved> {
        self.history.iter_mut().find(|h| h.id == id)
    }
}

struct PinRepair {
    id: u64,
    trial: MeasureChain,
    missing: Vec<usize>,
}

impl Book {
    pub(super) fn repairing(&self) -> Option<bool> {
        self.repair.as_ref().map(|r| r.missing.is_empty())
    }

    pub(crate) fn previous_pick(&self) -> Option<[f32; 3]> {
        let r = self.repair.as_ref()?;
        Some(r.trial.picks[*r.missing.last()?].pick.point())
    }
}

impl PrintCadApp {
    pub(crate) fn try_pin_pick(&mut self, reading: Option<&Reading>) -> bool {
        let tools = &mut self.session.tools;
        let book = &mut tools.measurements;
        let Some(r) = &mut book.repair else {
            return false;
        };
        let Some(&index) = r.missing.last() else {
            return true;
        };
        let old = &r.trial.picks[index];
        let Some(replacement) = reading.filter(|p| p.current(&self.session.document)) else {
            return true;
        };
        let same = old
            .source
            .as_ref()
            .zip(replacement.source.as_ref())
            .is_some_and(|(a, b)| {
                std::mem::discriminant(&a.origin) == std::mem::discriminant(&b.origin)
                    && std::mem::discriminant(&a.snap) == std::mem::discriminant(&b.snap)
            });
        if !same {
            book.notice = format!(
                "Pick {} needs the same geometry and snap type. Tab cycles snaps.",
                index + 1
            );
            return true;
        }
        r.trial.picks[index] = replacement.clone();
        r.missing.pop();
        if let Some(next) = r.missing.last() {
            book.notice = format!(
                "Pick {} matches. Replace pick {} at the dashed marker.",
                index + 1,
                next + 1
            );
        } else {
            book.notice =
                "Matching geometry and snap. Check the result before reconnecting.".into();
            r.trial.request(
                book.mode,
                &mut self.kernel_worker,
                &mut tools.gap_token,
                self.session.tab,
            );
            book.hover.chain = Some(std::mem::take(&mut r.trial));
        }
        self.redraw_needed = true;
        true
    }
}

impl MeasureChain {
    fn request(&mut self, mode: Mode, worker: &mut KernelWorker, token: &mut u64, tab: uuid::Uuid) {
        self.gap = None;
        self.report = None;
        if !matches!(mode, Mode::Auto | Mode::Distance) {
            return;
        }
        let Some([a, b]) = self.pair else { return };
        let (first, second) = (&self.picks[a], &self.picks[b]);
        if let (Some(body), Some(left), Some(right)) = (first.body(), &first.part, &second.part) {
            self.gap = Some(PrintCadApp::submit_gap(
                worker, token, tab, body, left, right,
            ));
        }
    }

    pub(super) fn last(&self) -> Option<&Reading> {
        self.pair
            .map(|[_, b]| &self.picks[b])
            .or_else(|| self.picks.last())
    }

    /// Opposing planes are wall candidates only. A gap in a fork or a
    /// hollow part must not read as a thickness through material.
    fn wall_candidate(&self) -> bool {
        let Some([a, b]) = self.pair else {
            return false;
        };
        let (a, b) = (&self.picks[a], &self.picks[b]);
        let (Some((oa, na)), Some((ob, nb))) = (a.pick.plane(), b.pick.plane()) else {
            return false;
        };
        a.body().is_some()
            && a.body() == b.body()
            && na.dot(nb) < -0.99999
            && (oa - ob).dot(nb) < -1e-6
    }

    fn analyze(&self, mode: Mode, doc: &Document) -> Result<Job<Report>, String> {
        let target = |id: Option<BodyId>| {
            id.and_then(|b| Target::new(doc, b))
                .ok_or("Pick a body in the view".to_owned())
        };
        let last = self.last().ok_or("Pick a face")?;
        let b = target(last.body())?;
        let job = if matches!(mode, Mode::Thickness | Mode::Auto) {
            let MeasurePick::Face { point, normal, .. } = last.pick else {
                return Err("Pick a face to measure through the material".into());
            };
            let check = if mode == Mode::Auto {
                self.pair
                    .and_then(|[i, _]| self.picks[i].source.as_ref().map(|s| s.paint.clone()))
            } else {
                None
            };
            Job::spawn("measure thickness", 1, move |_, _| {
                let (mm, other) = inspection::thickness(&b, point, normal)?;
                if let Some(patch) = check {
                    let p = glam::Vec3::from(other);
                    if !core_document::notes::closest_on_mesh(&patch, p, None)
                        .is_some_and(|(q, _)| q.distance(p) <= 1e-4)
                    {
                        return Err("The first wall hit is outside the opposite face".into());
                    }
                }
                Ok(Report {
                    row: row("Wall thickness", mm),
                    ends: [point, other],
                    status: String::new(),
                })
            })
        } else {
            let [i, _] = self.pair.ok_or("Pick a second body")?;
            let first = &self.picks[i];
            if first.body() == last.body() {
                return Err("Clearance needs two different bodies".into());
            }
            let a = target(first.body())?;
            Job::spawn("measure clearance", 1, move |_, _| {
                let (mm, p, q, status) = inspection::clearance(&a, &b)?;
                Ok(Report {
                    row: row("Body clearance", mm),
                    ends: [p, q],
                    status,
                })
            })
        };
        job.map_err(|e| e.to_string())
    }

    pub(super) fn bounds(&self, doc: &Document) -> Option<[[f32; 3]; 2]> {
        let (a, b) = doc
            .derived()
            .imported_geometry(self.last()?.body()?)?
            .bounds()?;
        Some([a, b])
    }

    pub(super) fn rows(&self, mode: Mode, doc: &Document) -> Vec<MeasureRow> {
        if matches!(mode, Mode::Thickness | Mode::Clearance) {
            return self
                .report
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|r| vec![r.row.clone()])
                .unwrap_or_default();
        }
        if mode == Mode::Bounds {
            let Some([lo, hi]) = self.bounds(doc) else {
                return Vec::new();
            };
            return ["Width X", "Depth Y", "Height Z"]
                .into_iter()
                .enumerate()
                .map(|(i, label)| row(label, (hi[i] - lo[i]) as f64))
                .collect();
        }
        let mut rows = smart::readings(self, mode);
        if mode == Mode::Auto
            && let Some(Ok(report)) = &self.report
        {
            rows.insert(0, report.row.clone());
        }
        rows
    }
}

fn row(label: &str, value: f64) -> MeasureRow {
    MeasureRow {
        label: label.to_owned(),
        quantity: Quantity::length(value),
        referenceable: false,
    }
}

impl PrintCadApp {
    pub(crate) fn measure_candidate(&self) -> Option<Reading> {
        if self.display_placements_active() {
            return None;
        }
        let book = &self.session.tools.measurements;
        if let Some(chain) = book.preview()
            && book.hover.cursor == Cursor::of(self)
            && let Some(pick) = chain.last()
            && pick.current(&self.session.document)
        {
            return Some(pick.clone());
        }
        Candidate::new(self, book.hover.cycle, book.mode == Mode::Thickness).resolve()
    }

    pub(crate) fn measure_changed(&mut self) {
        let cursor = Cursor::of(self);
        let tools = &mut self.session.tools;
        let book = &mut tools.measurements;
        book.reset_active();
        book.hover.cursor = cursor;
        if let Some(chain) = &mut tools.measure {
            chain.request(
                book.mode,
                &mut self.kernel_worker,
                &mut tools.gap_token,
                self.session.tab,
            );
            book.remember(chain);
        }
    }

    pub(crate) fn measure_action(&mut self, action: MeasureAction) {
        let tools = &mut self.session.tools;
        let book = &mut tools.measurements;
        if book.repair.is_some()
            && !matches!(
                action,
                MeasureAction::CancelRepair
                    | MeasureAction::Reconnect
                    | MeasureAction::Highlight(_)
                    | MeasureAction::CycleSnap
            )
        {
            return;
        }
        match action {
            MeasureAction::Repair(id) => {
                let Some(saved) = book.history.iter().find(|s| s.id == id && s.stale) else {
                    return;
                };
                let mut trial = saved.chain.clone();
                let mut missing = Vec::new();
                for (i, pick) in trial.picks.iter_mut().enumerate().rev() {
                    if let Some(current) = pick.reattach(&self.session.document) {
                        *pick = current;
                    } else {
                        missing.push(i);
                    }
                }
                let mode = saved.mode;
                book.reset_active();
                book.mode = mode;
                tools.measure = Some(MeasureChain::default());
                if let Some(i) = missing.last() {
                    book.notice = format!(
                        "Replace pick {} at the dashed marker with the same geometry and snap type.",
                        i + 1
                    );
                } else {
                    trial.request(
                        mode,
                        &mut self.kernel_worker,
                        &mut tools.gap_token,
                        self.session.tab,
                    );
                    book.hover.chain = Some(std::mem::take(&mut trial));
                }
                book.repair = Some(PinRepair { id, trial, missing });
            }
            MeasureAction::Reconnect => {
                let Some(r) = &book.repair else { return };
                if !r.missing.is_empty() {
                    return;
                }
                let id = r.id;
                let Some(chain) = book.hover.chain.take() else {
                    return;
                };
                if chain
                    .picks
                    .iter()
                    .any(|p| !p.current(&self.session.document))
                {
                    book.reset_active();
                    book.notice = "Geometry changed. Repair again.".into();
                    return;
                }
                if let Some(saved) = book.saved(id) {
                    saved.before_repair = Some(std::mem::replace(&mut saved.chain, chain));
                    saved.rows.take();
                    saved.stale = false;
                }
                book.reset_active();
            }
            MeasureAction::CancelRepair => book.reset_active(),
            MeasureAction::UndoRepair(id) => {
                if let Some(saved) = book.saved(id)
                    && let Some(old) = saved.before_repair.take()
                {
                    saved.chain = old;
                    saved.stale = true;
                    saved.rows.take();
                    if book.active == Some(id) {
                        self.clear_measure();
                    }
                }
            }
            MeasureAction::Mode(mode) => {
                book.mode = mode;
                self.measure_changed();
            }
            MeasureAction::Precision(n) => book.precision = n.min(9),
            MeasureAction::Heatmap(on) => {
                book.heatmap = on;
                book.map = Map::default();
            }
            MeasureAction::Threshold(n) => {
                if n.is_finite() && n > 0. {
                    book.threshold = n;
                    book.map = Map::default();
                }
            }
            MeasureAction::Highlight(id) => book.highlight = id,
            MeasureAction::Offset(slot, _) if slot >> 62 == 3 => return,
            MeasureAction::Offset(slot, p) if slot >> 62 != 0 => {
                let axis = (slot >> 62) as usize - 1;
                let id = slot & ((1 << 62) - 1);
                let saved = if id == 0 {
                    book.axes[axis] = Some(p);
                    book.active
                } else {
                    Some(id)
                };
                if let Some(h) = saved.and_then(|i| book.saved(i)) {
                    h.axes[axis] = Some(p);
                }
            }
            MeasureAction::Offset(0, p) => {
                book.offset = p;
                if let Some(id) = book.active
                    && let Some(saved) = book.saved(id)
                {
                    saved.offset = p;
                }
            }
            MeasureAction::Offset(id, p) => {
                if let Some(saved) = book.saved(id) {
                    saved.offset = p
                }
            }
            MeasureAction::TogglePins => book.pins_visible = !book.pins_visible,
            MeasureAction::Pin => {
                if let Some(id) = book.active
                    && let Some(saved) = book.saved(id)
                {
                    saved.pinned = true;
                    book.pins_visible = true;
                    self.clear_measure();
                }
            }
            MeasureAction::TogglePin(id) => {
                if let Some(saved) = book.saved(id)
                    && !saved.stale
                {
                    saved.pinned = !saved.pinned;
                    book.pins_visible = true;
                }
            }
            MeasureAction::Delete(id) => {
                book.history.retain(|s| s.id != id);
                if book.active == Some(id) {
                    self.clear_measure();
                }
            }
            MeasureAction::Restore(id) => {
                if let Some(saved) = book.history.iter().find(|s| s.id == id && !s.stale) {
                    if book.analysis.as_ref().is_some_and(|a| a.id == 0) {
                        book.analysis = None;
                    }
                    tools.measure = Some(saved.chain.clone());
                    book.mode = saved.mode;
                    book.offset = saved.offset;
                    book.axes = saved.axes;
                    book.active = Some(id);
                    book.hover = Preview::default();
                    book.map = Map::default();
                    book.notice.clear();
                }
            }
            MeasureAction::CycleSnap => {
                if let Some(repair) = &book.repair {
                    if !repair.missing.is_empty() {
                        book.hover.cycle = book.hover.cycle.wrapping_add(1);
                    }
                    return;
                }
                if book.analysis.as_ref().is_some_and(|a| a.id == 0) {
                    book.analysis = None;
                }
                book.hover.cycle = book.hover.cycle.wrapping_add(1);
                book.hover.due = Some(Instant::now());
                book.hover.job = None;
                book.hover.chain = None;
            }
            MeasureAction::Send(i) | MeasureAction::Parameter(i) | MeasureAction::Reference(i) => {
                self.use_measurement(action, i)
            }
        }
        self.redraw_needed = true;
    }

    pub(crate) fn drive_measurements(&mut self) {
        let doc = &self.session.document;
        let tools = &mut self.session.tools;
        let book = &mut tools.measurements;
        book.follow_printer(self.user_settings.printing.active.min_wall_mm as f32);
        if tools.measure.is_none() && book.history.is_empty() {
            return;
        }
        for saved in &mut book.history {
            if saved.stale || saved.chain.picks.iter().all(|p| p.current(doc)) {
                continue;
            }
            if book.analysis.as_ref().is_some_and(|a| a.id == saved.id) {
                book.analysis = None;
            }
            saved.rows.take();
            if let Some(picks) = saved
                .chain
                .picks
                .iter()
                .map(|p| p.reattach(doc))
                .collect::<Option<Vec<_>>>()
            {
                saved.chain.picks = picks;
                saved.chain.request(
                    saved.mode,
                    &mut self.kernel_worker,
                    &mut tools.gap_token,
                    self.session.tab,
                );
            } else {
                saved.stale = true;
            }
            if book.active == Some(saved.id) {
                tools.measure = Some(if saved.stale {
                    book.notice = "Picked geometry was lost".into();
                    MeasureChain::default()
                } else {
                    saved.chain.clone()
                });
                if saved.stale {
                    book.active = None;
                }
                book.map = Map::default();
                book.hover = Preview::default();
            }
        }
        self.drive_candidate();
        let doc = &self.session.document;
        let tools = &mut self.session.tools;
        let book = &mut tools.measurements;
        if let Some(a) = &book.analysis
            && let Some(answer) = a.job.answer("Measurement stopped")
        {
            let id = a.id;
            self.redraw_needed = true;
            book.analysis = None;
            if id == 0 {
                if let Some(preview) = &mut book.hover.chain {
                    preview.report = Some(answer);
                }
            } else {
                if book.active == Some(id)
                    && let Some(chain) = &mut tools.measure
                {
                    chain.report = Some(answer.clone());
                }
                if let Some(saved) = book.saved(id) {
                    saved.chain.report = Some(answer);
                    saved.rows.take();
                }
            }
        }
        if book.analysis.is_none() {
            let needs = |mode, chain: &MeasureChain| {
                (mode == Mode::Thickness
                    || (mode == Mode::Clearance && chain.pair.is_some())
                    || (mode == Mode::Auto && chain.wall_candidate()))
                    && chain.report.is_none()
                    && !chain.picks.is_empty()
            };
            let next = book
                .history
                .iter_mut()
                .rev()
                .find(|s| !s.stale && needs(s.mode, &s.chain))
                .map(|s| (s.id, s.mode, &mut s.chain))
                .or_else(|| {
                    book.hover
                        .chain
                        .as_mut()
                        .filter(|c| needs(book.mode, c))
                        .map(|c| (0, book.mode, c))
                });
            if let Some((id, mode, chain)) = next {
                match chain.analyze(mode, doc) {
                    Ok(job) => book.analysis = Some(Analysis { id, job }),
                    Err(why) => {
                        chain.report = Some(Err(why));
                        if book.active == Some(id)
                            && let Some(active) = &mut tools.measure
                        {
                            active.report = chain.report.clone();
                        }
                        self.redraw_needed = true;
                    }
                }
            }
        }
        if book.mode == Mode::Thickness
            && book.heatmap
            && let Some(body) = tools
                .measure
                .as_ref()
                .and_then(MeasureChain::last)
                .and_then(Reading::body)
        {
            if let Some(job) = &book.map.running {
                if let Some(answer) = job.answer("Thickness map stopped") {
                    book.map.running = None;
                    book.map.answer = Some(answer);
                }
            } else if book.map.answer.is_none()
                && let Some(target) = Target::new(doc, body)
            {
                let threshold = book.threshold;
                match Job::spawn("measure thickness map", 1, move |_, _| {
                    inspection::heatmap(&target, threshold)
                }) {
                    Ok(job) => book.map.running = Some(job),
                    Err(e) => book.map.answer = Some(Err(e.to_string())),
                }
            }
        }
    }

    fn drive_candidate(&mut self) {
        if self.session.tools.measure.is_none()
            || self.session.tools.measurements.repair.is_some()
            || self.display_placements_active()
        {
            return;
        }
        let cursor = Cursor::of(self);
        let book = &mut self.session.tools.measurements;
        let hover = &mut book.hover;
        if hover.cursor != cursor
            || hover
                .chain
                .as_ref()
                .and_then(MeasureChain::last)
                .is_some_and(|r| !r.current(&self.session.document))
        {
            *hover = Preview {
                due: cursor.as_ref().map(|_| Instant::now() + HOVER_DELAY),
                cursor,
                ..Default::default()
            };
            if book.analysis.as_ref().is_some_and(|a| a.id == 0) {
                book.analysis = None;
            }
        }
        if hover.due.is_some_and(|due| Instant::now() >= due) {
            hover.due = None;
            let cycle = hover.cycle;
            let face_only = book.mode == Mode::Thickness;
            let candidate = Candidate::new(self, cycle, face_only);
            let book = &mut self.session.tools.measurements;
            match Job::spawn("measure preview", 1, move |_, _| {
                candidate.resolve().ok_or("No geometry here".into())
            }) {
                Ok(job) => book.hover.job = Some(job),
                Err(e) => book.notice = e.to_string(),
            }
            return;
        }
        if let Some(job) = &hover.job
            && let Some(answer) = job.answer("Preview stopped")
        {
            hover.job = None;
            if let Ok(pick) = answer
                && pick.current(&self.session.document)
                && let Some(chain) = &self.session.tools.measure
            {
                let mut preview = chain.clone();
                preview.push(pick);
                preview.request(
                    book.mode,
                    &mut self.kernel_worker,
                    &mut self.session.tools.gap_token,
                    self.session.tab,
                );
                hover.chain = Some(preview);
            }
        }
    }
}
