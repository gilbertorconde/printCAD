//! Selection ancestry comes from the picked shape, not the body's history tip.

use super::session::DocumentSession;
use crate::contract::{SelectionLevel as Level, TreeItemId as Row};
use core_document::{BodyId, Document, FeatureId};

fn imported_path(doc: &Document, id: uuid::Uuid, path: &mut Vec<Level>) {
    let mut node = doc.imported_object(id);
    while let Some(current) = node {
        let parent = current.parent_id.and_then(|id| doc.imported_object(id));
        // The tree folds a product into the instance that places just that product.
        let row = parent
            .filter(|p| {
                p.kind == kernel_api::ImportedNodeKind::Instance
                    && p.children.as_slice() == [current.id]
                    && current.kind != kernel_api::ImportedNodeKind::Instance
            })
            .unwrap_or(current);
        let level = Level::Row(Row::ImportedObject(row.id));
        if path.contains(&level) {
            break;
        }
        path.push(level);
        node = row.parent_id.and_then(|id| doc.imported_object(id));
    }
    path.reverse();
}

fn body_path(doc: &Document, body: BodyId, path: &mut Vec<Level>) {
    if let Some(id) = doc.imported_object_for_body(body) {
        imported_path(doc, id, path);
    } else if doc.body(body).is_some() {
        if let Some(c) = doc.component_of(body) {
            path.extend(
                doc.component_chain(c)
                    .into_iter()
                    .rev()
                    .map(|id| Level::Row(Row::Component(id))),
            );
        }
        path.push(Level::Row(Row::Body(body)));
    }
}

impl DocumentSession {
    pub(super) fn selection_path(&self, face_maker: Option<FeatureId>) -> Vec<Level> {
        let doc = &self.document;
        let pick = &self.selection;
        let mut path = Vec::new();
        if let Some(body) = pick.body.map(BodyId) {
            body_path(doc, body, &mut path);
            if path.is_empty() {
                return path;
            }
            if let Some(edge) = pick.edges.iter().rev().find(|e| e.body == body.0) {
                for name in edge.faces {
                    if let Some(id) = doc.face_maker(body, name) {
                        let level = Level::Row(Row::Feature(id));
                        if path.last() != Some(&level) {
                            path.push(level);
                        }
                    }
                }
                path.push(Level::Edge(body, edge.edge));
            } else if let Some(face) = pick.face_highlight.as_ref().filter(|f| f.body == body.0) {
                if let Some(id) = face_maker {
                    path.push(Level::Row(Row::Feature(id)));
                }
                path.push(Level::Face(body, face.face));
            } else if pick.last_select_click.is_none()
                && pick.earlier_bodies.is_empty()
                && let Some(Row::Feature(id)) = pick.tree
                && doc
                    .get_feature_meta(id)
                    .is_some_and(|n| n.body == Some(body))
            {
                path.push(Level::Row(Row::Feature(id)));
            }
            return path;
        }
        match pick.tree {
            Some(Row::Feature(id)) => {
                if let Some(node) = doc.get_feature_meta(id) {
                    if let Some(body) = node.body {
                        body_path(doc, body, &mut path);
                    }
                    path.push(Level::Row(Row::Feature(id)));
                }
            }
            Some(Row::Component(c)) => path.extend(
                doc.component_chain(c)
                    .into_iter()
                    .rev()
                    .map(|id| Level::Row(Row::Component(id))),
            ),
            Some(Row::ImportedObject(id)) => imported_path(doc, id, &mut path),
            _ => {}
        }
        path
    }

    pub(super) fn select_level(&mut self, level: Level) {
        let selection = &mut self.selection;
        match level {
            Level::Face(body, face) => {
                if selection.face_highlight.as_ref().is_some_and(|f| {
                    selection.body == Some(body.0) && f.body == body.0 && f.face == face
                }) {
                    selection.edges.clear();
                    selection.earlier_faces.clear();
                    selection.earlier_bodies.clear();
                    selection.parts = None;
                    selection.last_edge_click = None;
                    selection.last_select_click = None;
                }
            }
            Level::Edge(body, edge) => {
                if let Some(hit) = selection
                    .edges
                    .iter()
                    .find(|e| selection.body == Some(body.0) && e.body == body.0 && e.edge == edge)
                    .copied()
                {
                    selection.clear_view();
                    selection.last_edge_click = None;
                    selection.body = Some(body.0);
                    selection.edges.push(hit);
                }
            }
            Level::Row(item) => {
                let valid = match item {
                    Row::Body(id) => self.document.body(id).is_some(),
                    Row::Component(id) => self.document.component(id).is_some(),
                    Row::ImportedObject(id) => self.document.imported_object(id).is_some(),
                    Row::Feature(id) => self.document.get_feature_meta(id).is_some(),
                    _ => false,
                };
                if !valid {
                    return;
                }
                selection.clear_view();
                selection.last_edge_click = None;
                if let Row::Feature(id) = item {
                    self.active_body_id = self
                        .document
                        .get_feature_meta(id)
                        .and_then(|node| node.body);
                }
                self.select_row(item);
            }
        }
    }
}

/// Group hover uses the ordinary body tint, including in a split view.
pub(super) fn lights_body(doc: &Document, level: Option<Level>, body: BodyId) -> bool {
    match level {
        Some(Level::Row(Row::Body(id))) => id == body,
        Some(Level::Row(Row::Component(id))) => {
            std::iter::successors(doc.component_of(body), |c| doc.component(*c)?.parent)
                .take(doc.components().len())
                .any(|c| c == id)
        }
        Some(Level::Row(Row::ImportedObject(id))) => {
            let mut at = doc.imported_object_for_body(body);
            while let Some(node) = at {
                if node == id {
                    return true;
                }
                at = doc.imported_object(node).and_then(|n| n.parent_id);
            }
            false
        }
        _ => false,
    }
}

/// A maker can own many disjoint faces. Keep just the hovered subset,
/// invalidated by a rebuild or a new placement.
pub(super) struct MakerPaint {
    feature: FeatureId,
    stamp: crate::app::face_pick::MeshStamp,
    mesh: Option<std::sync::Arc<kernel_api::TriMesh>>,
    revision: u64,
}

impl DocumentSession {
    pub(super) fn hovered_maker(
        &mut self,
    ) -> Option<(BodyId, std::sync::Arc<kernel_api::TriMesh>, u64)> {
        let Some(Level::Row(Row::Feature(feature))) =
            self.hover.level.or_else(|| self.hover.tree.map(Level::Row))
        else {
            self.drawn.maker_paint = None;
            return None;
        };
        let body = self.document.get_feature_meta(feature)?.body?;
        if self.builds.previews.contains_key(&body)
            || !self.document.imported_body_effective_visible(body)
        {
            return None;
        }
        let geometry = self.document.derived().imported_geometry(body)?;
        let stamp = crate::app::face_pick::MeshStamp::of(&geometry.mesh, geometry.revision);
        let cache = &mut self.drawn.maker_paint;
        if cache
            .as_ref()
            .is_none_or(|p| p.feature != feature || p.stamp != stamp)
        {
            let maker = kernel_api::naming::name_of_id(feature.0.as_bytes());
            let mesh = &geometry.mesh;
            let paint = if mesh.face_makers.contains(&maker) {
                crate::app::face_pick::faces_submesh(mesh, |face| {
                    mesh.face_makers.get(face as usize) == Some(&maker)
                })
            } else {
                None
            };
            *cache = Some(MakerPaint {
                feature,
                stamp,
                mesh: paint.map(Into::into),
                revision: core_document::fresh_revision(),
            });
        }
        let paint = cache.as_ref()?;
        Some((body, paint.mesh.clone()?, paint.revision))
    }
}
