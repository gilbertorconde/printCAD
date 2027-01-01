//! A tab can keep the displayed bodies while their replacements are being
//! worked on. A comparison is display-only: it owns no document operations.
use super::session::Builds;
use crate::{
    PrintCadApp,
    contract::{CompareAction, CompareView},
};
use core_document::{BodyId, Document, jobs::Job};
use glam::Vec3;
use kernel_api::{DistanceRequest, DistanceTarget, KernelQueries, TriMesh};
use render_wgpu::{BodySubmission, HighlightState};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

pub(super) type Snapshot = HashMap<BodyId, Arc<TriMesh>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Common,
    Added,
    Removed,
}

pub(super) struct Layer {
    id: Uuid,
    mesh: Arc<TriMesh>,
    surface: Surface,
    opacity: f32,
}

impl Layer {
    fn new(mesh: Arc<TriMesh>, surface: Surface, opacity: f32) -> Self {
        Self {
            id: Uuid::new_v4(),
            mesh,
            surface,
            opacity,
        }
    }
    pub(super) fn draw(&self, mode: settings::VisualMode) -> BodySubmission {
        let colors = mode.colors();
        let (color, highlight) = match self.surface {
            Surface::Common => (COMMON, HighlightState::None),
            Surface::Added => (colors.valid, HighlightState::AddedPaint),
            Surface::Removed => (colors.failed, HighlightState::RemovedPaint),
        };
        BodySubmission {
            id: self.id,
            revision: 0,
            mesh: self.mesh.clone(),
            color,
            opacity: self.opacity,
            highlight,
            scalar: None,
            is_wireframe: false,
            pickable: false,
            on_top: false,
            edge_color: None,
            front_only: true,
            vertex_colors: false,
            instance: None,
            section: Default::default(),
        }
    }
}

const COMMON: [f32; 3] = [0.46, 0.51, 0.57];

/// Sample triangle centres in both directions. This compares surfaces,
/// not volumes: a change smaller than a facet can fall between samples.
fn partition(
    source: &TriMesh,
    target: &TriMesh,
    keep_common: bool,
) -> Result<[TriMesh; 2], String> {
    let triangles = source.indices.as_chunks::<3>().0;
    let request = DistanceRequest {
        points: triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| Vec3::from_array(source.positions[i as usize]));
                ((a.as_dvec3() + b.as_dvec3() + c.as_dvec3()) / 3.).to_array()
            })
            .collect(),
        ..Default::default()
    };
    let distances = kernel_ogeom::QUERIES
        .signed_distance(DistanceTarget::Mesh(target), &request)
        .map_err(|e| e.to_string())?;
    let mut parts = [TriMesh::default(), TriMesh::default()];
    let mut remap = vec![[u32::MAX; 2]; source.positions.len()];
    for (triangle, distance) in triangles.iter().zip(distances) {
        if !distance.is_finite() {
            return Err("A surface could not be compared".into());
        }
        let changed = usize::from(distance.abs() > 0.01);
        if changed == 0 && !keep_common {
            continue;
        }
        let part = &mut parts[changed];
        for &i in triangle {
            let index = &mut remap[i as usize][changed];
            if *index == u32::MAX {
                *index = part.positions.len() as u32;
                part.positions.push(source.positions[i as usize]);
                if let Some(normal) = source.normals.get(i as usize) {
                    part.normals.push(*normal);
                }
            }
            part.indices.push(*index);
        }
    }
    Ok(parts)
}

fn difference(
    mut original: Snapshot,
    proposed: Snapshot,
    stop: &AtomicBool,
) -> Result<Vec<Layer>, String> {
    let mut layers = Vec::new();
    for (body, new) in proposed {
        if stop.load(Ordering::Relaxed) {
            return Err("Comparison closed".into());
        }
        let Some(old) = original.remove(&body) else {
            layers.push(Layer::new(new, Surface::Added, 0.9));
            continue;
        };
        if Arc::ptr_eq(&old, &new) {
            layers.push(Layer::new(new, Surface::Common, 0.35));
            continue;
        }
        let [common, added] = partition(&new, &old, true)?;
        if stop.load(Ordering::Relaxed) {
            return Err("Comparison closed".into());
        }
        let [_, removed] = partition(&old, &new, false)?;
        for (part, surface, opacity) in [
            (common, Surface::Common, 0.35),
            (added, Surface::Added, 0.9),
            (removed, Surface::Removed, 0.65),
        ] {
            if !part.indices.is_empty() {
                layers.push(Layer::new(Arc::new(part), surface, opacity));
            }
        }
    }
    layers.extend(
        original
            .into_values()
            .map(|m| Layer::new(m, Surface::Removed, 0.65)),
    );
    Ok(layers)
}

fn visible<'a>(doc: &'a Document, builds: &'a Builds) -> impl Iterator<Item = BodyId> + 'a {
    doc.bodies().iter().map(|b| b.id).filter(|id| {
        doc.imported_body_effective_visible(*id)
            && (builds.previews.contains_key(id)
                || doc
                    .derived()
                    .imported_geometry(*id)
                    .is_some_and(|g| !g.mesh.indices.is_empty()))
    })
}

pub(super) fn snapshot(doc: &Document, builds: &Builds) -> Snapshot {
    visible(doc, builds)
        .filter_map(|id| {
            let mesh = if let Some(p) = builds.previews.get(&id) {
                let source = &p.full.mesh;
                let placement = doc.body_placement(id);
                Arc::new(TriMesh {
                    positions: source
                        .positions
                        .iter()
                        .map(|&p| placement.point(p))
                        .collect(),
                    normals: source
                        .normals
                        .iter()
                        .map(|&n| placement.direction(n))
                        .collect(),
                    indices: source.indices.clone(),
                    edges: source.edges.clone(),
                    ..Default::default()
                })
            } else {
                doc.derived().imported_geometry(id)?.mesh.clone()
            };
            Some((id, mesh))
        })
        .collect()
}

pub(super) fn stamp(doc: &Document, builds: &Builds) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut key = std::collections::hash_map::DefaultHasher::new();
    doc.mutation_seq().hash(&mut key);
    for id in visible(doc, builds) {
        id.hash(&mut key);
        if let Some(p) = builds.previews.get(&id) {
            (p.id, p.revision).hash(&mut key);
        } else if let Some(g) = doc.derived().imported_geometry(id) {
            (g.revision, Arc::as_ptr(&g.mesh)).hash(&mut key);
        }
    }
    key.finish()
}

pub(super) fn proposal_layers(
    before: &Document,
    after: &Document,
    stop: &AtomicBool,
) -> Result<Vec<Layer>, String> {
    let builds = Builds::default();
    difference(snapshot(before, &builds), snapshot(after, &builds), stop)
}

pub(super) struct Comparison {
    document: Uuid,
    original: Snapshot,
    before: Vec<Layer>,
    pub(super) view: CompareView,
    result: Option<Vec<Layer>>,
    pending: Option<Job<Vec<Layer>>>,
    key: Option<u64>,
}

impl Comparison {
    pub(super) fn capture(document: &Document, builds: &Builds) -> Self {
        Self::from_snapshot(document.id(), snapshot(document, builds))
    }
    pub(super) fn from_snapshot(document: Uuid, original: Snapshot) -> Self {
        let before = original
            .values()
            .map(|mesh| Layer::new(mesh.clone(), Surface::Common, 1.))
            .collect();
        Self {
            document,
            original,
            before,
            view: CompareView::default(),
            result: None,
            pending: None,
            key: None,
        }
    }
    pub(super) fn release(&mut self) {
        self.view.held = false;
    }
    pub(super) fn draw(
        &self,
        bodies: &mut Vec<BodySubmission>,
        mode: settings::VisualMode,
    ) -> bool {
        let layers = if self.view.held {
            &self.before
        } else if let Some(parts) = &self.result {
            parts
        } else {
            return false;
        };
        bodies.clear();
        bodies.extend(layers.iter().map(|layer| layer.draw(mode)));
        true
    }
    fn drive(&mut self, doc: &Document, builds: &Builds, settled: bool) {
        if !self.view.overlay {
            return;
        }
        let key = settled.then(|| stamp(doc, builds));
        if key != self.key {
            self.result = None;
            self.pending = None;
            self.key = key;
            if settled {
                let original = self.original.clone();
                let proposed = snapshot(doc, builds);
                match Job::spawn("compare-surfaces", 1, move |_, stop| {
                    difference(original, proposed, stop)
                }) {
                    Ok(job) => self.pending = Some(job),
                    Err(e) => self.failed(e.to_string()),
                }
            }
        }
        if let Some(answer) = self
            .pending
            .as_ref()
            .and_then(|job| job.answer("Comparison stopped"))
        {
            self.pending = None;
            match answer {
                Ok(layers) => self.result = Some(layers),
                Err(e) => self.failed(e),
            }
        }
        self.view.busy = self.view.overlay && self.result.is_none();
    }
    fn failed(&mut self, why: String) {
        app_log::warn(format!("Could not compare surfaces: {why}"));
        self.view.overlay = false;
        self.key = None;
    }
}

impl PrintCadApp {
    pub(super) fn compare_action(&mut self, action: CompareAction) {
        let tab = &mut self.session;
        match action {
            CompareAction::Capture => {
                tab.tools.comparison =
                    Some(Box::new(Comparison::capture(&tab.document, &tab.builds)));
            }
            CompareAction::Close => tab.tools.comparison = None,
            CompareAction::Hold(held) => {
                if let Some(compare) = &mut tab.tools.comparison {
                    compare.view.held = held;
                }
            }
            CompareAction::Overlay => {
                if let Some(compare) = &mut tab.tools.comparison {
                    compare.view.overlay = !compare.view.overlay;
                    compare.result = None;
                    compare.pending = None;
                    compare.key = None;
                    compare.view.busy = compare.view.overlay;
                }
            }
        }
        self.redraw_needed = true;
    }
    pub(super) fn drive_comparison(&mut self) {
        let tab = &mut self.session;
        if let Some(compare) = &mut tab.tools.comparison {
            if compare.document != tab.document.id() {
                tab.tools.comparison = None;
                return;
            }
            let settled = tab.builds.quiet()
                && !tab.jobs.mesh_histories.pending()
                && tab.jobs.shapes.is_empty()
                && tab.jobs.repairs.is_empty()
                && tab.jobs.refines.is_empty()
                && tab.jobs.solids.is_empty();
            compare.drive(&tab.document, &tab.builds, settled);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sheets(heights: &[f32]) -> TriMesh {
        let mut mesh = TriMesh::default();
        for &z in heights {
            let i = mesh.positions.len() as u32;
            mesh.positions
                .extend([[0., 0., z], [1., 0., z], [0., 1., z]]);
            mesh.indices.extend([i, i + 1, i + 2]);
        }
        mesh
    }
    #[test]
    fn comparison_keeps_shared_surfaces_once_and_separates_added_and_removed_faces() {
        let id = BodyId::new();
        let before = Snapshot::from([(id, Arc::new(sheets(&[0., 1.])))]);
        let after = Snapshot::from([(id, Arc::new(sheets(&[0., 2.])))]);
        let layers = difference(before, after, &AtomicBool::new(false)).unwrap();
        assert_eq!(layers.len(), 3);
        for (surface, z, pattern) in [
            (Surface::Common, 0., HighlightState::None),
            (Surface::Added, 2., HighlightState::AddedPaint),
            (Surface::Removed, 1., HighlightState::RemovedPaint),
        ] {
            let layer = layers.iter().find(|l| l.surface == surface).unwrap();
            for mode in [
                settings::VisualMode::Standard,
                settings::VisualMode::HighContrast,
                settings::VisualMode::ColorVision,
            ] {
                let drawn = layer.draw(mode);
                assert_eq!(drawn.highlight, pattern);
                assert!(!drawn.pickable);
            }
            assert_eq!(layer.mesh.positions, sheets(&[z]).positions);
            assert_eq!(layer.mesh.indices, [0, 1, 2]);
        }
    }
}
