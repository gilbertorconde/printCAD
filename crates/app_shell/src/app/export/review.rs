//! Final review holds the encoded output until the user accepts it. Changes to
//! the model cannot silently substitute a different file for the one shown.
use super::*;
use crate::contract::{ExportReview, OutputFile};
use core_document::{BodyId, Document, DocumentService, jobs::Job};
use doc_render::{
    print_layout::{LayoutSettings, RestCache, lay_out, parts_to_print},
    thumbnail::{self, Look, Shape},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Review {
    pub(crate) view: ExportReview,
    job: Option<Job<Batch>>,
    files: Vec<PreparedFile>,
    open_with: Option<String>,
    reservation: Option<PathBuf>,
}
impl Drop for Review {
    fn drop(&mut self) {
        if let Some(path) = &self.reservation {
            let _ = std::fs::remove_file(path);
        }
    }
}
impl Review {
    pub(crate) fn pending(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn receive(&mut self) {
        let Some(answer) = self
            .job
            .as_ref()
            .and_then(|job| job.answer("Export preparation stopped"))
        else {
            return;
        };
        self.job = None;
        match answer {
            Ok(batch) => {
                self.files = batch.files;
                self.view.files = batch.rows;
                self.view.warnings.extend(batch.warnings);
                self.view.summary.push_str(&format!(
                    " · {} bytes",
                    self.files
                        .iter()
                        .map(|f| f.output.bytes.len())
                        .sum::<usize>()
                ));
            }
            Err(reason) => self.view.error = Some(reason),
        }
    }
}

#[derive(Default)]
pub(crate) struct Batch {
    pub(crate) files: Vec<PreparedFile>,
    rows: Vec<OutputFile>,
    warnings: Vec<String>,
}
struct Request {
    draft: ExportDraft,
    printing: settings::PrintingSettings,
    selected: Option<Vec<BodyId>>,
}

fn picture(meshes: &mut [kernel_ogeom::export::ReviewMesh]) -> Option<Vec<u8>> {
    if meshes.is_empty() {
        return None;
    }
    let shapes: Vec<_> = meshes
        .iter_mut()
        .map(|item| {
            let mut mesh = std::mem::take(&mut item.mesh);
            mesh.edges.clear();
            mesh.edges.reserve(mesh.indices.len() * 2);
            for &[a, b, c] in mesh.indices.as_chunks::<3>().0 {
                mesh.edges.extend_from_slice(&[a, b, b, c, c, a]);
            }
            Shape {
                mesh: Arc::new(mesh),
                color: [0.56, 0.73, 0.87],
                vertex_colours: false,
            }
        })
        .collect();
    let look = Look {
        edges: Some([0.07, 0.14, 0.19]),
        ..Default::default()
    };
    let drawn = thumbnail::draw(
        &shapes,
        &shapes,
        glam::Vec3::new(-1., 1., -0.8),
        glam::Vec3::Z,
        640,
        320,
        &look,
    )?;
    Some(drawn.rgba)
}

struct Collected {
    bodies: Vec<OwnedBody>,
    semantic: Vec<kernel_ogeom::export::ExportPmi>,
    layout: Option<doc_render::print_layout::Layout>,
    textures: Vec<usize>,
}
impl Request {
    fn collect(
        &self,
        batch: &mut Batch,
        path: &Path,
        doc: &Document,
        registry: &DocumentService,
    ) -> Result<Collected, String> {
        let draft = &self.draft;
        let listed = self.selected.as_deref();
        let layout = draft.layout.then(|| {
            let mut parts = parts_to_print(doc, registry);
            if let Some(ids) = listed {
                parts = parts_of(parts, ids);
            }
            lay_out(
                doc,
                &parts,
                &LayoutSettings::of(&self.printing),
                &kernel_ogeom::QUERIES,
                &mut RestCache::default(),
            )
        });
        let bodies = owned_bodies((doc, registry), draft, listed, layout.as_ref());
        let heading = path.file_name().unwrap_or_default().to_string_lossy();
        for body in doc.bodies() {
            if bodies.iter().any(|b| b.body == body.id) {
                continue;
            }
            let reason = if doc.isolation().is_some_and(|ids| !ids.contains(&body.id)) {
                "outside isolation"
            } else if !doc.imported_body_effective_visible(body.id) {
                "hidden or excluded by configuration"
            } else if listed.is_some_and(|ids| !ids.contains(&body.id)) {
                "not selected"
            } else if doc
                .derived()
                .imported_geometry(body.id)
                .is_none_or(|g| g.mesh.indices.is_empty())
            {
                "incomplete build · no geometry"
            } else {
                "not in the output parts list"
            };
            batch
                .warnings
                .push(format!("{heading} · {} excluded: {reason}", body.name));
        }
        for (id, node) in doc.feature_tree().all_nodes() {
            if let Some(error) = doc
                .derived()
                .error(*id)
                .map(str::to_owned)
                .or_else(|| doc.formula_error(*id))
            {
                batch.warnings.push(format!(
                    "{heading} · incomplete build · {}: {error}",
                    node.name
                ));
            }
        }
        if let Some(layout) = &layout {
            for (why, names) in [
                ("does not fit bed", &layout.too_big),
                ("exceeds build height", &layout.too_tall),
                ("not built", &layout.unbuilt),
                ("chosen face unavailable", &layout.rest_lost),
            ] {
                for name in names {
                    batch.warnings.push(format!("{heading} · {name}: {why}"));
                }
            }
        }
        if bodies.is_empty() {
            return Err(format!(
                "{heading}: nothing to export. {}",
                batch.warnings.join("; ")
            ));
        }

        let semantic = export_pmi(doc, registry, &bodies, draft.format);
        let textures = bodies
            .iter()
            .map(|b| {
                doc_export::textures::textures_of(doc, b.body)
                    .map_or(0, |(textures, _)| textures.len())
            })
            .collect();
        Ok(Collected {
            bodies,
            semantic,
            layout,
            textures,
        })
    }
    fn encode(&self, batch: &mut Batch, path: &Path, data: Collected) -> Result<(), String> {
        let Collected {
            bodies,
            semantic,
            layout,
            textures,
        } = data;
        let draft = &self.draft;
        let files = export_files(path, &bodies, draft.format, draft.per_body);
        let comp = self.compensation();
        let scale = comp.map(|c| c.scale);
        let rounds = comp
            .map(|c| [c.holes, c.bosses])
            .filter(|v| v.iter().any(|x| *x != 0.));
        let prepared = prepare_files(&bodies, &semantic, files, draft, (scale, rounds))?;
        for (position, mut file) in prepared.into_iter().enumerate() {
            if batch.files.iter().any(|f| f.path == file.path) {
                return Err(format!("Duplicate export path: {}", file.path.display()));
            }
            let output = &file.output;
            batch.warnings.extend(output.warnings.iter().cloned());
            for name in &output.skipped {
                batch
                    .warnings
                    .push(format!("{name} excluded: no exact solid"));
            }
            for name in &output.annotations_left_out {
                batch.warnings.push(format!("Annotation omitted: {name}"));
            }
            let mut lines = Vec::new();
            for (index, b) in bodies.iter().enumerate() {
                if draft.per_body && index != position {
                    continue;
                }
                let mesh = file.previews.iter().find(|m| m.index == index);
                if draft.format.is_mesh() && mesh.is_none() {
                    batch
                        .warnings
                        .push(format!("{}: no triangles written", b.name));
                    continue;
                }
                if !draft.format.is_mesh() && b.brep.is_none() {
                    continue;
                }
                let mut line = b.name.clone();
                if let Some(layout) = &layout
                    && let Some(piece) = layout
                        .pieces
                        .iter()
                        .find(|p| p.body == b.body && p.name == b.name)
                {
                    line.push_str(&format!(" · plate {}", piece.plate + 1));
                }
                let textures = textures[index];
                if textures > 0 {
                    line.push_str(&format!(
                        " · {textures} textures {}",
                        if draft.textures && draft.format.is_mesh() {
                            "enabled"
                        } else {
                            "excluded"
                        }
                    ));
                }
                if let Some(m) = mesh {
                    line.push_str(&format!(" · {} triangles", m.mesh.indices.len() / 3));
                    if let Some(d) = m.deviation_mm {
                        line.push_str(&format!(" · sampled deviation {d:.5} mm"));
                    } else {
                        line.push_str(" · deviation unavailable");
                    }
                }
                lines.push(line);
            }
            let mut details = format!(
                "{} bodies / copies · {} bytes",
                output.written,
                output.bytes.len()
            );
            if let Some(layout) = &layout {
                details.push_str(&format!(" · {} plates in layout", layout.plates));
            }
            if draft.format.is_mesh() {
                details.push_str(&format!(" · {} triangles", output.triangles));
            }
            let image = picture(&mut file.previews);
            file.previews.clear();
            batch.rows.push(OutputFile {
                path: file.path.display().to_string(),
                details,
                bodies: lines,
                image,
            });
            batch.files.push(file);
        }
        Ok(())
    }
    fn compensation(&self) -> Option<&settings::PrintCompensation> {
        let profile = &self.printing.active;
        profile
            .compensation
            .as_ref()
            .filter(|_| profile.apply_compensation && self.draft.format.is_mesh())
    }
    fn summary(&self) -> String {
        let units = if self.draft.format == ExportFormat::Stl {
            "mm coordinates (STL is unitless)"
        } else {
            "mm"
        };
        let mut text = format!(
            "{} · {units} · {}",
            self.draft.format.label(),
            self.printing.active.name
        );
        if let Some(c) = self.compensation() {
            let [x, y, z] = c.scale;
            text.push_str(&format!(
                " · scale ×{x:.5}, ×{y:.5}, ×{z:.5} · hole/boss radius {:+.4}/{:+.4} mm",
                c.holes, c.bosses
            ));
        } else {
            text.push_str(" · scale 1:1 · compensation off");
        }
        text.push_str(if self.draft.textures && self.draft.format.is_mesh() {
            " · textures on"
        } else {
            " · textures off"
        });
        text
    }
}

/// Rebuild configurations away from the user's tab. A failed batch never
/// releases a subset of its files for writing.
pub(crate) fn configurations(
    mut doc: Document,
    path: PathBuf,
    draft: ExportDraft,
    selected: Option<Vec<BodyId>>,
    settings: settings::UserSettings,
    detail: kernel_api::TessellationSettings,
    stop: &AtomicBool,
) -> Result<Batch, String> {
    let mut registry = DocumentService::default();
    registry.set_kernel(&kernel_ogeom::QUERIES);
    workbenches::register_all_workbenches(&mut registry).map_err(|e| e.to_string())?;
    package_store::register(&mut registry, &settings.packages);
    registry.apply_settings(&settings.workbenches);
    let request = Request {
        draft,
        selected,
        printing: settings.printing,
    };
    let mut batch = Batch::default();
    let mut kernel = kernel_ogeom::OgeomKernel::new();
    let (_, table) = doc.configurations().ok_or("No configurations")?;
    for row in table.rows {
        if stop.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        doc.activate_configuration(Some(&row.name))?;
        let built = build_driver::build_all(
            &mut doc,
            &registry,
            &mut kernel,
            &detail,
            &mut crate::headless::ShapeFiles,
        );
        for note in built.notes {
            batch.warnings.push(format!("{}: {note}", row.name));
        }
        let suffix: String = row
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_. ".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let mut name = path.file_stem().unwrap_or_default().to_os_string();
        name.push(format!("-{suffix}.{}", request.draft.format.extension()));
        let output = path.with_file_name(name);
        let data = request.collect(&mut batch, &output, &doc, &registry)?;
        request.encode(&mut batch, &output, data)?;
    }
    Ok(batch)
}

impl PrintCadApp {
    pub(super) fn prepare_review(&mut self, waiting: WaitingExport) {
        let WaitingExport {
            path,
            draft,
            open_with,
            ..
        } = waiting;
        let selected = draft.selected_only.then(|| {
            self.bodies_to_export_selected()
                .into_iter()
                .map(BodyId)
                .collect::<Vec<_>>()
        });
        let mut view = ExportReview {
            id: uuid::Uuid::new_v4(),
            slicer: open_with.is_some(),
            ..Default::default()
        };
        let request = Request {
            printing: self.user_settings.printing.clone(),
            draft,
            selected,
        };
        view.summary = request.summary();
        if let Some(command) = &open_with {
            view.summary.push_str(if command.is_empty() {
                " · system slicer"
            } else {
                " · configured slicer"
            });
        }
        let builds = &self.session.builds;
        if builds.preview_feature.is_some() || !builds.previews.is_empty() {
            view.warnings.push("Open task: output uses the built solid, not the viewport's tool or translucent preview.".into());
        }
        if !builds.quiet() {
            view.warnings
                .push("Build incomplete: inspect the staged geometry before continuing.".into());
        }
        for body in builds.stopped_at_task() {
            if let Some(b) = self.session.document.body(body) {
                view.warnings.push(format!(
                    "{} stops at the edited feature; later features are missing.",
                    b.name
                ));
            }
        }
        let reservation = open_with.is_some().then(|| path.clone());
        let doc = self.whole_solids();
        let batch = request.draft.every_configuration
            && !request.draft.per_body
            && doc
                .configurations()
                .is_some_and(|(_, t)| !t.rows.is_empty());
        let started = if batch {
            let settings = self.user_settings.clone();
            let detail = self.solid_detail();
            let doc = doc.into_owned();
            Job::spawn("export configurations", 1, move |_, stop| {
                configurations(
                    doc,
                    path,
                    request.draft,
                    request.selected,
                    settings,
                    detail,
                    stop,
                )
            })
        } else {
            let mut batch = Batch::default();
            let data = request.collect(&mut batch, &path, &doc, &self.registry);
            Job::spawn("prepare export", 1, move |_, _| {
                request.encode(&mut batch, &path, data?)?;
                Ok(batch)
            })
        };
        let job = match started {
            Ok(job) => Some(job),
            Err(err) => {
                view.error = Some(err.to_string());
                None
            }
        };
        self.session.file.export_review = Some(Box::new(Review {
            view,
            job,
            files: Vec::new(),
            open_with,
            reservation,
        }));
    }
    pub(crate) fn accept_review(&mut self) {
        if self.files.export_rx.is_some() {
            app_log::warn("Another file is being written");
            return;
        }
        let Some(review) = self.session.file.export_review.as_mut() else {
            return;
        };
        if review.files.is_empty() {
            return;
        }
        let files = std::mem::take(&mut review.files);
        let open_with = review.open_with.take();
        let (tx, rx) = channel();
        match app_platform::spawn("printcad-export", move || {
            let files = commit_files(files);
            let _ = tx.send(ExportOutcome { files, open_with });
        }) {
            Ok(_) => {
                self.files.export_rx = Some(rx);
                review.reservation = None;
                self.session.file.export_review = None;
            }
            Err(e) => review.view.error = Some(format!("Could not start export: {e}")),
        }
    }
}
