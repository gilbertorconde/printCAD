//! Transfer the original quantity, not the rounded label the user sees.
use core_document::{
    Document,
    reference::{self, Kind, Source},
};

use super::{
    MeasureChain, Reading,
    picks::{Origin, Snap},
};
use crate::{PrintCadApp, contract::MeasureAction};

impl Reading {
    fn reference_source(&self, doc: &Document) -> Option<Source> {
        let source = self.source.as_ref()?;
        if source.snap != Snap::Geometry || !self.current(doc) {
            return None;
        }
        match source.origin {
            Origin::Face(Some(key)) => Source::face(doc, source.body, key.index, self.pick.point()),
            Origin::Edge(hit) => Source::edge(doc, source.body, hit.edge, self.pick.point()),
            Origin::Face(None) => None,
        }
    }
}

impl MeasureChain {
    pub(super) fn reference_kind(&self, label: &str) -> Option<Kind> {
        let (last, label) = self.row_pick(label)?;
        let eligible = |p: &Reading| {
            p.source.as_ref().is_some_and(|s| {
                s.snap == Snap::Geometry
                    && match s.origin {
                        Origin::Face(Some(key)) => key.name != 0,
                        Origin::Edge(hit) => !hit.faces.contains(&0),
                        Origin::Face(None) => false,
                    }
            })
        };
        if matches!(label, "Total length" | "Perimeter") {
            return self
                .picks
                .iter()
                .all(|p| eligible(p) && matches!(p.pick, super::MeasurePick::Edge { .. }))
                .then_some(Kind::Length);
        }
        if !eligible(last) {
            return None;
        }
        match label {
            "Length" => Some(Kind::Length),
            "Cone angle" => Some(Kind::ConeAngle),
            "Half angle" => Some(Kind::HalfAngle),
            "Major radius" => Some(Kind::MajorRadius),
            "Minor radius" => Some(Kind::MinorRadius),
            "Tube diameter" => Some(Kind::TubeDiameter),
            "Radius" => Some(Kind::Radius),
            "Diameter" => Some(Kind::Diameter),
            _ => {
                let [a, _] = self.pair?;
                let first = &self.picks[a];
                if !eligible(first) {
                    return None;
                }
                match label {
                    "Plane separation" => Some(Kind::PlaneSeparation),
                    "Axis distance" => Some(Kind::AxisDistance),
                    "Center distance" => Some(Kind::CenterDistance),
                    "Angle" | "Angle to plane" => Some(Kind::Angle),
                    _ => None,
                }
            }
        }
    }

    pub(super) fn row_pick<'a>(&self, label: &'a str) -> Option<(&Reading, &'a str)> {
        if let Some((n, kind)) = label.split_once(" · ") {
            return Some((
                self.picks.get(n.parse::<usize>().ok()?.checked_sub(1)?)?,
                kind,
            ));
        }
        Some((self.last()?, label))
    }

    fn create_reference(&self, doc: &mut Document, label: &str) -> Result<String, String> {
        let kind = self
            .reference_kind(label)
            .ok_or("This measurement has no persistent geometric reference")?;
        let get = |p: &Reading| {
            p.reference_source(doc)
                .ok_or("The picked geometry cannot be identified reliably")
        };
        if matches!(label, "Total length" | "Perimeter") {
            let sources = self.picks.iter().map(get).collect::<Result<Vec<_>, _>>()?;
            return reference::create(doc, &sources, kind);
        }
        let last = get(self.row_pick(label).ok_or("Pick geometry first")?.0)?;
        if !matches!(
            kind,
            Kind::PlaneSeparation | Kind::AxisDistance | Kind::CenterDistance | Kind::Angle
        ) {
            reference::create(doc, &[last], kind)
        } else {
            let [a, _] = self.pair.ok_or("Pick two parts")?;
            let first = get(&self.picks[a])?;
            reference::create(doc, &[first, last], kind)
        }
    }
}

impl PrintCadApp {
    pub(super) fn use_measurement(&mut self, action: MeasureAction, i: usize) {
        let tools = &self.session.tools;
        let Some(chain) = &tools.measure else { return };
        if tools.measurements.preview().is_some() {
            return;
        }
        let doc = &mut self.session.document;
        let Some(row) = chain.rows(tools.measurements.mode, doc).into_iter().nth(i) else {
            return;
        };
        let result = match action {
            MeasureAction::Parameter(_) => reference::parameter(doc, row.quantity),
            MeasureAction::Reference(_) => chain.create_reference(doc, &row.label),
            MeasureAction::Send(_) => {
                if let Some(gfx) = &self.gfx {
                    self.session.tools.measurements.notice =
                        match gfx.ui_layer.send_measure(row.quantity) {
                            Ok(()) => "Sent to numeric field".into(),
                            Err(why) => why,
                        };
                }
                return;
            }
            _ => return,
        };
        let notice = match result {
            Ok(name) => {
                self.session.journal.label_next("Use measurement");
                self.close_gesture();
                if let Some(gfx) = &self.gfx {
                    gfx.ui_layer.copy_text(name.clone());
                }
                format!("Created {name} · formula reference copied")
            }
            Err(why) => why,
        };
        app_log::info(notice.clone());
        self.session.tools.measurements.notice = notice;
    }
}
