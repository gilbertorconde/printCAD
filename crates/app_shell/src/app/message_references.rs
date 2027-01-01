//! Transient highlights of the geometry cited by one assistant message.
use super::{frame::ViewportData, mentions::references, session::DocumentSession};
use crate::{PrintCadApp, contract::ReferenceView};
use assistant::mentions::Mention;
use core_document::{BodyId, ScreenSpaceLabel, ScreenSpaceMark, ScreenSpaceOverlay};
use render_wgpu::{BodySubmission, HighlightState};
use std::sync::Arc;
use uuid::Uuid;

pub(super) struct Highlights {
    pub view: ReferenceView,
    stamp: u64,
    targets: Vec<Paint>,
}
struct Paint {
    slot: Uuid,
    index: usize,
    body: BodyId,
    point: [f32; 3],
    mesh: Option<Arc<kernel_api::TriMesh>>,
    edge: bool,
}
impl Highlights {
    fn resolve(mut view: ReferenceView, s: &DocumentSession, stamp: u64) -> Self {
        let mut targets = Vec::new();
        view.lost.clear();
        for (index, m) in view.mentions.iter().enumerate() {
            let found = references::resolve(&s.document, m);
            view.lost.push(found.as_ref().is_none_or(Vec::is_empty));
            for target in found.into_iter().flatten() {
                let mesh = s
                    .document
                    .derived()
                    .imported_geometry(target.body)
                    .and_then(|g| {
                        if let Some(face) = target.face {
                            super::face_pick::faces_submesh(&g.mesh, |id| id == face).map(Arc::new)
                        } else if let Some(edge) = target.edge {
                            super::edges::outline_where(&g.mesh, false, |id| id == edge)
                                .map(Arc::new)
                        } else if m.kind == "selection" {
                            Some(Arc::clone(&g.mesh))
                        } else {
                            None
                        }
                    });
                targets.push(Paint {
                    slot: Uuid::new_v4(),
                    index,
                    body: target.body,
                    point: target.point,
                    mesh,
                    edge: target.edge.is_some(),
                });
            }
        }
        Self {
            view,
            stamp,
            targets,
        }
    }
}
impl PrintCadApp {
    pub(super) fn show_references(&mut self, chat: String, mentions: Vec<Mention>, focus: usize) {
        if focus >= mentions.len() {
            return;
        }
        let Some(tab) = self
            .agents
            .chats
            .iter()
            .find(|c| c.id == chat)
            .and_then(|c| self.tab_index_of(c.tab))
        else {
            return;
        };
        self.switch_tab(tab);
        let view = ReferenceView {
            chat,
            mentions,
            focus,
            lost: Vec::new(),
        };
        let s = &self.session;
        self.session.tools.references = Some(Box::new(Highlights::resolve(
            view,
            s,
            super::comparison::stamp(&s.document, &s.builds),
        )));
        self.redraw_needed = true;
    }
    pub(super) fn draw_references(
        &mut self,
        data: &mut ViewportData,
        meshes: &mut Vec<BodySubmission>,
    ) {
        let Some(old) = self.session.tools.references.as_ref() else {
            return;
        };
        if !self
            .agents
            .chats
            .iter()
            .any(|c| c.id == old.view.chat && c.tab == self.session.tab)
        {
            self.session.tools.references = None;
            return;
        }
        let s = &self.session;
        if s.tools.print_layout.is_some() {
            return;
        }
        let stamp = super::comparison::stamp(&s.document, &s.builds);
        if stamp != old.stamp {
            let old = self.session.tools.references.take().unwrap();
            self.session.tools.references = Some(Box::new(Highlights::resolve(
                old.view,
                &self.session,
                stamp,
            )));
        }
        let s = &self.session;
        let Some(shown) = s.tools.references.as_ref() else {
            return;
        };
        let mut occupied = Vec::<glam::Vec2>::new();
        for target in &shown.targets {
            if !s.tools.temporary.shows(target.body)
                || !s.document.imported_body_effective_visible(target.body)
            {
                continue;
            }
            let pose = super::display_placements::world_delta(
                &s.document,
                &s.drawn.display_placements,
                target.body,
            );
            let point = pose
                .as_ref()
                .map_or(target.point, |delta| delta.point(target.point));
            let Some((x, y)) = s.view.camera.world_to_viewport(point.into()) else {
                continue;
            };
            let active = target.index == shown.view.focus;
            let color = crate::contract::reference_color(target.index);
            if let Some(mesh) = &target.mesh {
                meshes.push(BodySubmission {
                    id: target.slot,
                    revision: 0,
                    mesh: Arc::clone(mesh),
                    color,
                    opacity: if active { 0.62 } else { 0.32 },
                    highlight: HighlightState::None,
                    scalar: None,
                    is_wireframe: target.edge,
                    pickable: false,
                    on_top: true,
                    edge_color: target.edge.then_some(color),
                    front_only: true,
                    vertex_colors: false,
                    instance: pose.map(|delta| render_wgpu::MeshInstance {
                        key: target.slot,
                        transform: delta.matrix(),
                    }),
                    section: Default::default(),
                });
            }
            let origin = glam::Vec2::new(x, y);
            let mut at = origin + glam::Vec2::new(24., -24.);
            while occupied.iter().any(|other| other.distance(at) < 25.) {
                at.y += 26.;
            }
            occupied.push(at);
            data.overlays.push(ScreenSpaceOverlay::new(
                [x, y],
                at.to_array(),
                color,
                if active { 2.5 } else { 1. },
            ));
            data.marks.push(ScreenSpaceMark::dot(
                [x, y],
                if active { 6. } else { 3.5 },
                color,
            ));
            data.labels.push(
                ScreenSpaceLabel::new(
                    at.to_array(),
                    format!("#{}", target.index + 1),
                    color,
                    if active { 16. } else { 13. },
                )
                .pill(),
            );
        }
    }
}
