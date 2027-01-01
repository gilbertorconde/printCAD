//! Solver examples belong to the displayed shape and never enter the document.
use std::sync::{Arc, mpsc};

use bench_api::{ButtonStyle, NoteKind, Select, Tone, Widget, panel};
use core_document::WorkbenchRuntimeContext;

use crate::solver::motions::{self, Motion, Preview};
use crate::{SketchFeature, SketchWorkbench, verdict::SolverKind};

#[derive(Default)]
pub(crate) struct Examples {
    shape: Option<u64>,
    visible: bool,
    pending: Option<mpsc::Receiver<Vec<Preview>>>,
    ready: Option<Vec<Preview>>,
    index: usize,
}

impl Examples {
    pub fn available(&self) -> bool {
        self.shape.is_some()
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn toggle(&mut self) {
        self.visible = self.available() && !self.visible;
    }
    pub fn selected(&self, shape: u64) -> Option<&Preview> {
        if !self.visible || self.shape != Some(shape) {
            return None;
        }
        self.ready.as_ref()?.get(self.index)
    }
    pub fn choose(&mut self, index: usize) {
        if self.ready.as_ref().is_some_and(|v| index < v.len()) {
            self.index = index;
        }
    }

    fn update(&mut self, ui: &egui::Context, feature: &Arc<SketchFeature>) {
        if !self.visible || self.ready.is_some() {
            return;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(v) => self.ready = Some(v),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.ready = Some(Vec::new()),
            }
            self.pending = None;
            ui.request_repaint();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let feature = Arc::clone(feature);
        let wake = ui.clone();
        let started = std::thread::Builder::new()
            .name("printcad-sketch-motions".into())
            .spawn(move || {
                let examples = motions::previews(&feature.sketch);
                if tx.send(examples).is_ok() {
                    wake.request_repaint();
                }
            });
        if started.is_ok() {
            self.pending = Some(rx);
        } else {
            self.ready = Some(Vec::new());
        }
    }

    pub fn widgets(&self, out: &mut Vec<Widget>) {
        if !self.visible {
            return;
        }
        match self.ready.as_deref() {
            None => out.push(panel::caption(
                "Checking possible movements…",
                Tone::Muted,
                true,
            )),
            Some([]) => out.push(panel::note(
                NoteKind::Info,
                None,
                "No movement verified. A freedom count alone does not identify a legal move.",
            )),
            Some(examples) => {
                let options = examples
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let kind = match p.motion {
                            Motion::Translate { .. } => "Translate",
                            Motion::Rotate { .. } => "Rotate",
                            Motion::Radius { .. } => "Change radius",
                        };
                        format!("{} · {kind}", i + 1)
                    })
                    .collect();
                out.push(
                    Select {
                        id: "motion.show".into(),
                        label: "Motion".into(),
                        options,
                        selected: self.index,
                        enabled: true,
                        ..Default::default()
                    }
                    .into(),
                );
                out.push(panel::caption(
                    "Solved copy · Examples can share a movement.",
                    Tone::Muted,
                    true,
                ));
            }
        }
        out.push(panel::button(
            "motion.hide",
            "Hide motion preview",
            ButtonStyle::Small,
            true,
        ));
    }
}

impl SketchWorkbench {
    pub(crate) fn update_motions(&mut self, ui: &egui::Context, ctx: &WorkbenchRuntimeContext) {
        let Some(feature) = self.frame_sketch(ctx) else {
            self.tab.motions = Examples::default();
            return;
        };
        let shape = self.frame.content(&feature).shape;
        let verdict = self.solver_verdict(&feature);
        let eligible = verdict.dof > 0
            && matches!(
                verdict.kind,
                SolverKind::Under | SolverKind::Redundant | SolverKind::Unanalyzed
            )
            && self
                .frame_displayed(ctx)
                .is_some_and(|f| self.frame.content(&f).shape == shape);
        let key = eligible.then_some(shape);
        if self.tab.motions.shape != key {
            self.tab.motions = Examples {
                shape: key,
                ..Default::default()
            };
        }
        if self.tab.motions.visible && self.tab.motions.ready.is_none() {
            self.tab.motions.update(ui, &feature);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{Circle, GeometryElement, Point, Sketch, SketchPlane, Vec2D};
    use bench_panel::BenchUi;
    use core_document::Document;

    #[test]
    fn motion_preview_stays_out_of_the_document_and_expires_with_the_shape() {
        let mut sketch = Sketch::new("circle");
        let center = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(3., 4.))));
        sketch.add_geometry(GeometryElement::Circle(Circle::new(center, 5.)));
        let mut doc = Document::new("test");
        let id = doc
            .add_feature(
                SketchFeature::new(sketch, SketchPlane::xy()),
                "circle".into(),
            )
            .unwrap();
        let revision = doc.mutation_seq();
        let mut wb = SketchWorkbench::default();
        let mut ctx =
            WorkbenchRuntimeContext::new(&mut doc, [0., 0., 30.], [0.; 3], (0, 0, 800, 600));
        ctx.active_document_object = Some(id);
        wb.tab.active_sketch_id = Some(id);
        let ui = egui::Context::default();
        wb.update_motions(&ui, &ctx);
        let original = wb.frame_sketch(&ctx).unwrap();
        let shape = wb.frame.content(&original).shape;
        wb.toggle_status();
        wb.update_motions(&ui, &ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while wb.tab.motions.ready.is_none() {
            assert!(
                std::time::Instant::now() < until,
                "preview worker did not answer"
            );
            std::thread::yield_now();
            wb.update_motions(&ui, &ctx);
        }
        let preview = wb.tab.motions.selected(shape).unwrap();
        assert_ne!(preview.sketch, original.sketch);
        assert!(crate::solver::holds(&preview.sketch));
        assert_eq!(ctx.document.mutation_seq(), revision);
        assert_eq!(wb.frame_sketch(&ctx).unwrap().sketch, original.sketch);
        wb.toggle_status();
        assert!(wb.tab.motions.selected(shape).is_none());
        wb.toggle_status();
        let mut changed = (*original).clone();
        changed
            .sketch
            .add_geometry(GeometryElement::Point(Point::new(Vec2D::new(8., 9.))));
        wb.store_solved(&mut ctx, changed, None);
        let now = wb.frame_sketch(&ctx).unwrap();
        assert!(
            wb.tab
                .motions
                .selected(wb.frame.content(&now).shape)
                .is_none()
        );
        wb.update_motions(&ui, &ctx);
        assert!(!wb.tab.motions.visible());
    }
}
