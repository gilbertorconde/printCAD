//! STEP import: kernel-worker submission and response application.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::Result;
use core_document::{BodyId, ImportedGeometry, Unit};
use glam::Vec3;
use kernel_api::{ImportedModel, LengthUnit, TessellationSettings};
use tracing::info;
use uuid::Uuid;

use crate::PrintCadApp;
use crate::app::view_fit::aabb_fit_center_radius;
use crate::contract::TreeItemId;
use kernel_worker::KernelResponse;

/// Map a STEP-declared length unit onto the document's display unit enum.
fn length_unit_to_document_unit(unit: LengthUnit) -> Unit {
    match unit {
        LengthUnit::Millimetre => Unit::Mm,
        LengthUnit::Centimetre => Unit::Cm,
        LengthUnit::Metre => Unit::M,
        LengthUnit::Inch => Unit::In,
        LengthUnit::Foot => Unit::Ft,
    }
}

impl PrintCadApp {
    /// Submit a STEP/STP import to the kernel worker. Returns immediately;
    /// the response is delivered later via `drain_kernel_responses` and the
    /// document mutation happens in `apply_step_import` once the worker is
    /// done. Logging the start/finish here keeps the user oriented while the
    /// import is in flight. A file a workbench imports goes to the
    /// workbench instead (`import_with_bench`).
    pub(crate) fn import_step_at(&mut self, path: &Path, detail: TessellationSettings) {
        if self.history_at_risk()
            && !self.autosave.recovery.approved
            && self
                .registry
                .file_import_for(path)
                .and_then(|(_, import)| self.registry.command(&import.command))
                .is_some_and(|(_, spec)| spec.clears_history)
        {
            let path = path.to_owned();
            self.before_barrier("Import asset", move |app, _, allowed| {
                if allowed {
                    app.import_with_bench(&path);
                }
            });
            return;
        }
        if self.import_with_bench(path) {
            return;
        }
        // A printCAD file's bodies come in linked to it.
        if is_document(path) {
            self.insert_linked(path.to_path_buf());
            return;
        }
        app_log::info(format!(
            "Importing {} {}...",
            format_of(path),
            path.display()
        ));
        self.imports
            .owner
            .insert(path.to_path_buf(), self.session.tab);
        self.kernel_worker
            .request_step_import(path.to_path_buf(), detail);
    }

    /// Whether a kernel error is the user's own cancellation rather than a
    /// geometry failure. The kernel reports it as an ordinary `Err` carrying
    /// `OgeomError::Cancelled`'s message, so match on that.
    pub(crate) fn is_cancellation(error: &str) -> bool {
        error.contains("cancelled")
    }

    /// Drain the responses that have arrived from the kernel worker and fold
    /// them into the document. Called once per frame in `about_to_wait`.
    pub(crate) fn drain_kernel_responses(&mut self) {
        for mut response in self.kernel_worker.drain() {
            // Each answer goes to the tab it belongs to: an import to the
            // tab that asked, a solid to the tab whose body it is.
            let target = match &mut response {
                KernelResponse::StepImported { path, .. }
                | KernelResponse::StepFailed { path, .. } => self
                    .imports
                    .owner
                    .remove(path)
                    .and_then(|tab| self.tab_index_of(tab)),
                KernelResponse::SolidBuilt { body_id, .. }
                | KernelResponse::SolidFailed { body_id, .. }
                | KernelResponse::ShapeRepaired { body_id, .. }
                | KernelResponse::SolidRead { body_id, .. }
                | KernelResponse::RepairFailed { body_id, .. }
                | KernelResponse::Measured { body_id, .. }
                | KernelResponse::MinDistance { body_id, .. }
                | KernelResponse::MeshSolidBuilt { body_id, .. }
                | KernelResponse::MeshSolidFailed { body_id, .. }
                | KernelResponse::ShapeRefined { body_id, .. }
                | KernelResponse::ShapeMirrored { body_id, .. }
                | KernelResponse::SizeLimitRead { body_id, .. } => self.tab_index_of_body(body_id),
            };
            match target {
                Some(index) => self.with_tab(index, |app| app.apply_kernel_response(response)),
                // The tab closed, or the body left it, while the job ran.
                None => continue,
            }
        }
    }

    fn apply_kernel_response(&mut self, response: KernelResponse) {
        if let KernelResponse::SolidBuilt {
            body_id,
            elapsed,
            kept: false,
            ..
        } = &response
        {
            self.session.builds.times.insert(*body_id, *elapsed);
        }
        // Whether the build landing stopped at the edited feature, which
        // feature it previews and whether a newer plan waits behind it,
        // read before the next build goes and says so of itself.
        let mut partial = false;
        let mut pipe_build = None;
        let mut landed = crate::app::recompute::BuildLanded {
            built_for: None,
            outrun: false,
        };
        if let KernelResponse::SolidBuilt { body_id, .. }
        | KernelResponse::SolidFailed { body_id, .. } = &response
        {
            pipe_build = self.session.builds.pipe_builds.remove(body_id);
            if matches!(&response, KernelResponse::SolidFailed { .. })
                && let Some(stamp) = pipe_build
            {
                self.session.document.derived_mut().finish_pipe_build(stamp);
            }
            partial = self.session.builds.partial_out.remove(body_id);
            let dropped = self.session.builds.dropped.remove(body_id);
            if dropped
                && let KernelResponse::SolidFailed { failure, .. } = &response
                && failure.cancelled()
            {
                // Dropped for the plan that goes now.
                self.session.builds.stale.remove(body_id);
                self.build_landed(*body_id);
                return;
            }
            let stale = self.session.builds.stale.remove(body_id);
            landed = self.build_landed(*body_id);
            // Built from a history that is not the body's current one.
            if stale {
                if let Some(stamp) = pipe_build {
                    self.session.document.derived_mut().finish_pipe_build(stamp);
                }
                return;
            }
        }
        {
            match response {
                KernelResponse::StepImported {
                    path,
                    model,
                    raw_bytes,
                    detail,
                    elapsed,
                } => {
                    if let Some(route) = self.session.connection.remote_import_routes.remove(&path)
                    {
                        // A peer's import, re-derived locally: the bodies
                        // already exist (their ImportModel op made them);
                        // only the derived geometry lands here.
                        self.apply_remote_import_geometry(route, model);
                        let _ = std::fs::remove_file(&path);
                    } else if self.history_at_risk() {
                        self.before_barrier("Import geometry", move |app, _, allowed| {
                            if allowed {
                                app.finish_import(&path, model, raw_bytes, detail, elapsed);
                            } else {
                                app.imports.scans.remove(&path);
                                app.imports.units.remove(&path);
                            }
                        });
                    } else {
                        self.finish_import(&path, model, raw_bytes, detail, elapsed);
                    }
                }
                KernelResponse::StepFailed { path, error } => {
                    if Self::is_cancellation(&error) {
                        app_log::info(format!(
                            "{} import cancelled `{}`",
                            format_of(&path),
                            path.display()
                        ));
                        return;
                    }
                    app_log::error(format!(
                        "{} import failed `{}`: {}",
                        format_of(&path),
                        path.display(),
                        error
                    ));
                }
                KernelResponse::SolidBuilt {
                    body_id,
                    result,
                    elapsed,
                    probes,
                    projections,
                    op_features,
                    failed,
                    ..
                } => {
                    let bid = BodyId(body_id);
                    if self.session.document.body(bid).is_none() {
                        // Body deleted (e.g. undo) while the rebuild ran.
                        return;
                    }
                    build_driver::store_answers(
                        &mut self.session.document,
                        &op_features,
                        &probes,
                        &projections,
                        &result,
                        pipe_build.filter(|_| !landed.outrun),
                    );
                    if (failed.is_some() || landed.outrun)
                        && let Some(stamp) = pipe_build
                    {
                        self.session.document.derived_mut().finish_pipe_build(stamp);
                    }
                    let mut result = *result;
                    let complete = !partial;
                    let landing = crate::app::recompute::preview_landing(
                        landed,
                        self.session.builds.preview_feature.map(|f| f.0),
                        self.session.builds.previews.contains_key(&bid),
                    );
                    use crate::app::recompute::PreviewLanding;
                    match (result.preview.take(), landing) {
                        (Some(preview), PreviewLanding::Show) => {
                            self.show_feature_preview(bid, result, *preview, complete);
                        }
                        // The preview shown stays until the newer plan lands.
                        (Some(_), PreviewLanding::Keep) => {}
                        _ => {
                            self.session.builds.previews.remove(&bid);
                            build_driver::store_solid(&mut self.session.document, bid, result);
                        }
                    }
                    self.session.shape_rebuilt(bid);
                    let name = self.body_name(bid);
                    match failed {
                        Some(failed) => {
                            self.drop_failed_preview(bid);
                            self.session.builds.coarse.remove(&body_id);
                            build_driver::record_failure(&mut self.session.document, &failed);
                            app_log::error(format!(
                                "Rebuild of `{name}` failed: {}; it shows the history before",
                                failed.error
                            ));
                        }
                        None => app_log::info(format!(
                            "Rebuilt `{name}` in {:.0}ms",
                            elapsed.as_secs_f64() * 1000.0
                        )),
                    }
                }
                KernelResponse::ShapeRepaired {
                    body_id,
                    result,
                    elapsed,
                } => self.apply_shape_repair(BodyId(body_id), result, elapsed),
                KernelResponse::SolidRead {
                    body_id,
                    asset,
                    result,
                    elapsed,
                } => self.apply_shape_read(BodyId(body_id), asset, result, elapsed),
                KernelResponse::MeshSolidBuilt {
                    body_id,
                    result,
                    elapsed,
                } => self.apply_mesh_solid(BodyId(body_id), result, elapsed),
                KernelResponse::MeshSolidFailed { body_id, error } => {
                    self.session.jobs.solids.remove(&body_id);
                    let name = self.body_name(BodyId(body_id));
                    if Self::is_cancellation(&error) {
                        app_log::info(format!("Conversion of `{name}` cancelled"));
                    } else {
                        app_log::error(format!("`{name}` did not convert to a solid: {error}"));
                    }
                }
                KernelResponse::ShapeRefined {
                    body_id,
                    result,
                    elapsed,
                } => self.apply_shape_refine(BodyId(body_id), result, elapsed),
                KernelResponse::ShapeMirrored {
                    body_id,
                    from,
                    result,
                } => {
                    self.session.jobs.mirrors.remove(&body_id);
                    match result {
                        // A source that changed meanwhile asks again.
                        Ok(blob) => {
                            self.session.document.derived_mut().set_mirrored_shape(
                                BodyId(body_id),
                                &from,
                                blob,
                            );
                        }
                        Err(error) => {
                            self.session.jobs.mirrors_failed.insert(body_id, from);
                            app_log::error(format!(
                                "`{}` could not be mirrored: {error}",
                                self.body_name(BodyId(body_id))
                            ));
                        }
                    }
                }
                KernelResponse::SizeLimitRead {
                    feature,
                    reading,
                    limit,
                    elapsed,
                    ..
                } => {
                    if build_driver::store_read_limit(
                        &mut self.session.document,
                        feature,
                        reading,
                        limit,
                    ) {
                        app_log::info(format!(
                            "Read the size limit of `{}` in {:.0}ms",
                            self.session
                                .document
                                .get_feature_meta(feature)
                                .map_or("feature", |f| f.name.as_str()),
                            elapsed.as_secs_f64() * 1000.0
                        ));
                    }
                }
                KernelResponse::MinDistance { token, result, .. } => {
                    let unit = self.measure_unit();
                    self.session.tools.measurements.receive_gap(token, &result);
                    if let Some(gap) = self
                        .session
                        .tools
                        .measure
                        .as_mut()
                        .and_then(|chain| chain.gap.as_mut())
                        .filter(|gap| gap.token == token)
                    {
                        gap.found = Some(result);
                        app_log::info(gap.label(unit));
                    } else if let Some(gap) = self
                        .session
                        .tools
                        .quick_measure
                        .as_mut()
                        .and_then(|quick| quick.gap.as_mut())
                        .filter(|gap| gap.token == token)
                    {
                        gap.found = Some(result);
                    }
                }
                KernelResponse::Measured {
                    body_id,
                    revision,
                    result,
                } => {
                    let reading = match result {
                        Ok(props) => crate::contract::Physical::Ready(Box::new(props)),
                        Err(error) => crate::contract::Physical::Failed(error),
                    };
                    self.session
                        .drawn
                        .physical
                        .insert(body_id, (revision, reading));
                }
                KernelResponse::RepairFailed { body_id, error } => {
                    self.session.jobs.repairs.remove(&body_id);
                    let name = self.body_name(BodyId(body_id));
                    if Self::is_cancellation(&error) {
                        app_log::info(format!("Repair of `{name}` cancelled"));
                    } else {
                        app_log::error(format!("Repair of `{name}` failed: {error}"));
                    }
                }
                KernelResponse::SolidFailed {
                    body_id,
                    failure,
                    nothing_built,
                } => {
                    let name = self
                        .session
                        .document
                        .body(BodyId(body_id))
                        .map(|b| b.name.clone())
                        .unwrap_or_else(|| "body".to_string());
                    // A cancellation is not a defect: leave the feature
                    // unbadged and the body on its last good solid. The next
                    // edit marks it dirty and rebuilds.
                    if failure.cancelled() {
                        // Do not automatically restart a cancelled preview or
                        // detail pass. A newer edit owns its own follow-up.
                        if !landed.outrun {
                            self.session.builds.preview_rest.remove(&body_id);
                            self.session.builds.coarse.remove(&body_id);
                            self.session.builds.moving.remove(&body_id);
                        }
                        app_log::info(format!("Rebuild of `{name}` cancelled"));
                        return;
                    }
                    self.drop_failed_preview(BodyId(body_id));
                    // Built again finely, it would fail the same way.
                    self.session.builds.coarse.remove(&body_id);
                    // Pin the failure on the culprit feature; the panel and
                    // tree surface it, and the features after it say they
                    // were left out.
                    build_driver::record_failure(&mut self.session.document, &failure);
                    // The first feature failed: nothing of the history
                    // builds, and a shape left from before would be stale.
                    let bid = BodyId(body_id);
                    if nothing_built && !self.session.document.body_solid_is_imported(bid) {
                        self.session.builds.previews.remove(&bid);
                        build_driver::clear_unbuilt(&mut self.session.document, bid);
                    }
                    app_log::error(format!("Rebuild of `{name}` failed: {}", failure.error));
                }
            }
        }
    }

    /// Land a re-derived remote import's meshes on the bodies the peer's
    /// op created. Import order is the correspondence: the kernel is
    /// deterministic at any thread count, so the n-th imported body is the
    /// n-th id the op carried.
    fn apply_remote_import_geometry(
        &mut self,
        route: crate::RemoteImportRoute,
        imported: ImportedModel,
    ) {
        let bodies = imported.bodies;
        if bodies.len() != route.body_ids.len() {
            app_log::error(format!(
                "Remote import mismatch: peer created {} bodies, re-derivation produced {}; geometry left empty",
                route.body_ids.len(),
                bodies.len()
            ));
            return;
        }
        let count = bodies.len();
        for (body, body_id) in bodies.into_iter().zip(&route.body_ids) {
            self.session.document.derived_mut().set_imported_brep_data(
                *body_id,
                body.brep_blob,
                body.face_colors.clone(),
            );
            self.session.document.derived_mut().set_imported_geometry(
                *body_id,
                ImportedGeometry {
                    mesh: Arc::new(body.mesh),
                    source_asset: Some(route.asset_id),
                    revision: 0,
                    bounds_mm: body.bounds_mm,
                    brep_blob_path: None,
                    mesh_path: None,
                    face_colors_path: None,
                    health: body.health,
                },
            );
        }
        app_log::info(format!("Remote import materialized: {count} bodies"));
    }

    fn finish_import(
        &mut self,
        path: &Path,
        model: ImportedModel,
        raw_bytes: Vec<u8>,
        detail: TessellationSettings,
        elapsed: Duration,
    ) {
        if let Err(err) = self.apply_step_import(path, model, raw_bytes, detail, elapsed) {
            app_log::error(format!(
                "Failed to apply {} import {}: {err}",
                format_of(path),
                path.display()
            ));
        }
    }

    /// Register the imported bodies and raw asset bytes on the document and
    /// frame the camera around the new geometry, on the UI thread once the
    /// worker has done the heavy work.
    fn apply_step_import(
        &mut self,
        path: &Path,
        imported: ImportedModel,
        raw_bytes: Vec<u8>,
        detail: TessellationSettings,
        elapsed: Duration,
    ) -> Result<()> {
        let apply_start = Instant::now();
        let raw_len = raw_bytes.len();
        let mut imported = imported;
        let mut args = serde_json::Map::from_iter([(
            "path".to_string(),
            serde_json::json!(path.display().to_string()),
        )]);
        if self.imports.scans.contains(path) {
            args.insert("scan".into(), serde_json::json!(true));
        }
        if let Some(unit) = self.imports.units.get(path) {
            args.insert(
                "units".into(),
                serde_json::json!(crate::scans::unit_key(*unit)),
            );
        }
        self.record_calls(vec![core_document::Recorded {
            id: "file.import".into(),
            args,
            result: serde_json::Value::Null,
        }]);
        let unit = self
            .imports
            .units
            .remove(path)
            .unwrap_or(kernel_api::LengthUnit::Millimetre);
        crate::scans::scale_to_millimetres(&mut imported, unit);
        let landed = land_import(
            &mut self.session.document,
            path,
            imported,
            raw_bytes,
            detail,
        );
        if self.imports.scans.remove(path) {
            crate::scans::mark_scans(&mut self.session.document, &landed.bodies, unit);
        }

        // The reader's warnings never reach the terminal one by one: a
        // thousand lines help nobody. With the diagnostic on they go to a
        // file, whole, which is what gets sent to a developer; otherwise one
        // line says how many there were and where the switch is.
        if !landed.report.is_clean() && !self.user_settings.diagnostics.import_report {
            app_log::warn(format!(
                "{} import read with {} warnings and {} untrimmed faces \
                 (Preferences › General › Diagnostics writes them to a file)",
                format_of(path),
                landed.report.warnings.len(),
                landed.report.untrimmed_faces.len()
            ));
        } else if !landed.report.is_clean() {
            match crate::app::import_report::write(
                path,
                raw_len,
                landed.bodies.len(),
                &landed.report,
            ) {
                Ok(written) => app_log::warn(format!(
                    "{} import read with {} warnings and {} untrimmed faces; report at {}",
                    format_of(path),
                    landed.report.warnings.len(),
                    landed.report.untrimmed_faces.len(),
                    written.display()
                )),
                Err(err) => app_log::warn(format!(
                    "{} import read with {} warnings; the report could not be written: {err}",
                    format_of(path),
                    landed.report.warnings.len()
                )),
            }
        }

        if landed.bodies.is_empty() {
            app_log::warn(format!(
                "{} import produced no geometry: {}",
                format_of(path),
                path.display()
            ));
            return Ok(());
        }
        let pending_note = if landed.meshes_pending {
            "background tessellation may still be running"
        } else {
            "mesh from import (no pending tessellation)"
        };
        // The checker's verdict reaches the user as a count here and as red
        // rows in the tree, where each broken body offers its repair.
        if landed.broken > 0 {
            app_log::warn(format!(
                "{} of {} bodies have shape defects the kernel's checker calls broken; \
                 they show red in the tree, and right-click › Repair shape runs its repair",
                landed.broken,
                landed.bodies.len()
            ));
        }

        if let Some((aabb_min, aabb_max)) = landed.bounds {
            let (center, radius) = aabb_fit_center_radius(aabb_min, aabb_max);
            self.session
                .view
                .camera
                .reset_to_fit(center, radius, &self.user_settings.camera);
        }

        if let Some(body_id) = landed.bodies.first().copied() {
            self.session.active_body_id = Some(body_id);
            // The tree draws imported parts as their own rows and hides the
            // body behind them, so point the selection at the row on screen.
            self.session.selection.tree = Some(
                self.session
                    .document
                    .imported_object_for_body(body_id)
                    .map(TreeItemId::ImportedObject)
                    .unwrap_or(TreeItemId::Body(body_id)),
            );
            // No viewport selection: the first click on the model picks a
            // face rather than undoing a selection nobody made.
            self.session.selection.body = None;
            self.session.selection.last_select_click = None;
        }

        if let Some(unit) = landed.unit {
            app_log::info(format!(
                "Display unit set to {} from imported {} `{}`",
                unit.short_label(),
                format_of(path),
                path.display()
            ));
        }

        self.remember_recent_dir(path);
        self.session.screen = crate::contract::Screen::Workspace;
        let apply_ms = apply_start.elapsed().as_secs_f64() * 1000.0;
        info!(
            path = %path.display(),
            apply_to_document_ms = format!("{apply_ms:.2}"),
            worker_elapsed_ms = format!("{:.2}", elapsed.as_secs_f64() * 1000.0),
            "STEP import timing (UI thread apply)"
        );
        app_log::info(format!(
            "Imported {} `{}` in {:.0}ms worker + {:.1}ms apply: {} bodies ({} triangles; {pending_note})",
            format_of(path),
            path.display(),
            elapsed.as_secs_f64() * 1000.0,
            apply_ms,
            landed.bodies.len(),
            landed.triangles,
        ));

        // ImportModel is a history barrier; closing the boundary clears undo.
        self.close_gesture();

        Ok(())
    }
}

/// What landing an import in a document made of it.
pub(crate) struct Landed {
    /// The reader's warnings, for whoever reports them.
    pub report: kernel_api::ImportReport,
    /// The bodies made, in the file's order; none when it held no geometry
    /// and nothing was written.
    pub bodies: Vec<BodyId>,
    /// Their bounds together, in mm.
    pub bounds: Option<(Vec3, Vec3)>,
    /// How many the kernel's checker calls broken.
    pub broken: usize,
    pub triangles: usize,
    /// Some body's shape came without its mesh, which meshing still makes.
    pub meshes_pending: bool,
    /// The display unit taken from the file, on a document that had none.
    pub unit: Option<Unit>,
}

/// Land a read import in `document`: the file as an asset, its bodies and
/// their graph and annotations, and on a fresh document its unit, as one
/// op (a history barrier), then each body's shape and mesh as derived
/// state. The app's import and `printcad --script`'s land alike.
pub(crate) fn land_import(
    document: &mut core_document::Document,
    path: &Path,
    imported: ImportedModel,
    raw_bytes: Vec<u8>,
    detail: TessellationSettings,
) -> Landed {
    // Whether the document is fresh, read before any write so the
    // auto-unit pick below is not confused by the bodies the import adds.
    let was_fresh_document = document.bodies().is_empty()
        && !document.assets().any(|_| true)
        && document.derived().imported_geometries().next().is_none();

    let ImportedModel {
        bodies: imported_bodies,
        report,
        nodes: imported_nodes,
        source_unit,
        annotations,
    } = imported;

    if imported_bodies.is_empty() {
        return Landed {
            report,
            bodies: Vec::new(),
            bounds: None,
            broken: 0,
            triangles: 0,
            meshes_pending: false,
            unit: None,
        };
    }
    let detected_unit = source_unit.map(length_unit_to_document_unit);

    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "step".to_string());
    let asset = core_document::AssetReference::new(
        format!("assets/{}.{}", uuid::Uuid::new_v4(), extension),
        core_document::AssetType::from_extension(&extension),
        serde_json::json!({
            "source_path": path.display().to_string(),
            "body_count": imported_bodies.len(),
        }),
    );
    let asset_id = asset.id;

    let mut total_triangles: usize = 0;
    let mut combined_min = [f32::INFINITY; 3];
    let mut combined_max = [f32::NEG_INFINITY; 3];

    // Identities are resolved here, before any document write, so the
    // whole import can land as ONE op with the derived geometry keyed
    // to the same ids afterwards.
    let import_epoch_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut unnamed_index = document.bodies().len();
    let body_inits: Vec<core_document::op::ImportedBodyInit> = imported_bodies
        .iter()
        .map(|body| {
            let name = body.name.clone().unwrap_or_else(|| {
                unnamed_index += 1;
                format!("body{unnamed_index}")
            });
            core_document::op::ImportedBodyInit {
                id: BodyId::new(),
                name,
                created_at: import_epoch_ms,
            }
        })
        .collect();
    let body_ids_by_import_index: Vec<BodyId> = body_inits.iter().map(|init| init.id).collect();

    for body in &imported_bodies {
        total_triangles += body.mesh.indices.len() / 3;
        if let Some((min, max)) = body.bounds_mm {
            for axis in 0..3 {
                combined_min[axis] = combined_min[axis].min(min[axis]);
                combined_max[axis] = combined_max[axis].max(max[axis]);
            }
        } else if let Some((min, max)) = body.mesh.bounds() {
            for axis in 0..3 {
                combined_min[axis] = combined_min[axis].min(min[axis]);
                combined_max[axis] = combined_max[axis].max(max[axis]);
            }
        }
    }

    let mut roots = Vec::new();
    let mut nodes_map = HashMap::new();
    if !imported_nodes.is_empty() {
        let mut id_map = HashMap::with_capacity(imported_nodes.len());
        for src in &imported_nodes {
            id_map.insert(src.id, Uuid::new_v4());
        }
        let mut claimed_body_indices: HashMap<usize, Uuid> = HashMap::new();
        // Keep the kernel's preorder emission order so siblings appear
        // in source-file order instead of HashMap-iteration order.
        let mut parent_links_in_order: Vec<(Uuid, Uuid)> = Vec::with_capacity(imported_nodes.len());
        for src in imported_nodes {
            let Some(doc_id) = id_map.get(&src.id).copied() else {
                continue;
            };
            let parent_id = src.parent_id.and_then(|pid| id_map.get(&pid).copied());
            let body_id = src.body_index.and_then(|idx| {
                if let std::collections::hash_map::Entry::Vacant(e) =
                    claimed_body_indices.entry(idx)
                {
                    let out = body_ids_by_import_index.get(idx).copied();
                    if out.is_some() {
                        e.insert(doc_id);
                    }
                    out
                } else {
                    // The same tessellated body can appear on both an
                    // instance node and its referred prototype node.
                    // Bind it once (first owner) so visibility links stay stable.
                    None
                }
            });
            let name = src.name.unwrap_or_else(|| match src.kind {
                kernel_api::ImportedNodeKind::Assembly => "Assembly".to_string(),
                kernel_api::ImportedNodeKind::Part => "Part".to_string(),
                kernel_api::ImportedNodeKind::Instance => "Instance".to_string(),
                kernel_api::ImportedNodeKind::Annotations => "Annotations".to_string(),
                kernel_api::ImportedNodeKind::Annotation => "Annotation".to_string(),
            });
            let layers = body_id
                .and(src.body_index)
                .and_then(|idx| imported_bodies.get(idx))
                .map(|body| body.layers.clone())
                .unwrap_or_default();
            let node = core_document::ImportedObjectNode {
                id: doc_id,
                parent_id,
                children: Vec::new(),
                kind: src.kind,
                name,
                visible: src.visible,
                body_id,
                local_transform: src.local_transform,
                annotation: None,
                layers,
            };
            if let Some(parent) = parent_id {
                parent_links_in_order.push((doc_id, parent));
            } else {
                roots.push(doc_id);
            }
            nodes_map.insert(doc_id, node);
        }
        for (child, parent) in parent_links_in_order {
            if let Some(parent_node) = nodes_map.get_mut(&parent) {
                parent_node.children.push(child);
            }
        }
    }
    // The file's annotations, as one group under the model they came
    // with, each tied to the body it describes.
    if !annotations.is_empty() {
        let group_id = Uuid::new_v4();
        let parent_id = roots.first().copied();
        let mut children = Vec::with_capacity(annotations.len());
        for annotation in annotations {
            let id = Uuid::new_v4();
            children.push(id);
            nodes_map.insert(
                id,
                core_document::ImportedObjectNode {
                    id,
                    parent_id: Some(group_id),
                    children: Vec::new(),
                    kind: kernel_api::ImportedNodeKind::Annotation,
                    name: annotation.name,
                    visible: true,
                    body_id: None,
                    local_transform: None,
                    annotation: Some(core_document::Annotation {
                        kind: annotation.kind,
                        text: annotation.text,
                        polylines: annotation.polylines,
                        anchor: annotation.anchor,
                        body: annotation
                            .body_index
                            .and_then(|idx| body_ids_by_import_index.get(idx).copied()),
                    }),
                    layers: Vec::new(),
                },
            );
        }
        nodes_map.insert(
            group_id,
            core_document::ImportedObjectNode {
                id: group_id,
                parent_id,
                children,
                kind: kernel_api::ImportedNodeKind::Annotations,
                name: "Annotations".to_string(),
                visible: true,
                body_id: None,
                local_transform: None,
                annotation: None,
                layers: Vec::new(),
            },
        );
        match parent_id.and_then(|parent| nodes_map.get_mut(&parent)) {
            Some(parent) => parent.children.push(group_id),
            None => roots.push(group_id),
        }
    }
    // On a fresh document the file's declared unit becomes the display
    // unit, and it rides inside the import op; on a working document the
    // user's choice stands.
    let adopt_unit = if was_fresh_document {
        detected_unit
    } else {
        None
    };

    // The whole import is one atomic op: asset + bytes + bodies + graph
    // + unit. Geometry lands separately below: derived, not replicated.
    document.apply_import(
        asset,
        raw_bytes,
        detail.clone(),
        body_inits,
        roots,
        nodes_map.into_values().collect(),
        adopt_unit,
    );

    let broken = imported_bodies
        .iter()
        .filter(|b| b.health.as_ref().is_some_and(|h| h.is_broken()))
        .count();
    let meshes_pending = imported_bodies
        .iter()
        .any(|b| !b.brep_blob.is_empty() && b.mesh.positions.is_empty());
    for (body, body_id) in imported_bodies.into_iter().zip(&body_ids_by_import_index) {
        document.derived_mut().set_imported_brep_data(
            *body_id,
            body.brep_blob,
            body.face_colors.clone(),
        );
        document.derived_mut().set_imported_geometry(
            *body_id,
            ImportedGeometry {
                mesh: Arc::new(body.mesh),
                source_asset: Some(asset_id),
                revision: 0,
                bounds_mm: body.bounds_mm,
                brep_blob_path: None,
                mesh_path: None,
                face_colors_path: None,
                health: body.health,
            },
        );
    }

    let bounds = (combined_min[0] <= combined_max[0]).then(|| {
        (
            Vec3::from_array(combined_min),
            Vec3::from_array(combined_max),
        )
    });
    Landed {
        report,
        bodies: body_ids_by_import_index,
        bounds,
        broken,
        triangles: total_triangles,
        meshes_pending,
        unit: adopt_unit,
    }
}

/// The format a path names, for log lines.
fn format_of(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("iges" | "igs") => "IGES",
        Some("stl") => "STL",
        Some("obj") => "OBJ",
        Some("3mf") => "3MF",
        Some("ply") => "PLY",
        Some("glb" | "gltf") => "glTF",
        Some("wrl" | "vrml") => "VRML",
        _ => "STEP",
    }
}

/// Whether `path` names a printCAD document.
pub(crate) fn is_document(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("prtcad"))
}
