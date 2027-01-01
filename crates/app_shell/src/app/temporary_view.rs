//! Presentation-only filters, layered over the document's visibility and isolation.
use super::measure::inspection::{self, Target};
use crate::PrintCadApp;
use core_document::{BodyId, Document, jobs::Job};
use std::{
    collections::HashSet,
    hash::{Hash, Hasher},
    sync::atomic::{AtomicBool, Ordering},
};
use winit::keyboard::PhysicalKey;

#[derive(Default)]
pub(crate) struct TemporaryView {
    peek: Option<(PhysicalKey, BodyId)>,
    focus: Option<Box<Focus>>,
}
struct Focus {
    stamp: u64,
    job: Option<Job<HashSet<BodyId>>>,
    kept: Option<HashSet<BodyId>>,
    label: String,
}
impl TemporaryView {
    pub(crate) fn shows(&self, id: BodyId) -> bool {
        self.peek.is_none_or(|(_, body)| body != id)
            && self
                .focus
                .as_ref()
                .and_then(|f| f.kept.as_ref())
                .is_none_or(|set| set.contains(&id))
    }
    pub(crate) fn active(&self) -> bool {
        self.peek.is_some() || self.focus.is_some()
    }
    pub(crate) fn label(&self) -> Option<&str> {
        self.focus.as_ref().map(|f| f.label.as_str())
    }
    pub(crate) fn busy(&self) -> bool {
        self.focus.as_ref().is_some_and(|f| f.job.is_some())
    }
}

fn stamp(doc: &Document) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    doc.id().hash(&mut h);
    doc.mutation_seq().hash(&mut h);
    doc.isolation().hash(&mut h);
    for (id, g) in doc.derived().imported_geometries() {
        id.hash(&mut h);
        g.revision.hash(&mut h);
        std::sync::Arc::as_ptr(&g.mesh).hash(&mut h);
    }
    h.finish()
}

struct Part {
    id: BodyId,
    bounds: ([f32; 3], [f32; 3]),
    target: Target,
}
fn contacts(
    parts: &[Part],
    seeds: &HashSet<BodyId>,
    stop: &AtomicBool,
) -> Result<HashSet<BodyId>, String> {
    let mut kept = seeds.clone();
    for a in parts.iter().filter(|p| seeds.contains(&p.id)) {
        for b in parts {
            if stop.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            if kept.contains(&b.id)
                || (0..3).any(|i| {
                    a.bounds.0[i] > b.bounds.1[i] + 1e-5 || b.bounds.0[i] > a.bounds.1[i] + 1e-5
                })
            {
                continue;
            }
            let (gap, _, _, _) = inspection::clearance(&a.target, &b.target)?;
            if gap <= 1e-5 {
                kept.insert(b.id);
            }
        }
    }
    Ok(kept)
}

impl PrintCadApp {
    fn visibility_changed(&mut self) {
        self.session.hover = Default::default();
        self.redraw_needed = true;
        let vp = self.session.view.camera.viewport_info();
        let pixel = self
            .input
            .cursor_in_viewport
            .map(|(x, y)| (vp.0 + x, vp.1 + y))
            .or_else(|| {
                let (x, y) = self.input.cursor_in_side?;
                let (left, top, _, _) = self.session.view.side_rect?;
                Some((left as f32 + x, top as f32 + y))
            });
        if let Some((x, y)) = pixel
            && let Some(gfx) = &mut self.gfx
        {
            gfx.renderer.request_pick(x as u32, y as u32);
        }
    }
    pub(crate) fn peek_key(&self) -> Option<PhysicalKey> {
        self.session.tools.temporary.peek.map(|p| p.0)
    }
    pub(crate) fn begin_peek(&mut self, key: PhysicalKey) -> bool {
        let Some(body) = self.session.hover.body.map(BodyId) else {
            return false;
        };
        if self.peek_key().is_some()
            || self.session.tools.print_layout.is_some()
            || !self.session.tools.temporary.shows(body)
            || self
                .session
                .document
                .derived()
                .imported_geometry(body)
                .is_none()
        {
            return false;
        }
        self.session.tools.temporary.peek = Some((key, body));
        self.visibility_changed();
        true
    }
    pub(crate) fn end_peek(&mut self, key: Option<PhysicalKey>) -> bool {
        if self.peek_key().is_none() || key.is_some_and(|k| Some(k) != self.peek_key()) {
            return false;
        }
        self.session.tools.temporary.peek = None;
        self.visibility_changed();
        true
    }
    pub(crate) fn leave_temporary_view(&mut self) -> bool {
        if self.session.tools.temporary.focus.take().is_none() {
            return false;
        }
        self.visibility_changed();
        true
    }
    pub(super) fn focus_parts(&mut self, touching: bool) {
        let doc = &self.session.document;
        let seeds: Vec<_> = self
            .bodies_to_isolate()
            .into_iter()
            .filter(|id| {
                doc.imported_body_effective_visible(*id)
                    && doc.derived().imported_geometry(*id).is_some()
            })
            .collect();
        if seeds.is_empty() {
            app_log::warn("Select a visible part first");
            return;
        }
        if !self.session.builds.quiet() || self.session.tools.print_layout.is_some() {
            app_log::warn("Finish the layout or rebuild before isolating parts");
            return;
        }
        let mut focus = Focus {
            stamp: stamp(doc),
            job: None,
            kept: None,
            label: "Checking touching parts…".into(),
        };
        if touching {
            let parts: Vec<_> = doc
                .derived()
                .imported_geometries()
                .filter(|(id, _)| doc.imported_body_effective_visible(**id))
                .filter_map(|(&id, g)| {
                    Some(Part {
                        id,
                        bounds: g.bounds()?,
                        target: Target::new(doc, id)?,
                    })
                })
                .collect();
            let seeds = seeds.into_iter().collect();
            match Job::spawn("touching parts", 1, move |_, stop| {
                contacts(&parts, &seeds, stop)
            }) {
                Ok(job) => focus.job = Some(job),
                Err(e) => {
                    app_log::warn(format!("Could not check touching parts: {e}"));
                    return;
                }
            }
        } else {
            let kept: HashSet<_> = self
                .registry
                .connected_bodies(doc, &seeds)
                .into_iter()
                .filter(|id| doc.imported_body_effective_visible(*id))
                .collect();
            focus.label = format!("Connected · {} visible · export unchanged", kept.len());
            focus.kept = Some(kept);
        }
        self.session.tools.temporary.focus = Some(Box::new(focus));
        self.visibility_changed();
    }
    pub(super) fn drive_temporary_view(&mut self) {
        let Some(focus) = &mut self.session.tools.temporary.focus else {
            return;
        };
        if stamp(&self.session.document) != focus.stamp || self.session.tools.print_layout_shown {
            self.leave_temporary_view();
            return;
        }
        if let Some(result) = focus
            .job
            .as_ref()
            .and_then(|job| job.answer("Contact check stopped"))
        {
            focus.job = None;
            match result {
                Ok(kept) => {
                    focus.label = format!("Touching · {} visible · export unchanged", kept.len());
                    focus.kept = Some(kept);
                }
                Err(why) => {
                    app_log::warn(format!("Could not check touching parts: {why}"));
                    self.session.tools.temporary.focus = None;
                }
            }
            self.visibility_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_api::TriMesh;
    #[test]
    fn held_peek_and_focus_do_not_change_isolation_or_export_scope() {
        let mut doc = Document::new("View");
        let mesh = TriMesh {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let ids = ["A", "B", "C"].map(|name| doc.create_mesh_body(name.into(), &mesh).unwrap());
        let [a, b, c] = ids;
        doc.set_body_visible(c, false);
        doc.set_isolation(Some(vec![a, b]));
        let mut view = TemporaryView {
            focus: Some(Box::new(Focus {
                stamp: stamp(&doc),
                job: None,
                kept: Some([a].into()),
                label: String::new(),
            })),
            peek: Some((winit::keyboard::KeyCode::KeyH.into(), a)),
        };
        let visible = |v: &TemporaryView| {
            ids.into_iter()
                .filter(|id| v.shows(*id) && doc.imported_body_effective_visible(*id))
                .collect::<Vec<_>>()
        };
        assert!(visible(&view).is_empty());
        let bodies =
            doc_export::bodies_to_export(&doc, |id| doc.imported_body_effective_visible(id), false);
        assert_eq!(bodies.iter().map(|b| b.body).collect::<Vec<_>>(), [a, b]);
        view.peek = None;
        assert_eq!(visible(&view), [a]);
        view.focus = None;
        assert_eq!(visible(&view), [a, b]);
    }
    #[test]
    fn coincident_bounding_boxes_are_not_contact() {
        let mut doc = Document::new("View");
        let parts: Vec<_> = [0., 1.1, 1.]
            .into_iter()
            .map(|x| {
                let mesh = TriMesh {
                    positions: vec![[x, 0., 0.], [x + 1., 0., 0.], [x, 1., 0.]],
                    indices: vec![0, 1, 2],
                    ..Default::default()
                };
                let id = doc.create_mesh_body("Part".into(), &mesh).unwrap();
                Part {
                    id,
                    bounds: ([0.; 3], [3.; 3]),
                    target: Target::new(&doc, id).unwrap(),
                }
            })
            .collect();
        let kept = contacts(&parts, &[parts[0].id].into(), &AtomicBool::new(false)).unwrap();
        assert_eq!(kept, HashSet::from([parts[0].id, parts[2].id]));
    }
}
