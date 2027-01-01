//! Trial one reference on a snapshot. The displayed result and the operations
//! behind it expire together when geometry, selection or the document changes.

use super::{face_pick::MeshStamp, session::DocumentSession, workbench_host::WbCtxParams};
use crate::{
    PrintCadApp,
    contract::{RepairAction as Action, RepairView, TreeItemId},
};
use core_document::{
    BodyId, Document, DocumentService, FeatureId, ScreenSpaceOverlay,
    repair::{self, Pick, Plan},
};
use kernel_api::TriMesh;
use render_wgpu::{BodySubmission, HighlightState};
use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use uuid::Uuid;

type Geometry = HashMap<BodyId, MeshStamp>;
struct ResultView {
    plan: Plan,
    point: Option<[f32; 3]>,
    meshes: Vec<(Uuid, Arc<TriMesh>)>,
    report: String,
}

pub(super) struct Preview {
    pub(super) view: RepairView,
    id: FeatureId,
    seq: u64,
    geometry: Geometry,
    pick: Option<Pick>,
    pending: Option<mpsc::Receiver<Result<ResultView, String>>>,
    result: Option<ResultView>,
}

fn selection(tab: &DocumentSession, owner: FeatureId) -> Option<Pick> {
    let s = &tab.selection;
    if !s.earlier_faces.is_empty() || !s.tree_also().is_empty() || !s.earlier_bodies.is_empty() {
        return None;
    }
    match (s.edges.as_slice(), s.face(), s.face_highlight.as_ref()) {
        ([edge], None, None) => Some(Pick::Edge {
            body: BodyId(edge.body),
            index: edge.edge,
            edge: edge.as_ref(),
        }),
        ([], Some(face), Some(hit)) if Some(hit.body) == s.body => Some(Pick::Face {
            body: BodyId(hit.body),
            index: hit.face?,
            face,
        }),
        ([], None, None) => match s.tree {
            Some(TreeItemId::Feature(id)) if id != owner => Some(Pick::Feature(id)),
            _ => None,
        },
        _ => None,
    }
}

fn trial(
    mut doc: Document,
    id: FeatureId,
    key: String,
    pick: Pick,
    geometry: Geometry,
) -> Result<ResultView, String> {
    use std::fmt::Write;
    let mut registry = DocumentService::default();
    registry.set_kernel(&kernel_ogeom::QUERIES);
    workbenches::register_all_workbenches(&mut registry).map_err(|e| e.to_string())?;
    let node = doc.get_feature_meta(id).ok_or("The feature was removed")?;
    if node.suppressed {
        return Err("Unsuppress this feature before repairing its inputs".into());
    }
    if let Some(body) = node.body {
        if doc.body_frozen(body) {
            return Err("Unfreeze this body to preview a repair".into());
        }
        if doc
            .body_tip(body)
            .and_then(|tip| doc.get_feature_meta(tip))
            .is_some_and(|tip| tip.seq < node.seq)
        {
            return Err("Return to latest to preview this feature".into());
        }
    }
    let mut ctx = WbCtxParams::windowless().context(&mut doc, &registry);
    let (plan, candidate) = Plan::prepare(&registry, &mut ctx, id, &key, pick)?;
    let mut report = candidate.reason;
    registry.evaluate(&mut doc);
    let moved = doc.take_moved_values();
    if !moved.is_empty() {
        for owner in registry.ids().to_vec() {
            let mut ctx = WbCtxParams::windowless().context(&mut doc, &registry);
            registry
                .workbench_mut(&owner)
                .map_err(|e| e.to_string())?
                .values_moved(&mut ctx, &moved);
        }
    }
    let built = build_driver::build_all(
        &mut doc,
        &registry,
        &mut kernel_ogeom::OgeomKernel::new(),
        &kernel_api::TessellationSettings::default(),
        &mut crate::headless::ShapeFiles,
    );
    let node = doc.get_feature_meta(id).ok_or("The feature was removed")?;
    if let Some(error) = doc
        .derived()
        .error(id)
        .map(str::to_owned)
        .or_else(|| doc.formula_error(id))
    {
        return Err(format!(
            "{} cannot use this replacement: {error}",
            node.name
        ));
    }
    if let Some(owner) = registry.owner_of(&node.workbench_id) {
        owner.validate_repair(&doc, id, &key)?;
    }
    let mut meshes = Vec::new();
    for body in doc.bodies() {
        let Some(g) = doc.derived().imported_geometry(body.id) else {
            continue;
        };
        if geometry.get(&body.id) == Some(&MeshStamp::of(&g.mesh, g.revision)) {
            continue;
        }
        let _ = write!(
            report,
            "\n{} · {} triangles",
            body.name,
            g.mesh.indices.len() / 3
        );
        if doc.imported_body_effective_visible(body.id) {
            meshes.push((Uuid::new_v4(), Arc::clone(&g.mesh)));
        }
    }
    let _ = write!(report, "\n{} bodies rebuilt", built.bodies.len());
    for note in built.notes {
        let _ = write!(report, "\n{note}");
    }
    for error in super::scripts::rebuild_failures(&doc) {
        let _ = write!(
            report,
            "\n{}: {}",
            error["name"].as_str().unwrap_or_default(),
            error["error"].as_str().unwrap_or_default()
        );
    }
    Ok(ResultView {
        plan,
        point: candidate.point,
        meshes,
        report,
    })
}

pub(super) fn ghost(lines: &mut Vec<ScreenSpaceOverlay>, at: [f32; 2], scale: f32) {
    let [r, g, b, _] = ui_kit::tokens::WARNING.to_normalized_gamma_f32();
    for d in [[1., 0.], [0., 1.]] {
        let pos = |t: f32| [at[0] + d[0] * t * scale, at[1] + d[1] * t * scale];
        let mut line = ScreenSpaceOverlay::new(pos(-16.), pos(16.), [r, g, b], 2. * scale);
        line.dash = Some((5. * scale, 3. * scale));
        lines.push(line);
    }
}

impl Preview {
    fn valid(&self, doc: &Document) -> bool {
        self.seq == doc.mutation_seq()
            && self.geometry.len() == doc.derived().imported_geometries().count()
            && doc
                .derived()
                .imported_geometries()
                .all(|(id, g)| self.geometry.get(id) == Some(&MeshStamp::of(&g.mesh, g.revision)))
    }

    fn clear(&mut self) {
        self.result = None;
        self.pending = None;
        self.view.busy = false;
        self.view.ready = false;
        self.view.report.clear();
    }

    fn update(&mut self, tab: &DocumentSession) {
        let pick = selection(tab, self.id);
        if pick != self.pick {
            self.clear();
            self.pick = pick;
            self.view.selection = match pick {
                Some(Pick::Feature(id)) => tab
                    .document
                    .get_feature_meta(id)
                    .map(|n| n.name.clone())
                    .unwrap_or_default(),
                Some(Pick::Face { index, .. }) => format!("Face {}", index + 1),
                Some(Pick::Edge { index, .. }) => format!("Edge {}", index + 1),
                None => String::new(),
            };
        }
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => self.view.report = "Preview stopped".into(),
            Ok(Err(why)) => self.view.report = why,
            Ok(Ok(mut result)) => {
                self.view.report = std::mem::take(&mut result.report);
                self.result = Some(result);
                self.view.ready = true;
            }
        }
        self.pending = None;
        self.view.busy = false;
    }

    fn preview(&mut self, doc: &Document) {
        let (Some(i), Some(pick)) = (self.view.selected, self.pick) else {
            return;
        };
        self.clear();
        let key = self.view.targets[i].key.clone();
        let id = self.id;
        let snapshot = doc.clone();
        let geometry = self.geometry.clone();
        let (send, rx) = mpsc::channel();
        match app_platform::spawn("repair-reference", move || {
            let _ = send.send(trial(snapshot, id, key, pick, geometry));
        }) {
            Ok(_) => {
                self.pending = Some(rx);
                self.view.busy = true;
            }
            Err(e) => self.view.report = e.to_string(),
        }
    }

    pub(super) fn draw(
        &self,
        app: &PrintCadApp,
        lines: &mut Vec<ScreenSpaceOverlay>,
        meshes: &mut Vec<BodySubmission>,
    ) {
        let Some(i) = self.view.selected else { return };
        let project = |p: [f32; 3]| {
            app.session
                .view
                .camera
                .world_to_viewport(p.into())
                .map(|(x, y)| [x, y])
        };
        let color = app.user_settings.rendering.preview_color;
        let scale = app.pixels_per_point();
        if let Some(at) = self.view.targets[i].previous.and_then(project) {
            ghost(lines, at, scale);
            if let Some(to) = self.result.as_ref().and_then(|r| r.point).and_then(project) {
                let mut line = ScreenSpaceOverlay::new(at, to, color, 1.5 * scale);
                line.dash = Some((5. * scale, 3. * scale));
                lines.push(line);
            }
        }
        if let Some(result) = &self.result {
            for (id, mesh) in &result.meshes {
                meshes.push(BodySubmission {
                    id: *id,
                    mesh: Arc::clone(mesh),
                    revision: 1,
                    color,
                    opacity: 0.42,
                    highlight: HighlightState::None,
                    scalar: None,
                    is_wireframe: false,
                    pickable: false,
                    on_top: true,
                    edge_color: Some(color),
                    front_only: true,
                    vertex_colors: false,
                    instance: None,
                    section: Default::default(),
                });
            }
        }
    }
}

impl PrintCadApp {
    pub(super) fn drive_repair(&mut self) {
        let Some(mut preview) = self.session.tools.repair.take() else {
            return;
        };
        if !preview.valid(&self.session.document) {
            app_log::warn("The model changed. Open Repair reference again.");
            return;
        }
        preview.update(&self.session);
        self.session.tools.repair = Some(preview);
    }

    pub(super) fn repair_action(&mut self, action: Action) {
        self.redraw_needed = true;
        if let Action::Open(id) = action {
            let doc = &self.session.document;
            let Some(node) = doc.get_feature_meta(id) else {
                return;
            };
            let targets = repair::targets(&self.registry, doc, id);
            if targets.is_empty() {
                return;
            }
            let view = RepairView {
                name: node.name.clone(),
                targets,
                selected: None,
                selection: String::new(),
                busy: false,
                ready: false,
                report: String::new(),
            };
            let geometry = doc
                .derived()
                .imported_geometries()
                .map(|(id, g)| (*id, MeshStamp::of(&g.mesh, g.revision)))
                .collect();
            self.session.tools.repair = Some(Box::new(Preview {
                view,
                id,
                seq: doc.mutation_seq(),
                geometry,
                pick: None,
                pending: None,
                result: None,
            }));
            return;
        }
        self.drive_repair();
        let Some(mut preview) = self.session.tools.repair.take() else {
            return;
        };
        match action {
            Action::Target(i) if i < preview.view.targets.len() => {
                preview.clear();
                preview.view.selected = Some(i);
            }
            Action::Preview => preview.preview(&self.session.document),
            Action::Apply => {
                if let Some(result) = preview.result.take() {
                    match result.plan.apply(&mut self.session.document) {
                        Ok(()) => {
                            self.session.journal.label_next("Repair reference");
                            self.close_gesture();
                        }
                        Err(why) => app_log::warn(why),
                    }
                    return;
                }
            }
            Action::Cancel => return,
            _ => {}
        }
        self.session.tools.repair = Some(preview);
    }
}
