//! Select similar keeps one tab's proposed picks separate from the live ones.

mod matching;

use std::collections::HashSet;
use std::sync::{Arc, mpsc};

use core_document::BodyId;
use kernel_api::{EdgeKind, FaceSurface, TriMesh};
use uuid::Uuid;

use super::face_pick::{MeshStamp, picked_faces};
use super::session::DocumentSession;
use crate::PrintCadApp;
use crate::contract::{
    SimilarAction as Action, SimilarKind as Kind, SimilarRow, SimilarSeed, SimilarView,
};
use matching::Matches;

pub(super) struct Preview {
    pub(super) view: SimilarView,
    body: BodyId,
    seed: u32,
    stamp: MeshStamp,
    seq: u64,
    pending: Option<mpsc::Receiver<Result<Matches, String>>>,
    matches: Option<Matches>,
    groups: Vec<Vec<u32>>,
    excluded: HashSet<u32>,
    included: Option<Paint>,
    hovered: Option<Paint>,
}

struct Paint {
    mesh: Arc<TriMesh>,
    revision: u64,
}

fn parts(seed: SimilarSeed) -> (bool, u32) {
    match seed {
        SimilarSeed::Face(id) => (false, id),
        SimilarSeed::Edge(id) => (true, id),
    }
}

pub(super) fn available(tab: &DocumentSession, body: BodyId, seed: SimilarSeed) -> bool {
    let doc = &tab.document;
    let Some(g) = doc.derived().imported_geometry(body) else {
        return false;
    };
    let (edge, id) = parts(seed);
    if tab.builds.previews.contains_key(&body) {
        return false;
    }
    kinds(
        &g.mesh,
        doc.derived().imported_brep_blob(body).is_some(),
        edge,
        id,
    )
    .next()
    .is_some()
}

fn kinds(mesh: &TriMesh, solid: bool, edge: bool, seed: u32) -> impl Iterator<Item = Kind> {
    let mut choices = [None; 3];
    if edge {
        if let Some(curve) = mesh.edge_curve(seed) {
            if matches!(curve.kind, EdgeKind::Circle { .. }) {
                choices[0] = Some(Kind::Radius);
            }
            choices[1] = Some(Kind::Length);
        }
    } else if let Some(surface) = mesh.face_surfaces.get(seed as usize) {
        choices[0] = match surface {
            FaceSurface::Plane { .. } => Some(Kind::Parallel),
            FaceSurface::Cylinder { .. }
            | FaceSurface::Sphere { .. }
            | FaceSurface::Torus { .. } => Some(Kind::Radius),
            _ => None,
        };
        if solid {
            if matches!(
                surface,
                FaceSurface::Cylinder { .. } | FaceSurface::Cone { .. } | FaceSurface::Plane { .. }
            ) {
                choices[1] = Some(Kind::Holes);
            }
            choices[2] = Some(Kind::Tangent);
        }
    }
    choices.into_iter().flatten()
}

impl Preview {
    pub(super) fn start(
        tab: &DocumentSession,
        body: BodyId,
        edge: bool,
        seed: u32,
    ) -> Option<Box<Self>> {
        let doc = &tab.document;
        let g = doc.derived().imported_geometry(body)?;
        let kinds: Vec<_> = kinds(
            &g.mesh,
            doc.derived().imported_brep_blob(body).is_some(),
            edge,
            seed,
        )
        .collect();
        let kind = *kinds.first()?;
        let mut preview = Box::new(Self {
            view: SimilarView {
                body: doc.body(body)?.name.clone(),
                edge,
                kinds,
                kind,
                tolerance: 0.01,
                rows: Vec::new(),
                error: None,
                hovered: None,
                busy: false,
            },
            body,
            seed,
            stamp: MeshStamp::of(&g.mesh, g.revision),
            seq: doc.mutation_seq(),
            pending: None,
            matches: None,
            groups: Vec::new(),
            excluded: HashSet::new(),
            included: None,
            hovered: None,
        });
        preview.search(tab, kind);
        Some(preview)
    }

    fn valid(&self, tab: &DocumentSession) -> bool {
        let doc = &tab.document;
        self.seq == doc.mutation_seq()
            && doc.imported_body_effective_visible(self.body)
            && doc.body_selectable(self.body)
            && !tab.builds.previews.contains_key(&self.body)
            && doc
                .derived()
                .imported_geometry(self.body)
                .is_some_and(|g| MeshStamp::of(&g.mesh, g.revision) == self.stamp)
    }

    fn search(&mut self, tab: &DocumentSession, kind: Kind) {
        self.view.busy = false;
        self.view.kind = kind;
        self.view.rows.clear();
        self.view.hovered = None;
        self.view.error = None;
        self.hovered = None;
        self.included = None;
        self.excluded.clear();
        self.groups.clear();
        self.matches = None;
        self.pending = None;
        let doc = &tab.document;
        let Some(g) = doc.derived().imported_geometry(self.body) else {
            return;
        };
        let (edge, seed) = (self.view.edge, self.seed);
        if matches!(kind, Kind::Holes | Kind::Tangent) {
            let mesh = Arc::clone(&g.mesh);
            let brep = doc.derived().imported_brep_blob_arc(self.body);
            let (send, recv) = mpsc::channel();
            match app_platform::spawn("select-similar", move || {
                let answer =
                    Matches::new(&mesh, brep.as_ref().map(|b| b.as_slice()), edge, seed, kind);
                let _ = send.send(answer);
            }) {
                Ok(_) => {
                    self.pending = Some(recv);
                    self.view.busy = true;
                }
                Err(e) => self.view.error = Some(e.to_string()),
            }
        } else {
            self.receive(&g.mesh, Matches::new(&g.mesh, None, edge, seed, kind));
        }
    }

    fn receive(&mut self, mesh: &TriMesh, answer: Result<Matches, String>) {
        self.view.busy = false;
        match answer {
            Ok(matches) => {
                self.matches = Some(matches);
                self.filter(mesh);
            }
            Err(error) => self.view.error = Some(error),
        }
    }

    fn filter(&mut self, mesh: &TriMesh) {
        let Some(matches) = &self.matches else { return };
        self.groups = matches.groups(self.view.tolerance);
        self.view.rows = self
            .groups
            .iter()
            .map(|g| SimilarRow {
                id: g[0],
                included: !self.excluded.contains(&g[0]),
            })
            .collect();
        self.view.hovered = None;
        self.hovered = None;
        self.repaint(mesh);
    }

    fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.groups
            .iter()
            .zip(&self.view.rows)
            .filter(|(_, row)| row.included)
            .flat_map(|(g, _)| g.iter().copied())
    }

    fn paint(&self, mesh: &TriMesh, include: impl Fn(u32) -> bool) -> Option<Paint> {
        let part = if self.view.edge {
            super::edges::outline_where(mesh, false, include)
        } else {
            super::face_pick::faces_submesh(mesh, include)
        }?;
        Some(Paint {
            mesh: Arc::new(part),
            revision: core_document::fresh_revision(),
        })
    }

    fn repaint(&mut self, mesh: &TriMesh) {
        let ids: HashSet<_> = self.ids().collect();
        self.included = if ids.is_empty() {
            None
        } else {
            self.paint(mesh, |i| ids.contains(&i))
        };
    }

    pub(super) fn apply(&self, tab: &mut DocumentSession) -> bool {
        if self.included.is_none() || !self.valid(tab) {
            return false;
        }
        let Some(g) = tab.document.derived().imported_geometry(self.body) else {
            return false;
        };
        let ids: Vec<_> = self.ids().collect();
        let body = self.body.0;
        let pick = &mut tab.selection;
        if self.view.edge {
            let Some(edges) = super::edges::edge_hits(&g.mesh, body, &ids) else {
                return false;
            };
            pick.clear_view();
            pick.edges = edges;
        } else {
            let Some(mut faces) = picked_faces(&g.mesh, body, &ids) else {
                return false;
            };
            let Some(last) = faces.pop() else {
                return false;
            };
            pick.clear_view();
            pick.last_face_hit = Some((body, last.face));
            pick.face_highlight = Some(last.highlight);
            pick.earlier_faces = faces;
            pick.reveal_face_maker = true;
        }
        pick.last_edge_click = None;
        pick.body = Some(body);
        app_log::info(format!(
            "Selected {} {}",
            ids.len(),
            if self.view.edge { "edges" } else { "faces" }
        ));
        true
    }

    pub(super) fn draw(
        &self,
        meshes: &mut Vec<render_wgpu::BodySubmission>,
        overlays: &mut Vec<(Uuid, Uuid)>,
        slots: [Uuid; 2],
        colors: [[f32; 3]; 2],
    ) {
        for ((part, id), color) in [self.included.as_ref(), self.hovered.as_ref()]
            .into_iter()
            .zip(slots)
            .zip(colors)
        {
            let Some(part) = part else { continue };
            overlays.push((id, self.body.0));
            meshes.push(render_wgpu::BodySubmission {
                id,
                mesh: Arc::clone(&part.mesh),
                revision: part.revision,
                color,
                opacity: if self.view.edge { 1.0 } else { 0.55 },
                highlight: if id == slots[0] {
                    render_wgpu::HighlightState::SelectedPaint
                } else {
                    render_wgpu::HighlightState::CandidatePaint
                },
                scalar: None,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }
    }
}

impl PrintCadApp {
    pub(super) fn drive_similar(&mut self) {
        let Some(mut preview) = self.session.tools.similar.take() else {
            return;
        };
        if !preview.valid(&self.session) || !self.can_pick_through() || self.session.task_open {
            app_log::info("Select similar closed because the model or tool changed");
            return;
        }
        if let Some(answer) = app_platform::take_answer(&mut preview.pending)
            && let Some(g) = self
                .session
                .document
                .derived()
                .imported_geometry(preview.body)
        {
            preview.receive(
                &g.mesh,
                answer.unwrap_or_else(|_| Err("The geometry query stopped".into())),
            );
        }
        self.session.tools.similar = Some(preview);
    }

    pub(super) fn similar_action(&mut self, action: Action) {
        self.redraw_needed = true;
        if matches!(action, Action::Start) {
            self.expire_candidates();
            let Some(menu) = self.session.viewport_menu.take() else {
                return;
            };
            self.session.hover.through = None;
            if let Some(target) = menu.similar {
                let (edge, seed) = parts(target);
                self.session.tools.similar = Preview::start(&self.session, menu.body, edge, seed);
            }
            return;
        }
        let Some(mut preview) = self.session.tools.similar.take() else {
            return;
        };
        if !preview.valid(&self.session) {
            return;
        }
        let Some(g) = self
            .session
            .document
            .derived()
            .imported_geometry(preview.body)
        else {
            return;
        };
        match action {
            Action::Cancel => return,
            Action::Apply => {
                if preview.apply(&mut self.session) {
                    return;
                }
                app_log::warn("Include at least one valid match before choosing Done");
            }
            Action::Kind(kind)
                if preview.view.kinds.contains(&kind) && kind != preview.view.kind =>
            {
                preview.view.tolerance = 0.01;
                preview.search(&self.session, kind);
            }
            Action::Tolerance(t) if t.is_finite() && t >= 0.0 => {
                preview.view.tolerance = t;
                preview.filter(&g.mesh);
            }
            Action::Include(id, value) => {
                if let Some(row) = preview.view.rows.iter_mut().find(|r| r.id == id) {
                    row.included = value;
                    if value {
                        preview.excluded.remove(&id);
                    } else {
                        preview.excluded.insert(id);
                    }
                    preview.repaint(&g.mesh);
                }
            }
            Action::All(value) => {
                preview.excluded.clear();
                for row in &mut preview.view.rows {
                    row.included = value;
                    if !value {
                        preview.excluded.insert(row.id);
                    }
                }
                preview.repaint(&g.mesh);
            }
            Action::Hover(id) => {
                preview.view.hovered = id;
                preview.hovered = preview
                    .groups
                    .iter()
                    .find(|group| Some(group[0]) == id)
                    .and_then(|group| preview.paint(&g.mesh, |i| group.contains(&i)));
            }
            _ => {}
        }
        self.session.tools.similar = Some(preview);
    }
}
