//! Mating faces belong to a tab, not to the transient viewport selection.
mod geometry;
use super::{face_pick::MeshStamp, session::DocumentSession};
use crate::{
    PrintCadApp,
    contract::{FitAction, FitView},
};
use core_document::{BodyId, FaceRef};
use kernel_api::TriMesh;
use render_wgpu::{BodySubmission, HighlightState};
use std::sync::Arc;
use uuid::Uuid;

struct Surface {
    body: BodyId,
    face: FaceRef,
    patch: Arc<TriMesh>,
    stamp: MeshStamp,
}
impl Surface {
    fn selected(tab: &DocumentSession) -> Result<(Self, String), String> {
        let pick = &tab.selection;
        let face = pick
            .face()
            .ok_or("Select a mating face in the view first.")?;
        let highlight = pick
            .face_highlight
            .as_ref()
            .filter(|h| Some(h.body) == pick.body)
            .ok_or("Pick a face on a finished solid.")?;
        let body = BodyId(highlight.body);
        let doc = &tab.document;
        let geometry = doc
            .derived()
            .imported_geometry(body)
            .ok_or("The selected body is not built.")?;
        if !tab.builds.quiet()
            || tab.builds.previews.contains_key(&body)
            || !doc.imported_body_effective_visible(body)
        {
            return Err("Finish the edit and pick a visible face.".into());
        }
        let index = highlight
            .face
            .ok_or("Select a plane or cylinder with an exact surface.")?;
        if !matches!(
            face.surface,
            Some(kernel_api::FaceSurface::Plane { .. } | kernel_api::FaceSurface::Cylinder { .. })
        ) || geometry.mesh.face_surfaces.get(index as usize) != face.surface.as_ref()
        {
            return Err("Pick a current planar or cylindrical face.".into());
        }
        let name = &doc.body(body).ok_or("The body is missing.")?.name;
        Ok((
            Self {
                body,
                face,
                patch: highlight.mesh.clone(),
                stamp: MeshStamp::of(&geometry.mesh, geometry.revision),
            },
            format!("{name} · Face {}", index + 1),
        ))
    }
    fn current(&self, tab: &DocumentSession) -> bool {
        tab.document.imported_body_effective_visible(self.body)
            && !tab.builds.previews.contains_key(&self.body)
            && tab
                .document
                .derived()
                .imported_geometry(self.body)
                .is_some_and(|g| self.stamp == MeshStamp::of(&g.mesh, g.revision))
    }
}

#[derive(Default)]
pub(super) struct Assistant {
    pub(super) view: FitView,
    first: Option<Surface>,
    second: Option<Surface>,
    measured: Option<geometry::Measurement>,
    ghost: Option<(Uuid, Arc<TriMesh>, [f64; 2])>,
}
impl Assistant {
    fn hide(&mut self) {
        self.ghost = None;
        self.view.preview = false;
    }
    fn reset(&mut self) {
        let kind = self.view.kind;
        *self = Self::default();
        self.view.kind = kind;
    }
    fn current(&self, tab: &DocumentSession) -> bool {
        self.first
            .iter()
            .chain(&self.second)
            .all(|s| s.current(tab))
    }
    fn change(
        &mut self,
        tab: &DocumentSession,
        action: FitAction,
        profile: &settings::PrintProfile,
    ) -> Result<(), String> {
        self.view.message = None;
        self.hide();
        if !self.current(tab) {
            self.reset();
            return Err("The geometry changed. Pick the faces again.".into());
        }
        match action {
            FitAction::UseFirst => {
                let (surface, name) = Surface::selected(tab)?;
                self.reset();
                self.first = Some(surface);
                self.view.first = Some(name);
            }
            FitAction::UseSecond => {
                let a = self.first.as_ref().ok_or("Set face A first.")?;
                self.second = None;
                self.view.second = None;
                self.measured = None;
                self.view.reading = None;
                let (b, name) = Surface::selected(tab)?;
                let result = geometry::measure(&a.face, &a.patch, &b.face, &b.patch)?;
                self.view.reading = Some((result.kind, result.gap));
                self.measured = Some(result);
                self.second = Some(b);
                self.view.second = Some(name);
            }
            FitAction::Kind(kind) => self.view.kind = kind,
            FitAction::Preview => {
                let range = profile
                    .fit_range(self.view.kind)
                    .ok_or("Calibrate this fit first.")?;
                let b = self.second.as_ref().ok_or("Set face B first.")?;
                let result = self.measured.as_ref().ok_or("Measure a pair first.")?;
                let mesh = result.preview(&b.patch, range[0].midpoint(range[1]))?;
                self.ghost = Some((Uuid::new_v4(), Arc::new(mesh), range));
                self.view.preview = true;
            }
            FitAction::Reset => self.reset(),
            FitAction::Open | FitAction::Hide | FitAction::Close => {}
        }
        Ok(())
    }
    pub(crate) fn draw(
        &self,
        meshes: &mut Vec<BodySubmission>,
        owners: &mut Vec<(Uuid, Uuid)>,
        color: [f32; 3],
    ) {
        let (Some((id, mesh, _)), Some(b)) = (&self.ghost, &self.second) else {
            return;
        };
        owners.push((*id, b.body.0));
        meshes.push(BodySubmission {
            id: *id,
            mesh: mesh.clone(),
            revision: 0,
            color,
            opacity: 0.55,
            highlight: HighlightState::None,
            scalar: None,
            is_wireframe: false,
            pickable: false,
            on_top: true,
            edge_color: None,
            front_only: false,
            vertex_colors: false,
            instance: None,
            section: Default::default(),
        });
    }
}
impl PrintCadApp {
    pub(super) fn fit_action(&mut self, action: FitAction) {
        let tab = &mut self.session;
        if matches!(action, FitAction::Close) {
            tab.tools.fit = None;
        } else {
            let mut fit = tab.tools.fit.take().unwrap_or_default();
            if let Err(reason) = fit.change(tab, action, &self.user_settings.printing.active) {
                fit.view.message = Some(reason);
            }
            tab.tools.fit = Some(fit);
        }
        self.redraw_needed = true;
    }
    pub(super) fn drive_fit(&mut self) {
        let tab = &mut self.session;
        let Some(fit) = tab.tools.fit.as_ref() else {
            return;
        };
        if !fit.current(tab) {
            let fit = tab.tools.fit.as_mut().unwrap();
            fit.reset();
            fit.view.message = Some("The geometry changed. Pick the faces again.".into());
        } else if let Some((_, _, range)) = &fit.ghost
            && self.user_settings.printing.active.fit_range(fit.view.kind) != Some(*range)
        {
            tab.tools.fit.as_mut().unwrap().hide();
        }
    }
}
