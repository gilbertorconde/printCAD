//! Framing the view: fit to the scene, the selection or an edit session,
//! fly to a standard view, look square at a face. Every fit frames what
//! the view draws, so a hidden body is left out.

use core_document::Document;
use glam::Vec3;

use crate::PrintCadApp;
use orientation_cube::CameraSnapView;
pub(crate) use view_camera::aabb_fit_center_radius;

/// The box `(min, max)` of every body the view draws, in world space:
/// hidden bodies are left out. `None` when nothing is drawn.
pub(crate) fn document_imported_aabb(document: &Document) -> Option<(Vec3, Vec3)> {
    drawn_body_bounds(document)
        .map(|(lo, hi)| (Vec3::from_array(lo), Vec3::from_array(hi)))
        .reduce(|(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
}

/// The bounds of each body the view draws.
pub(crate) fn drawn_body_bounds(
    document: &Document,
) -> impl Iterator<Item = ([f32; 3], [f32; 3])> + '_ {
    document
        .derived()
        .imported_geometries()
        .filter(|(body, _)| document.imported_body_effective_visible(**body))
        .filter_map(|(_, geometry)| geometry.bounds())
}

/// Visible body bounds after inspection poses, without changing the model.
pub(super) fn displayed_body_bounds<'a>(
    document: &'a Document,
    placements: &'a super::display_placements::DisplayPlacements,
    shows: impl Fn(core_document::BodyId) -> bool + 'a,
) -> impl Iterator<Item = ([f32; 3], [f32; 3])> + 'a {
    document
        .derived()
        .imported_geometries()
        .filter(move |(body, _)| shows(**body) && document.imported_body_effective_visible(**body))
        .filter_map(|(body, geometry)| {
            Some(super::display_placements::displayed_bounds(
                document,
                placements,
                *body,
                geometry.bounds()?,
            ))
        })
}

impl PrintCadApp {
    /// Turn the view square to a face of a body, looking at it from
    /// outside, centred on it, keeping the view's up as near as it goes.
    pub(crate) fn look_at_face(&mut self, body: core_document::BodyId, face: u32) {
        let Some(frame) = self
            .session
            .document
            .derived()
            .imported_geometry(body)
            .and_then(|g| crate::app::input::face_frame(&g.mesh, face))
        else {
            return;
        };
        let (centre, normal) = frame;
        let placements = self.current_display_placements();
        let (centre, normal) =
            match super::display_placements::world_delta(&self.session.document, &placements, body)
            {
                Some(delta) => (
                    Vec3::from_array(delta.point(centre.to_array())),
                    Vec3::from_array(delta.direction(normal.to_array())),
                ),
                None => (centre, normal),
            };
        let (forward, up) = self.session.view.camera.view_basis();
        // Looking straight along the view's up, the view's forward is up.
        let up = if up.dot(normal).abs() > 0.99 {
            forward
        } else {
            up
        };
        self.session.view.camera.orient_to_plane(
            centre,
            normal,
            up,
            Some(centre),
            &self.user_settings.camera,
        );
    }

    /// Frame the selected body (else the active one); the whole scene when
    /// neither has geometry.
    pub(crate) fn fit_view_to_selection(&mut self) {
        if self.fit_edit_session() {
            return;
        }
        let body = self
            .session
            .selection
            .body
            .map(core_document::BodyId)
            .or(self.session.active_body_id);
        let placements = self.current_display_placements();
        let aabb = body.and_then(|body| {
            let geometry = self.session.document.derived().imported_geometry(body)?;
            Some(super::display_placements::displayed_bounds(
                &self.session.document,
                &placements,
                body,
                geometry.bounds()?,
            ))
        });
        let Some((mn, mx)) = aabb else {
            self.fit_view_to_scene();
            return;
        };
        let (mn, mx) = (Vec3::from_array(mn), Vec3::from_array(mx));
        let (center, radius) = aabb_fit_center_radius(mn, mx);
        self.session
            .view
            .camera
            .reset_to_fit(center, radius, &self.user_settings.camera);
    }

    /// Frame the camera around the imported geometry (or the default box).
    pub(crate) fn fit_view_to_scene(&mut self) {
        app_log::info("Fit View requested");
        if self.fit_edit_session() {
            return;
        }
        self.frame_scene();
    }

    /// While an edit session holds the view square to its plane, frame
    /// what it edits without turning the view: the edited feature's
    /// geometry, else the bodies, else 50 mm about where the view is.
    /// False when no such session is open.
    fn fit_edit_session(&mut self) -> bool {
        if !self.sketch_editing_active() {
            return false;
        }
        let edited = self
            .registry
            .workbench(&self.session.active_workbench.0)
            .ok()
            .and_then(|wb| wb.editing_feature())
            .and_then(|id| self.registry.feature_geometry(&self.session.document, id))
            .and_then(|geometry| geometry.mesh.bounds())
            .map(|(mn, mx)| (Vec3::from_array(mn), Vec3::from_array(mx)));
        let (center, radius) =
            match edited.or_else(|| document_imported_aabb(&self.session.document)) {
                Some((mn, mx)) => aabb_fit_center_radius(mn, mx),
                None => (self.session.view.camera.focal_point_world(), 50.0),
            };
        self.session.view.camera.fit_keeping_orientation(
            center,
            radius,
            &self.user_settings.camera,
        );
        true
    }

    /// [`Self::fit_view_to_scene`] without the log line.
    pub(crate) fn frame_scene(&mut self) {
        let settings = &self.user_settings.camera;
        let aabb = self.drawn_bodies_aabb();
        // The split view's side pane, with a camera of its own, is framed
        // alike.
        let session = &mut self.session;
        for camera in
            std::iter::once(&mut session.view.camera).chain(session.view.side_camera.as_mut())
        {
            if let Some(aabb) = aabb {
                let (center, radius) = aabb_fit_center_radius(aabb.0, aabb.1);
                camera.reset_to_fit(center, radius, settings);
            } else {
                camera.reset_to_fit(Vec3::ZERO, 50.0, settings);
            }
        }
    }

    /// The box around the bodies as the view draws them: the document's
    /// geometry and, while a feature is edited, its preview's tool, which
    /// stands in for a body that has no built shape yet.
    fn drawn_bodies_aabb(&self) -> Option<(Vec3, Vec3)> {
        let placements = self.current_display_placements();
        let previews = self
            .session
            .builds
            .previews
            .iter()
            .filter(|(body, _)| {
                self.session.tools.temporary.shows(**body)
                    && self
                        .session
                        .document
                        .imported_body_effective_visible(**body)
            })
            .filter_map(|(_, preview)| preview.tool.bounds())
            .map(|(lo, hi)| (Vec3::from_array(lo), Vec3::from_array(hi)));
        displayed_body_bounds(&self.session.document, &placements, |body| {
            self.session.tools.temporary.shows(body)
        })
        .map(|(lo, hi)| (Vec3::from_array(lo), Vec3::from_array(hi)))
        .chain(previews)
        .reduce(|(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
    }

    /// Turn to `view` (the default corner view when `None`) framing what
    /// [`Self::frame_scene`] frames, as one transition.
    pub(crate) fn fly_to_scene(&mut self, view: Option<CameraSnapView>) {
        let (center, radius) = self
            .drawn_bodies_aabb()
            .map_or((Vec3::ZERO, 50.0), |(mn, mx)| {
                aabb_fit_center_radius(mn, mx)
            });
        self.session
            .view
            .camera
            .fly_to_fit(view, center, radius, &self.user_settings.camera);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fit frames what is drawn: a hidden body's box is left out.
    #[test]
    fn the_drawn_bounds_leave_hidden_bodies_out() {
        let mut document = Document::new("Fit");
        let cube = |at: f32| crate::test_support::block([1.0; 3], [at; 3]);
        let near = document.create_body(Some("Near".into()));
        let far = document.create_body(Some("Far".into()));
        document
            .derived_mut()
            .set_imported_geometry(near, crate::test_support::geometry(cube(0.0)));
        document
            .derived_mut()
            .set_imported_geometry(far, crate::test_support::geometry(cube(100.0)));
        assert_eq!(
            document_imported_aabb(&document),
            Some((Vec3::ZERO, Vec3::splat(101.0)))
        );
        let placements = super::super::display_placements::DisplayPlacements::from([
            (
                near,
                core_document::BodyPlacement::new(glam::Quat::IDENTITY, Vec3::X * 30.0),
            ),
            (
                far,
                core_document::BodyPlacement::new(glam::Quat::IDENTITY, Vec3::Y * 200.0),
            ),
        ]);
        let displayed =
            || displayed_body_bounds(&document, &placements, |_| true).collect::<Vec<_>>();
        assert!(displayed().contains(&([30.0, 0.0, 0.0], [31.0, 1.0, 1.0])));
        assert!(displayed().contains(&([100.0, 300.0, 100.0], [101.0, 301.0, 101.0])));
        assert_eq!(
            displayed_body_bounds(&document, &placements, |id| id != far).collect::<Vec<_>>(),
            vec![([30.0, 0.0, 0.0], [31.0, 1.0, 1.0])],
        );
        document.set_body_visible(far, false);
        assert_eq!(
            document_imported_aabb(&document),
            Some((Vec3::ZERO, Vec3::ONE))
        );
        assert_eq!(
            displayed_body_bounds(&document, &placements, |_| true).collect::<Vec<_>>(),
            vec![([30.0, 0.0, 0.0], [31.0, 1.0, 1.0])],
        );
        document.set_body_visible(near, false);
        assert_eq!(document_imported_aabb(&document), None);
        assert_eq!(
            displayed_body_bounds(&document, &placements, |_| true).next(),
            None
        );
    }
}
