//! Inspection poses live only in the view: document geometry stays assembled.

use std::collections::HashMap;

use core_document::{BodyId, BodyPlacement, Document};
use glam::Mat4;
use render_wgpu::{BodySubmission, MeshInstance};
use uuid::Uuid;

use crate::PrintCadApp;

pub(super) type DisplayPlacements = HashMap<BodyId, BodyPlacement>;

/// Move geometry already placed in the document into its inspection pose.
pub(super) fn world_delta(
    document: &Document,
    placements: &DisplayPlacements,
    body: BodyId,
) -> Option<BodyPlacement> {
    let displayed = placements.get(&body)?;
    Some(displayed.after(&document.body_placement(body).inverse()))
}

pub(super) fn displayed_bounds(
    document: &Document,
    placements: &DisplayPlacements,
    body: BodyId,
    bounds: ([f32; 3], [f32; 3]),
) -> ([f32; 3], [f32; 3]) {
    match world_delta(document, placements, body) {
        Some(delta) => kernel_api::Aabb::from(bounds)
            .transformed(&delta.matrix())
            .into(),
        None => bounds,
    }
}

/// Keep mesh buffers, colours, revisions and pick ids; only the draw moves.
/// Paints use world meshes while shared meshes already have a local model.
pub(super) fn apply(
    document: &Document,
    placements: &DisplayPlacements,
    overlays: &[(Uuid, Uuid)],
    submissions: &mut [BodySubmission],
) {
    if placements.is_empty() {
        return;
    }
    for submission in submissions {
        let body = if placements.contains_key(&BodyId(submission.id)) {
            BodyId(submission.id)
        } else if let Some((_, body)) = overlays.iter().find(|(slot, _)| *slot == submission.id) {
            BodyId(*body)
        } else {
            continue;
        };
        let Some(delta) = world_delta(document, placements, body) else {
            continue;
        };
        let mut transform = Mat4::from_cols_array_2d(&delta.matrix());
        let key = match submission.instance {
            Some(instance) => {
                transform *= Mat4::from_cols_array_2d(&instance.transform);
                instance.key
            }
            None => submission.id,
        };
        submission.instance = Some(MeshInstance {
            key,
            transform: transform.to_cols_array_2d(),
        });
    }
}

impl PrintCadApp {
    pub(super) fn current_display_placements(&self) -> DisplayPlacements {
        if self.session.tools.print_layout.is_some() {
            return DisplayPlacements::new();
        }
        self.registry
            .display_placements(&self.session.document)
            .into_iter()
            .collect()
    }

    pub(super) fn display_placements_active(&self) -> bool {
        !self.session.drawn.display_placements.is_empty()
    }

    pub(super) fn invalidate_display_picks(&mut self) {
        self.session.hover = super::session_state::Hover {
            tree: self.session.hover.tree,
            level: self.session.hover.level,
            ..Default::default()
        };
        let vp = self.session.view.camera.viewport_info();
        let cursor = self
            .input
            .cursor_in_viewport
            .map(|(x, y)| ((vp.0 + x) as u32, (vp.1 + y) as u32))
            .or_else(|| {
                let (x, y) = self.input.cursor_in_side?;
                let (left, top, _, _) = self.session.view.side_rect?;
                Some((left + x as u32, top + y as u32))
            });
        if let Some(gfx) = self.gfx.as_mut() {
            gfx.renderer.invalidate_picks();
            if let Some((x, y)) = cursor {
                gfx.renderer.request_pick(x, y);
            }
        }
    }

    pub(super) fn refresh_display_placements(&mut self) {
        let placements = self.current_display_placements();
        if placements == self.session.drawn.display_placements {
            return;
        }
        self.session.drawn.display_placements = placements;
        // Cached picks and CPU probes belong to the pose that produced them.
        self.invalidate_display_picks();
        self.session.viewport_menu = None;
        self.session.gestures.take_box();
        self.session.gestures.take_mark();
        self.session.tools.measurements.reset_active();
        self.session.tools.quick_measure = None;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::{Quat, Vec3};

    use super::*;

    fn submission(id: Uuid, mesh: Arc<kernel_api::TriMesh>) -> BodySubmission {
        BodySubmission {
            id,
            revision: 7,
            mesh,
            color: [0.2, 0.4, 0.6],
            highlight: Default::default(),
            is_wireframe: false,
            opacity: 1.0,
            pickable: true,
            on_top: false,
            edge_color: None,
            front_only: false,
            vertex_colors: true,
            instance: None,
            section: Default::default(),
            scalar: None,
        }
    }

    #[test]
    fn inspection_poses_move_shared_world_and_selection_meshes_without_editing_them() {
        let mut document = Document::new("Inspection");
        let body = document.create_body(None);
        let assembled = BodyPlacement::new(
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::new(10.0, 20.0, 0.0),
        );
        document.set_body_placement(body, assembled);
        let mut colored = crate::test_support::block([2.0, 3.0, 4.0], [0.0; 3]);
        colored.colors = vec![[0.8, 0.1, 0.2]; colored.positions.len()];
        let local = Arc::new(colored);
        document
            .derived_mut()
            .set_imported_geometry(body, crate::test_support::geometry(Arc::clone(&local)));
        let world = Arc::clone(&document.derived().imported_geometry(body).unwrap().mesh);
        let seq = document.mutation_seq();
        let displayed = BodyPlacement::new(Quat::IDENTITY, Vec3::new(100.0, 200.0, 300.0));
        let placements = DisplayPlacements::from([(body, displayed)]);
        let overlay = Uuid::new_v4();
        let shared_key = Uuid::new_v4();
        let mut shared = submission(body.0, Arc::clone(&local));
        shared.instance = Some(MeshInstance {
            key: shared_key,
            transform: assembled.matrix(),
        });
        let mut paint = submission(overlay, Arc::clone(&world));
        paint.opacity = 0.3;
        paint.pickable = false;
        let mut submissions = [submission(body.0, Arc::clone(&world)), shared, paint];
        apply(
            &document,
            &placements,
            &[(overlay, body.0)],
            &mut submissions,
        );
        for (index, submitted) in submissions.iter().enumerate() {
            let model = Mat4::from_cols_array_2d(&submitted.instance.unwrap().transform);
            // The local far corner [2,3,4] must land at [102,203,304].
            let p = Vec3::from_array(submitted.mesh.positions[7]);
            assert!(
                (model.transform_point3(p) - Vec3::new(102.0, 203.0, 304.0)).length() < 1e-4,
                "rigid-pose roundoff only"
            );
            assert_eq!(submitted.revision, 7);
            assert_eq!(submitted.id, if index == 2 { overlay } else { body.0 });
        }
        assert!(Arc::ptr_eq(&submissions[0].mesh, &world));
        assert!(Arc::ptr_eq(&submissions[1].mesh, &local));
        assert_eq!(submissions[0].mesh.colors[0], [0.8, 0.1, 0.2]);
        assert_eq!(submissions[1].instance.unwrap().key, shared_key);
        assert_eq!(submissions[0].instance.unwrap().key, body.0);
        assert!(submissions[0].pickable);
        assert!(!submissions[2].pickable);
        assert_eq!(submissions[2].opacity, 0.3);
        let bounds = displayed_bounds(&document, &placements, body, world.bounds().unwrap());
        assert!((Vec3::from_array(bounds.0) - Vec3::new(100.0, 200.0, 300.0)).length() < 1e-4);
        assert!((Vec3::from_array(bounds.1) - Vec3::new(102.0, 203.0, 304.0)).length() < 1e-4);
        assert_eq!(document.body_placement(body), assembled);
        assert_eq!(document.mutation_seq(), seq);
        assert!(Arc::ptr_eq(
            &document.derived().imported_geometry(body).unwrap().mesh,
            &world
        ));

        // Pose-only changes reuse buffers; leaving inspection is a fresh normal draw.
        let mut next = [submission(body.0, Arc::clone(&world))];
        let next_pose = BodyPlacement::new(Quat::IDENTITY, Vec3::new(-100.0, 0.0, 0.0));
        apply(
            &document,
            &DisplayPlacements::from([(body, next_pose)]),
            &[],
            &mut next,
        );
        assert_eq!(
            next[0].instance.unwrap().key,
            submissions[0].instance.unwrap().key
        );
        assert_ne!(
            next[0].instance.unwrap().transform,
            submissions[0].instance.unwrap().transform
        );
        let mut assembled_draw = [submission(body.0, Arc::clone(&world))];
        apply(
            &document,
            &DisplayPlacements::new(),
            &[],
            &mut assembled_draw,
        );
        assert!(assembled_draw[0].instance.is_none());
        assert_eq!(assembled_draw[0].mesh.positions[7], world.positions[7]);
    }
}
