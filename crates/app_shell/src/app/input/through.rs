//! The viewport and Select other share one ordered stack at a fixed ray.
//! GPU hover keeps tracking the pointer, but never chooses from the stack.

use std::collections::HashMap;
use std::sync::Arc;

use core_document::{BodyId, Document, ViewportPick};
use glam::{Vec2, Vec3};
use kernel_api::TriMesh;
use view_camera::section::Clip;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{Key, NamedKey};

use super::{
    FaceHighlight, HoveredTriangle, MeshStamp, OTHER_PICKS, face_ref_at_pick, face_submesh_by_id,
    ray_meets_box, ray_triangle, surface_word,
};
use crate::PrintCadApp;
use crate::app::edges::{self, SegmentHit};
use crate::contract::{HoverCard, PickFilter, Screen};

#[derive(Clone, Copy)]
enum Target {
    Body,
    Face { id: u32, triangle: HoveredTriangle },
    Edge { id: u32, segment: SegmentHit },
}

#[derive(Clone, Copy)]
struct Hit {
    body: BodyId,
    target: Target,
    point: [f32; 3],
    depth: f32,
}

#[derive(Default)]
struct Hits {
    ordered: Vec<Hit>,
    // A part can hide a candidate even when the filter excludes its faces
    // or the user has turned off picking on the part.
    fronts: HashMap<BodyId, f32>,
}

impl Hits {
    fn cast(
        doc: &Document,
        pick: ViewportPick,
        filter: PickFilter,
        scale: f32,
        in_pane: impl Fn(BodyId) -> bool,
        clip_of: impl Fn(BodyId) -> Option<Clip>,
    ) -> Self {
        let mut hits = Self::default();
        let Some((origin, direction)) =
            core_document::runtime::viewport_to_ray(pick.view_proj, pick.viewport, pick.cursor)
        else {
            return hits;
        };
        let (eye, ray) = (Vec3::from(origin), Vec3::from(direction));
        let cursor = Vec2::new(pick.cursor.0, pick.cursor.1);
        let project =
            |p| core_document::runtime::world_to_viewport(pick.view_proj, pick.viewport, p);
        let projection = glam::Mat4::from_cols_array_2d(&pick.view_proj);
        let w = projection.row(3);
        let depth = |point: Vec3| (point - eye).dot(ray);
        for (&body, geometry) in doc.derived().imported_geometries() {
            if !in_pane(body)
                || !doc.imported_body_effective_visible(body)
                || doc
                    .get_feature_meta(core_document::FeatureId(body.0))
                    .is_some()
            {
                continue;
            }
            let mesh = &geometry.mesh;
            let bounds = geometry.bounds();
            let selectable = doc.body_selectable(body);
            let clip = clip_of(body);
            let kept = |p: Vec3| {
                let pos = p.extend(1.0);
                let z = projection.row(2).dot(pos);
                z >= 0.0
                    && z <= w.dot(pos)
                    && clip.is_none_or(|plane| view_camera::section::keeps(plane, p))
            };
            let first = hits.ordered.len();
            if bounds.is_none_or(|(lo, hi)| ray_meets_box(eye, ray, lo, hi)) {
                let solid = mesh.faces.len() == mesh.indices.len() / 3 && !doc.is_mesh_body(body);
                let whole = filter == PickFilter::Bodies || (!solid && filter == PickFilter::Any);
                let mut front = f32::INFINITY;
                for (index, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
                    let points = tri.map(|i| Vec3::from(mesh.positions[i as usize]));
                    let Some(t) = ray_triangle(eye, ray, points) else {
                        continue;
                    };
                    let point = eye + t * ray;
                    if !kept(point) {
                        continue;
                    }
                    front = front.min(t);
                    if selectable && solid && filter.faces() {
                        let id = mesh.faces[index];
                        let triangle = HoveredTriangle {
                            index: index as u32,
                            revision: geometry.revision,
                        };
                        let hit = Hit {
                            body,
                            target: Target::Face { id, triangle },
                            point: point.to_array(),
                            depth: t,
                        };
                        match hits.ordered[first..]
                            .iter_mut()
                            .find(|h| matches!(h.target, Target::Face { id: f, .. } if f == id))
                        {
                            Some(old) if t < old.depth => *old = hit,
                            Some(_) => {}
                            None => hits.ordered.push(hit),
                        }
                    }
                }
                if front.is_finite() {
                    hits.fronts.insert(body, front);
                    if selectable && whole {
                        hits.ordered.push(Hit {
                            body,
                            target: Target::Body,
                            point: (eye + front * ray).to_array(),
                            depth: front,
                        });
                    }
                }
            }
            if !selectable
                || !filter.edges()
                || mesh.edges.is_empty()
                || mesh.edge_ids.len() != mesh.edges.len() / 2
            {
                continue;
            }
            let reach = scale
                * if hits.fronts.contains_key(&body) {
                    edges::EDGE_REACH_ON_SURFACE_PT
                } else {
                    edges::EDGE_REACH_PT
                };
            if bounds.is_some_and(|(lo, hi)| !edges::bounds_reach(project, lo, hi, cursor, reach)) {
                continue;
            }
            let projected = |p: [f32; 3]| {
                let (x, y) = project(p)?;
                Some((Vec2::new(x, y), w.dot(Vec3::from(p).extend(1.0))))
            };
            let start = hits.ordered.len();
            edges::segments_near(mesh, projected, depth, cursor, reach, |segment, _| {
                let point = Vec3::from(segment.point);
                if !kept(point) || depth(point) < 0.0 {
                    return;
                }
                let id = mesh.edge_ids[segment.segment];
                let hit = Hit {
                    body,
                    target: Target::Edge { id, segment },
                    point: segment.point,
                    depth: depth(point),
                };
                if let Some(old) = hits.ordered[start..]
                    .iter_mut()
                    .find(|h| matches!(h.target, Target::Edge { id: e, .. } if e == id))
                {
                    if let Target::Edge { segment: prev, .. } = old.target
                        && segment.beats(&prev)
                    {
                        *old = hit;
                    }
                } else {
                    hits.ordered.push(hit);
                }
            });
        }
        hits.ordered.sort_by(|a, b| {
            a.depth
                .total_cmp(&b.depth)
                .then_with(|| {
                    matches!(b.target, Target::Edge { .. })
                        .cmp(&matches!(a.target, Target::Edge { .. }))
                })
                .then_with(|| a.body.0.cmp(&b.body.0))
        });
        hits.ordered.truncate(OTHER_PICKS);
        hits
    }

    fn fades(&self, body: BodyId, hit: Hit) -> bool {
        // An edge can lie just outside the ray, on its own body's far side.
        (hit.body == body && matches!(hit.target, Target::Edge { .. }))
            || self
                .fronts
                .get(&body)
                .is_some_and(|&front| front < hit.depth)
    }
}

impl Hit {
    fn label(self, doc: &Document) -> String {
        let name = doc.body(self.body).map_or("Body", |b| b.name.as_str());
        match self.target {
            Target::Body => format!("{name} · body"),
            Target::Edge { id, .. } => format!("{name} · edge {}", id + 1),
            Target::Face { id, .. } => {
                let kind = doc
                    .derived()
                    .imported_geometry(self.body)
                    .and_then(|g| g.mesh.face_surfaces.get(id as usize).copied())
                    .map_or("face", surface_word);
                format!("{name} · {kind} {}", id + 1)
            }
        }
    }
}

struct Preview {
    index: usize,
    mesh: Arc<TriMesh>,
    revision: u64,
}

pub(crate) struct PickStack {
    pick: ViewportPick,
    side: bool,
    filter: PickFilter,
    clip: Option<Clip>,
    section: Option<view_camera::section::SectionPlane>,
    seq: u64,
    menu: bool,
    hits: Hits,
    stamps: Vec<MeshStamp>,
    preview: Option<Preview>,
}

impl PickStack {
    fn current(&self) -> Option<Hit> {
        Some(self.hits.ordered[self.preview.as_ref()?.index])
    }

    pub(crate) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub(crate) fn fades(&self, body: BodyId) -> bool {
        self.current().is_some_and(|h| self.hits.fades(body, h))
    }

    pub(crate) fn paint(&self) -> Option<(BodyId, &Arc<TriMesh>, u64)> {
        let preview = self.preview.as_ref()?;
        Some((self.current()?.body, &preview.mesh, preview.revision))
    }

    pub(crate) fn card(&self, doc: &Document) -> Option<HoverCard> {
        let hit = self.current()?;
        Some(HoverCard {
            title: format!(
                "{}/{} · {}",
                self.preview.as_ref()?.index + 1,
                self.hits.ordered.len(),
                hit.label(doc)
            ),
            point_mm: hit.point,
        })
    }

    fn preview(&mut self, index: usize, app: &PrintCadApp) -> Option<()> {
        if self.preview.as_ref().is_some_and(|p| p.index == index) {
            return Some(());
        }
        let hit = self.hits.ordered.get(index)?;
        let mesh = &app
            .session
            .document
            .derived()
            .imported_geometry(hit.body)?
            .mesh;
        let mesh = match hit.target {
            Target::Body => Arc::clone(mesh),
            Target::Face { id, .. } => Arc::new(face_submesh_by_id(mesh, id)?),
            Target::Edge { id, .. } => Arc::new(app.edge_outline_mesh(hit.body.0, &[id])?),
        };
        self.preview = Some(Preview {
            index,
            mesh,
            revision: core_document::fresh_revision(),
        });
        Some(())
    }

    fn valid(&self, app: &PrintCadApp) -> bool {
        let doc = &app.session.document;
        let view = &app.session.view;
        let camera = if self.side {
            view.side_camera.as_ref().unwrap_or(&view.camera)
        } else {
            &view.camera
        };
        if !self.menu
            && app.gfx.as_ref().is_some_and(|g| {
                g.ui_layer.pointer_over_floating_ui() || g.ui_layer.wants_keyboard_input()
            })
        {
            return false;
        }
        let vp = camera.viewport_info();
        let viewport = if self.side {
            view.side_rect
        } else {
            Some((vp.0 as u32, vp.1 as u32, vp.2, vp.3))
        };
        self.filter == view.pick_filter
            && app.scene_clip() == self.clip
            && self.section == view.section
            && self.seq == doc.mutation_seq()
            && self.menu == app.session.viewport_menu.is_some()
            && app.can_pick_through()
            && camera.view_projection() == self.pick.view_proj
            && viewport == Some(self.pick.viewport)
            && self
                .hits
                .ordered
                .iter()
                .zip(&self.stamps)
                .all(|(h, stamp)| {
                    doc.imported_body_effective_visible(h.body)
                        && doc.body_selectable(h.body)
                        && app.in_pick_pane(h.body, self.side)
                        && doc
                            .derived()
                            .imported_geometry(h.body)
                            .is_some_and(|g| MeshStamp::of(&g.mesh, g.revision) == *stamp)
                })
    }
}

impl PrintCadApp {
    fn in_pick_pane(&self, body: BodyId, side: bool) -> bool {
        if !self.session.tools.temporary.shows(body) {
            return false;
        }
        self.frame_submission
            .side_pane
            .as_ref()
            .is_some_and(|p| p.bodies.contains(&body.0))
            == side
    }

    pub(in crate::app) fn can_pick_through(&self) -> bool {
        let s = &self.session;
        s.screen == Screen::Workspace
            && !self.display_placements_active()
            && s.tools.similar.is_none()
            && s.tools.measure.is_none()
            && !s.tools.note_tool
            && s.tools.mark_arm.is_none()
            && s.tools.print_layout.is_none()
            && s.view.section_pick.is_none()
            && s.card.is_none()
            && s.bench_menu.is_none()
            && !self.sketch_editing_active()
            && !self.bench_shows_origin_planes()
            && s.active_tool
                .active_ids
                .iter()
                .all(|id| core_document::base_tool_id(id).ends_with(".select"))
    }

    fn pick_view(&self) -> Option<ViewportPick> {
        if self.display_placements_active() {
            return None;
        }
        if let Some(cursor) = self.input.cursor_in_side
            && self.input.cursor_in_viewport.is_none()
        {
            let view = &self.session.view;
            return Some(ViewportPick {
                cursor,
                viewport: view.side_rect?,
                view_proj: view
                    .side_camera
                    .as_ref()
                    .unwrap_or(&view.camera)
                    .view_projection(),
            });
        }
        self.viewport_pick()
    }

    fn pick_hits(&self, pick: ViewportPick, filter: PickFilter) -> Hits {
        Hits::cast(
            &self.session.document,
            pick,
            filter,
            self.pixels_per_point(),
            |id| self.in_pick_pane(id, self.input.cursor_in_side.is_some()),
            |id| self.clip_of(id),
        )
    }

    /// Measure asks for faces regardless of the ordinary selection filter.
    pub(crate) fn faces_under_cursor(
        &self,
    ) -> impl Iterator<Item = (BodyId, [f32; 3], HoveredTriangle)> {
        self.pick_view()
            .map(|pick| self.pick_hits(pick, PickFilter::Faces))
            .unwrap_or_default()
            .ordered
            .into_iter()
            .filter_map(|hit| match hit.target {
                Target::Face { triangle, .. } => Some((hit.body, hit.point, triangle)),
                _ => None,
            })
    }

    fn pick_stack(&self, menu: bool) -> Option<Box<PickStack>> {
        let pick = self.pick_view()?;
        let filter = self.session.view.pick_filter;
        let hits = self.pick_hits(pick, filter);
        if hits.ordered.is_empty() {
            return None;
        }
        let doc = &self.session.document;
        let stamps = hits
            .ordered
            .iter()
            .map(|h| {
                let g = doc.derived().imported_geometry(h.body).unwrap();
                MeshStamp::of(&g.mesh, g.revision)
            })
            .collect();
        Some(Box::new(PickStack {
            pick,
            side: self.input.cursor_in_side.is_some(),
            filter,
            clip: self.scene_clip(),
            section: self.session.view.section.clone(),
            seq: doc.mutation_seq(),
            menu,
            hits,
            stamps,
            preview: None,
        }))
    }

    pub(super) fn similar_seed(&self, body: BodyId) -> Option<crate::contract::SimilarSeed> {
        use crate::contract::SimilarSeed;
        let stack = self.session.hover.through.as_ref()?;
        if self.session.task_open || !stack.menu {
            return None;
        }
        let hit = stack.hits.ordered.first()?;
        if hit.body != body {
            return None;
        }
        let seed = if let Some(edge) = self
            .session
            .hover
            .edge
            .filter(|h| h.body == body.0 && stack.filter.edges())
        {
            SimilarSeed::Edge(edge.edge)
        } else {
            match hit.target {
                Target::Face { id, .. } => SimilarSeed::Face(id),
                Target::Edge { id, .. } => SimilarSeed::Edge(id),
                Target::Body => return None,
            }
        };
        crate::app::similar::available(&self.session, body, seed).then_some(seed)
    }

    pub(super) fn menu_candidates(&mut self, on_body: bool) -> Arc<[String]> {
        self.session.hover.through = if on_body && self.can_pick_through() {
            self.pick_stack(true)
        } else {
            None
        };
        let Some(stack) = &self.session.hover.through else {
            return Arc::default();
        };
        let nearest = stack.hits.ordered[0].depth;
        stack
            .hits
            .ordered
            .iter()
            .map(|h| {
                let name = h.label(&self.session.document);
                let behind = h.depth - nearest;
                if behind < 1e-3 {
                    name
                } else {
                    format!("{name}, {behind:.1} mm behind")
                }
            })
            .collect()
    }

    pub(crate) fn expire_candidates(&mut self) {
        if let Some(stack) = &self.session.hover.through
            && !stack.valid(self)
        {
            if stack.menu {
                self.session.viewport_menu = None;
            }
            self.session.hover.through = None;
        }
    }

    pub(crate) fn preview_other(&mut self, index: Option<usize>) {
        self.expire_candidates();
        let Some(mut stack) = self.session.hover.through.take() else {
            return;
        };
        if stack.menu
            && let Some(menu) = &mut self.session.viewport_menu
        {
            menu.preview = index;
            stack.preview = None;
            if let Some(i) = index
                && stack.preview(i, self).is_none()
            {
                self.session.hover.through = None;
                return;
            }
            self.redraw_needed = true;
        }
        self.session.hover.through = Some(stack);
    }

    pub(crate) fn select_other(&mut self, index: usize, ctrl: bool) {
        let Some(mut stack) = self.session.hover.through.take() else {
            return;
        };
        if !stack.valid(self) || stack.preview(index, self).is_none() {
            return;
        }
        let hit = stack.hits.ordered[index];
        let body = hit.body.0;
        let Some(g) = self.session.document.derived().imported_geometry(hit.body) else {
            return;
        };
        self.session.selection.last_select_click = None;
        self.session.selection.last_edge_click = None;
        self.session.selection.parts = None;
        match hit.target {
            Target::Body => self.box_bodies(std::iter::once(body), ctrl),
            Target::Edge { segment, .. } => {
                if let Some(edge) = segment.edge_hit(&g.mesh, body, true) {
                    self.session.selection.earlier_bodies.clear();
                    self.pick_edge(edge, ctrl);
                }
            }
            Target::Face { id, triangle } => {
                let Some(face) =
                    face_ref_at_pick(&g.mesh, g.revision, Some(triangle), hit.point.into())
                else {
                    return;
                };
                let Some(paint) = stack.preview else { return };
                let highlight = FaceHighlight {
                    body,
                    face: Some(id),
                    mesh: paint.mesh,
                    revision: paint.revision,
                };
                self.session.selection.earlier_bodies.clear();
                if !ctrl {
                    self.session.selection.edges.clear();
                }
                self.pick_face(body, Some(face), Some(highlight), ctrl);
            }
        }
        self.redraw_needed = true;
    }

    pub(super) fn cycle_under_cursor(&mut self, event: &WindowEvent) -> bool {
        let WindowEvent::KeyboardInput { event: key, .. } = event else {
            return false;
        };
        let modifiers = self.input.modifiers;
        if !key.state.is_pressed()
            || key.logical_key != Key::Named(NamedKey::Tab)
            || modifiers.control_key()
            || modifiers.alt_key()
            || modifiers.super_key()
            || self.input.mouse_buttons_down != 0
            || self.session.viewport_menu.is_some()
            || self
                .gfx
                .as_ref()
                .is_some_and(|g| g.ui_layer.wants_keyboard_input())
            || !self.can_pick_through()
            || self.pick_view().is_none()
        {
            return false;
        }
        self.expire_candidates();
        if let Some(mut stack) = self
            .session
            .hover
            .through
            .take()
            .or_else(|| self.pick_stack(false))
        {
            let count = stack.hits.ordered.len();
            let current = stack.preview.as_ref().map_or(0, |p| p.index);
            let next = if modifiers.shift_key() {
                (current + count - 1) % count
            } else {
                (current + 1) % count
            };
            if stack.preview(next, self).is_some() {
                self.session.hover.through = Some(stack);
            }
        }
        if let Some(gfx) = &mut self.gfx {
            gfx.ui_layer.swallow_key(egui::Key::Tab);
        }
        self.redraw_needed = true;
        true
    }

    pub(super) fn through_key(&mut self, event: &WindowEvent) -> bool {
        let WindowEvent::KeyboardInput { event: key, .. } = event else {
            return false;
        };
        let Some(stack) = &self.session.hover.through else {
            return false;
        };
        if !key.state.is_pressed()
            || self
                .gfx
                .as_ref()
                .is_some_and(|g| g.ui_layer.wants_keyboard_input())
        {
            return false;
        }
        let swallowed = match key.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.session.hover.through = None;
                self.session.viewport_menu = None;
                egui::Key::Escape
            }
            Key::Named(NamedKey::Enter) if stack.preview.is_some() => {
                self.commit_preview();
                self.session.viewport_menu = None;
                egui::Key::Enter
            }
            _ => return false,
        };
        if let Some(gfx) = &mut self.gfx {
            gfx.ui_layer.swallow_key(swallowed);
        }
        self.redraw_needed = true;
        true
    }

    fn commit_preview(&mut self) {
        if let Some(stack) = &self.session.hover.through
            && let Some(p) = &stack.preview
        {
            self.select_other(p.index, self.input.modifiers.control_key());
        }
    }

    /// Claim both halves of a preview click. Even if cancelled during the
    /// press, the release must not pick the GPU's front face instead.
    pub(super) fn through_pointer(&mut self, event: &WindowEvent, floating: bool) -> bool {
        let left_release = matches!(
            event,
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Released,
                ..
            }
        );
        if left_release && std::mem::take(&mut self.session.hover.through_pressed) {
            if !floating {
                self.commit_preview();
            }
            self.redraw_needed = true;
            self.session.hover.through = None;
            return true;
        }
        let Some(stack) = &self.session.hover.through else {
            return false;
        };
        if stack.menu {
            return false;
        }
        match event {
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } if !floating => {
                self.session.hover.through_pressed = true;
                return true;
            }
            WindowEvent::CursorMoved { .. } => {
                let threshold =
                    self.user_settings.camera.click_drag_threshold_px * self.pixels_per_point();
                if self.input.cursor_in_side.is_some() == stack.side
                    && self
                        .input
                        .cursor_in_side
                        .or(self.input.cursor_in_viewport)
                        .is_some_and(|p| {
                            Vec2::new(p.0, p.1)
                                .distance(Vec2::new(stack.pick.cursor.0, stack.pick.cursor.1))
                                <= threshold
                        })
                {
                    return false;
                }
            }
            WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::PinchGesture { .. } => {}
            _ => return false,
        }
        self.session.hover.through = None;
        self.redraw_needed = true;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{block, geometry};

    #[test]
    fn visible_crossings_are_filtered_before_cycling_and_fade_only_what_hides_them() {
        // The identity camera looks along +Z. The ray crosses the seam of
        // two triangles on each face and the midpoint of each tagged edge.
        let mut doc = Document::new("parts");
        let mut part = |z| {
            let id = doc.create_body(None);
            let mut mesh = block([1.0, 1.0, 0.125], [-0.5, -0.5, z]);
            mesh.faces = (0..6).flat_map(|i| [i, i]).collect();
            mesh.edges = vec![0, 3, 4, 7];
            mesh.edge_ids = vec![0, 1];
            doc.derived_mut().set_imported_geometry(id, geometry(mesh));
            id
        };
        let rear = part(0.75);
        let hidden = part(0.5);
        let cover = part(0.25);
        let locked = part(0.0625);
        doc.set_body_visible(hidden, false);
        doc.set_body_selectable(locked, false);
        let pick = ViewportPick {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            viewport: (0, 0, 100, 100),
            cursor: (50.0, 50.0),
        };
        let cast = |doc: &Document, filter| {
            Hits::cast(
                doc,
                pick,
                filter,
                1.0,
                |_| true,
                |id| (id == cover).then_some([0.0, 0.0, 1.0, -0.3].into()),
            )
        };
        let faces = cast(&doc, PickFilter::Faces);
        let depths = |hits: &Hits| hits.ordered.iter().map(|h| h.depth).collect::<Vec<_>>();
        assert_eq!(depths(&faces), [0.375, 0.75, 0.875]);
        assert!(matches!(
            faces.ordered[0].target,
            Target::Face { id: 1, .. }
        ));
        let behind = faces.ordered[1];
        assert_eq!(behind.body, rear);
        assert!(faces.fades(cover, behind) && faces.fades(locked, behind));
        assert!(!faces.fades(hidden, behind) && !faces.fades(rear, behind));
        assert!(
            faces.fades(rear, faces.ordered[2]),
            "the back of the same part"
        );
        let edges = cast(&doc, PickFilter::Edges);
        assert_eq!(depths(&edges), [0.375, 0.75, 0.875]);
        assert!(matches!(
            edges.ordered[1].target,
            Target::Edge { id: 0, .. }
        ));
        assert_eq!(depths(&cast(&doc, PickFilter::Bodies)), [0.375, 0.75]);
        doc.set_isolation(Some(vec![rear]));
        assert_eq!(
            depths(&cast(&doc, PickFilter::Any)),
            [0.75, 0.75, 0.875, 0.875]
        );
    }
}
