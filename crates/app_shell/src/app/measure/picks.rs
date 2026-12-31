//! Resolve a pick once, including the geometry needed to paint and reattach it.
use std::sync::{Arc, Weak};

use core_document::{BodyId, BodyPlacement, Document, FaceKey, notes::closest_on_mesh};
use glam::Vec3;
use kernel_api::{EdgeKind, TriMesh};
use kernel_worker::{MeasureOperand, MeasuredPart};
use uuid::Uuid;

use super::{HoveredTriangle, MeasurePick, Part, Reading, area_on, face_id_at_pick, picked_face};
use crate::app::{
    edges::{self, EdgeHit},
    face_pick::{MeshStamp, face_submesh_by_id},
};

#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Snap {
    #[default]
    Geometry,
    End(usize),
    Middle,
    Center,
    Axis,
    Closest([f32; 3]),
    Point,
}

impl Snap {
    pub(super) fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Geometry => return None,
            Self::End(_) => "Vertex",
            Self::Middle => "Midpoint",
            Self::Center => "Center",
            Self::Axis => "Axis",
            Self::Closest(_) => "Closest point",
            Self::Point => "Point",
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Origin {
    Edge(EdgeHit),
    Face(Option<FaceKey>),
}

#[derive(Clone)]
pub(super) struct Anchor {
    pub body: BodyId,
    pub snap: Snap,
    pub origin: Origin,
    pub paint: Arc<TriMesh>,
    pub paint_id: Uuid,
    pub stamp: MeshStamp,
    local: Weak<TriMesh>,
    at: [f32; 3],
    triangle: Option<u32>,
    pub mesh_area: bool,
}

#[derive(Clone)]
struct Shape {
    body: BodyId,
    mesh: Arc<TriMesh>,
    local: Weak<TriMesh>,
    revision: u64,
    placement: BodyPlacement,
    blob: Option<Arc<Vec<u8>>>,
}

impl Shape {
    fn new(doc: &Document, body: BodyId) -> Option<Self> {
        let g = doc.derived().imported_geometry(body)?;
        Some(Self {
            body,
            mesh: g.mesh.clone(),
            local: Arc::downgrade(&doc.derived().local_geometry(body)?.0),
            revision: g.revision,
            placement: doc.body_placement(body),
            blob: doc.derived().imported_brep_blob_arc(body),
        })
    }

    fn brep(&self, part: MeasuredPart, point: [f32; 3]) -> Option<Part> {
        Some(Part::local(self.blob.clone()?, self.placement, part, point))
    }

    fn anchor(&self, origin: Origin, point: [f32; 3], paint: Arc<TriMesh>) -> Anchor {
        Anchor {
            body: self.body,
            stamp: MeshStamp::of(&self.mesh, self.revision),
            local: self.local.clone(),
            at: self.placement.inverse().point(point),
            origin,
            snap: Snap::Geometry,
            paint,
            paint_id: Uuid::new_v4(),
            triangle: None,
            mesh_area: false,
        }
    }

    fn edge(&self, hit: EdgeHit) -> Option<Reading> {
        let mesh = &self.mesh;
        let outline = Part::outline(mesh, hit.edge)?;
        let segments = match &outline.geometry {
            MeasureOperand::Segment(segment) => std::slice::from_ref(segment),
            MeasureOperand::Polyline(segments) => segments.as_slice(),
            _ => return None,
        };
        let mut paint = TriMesh::default();
        paint.positions.extend(segments.iter().flatten().copied());
        paint.edges.extend(0..paint.positions.len() as u32);
        let ends = if let [only] = segments {
            Some(*only)
        } else if matches!(
            mesh.edge_curve(hit.edge).map(|c| c.kind),
            Some(EdgeKind::Line)
        ) {
            match edges::edge_ends(mesh, hit.edge).as_slice() {
                [(a, _), (b, _)] => Some([a.to_array(), b.to_array()]),
                _ => None,
            }
        } else {
            None
        };
        let length = if self.blob.is_some() {
            hit.length_mm
        } else {
            segments
                .iter()
                .map(|[a, b]| Vec3::from(*a).distance(Vec3::from(*b)))
                .sum()
        };
        let part = self.brep(MeasuredPart::Edge, hit.point).unwrap_or(outline);
        Some(Reading {
            pick: MeasurePick::Edge {
                point: hit.point,
                direction: hit.direction,
                length,
                circle: hit.circle,
                body: Some(self.body),
            },
            ends,
            part: Some(part),
            source: Some(self.anchor(Origin::Edge(hit), hit.point, Arc::new(paint))),
        })
    }

    fn face(&self, at: [f32; 3], hit: Option<HoveredTriangle>) -> Option<Reading> {
        let (mut pick, patch) = picked_face(&self.mesh, self.revision, hit, at, |id| {
            area_on(
                &self.mesh,
                self.blob.as_deref()?,
                self.placement.inverse(),
                id,
            )
        })?;
        let MeasurePick::Face { body, point, .. } = &mut pick else {
            return None;
        };
        *body = Some(self.body);
        let id = face_id_at_pick(&self.mesh, self.revision, hit, *point);
        let mesh_area = patch.is_some();
        let patch = Arc::new(match patch {
            Some(mesh) => mesh,
            None => face_submesh_by_id(&self.mesh, id?)?,
        });
        let mut anchor = self.anchor(
            Origin::Face(id.map(|i| FaceKey::of(&self.mesh, i))),
            *point,
            patch.clone(),
        );
        anchor.triangle = hit.filter(|h| h.revision == self.revision).map(|h| h.index);
        anchor.mesh_area = mesh_area;
        let part = self
            .brep(MeasuredPart::Face, *point)
            .unwrap_or_else(|| Part::world(MeasureOperand::Patch(patch)));
        Some(Reading {
            pick,
            part: Some(part),
            source: Some(anchor),
            ends: None,
        })
    }
}

impl Reading {
    pub(crate) fn body(&self) -> Option<BodyId> {
        self.source
            .as_ref()
            .map(|s| s.body)
            .or_else(|| self.pick.body())
    }

    pub(super) fn current(&self, doc: &Document) -> bool {
        self.source.as_ref().is_none_or(|s| {
            doc.derived()
                .imported_geometry(s.body)
                .is_some_and(|g| MeshStamp::of(&g.mesh, g.revision) == s.stamp)
        })
    }

    /// An unnamed index is only meaningful on the same underlying mesh.
    pub(super) fn reattach(&self, doc: &Document) -> Option<Reading> {
        if self.current(doc) {
            return Some(self.clone());
        }
        let s = self.source.as_ref()?;
        let shape = Shape::new(doc, s.body)?;
        let same = shape.local.ptr_eq(&s.local);
        let at = shape.placement.point(s.at);
        let mesh = &shape.mesh;
        let raw = match s.origin {
            Origin::Face(key) => {
                let index = match key {
                    Some(key) if key.name != 0 => {
                        Some(core_document::reference::find_face(mesh, key, at.into())?)
                    }
                    Some(key) if same => Some(key.index),
                    None if same => None,
                    _ => return None,
                };
                let (p, i) = if same && let Some(i) = s.triangle {
                    (at, i)
                } else {
                    let (p, i) = closest_on_mesh(mesh, Vec3::from(at), index)?;
                    (p.to_array(), u32::try_from(i).ok()?)
                };
                shape.face(
                    p,
                    Some(HoveredTriangle {
                        index: i,
                        revision: shape.revision,
                    }),
                )?
            }
            Origin::Edge(mut hit) => {
                hit.point = at;
                if same {
                    if let Some([a, b]) = edges::mesh_segment(mesh, hit.edge) {
                        hit.direction = (Vec3::from(b) - Vec3::from(a))
                            .normalize_or_zero()
                            .to_array();
                    } else {
                        hit = EdgeHit {
                            point: at,
                            ..edges::edge_hit(mesh, hit.body, hit.edge)?
                        };
                    }
                } else {
                    hit = edges::edge_again(mesh, &hit)?;
                }
                shape.edge(hit)?
            }
        };
        if let Snap::Closest(_) = s.snap {
            return None;
        }
        raw.snapped(s.snap)
    }

    fn snapped(mut self, snap: Snap) -> Option<Self> {
        if snap == Snap::Geometry {
            return Some(self);
        }
        let point = self.pick.point();
        let p = match snap {
            Snap::Geometry => unreachable!(),
            Snap::Point => point,
            Snap::Closest(p) => p,
            Snap::End(i) => self.ends?[i],
            Snap::Middle => {
                let [a, b] = self.ends?;
                Vec3::from(a).lerp(Vec3::from(b), 0.5).to_array()
            }
            Snap::Center => match self.pick {
                MeasurePick::Edge {
                    circle: Some(c), ..
                } => c.center,
                MeasurePick::Face {
                    surface: Some(kernel_api::FaceSurface::Sphere { center, .. }),
                    ..
                } => center,
                _ => {
                    let mesh = &self.source.as_ref()?.paint;
                    patch_center(mesh)?.to_array()
                }
            },
            Snap::Axis => {
                let (a, d) = self.pick.axis()?;
                let d = d.try_normalize()?;
                (a + d * (Vec3::from(point) - a).dot(d)).to_array()
            }
        };
        self.source.as_mut()?.snap = snap;
        self.pick = MeasurePick::Point(p);
        self.part = None;
        self.ends = None;
        Some(self)
    }
}

fn patch_center(mesh: &TriMesh) -> Option<Vec3> {
    let mut sum = glam::DVec3::ZERO;
    let mut weight = 0.;
    for tri in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = tri.map(|i| Vec3::from(mesh.positions[i as usize]).as_dvec3());
        let area = (b - a).cross(c - a).length();
        sum += (a + b + c) * area;
        weight += area;
    }
    (weight > 0.).then(|| (sum / (3. * weight)).as_vec3())
}

#[derive(Clone, PartialEq)]
pub(super) struct Cursor {
    pos: (f32, f32),
    body: Option<Uuid>,
    point: Option<[f32; 3]>,
    edge: Option<EdgeHit>,
    triangle: Option<HoveredTriangle>,
    feature: Option<core_document::FeatureId>,
}

impl Cursor {
    pub(super) fn of(app: &crate::PrintCadApp) -> Option<Self> {
        let h = &app.session.hover;
        let pos = app.input.cursor_in_viewport.or(app.input.cursor_in_side)?;
        if app
            .gfx
            .as_ref()
            .is_some_and(|g| g.ui_layer.pointer_over_floating_ui())
            || (h.world_pos.is_none() && h.edge.is_none() && h.feature.is_none())
        {
            return None;
        }
        Some(Self {
            pos,
            body: h.body,
            point: h.world_pos,
            edge: h.edge,
            triangle: h.triangle,
            feature: h.feature,
        })
    }
}

pub(super) struct Candidate {
    behind: Vec<(Shape, [f32; 3], HoveredTriangle)>,
    edge: Option<(Shape, EdgeHit)>,
    face: Option<(Shape, [f32; 3], Option<HoveredTriangle>)>,
    fallback: Option<MeasurePick>,
    auto_vertex: Option<[f32; 3]>,
    cycle: usize,
    closest: Option<[f32; 3]>,
    face_only: bool,
}

impl Candidate {
    pub(super) fn new(app: &crate::PrintCadApp, cycle: usize, face_only: bool) -> Self {
        let doc = &app.session.document;
        let h = &app.session.hover;
        let edge = if app.input.side_gesture && app.session.view.pick_filter.edges() {
            app.edge_under_cursor()
        } else {
            h.edge
        };
        let edge = edge.and_then(|e| Some((Shape::new(doc, BodyId(e.body))?, e)));
        let face = h.body.and_then(|id| {
            Some((
                Shape::new(doc, BodyId(id))?,
                h.world_pos?,
                app.hovered_triangle_of(id),
            ))
        });
        let fallback = app
            .datum_under_cursor()
            .or_else(|| h.world_pos.map(MeasurePick::Point));
        // Only Tab asks for occluded faces. The hover path stays on the GPU hit.
        let mut behind = Vec::new();
        if cycle > 0
            && !face_only
            && let Some((eye, ray)) = app.cursor_ray()
        {
            for other in app.faces_under_cursor() {
                let Some(shape) = Shape::new(doc, other.body) else {
                    continue;
                };
                if let Some((front, p, hit)) = &face
                    && front.body == shape.body
                    && face_id_at_pick(&front.mesh, front.revision, *hit, *p)
                        == shape.mesh.faces.get(other.triangle as usize).copied()
                {
                    continue;
                }
                let Some(tri) = shape
                    .mesh
                    .indices
                    .as_chunks::<3>()
                    .0
                    .get(other.triangle as usize)
                else {
                    continue;
                };
                let points = tri.map(|i| Vec3::from(shape.mesh.positions[i as usize]));
                if let Some(t) = core_document::mesh_query::ray_triangle(eye, ray, points) {
                    let hit = HoveredTriangle {
                        index: other.triangle,
                        revision: shape.revision,
                    };
                    behind.push((shape, (eye + t * ray).to_array(), hit));
                }
            }
        }
        Self {
            behind,
            closest: app
                .session
                .tools
                .measure
                .as_ref()
                .and_then(|c| c.last())
                .map(|p| p.pick.point()),
            edge,
            face,
            fallback,
            auto_vertex: h.vertex.as_ref().map(|v| v.point).or_else(|| {
                let hit = h.edge?;
                let mesh = &doc.derived().imported_geometry(BodyId(hit.body))?.mesh;
                let (cx, cy) = app.input.cursor_in_viewport?;
                edges::mesh_segment(mesh, hit.edge)?.into_iter().find(|p| {
                    app.session
                        .view
                        .camera
                        .world_to_viewport((*p).into())
                        .is_some_and(|(x, y)| (x - cx).hypot(y - cy) <= 5. * app.pixels_per_point())
                })
            }),
            cycle,
            face_only,
        }
    }

    pub(super) fn resolve(self) -> Option<Reading> {
        let mut options = Vec::new();
        if !self.face_only
            && let Some((shape, hit)) = self.edge
            && let Some(edge) = shape.edge(hit)
        {
            options.push(edge.clone());
            if self.cycle == 0 && self.auto_vertex.is_none() {
                return Some(edge);
            }
            if let Some(ends) = edge.ends {
                for (i, p) in ends.into_iter().enumerate() {
                    let vertex = edge.clone().snapped(Snap::End(i))?;
                    if self.auto_vertex == Some(p) {
                        options.insert(0, vertex)
                    } else {
                        options.push(vertex)
                    }
                }
                options.push(edge.clone().snapped(Snap::Middle)?);
            }
            if edge.pick.axis().is_some() {
                options.push(edge.clone().snapped(Snap::Center)?);
            }
            options.push(edge.snapped(Snap::Point)?);
        }
        if let Some(pick @ MeasurePick::Datum { .. }) = &self.fallback {
            options.push(Reading {
                pick: pick.clone(),
                ends: None,
                part: None,
                source: None,
            });
        }
        if self.cycle < options.len() {
            return Some(options.swap_remove(self.cycle));
        }
        if let Some((shape, p, hit)) = self.face
            && let Some(face) = shape.face(p, hit)
        {
            if self.cycle == options.len() || self.face_only {
                return Some(face);
            }
            options.push(face.clone());
            if let Some(from) = self.closest
                && shape.blob.is_none()
                && let Some((nearest, _)) =
                    closest_on_mesh(&face.source.as_ref()?.paint, from.into(), None)
            {
                options.push(face.clone().snapped(Snap::Closest(nearest.to_array()))?);
            }
            if face.pick.axis().is_some()
                && let Some(axis) = face.clone().snapped(Snap::Axis)
            {
                options.push(axis)
            }
            if let Some(center) = face.clone().snapped(Snap::Center) {
                options.push(center)
            }
            options.push(face.snapped(Snap::Point)?);
        }
        if self.cycle >= options.len() && !self.behind.is_empty() {
            let slot = self.cycle % (options.len() + self.behind.len());
            if slot >= options.len() {
                let (shape, at, hit) = &self.behind[slot - options.len()];
                return shape.face(*at, Some(*hit));
            }
            return Some(options.swap_remove(slot));
        }
        if !options.is_empty() {
            return Some(options.swap_remove(self.cycle % options.len()));
        }
        Some(Reading {
            pick: self.fallback?,
            part: None,
            ends: None,
            source: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_face_center_tracks_placement_and_renumbering_but_not_a_replacement() {
        let mut doc = Document::new("Panels");
        let body = doc.create_body(None);
        let plate = |name, index: usize, width| {
            let mut names = vec![0; index + 1];
            names[index] = name;
            core_document::ImportedGeometry {
                mesh: Arc::new(TriMesh {
                    positions: vec![[0., 0., 0.], [width, 0., 0.], [width, 4., 0.], [0., 4., 0.]],
                    normals: vec![[0., 0., 1.]; 4],
                    indices: vec![0, 1, 2, 0, 2, 3],
                    faces: vec![index as u32; 2],
                    face_names: names,
                    ..Default::default()
                }),
                mesh_path: None,
                source_asset: None,
                revision: 0,
                bounds_mm: None,
                brep_blob_path: None,
                face_colors_path: None,
                health: None,
            }
        };
        doc.derived_mut()
            .set_imported_geometry(body, plate(31, 0, 6.));
        let center = Shape::new(&doc, body)
            .unwrap()
            .face([1., 1., 0.], None)
            .unwrap()
            .snapped(Snap::Center)
            .unwrap();
        assert_eq!(center.pick.point(), [3., 2., 0.]);
        doc.set_body_placement(
            body,
            BodyPlacement::new(glam::Quat::IDENTITY, Vec3::X * 10.),
        );
        assert_eq!(center.reattach(&doc).unwrap().pick.point(), [13., 2., 0.]);
        doc.derived_mut()
            .set_imported_geometry(body, plate(31, 2, 12.));
        assert_eq!(center.reattach(&doc).unwrap().pick.point(), [16., 2., 0.]);
        doc.derived_mut()
            .set_imported_geometry(body, plate(55, 0, 6.));
        assert!(center.reattach(&doc).is_none());
    }
}
