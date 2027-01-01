//! Compare in part coordinates, just as Print layout does. Only the print
//! rest is committed; neither a comparison nor a choice moves a body.
use super::session::DocumentSession;
use crate::{
    PrintCadApp,
    contract::{BodyEdit, OrientationAction, OrientationView, PrintOn},
};
use core_document::{BodyId, FaceKey, PrintRest, jobs::Job};
use doc_render::print_layout::orientations::{self, Candidate};
use kernel_api::TriMesh;
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(super) struct Comparison {
    pub(super) view: OrientationView,
    mesh: Weak<TriMesh>,
    layer: f64,
    job: Option<Job<Vec<Candidate>>>,
    chosen: Vec<PrintRest>,
}

fn available(tab: &DocumentSession, body: BodyId) -> Option<Arc<TriMesh>> {
    if !tab.builds.quiet()
        || tab.builds.previews.contains_key(&body)
        || !tab.document.imported_body_effective_visible(body)
    {
        return None;
    }
    tab.document
        .derived()
        .local_geometry(body)
        .map(|(m, _)| m)
        .filter(|m| !m.indices.is_empty())
}

impl Comparison {
    fn current(&self, tab: &DocumentSession, layer: f64) -> bool {
        self.layer == layer
            && self
                .view
                .part
                .and_then(|id| available(tab, id))
                .is_some_and(|mesh| Arc::as_ptr(&mesh) == self.mesh.as_ptr())
    }
    fn clear(&mut self, why: String) {
        self.view.rows.clear();
        self.view.pending = false;
        self.job = None;
        self.view.message = Some(why);
    }
    fn compare(&mut self, app: &PrintCadApp, custom: Option<[f64; 3]>) -> Result<(), String> {
        let tab = &app.session;
        let doc = &tab.document;
        let id = if custom.is_some() {
            self.view.part
        } else {
            tab.selection
                .body
                .map(BodyId)
                .or(tab.active_body_id)
                .or_else(|| {
                    let mut ids = doc
                        .bodies()
                        .iter()
                        .map(|b| b.id)
                        .filter(|&id| available(tab, id).is_some());
                    ids.next().filter(|_| ids.next().is_none())
                })
        }
        .ok_or("Select a body or flat face and choose Compare selection.")?;
        let mesh = available(tab, id).ok_or("Finish building and select a visible part.")?;
        if self.view.part != Some(id) || Arc::as_ptr(&mesh) != self.mesh.as_ptr() {
            self.chosen.clear();
        }
        self.view.part = Some(id);
        self.view.name = doc.body(id).ok_or("Select a body.")?.name.clone();
        self.mesh = Arc::downgrade(&mesh);
        self.layer = app.user_settings.printing.active.layer_mm;
        if let Some(v) = custom {
            let choice = PrintRest::direction(v).ok_or("Enter a nonzero down vector.")?;
            self.view.custom = v;
            if !self.chosen.contains(&choice) {
                self.chosen.push(choice);
            }
        } else {
            for (body, index) in app.picked_face_ids() {
                if body == id {
                    let face = PrintRest::Face(FaceKey::of(&mesh, index));
                    if !self.chosen.contains(&face) {
                        self.chosen.push(face);
                    }
                }
            }
        }
        let mut choices = self.chosen.clone();
        if let Some(current) = doc.body_print_rest(id)
            && !choices.contains(&current)
            && current != PrintRest::AsModelled
        {
            choices.push(current);
        }
        let layer = self.layer;
        self.job = Some(
            Job::spawn("compare print orientations", 1, move |_, stop| {
                orientations::compare(&mesh, &kernel_ogeom::QUERIES, &choices, layer, stop)
            })
            .map_err(|e| e.to_string())?,
        );
        self.view.pending = true;
        self.view.rows.clear();
        self.view.message = None;
        Ok(())
    }
}

impl PrintCadApp {
    pub(super) fn orientation_action(&mut self, action: OrientationAction) {
        use OrientationAction::*;
        let mut comparison = self.session.tools.orientations.take().unwrap_or_default();
        match action {
            Close => {
                self.redraw_needed = true;
                return;
            }
            Load(v) => comparison.view.load = v,
            EditDown(v) => comparison.view.custom = v,
            Compare | Custom(_) => {
                let custom = if let Custom(v) = action {
                    Some(v)
                } else {
                    None
                };
                if let Err(why) = comparison.compare(self, custom) {
                    comparison.clear(why);
                }
            }
            Apply(index) => {
                if comparison.current(&self.session, self.user_settings.printing.active.layer_mm)
                    && let Some(part) = comparison.view.part
                    && let Some(row) = comparison.view.rows.get(index)
                {
                    let on = match row.rest {
                        PrintRest::AsModelled => PrintOn::AsModelled,
                        PrintRest::Face(face) => PrintOn::Face(face.index),
                        PrintRest::Direction(down) => PrintOn::Direction(down),
                    };
                    self.apply_body_edit(part, BodyEdit::PrintOn(on));
                } else {
                    comparison
                        .clear("Part or profile changed. Compare the selection again.".into());
                }
            }
        }
        self.session.tools.orientations = Some(comparison);
        self.redraw_needed = true;
    }
    pub(super) fn drive_orientations(&mut self) {
        let tab = &mut self.session;
        let Some(c) = tab.tools.orientations.as_ref() else {
            return;
        };
        if !c.view.pending && c.view.rows.is_empty() {
            return;
        }
        let current = c.current(tab, self.user_settings.printing.active.layer_mm);
        let c = tab.tools.orientations.as_mut().unwrap();
        if !current {
            c.clear("Part or layer height changed. Compare the selection again.".into());
        } else if let Some(answer) = c
            .job
            .as_ref()
            .and_then(|job| job.answer("Orientation check stopped"))
        {
            c.job = None;
            c.view.pending = false;
            match answer {
                Ok(rows) => c.view.rows = rows,
                Err(reason) => {
                    c.chosen.clear();
                    c.clear(reason);
                }
            }
        }
    }
}
