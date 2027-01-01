//! Assistant proposals run once against an owned document, with fresh built-in
//! benches. Only the commands listed here may execute; neither a read-only
//! declaration nor an approval grants a proposal access to files or the UI.
//! Fonts must be bundled, and shapes needing file intake are reported rather
//! than read. The returned document keeps its pending ops for reviewed apply.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use core_document::{
    CommandArgs, CommandError, CommandResult, CommandSpec, Document, DocumentService,
};
use scripting::{Event, Job, RunOutput};
use serde_json::Value;

use super::Headless;

const STOP_INTERVAL: Duration = Duration::from_millis(10);

type Proposal = (Document, DocumentService, RunOutput, Vec<String>);

/// Execute a proposal without touching the live document or consuming its ops.
/// Runtime and build failures stay in the output so the review can show them.
/// Setup failures and a proposal cancelled before it starts return an error.
pub(crate) fn propose(
    document: Document,
    printing: &settings::PrintingSettings,
    job: Job,
    stop: &AtomicBool,
) -> Result<Proposal, String> {
    if stop.load(Ordering::Relaxed) {
        return Err(scripting::STOPPED.into());
    }
    for (_, feature) in document.feature_tree().all_nodes() {
        bundled_fonts(&feature.data)?;
    }
    let mut registry = DocumentService::default();
    workbenches::register_all_workbenches(&mut registry).map_err(|e| e.to_string())?;
    let specs = crate::app::scripts::command_specs(&registry);
    let mut host = ProposalHost {
        headless: Headless {
            registry,
            document,
            printing,
            file: None,
            journal: None,
        },
        specs,
        executed: Vec::new(),
        refusal: None,
        build_notes: Vec::new(),
        stop,
    };
    let watch = kernel_ogeom::Watch::new();
    let canceller = watch.canceller();
    let mut output = std::thread::scope(|scope| {
        let (done, until_done) = mpsc::channel::<()>();
        scope.spawn(move || {
            loop {
                if stop.load(Ordering::Relaxed) {
                    canceller.cancel();
                    break;
                }
                if until_done.recv_timeout(STOP_INTERVAL) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
            }
        });
        let output = kernel_ogeom::watched(&watch, || {
            let mut runner = scripting::ScriptThread::spawn(|| {});
            let commands = host
                .specs
                .iter()
                .filter(|s| in_scope(&s.id))
                .cloned()
                .collect();
            runner.submit_for_agent(job, commands, scripting::AGENT_TIME_LIMIT);
            let mut output = loop {
                if stop.load(Ordering::Relaxed) {
                    runner.stop();
                }
                match runner.next_event(STOP_INTERVAL) {
                    Some(Event::Call { id, args, reply }) => {
                        let _ = reply.send(host.call(&id, args));
                    }
                    Some(Event::Finished { output, .. }) => break output,
                    Some(Event::Started { .. } | Event::Printed(_)) | None => {}
                }
            };
            if stop.load(Ordering::Relaxed) {
                add_error(&mut output, scripting::STOPPED);
            } else {
                let failures = host.rebuild();
                if !failures.is_empty() {
                    add_error(
                        &mut output,
                        &format!("model build errors: {}", Value::Array(failures)),
                    );
                }
            }
            output
        });
        drop(done);
        output
    });
    if stop.load(Ordering::Relaxed) {
        add_error(&mut output, scripting::STOPPED);
    }
    if let Some(refusal) = host.refusal {
        add_error(&mut output, &refusal);
    }
    output.printed.extend(host.build_notes);
    Ok((
        host.headless.document,
        host.headless.registry,
        output,
        host.executed,
    ))
}

fn add_error(output: &mut RunOutput, error: &str) {
    match &mut output.error {
        Some(existing) if !existing.contains(error) => {
            existing.push('\n');
            existing.push_str(error);
        }
        None => output.error = Some(error.into()),
        Some(_) => {}
    }
}

struct ProposalHost<'a> {
    headless: Headless<'a>,
    specs: Vec<CommandSpec>,
    executed: Vec<String>,
    refusal: Option<String>,
    build_notes: Vec<String>,
    stop: &'a AtomicBool,
}

impl ProposalHost<'_> {
    fn call(&mut self, id: &str, mut args: CommandArgs) -> CommandResult {
        if self.stop.load(Ordering::Relaxed) {
            return Err(CommandError::failed(scripting::STOPPED));
        }
        let id = core_document::renamed::command(id);
        let checked = (|| {
            let spec = self
                .specs
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| format!("unknown proposal command `{id}`"))?;
            crate::app::mcp::agent_check(&spec.agent, &id, false)?;
            if !in_scope(&id) {
                return Err(format!(
                    "`{id}` is outside a proposal's document-modeling scope"
                ));
            }
            for value in args.values() {
                bundled_fonts(value)?;
            }
            if args
                .get("font")
                .is_some_and(|font| font.as_str().is_some_and(|font| !allowed_font(font)))
            {
                return Err(
                    "proposals use only bundled fonts; external font access is not allowed".into(),
                );
            }
            Ok(())
        })();
        if let Err(why) = checked {
            self.refusal.get_or_insert_with(|| why.clone());
            return Err(CommandError::failed(why));
        }
        if matches!(
            &*id,
            "doc.note_add" | "doc.note_set" | "doc.delete" | "doc.rename"
        ) {
            args.insert("author".into(), Value::String("agent".into()));
        }
        let spec = self
            .specs
            .iter()
            .find(|s| s.id == id)
            .expect("checked spec");
        spec.check(&args)?;
        self.executed.push(id.to_string());
        if id == "doc.rebuild" {
            return Ok(Value::Array(self.rebuild()));
        }
        // No journal: the review applies these exact ops, not a script replay.
        let answer = self.headless.call_one(&id, args);
        self.headless.settle_formulas();
        answer
    }

    fn rebuild(&mut self) -> Vec<Value> {
        if self.stop.load(Ordering::Relaxed) {
            return vec![Value::String(scripting::STOPPED.into())];
        }
        let built = build_driver::build_all(
            &mut self.headless.document,
            &self.headless.registry,
            &mut kernel_ogeom::OgeomKernel::new(),
            &kernel_api::TessellationSettings::default(),
            &mut (),
        );
        self.build_notes.extend(built.notes);
        for body in built.bodies {
            match body.kernel {
                build_driver::KernelStep::Cancelled => {
                    self.build_notes.push(scripting::STOPPED.into())
                }
                build_driver::KernelStep::Panicked(why) => self
                    .build_notes
                    .push(format!("body {} could not build: {why}", body.body.0)),
                _ => {}
            }
        }
        let mut failures = crate::app::scripts::rebuild_failures(&self.headless.document);
        for (body, asset) in self.headless.document.bodies_awaiting_shape() {
            failures.push(serde_json::json!({
                "body": body.0.to_string(),
                "asset": asset.to_string(),
                "error": "this shape needs file intake, which a proposal cannot perform",
            }));
        }
        for note in &self.build_notes {
            failures.push(serde_json::json!({"error": note}));
        }
        failures
    }
}

fn allowed_font(font: &str) -> bool {
    matches!(
        font,
        "IBM Plex Sans" | "IBM Plex Sans SemiBold" | "IBM Plex Mono"
    )
}

/// Font names also occur inside restored sketches and described feature fields.
/// Check their data before a bench can evaluate or rebuild it.
fn bundled_fonts(value: &Value) -> Result<(), String> {
    match value {
        Value::Object(fields) => {
            if let Some(font) = fields.get("font").and_then(Value::as_str)
                && !allowed_font(font)
            {
                return Err(
                    "proposals use only bundled fonts; external font access is not allowed".into(),
                );
            }
            for value in fields.values() {
                bundled_fonts(value)?;
            }
        }
        Value::Array(items) => {
            for value in items {
                bundled_fonts(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// A positive capability boundary: new commands are unavailable until their
/// effects have been reviewed here, even when registered as read-only.
fn in_scope(id: &str) -> bool {
    matches!(
        id,
        "doc.info"
            | "doc.agent_rules"
            | "doc.bodies"
            | "doc.features"
            | "doc.feature"
            | "doc.parameters"
            | "doc.set_formula"
            | "doc.set_value"
            | "doc.coupon"
            | "doc.new_body"
            | "doc.rename"
            | "doc.set_body"
            | "doc.set_textures"
            | "doc.set_face_color"
            | "doc.linked_copy"
            | "doc.array"
            | "doc.set_array"
            | "doc.move_after"
            | "doc.recompute"
            | "doc.set_visible"
            | "doc.delete"
            | "doc.suppress"
            | "doc.move"
            | "doc.set_tip"
            | "doc.rebuild"
            | "doc.note_add"
            | "doc.note_set"
            | "doc.notes_open"
            | "doc.notes"
            | "doc.faces"
            | "doc.edges"
            | "doc.measure"
            | "doc.sections"
            | "doc.save_section"
            | "doc.remove_section"
            | "var.new"
            | "var.set"
            | "var.remove"
            | "var.rename"
            | "var.list"
            | "var.eval"
            | "config.list"
            | "config.new"
            | "config.remove"
            | "config.rename"
            | "config.add_variable"
            | "config.remove_variable"
            | "config.set"
            | "config.leave_out"
            | "config.activate"
            | "sketch.new"
            | "sketch.set_image"
            | "sketch.point"
            | "sketch.line"
            | "sketch.polyline"
            | "sketch.rect"
            | "sketch.circle"
            | "sketch.arc"
            | "sketch.export_csv"
            | "sketch.align_image"
            | "sketch.turn_image"
            | "sketch.bolt_circle"
            | "sketch.calibrate_axis"
            | "sketch.image_profile"
            | "sketch.calibrate_image"
            | "sketch.image_objects"
            | "sketch.fit_edge"
            | "sketch.candidates"
            | "sketch.design_values"
            | "sketch.geometry"
            | "sketch.constrain"
            | "sketch.set_value"
            | "sketch.draw"
            | "sketch.drag"
            | "sketch.attachment"
            | "sketch.external_from"
            | "sketch.external_defining"
            | "sketch.solver_settings"
            | "sketch.repair"
            | "sketch.restore"
            | "sketch.set_plane"
            | "sketch.array"
            | "sketch.text"
            | "sketch.text_edit"
            | "sketch.explode_text"
            | "sketch.to_bspline"
            | "sketch.spline_degree"
            | "sketch.insert_knot"
            | "sketch.knot_multiplicity"
            | "sketch.spline_knots"
            | "sketch.spline_weight"
            | "sketch.join"
            | "sketch.set_constraint"
            | "sketch.mirror_sketch"
            | "sketch.merge"
            | "sketch.carbon_copy"
            | "sketch.paste"
            | "sketch.external"
            | "sketch.fit_scan"
            | "sketch.intersection"
            | "sketch.constraints"
            | "sketch.regions"
            | "sketch.wall_thickness"
            | "sketch.status"
            | "sketch.delete"
            | "sketch.construction"
            | "sketch.internal_geometry"
            | "sketch.remove_axis_alignment"
            | "sketch.generator"
            | "design.pad"
            | "design.pocket"
            | "design.revolve"
            | "design.groove"
            | "design.loft"
            | "design.subtractive_loft"
            | "design.pipe"
            | "design.subtractive_pipe"
            | "design.two_rail"
            | "design.helix"
            | "design.subtractive_helix"
            | "design.primitive"
            | "design.subtractive_primitive"
            | "design.hole"
            | "design.thread"
            | "design.rib"
            | "design.fillet"
            | "design.chamfer"
            | "design.draft"
            | "design.thickness"
            | "design.delete_faces"
            | "design.defeature"
            | "design.offset_faces"
            | "design.scale_body"
            | "design.offset_solid"
            | "design.move_faces"
            | "design.project"
            | "design.text"
            | "design.mirror"
            | "design.linear_pattern"
            | "design.polar_pattern"
            | "design.circular_pattern"
            | "design.point_pattern"
            | "design.path_pattern"
            | "design.fill_pattern"
            | "design.scaled"
            | "design.boolean"
            | "design.set"
            | "design.datum"
            | "design.borrow"
            | "design.read_hole"
            | "design.snap_to_scan"
            | "design.scan_symmetry"
            | "design.read_thread"
            | "design.scan_deviation"
            | "design.recognize_holes"
            | "design.split"
            | "design.separate"
            | "design.section"
            | "design.freeze"
            | "design.map_sketch"
            | "design.move_to_body"
            | "design.duplicate"
            | "design.centre_line"
            | "design.gear"
            | "design.sprocket"
            | "design.shaft"
            | "design.keyway"
            | "surface.extrude"
            | "surface.revolve"
            | "surface.planar"
            | "surface.fill"
            | "surface.ruled"
            | "surface.loft"
            | "surface.sweep"
            | "surface.offset"
            | "surface.extend"
            | "surface.blend"
            | "surface.split"
            | "surface.sew"
            | "surface.fillet"
            | "surface.fillet_faces"
            | "surface.thicken"
            | "surface.trim"
            | "surface.mirror"
            | "surface.fit_scan"
            | "surface.trim_scan"
            | "surface.fit_scan_spline"
            | "surface.fit_network"
            | "surface.check"
            | "surface.set"
            | "asm.mate"
            | "asm.align"
            | "asm.angle"
            | "asm.hinge"
            | "asm.slider"
            | "asm.fix"
            | "asm.parallel"
            | "asm.perpendicular"
            | "asm.distance"
            | "asm.tangent"
            | "asm.ball"
            | "asm.universal"
            | "asm.slot"
            | "asm.path"
            | "asm.cam"
            | "asm.width"
            | "asm.couple"
            | "asm.set"
            | "asm.copy"
            | "asm.mirror"
            | "asm.replace"
            | "asm.group"
            | "asm.component"
            | "asm.component_set"
            | "asm.component_add"
            | "asm.component_remove"
            | "asm.motion"
            | "asm.motion_frames"
            | "asm.trace"
            | "asm.exploded_view"
            | "asm.explode_at"
            | "asm.save_state"
            | "asm.restore_state"
            | "asm.redundant"
            | "asm.motion_clashes"
            | "asm.turn"
            | "asm.flip"
            | "asm.turn90"
            | "asm.unmet"
            | "asm.interference"
            | "asm.mass"
            | "asm.parts"
            | "asm.part"
            | "asm.print_material"
            | "asm.parts_table"
            | "asm.travel"
            | "asm.ground"
            | "asm.freedom"
            | "asm.solve"
            | "asm.placement"
            | "asm.place"
            | "asm.move"
            | "inspect.align_datums"
            | "inspect.align_points"
            | "inspect.auto_align"
            | "inspect.use_symmetry"
            | "inspect.section"
            | "inspect.shadow"
            | "inspect.pin"
            | "inspect.element_map"
            | "inspect.compensation"
            | "inspect.tolerance"
            | "inspect.walls"
            | "inspect.element_solid"
            | "inspect.clearance"
            | "inspect.overhang"
            | "inspect.hot_spots"
            | "inspect.volume_errors"
            | "inspect.best_fit"
            | "inspect.move"
            | "inspect.reset_alignment"
            | "inspect.compare"
            | "inspect.construct"
            | "inspect.fit"
            | "inspect.dimension"
            | "inspect.grow"
            | "mesh.boolean"
            | "mesh.thicken"
            | "mesh.preview_cut"
            | "mesh.fill"
            | "mesh.smooth"
            | "mesh.offset"
            | "mesh.reduce"
            | "mesh.remesh"
            | "mesh.subdivide"
            | "mesh.repair_intersections"
            | "mesh.result"
            | "mesh.set"
            | "mesh.islands"
            | "mesh.delete"
            | "mesh.flip"
            | "mesh.cut"
            | "mesh.split"
            | "mesh.intersections"
            | "mesh.deviation"
            | "mesh.inspect"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn script(source: &str) -> Job {
        Job::Script {
            source: source.into(),
            name: "proposal".into(),
        }
    }

    #[test]
    fn models_on_a_copy_preserving_ops_output_and_real_solid() {
        let original = Document::new("Live");
        let (mut preview, _, output, calls) = propose(
            original.clone(),
            &Default::default(),
            script(
                r#"
                assert(io == nil and os == nil and package == nil and debug == nil)
                assert(load == nil and loadfile == nil and dofile == nil)
                local s = pc.sketch.new{plane = "XY"}
                pc.sketch.rect{sketch = s, x = 0, y = 0, width = 20, height = 10}
                pc.design.pad{sketch = s, length = 5}
                print("review me")
                return {sketch = s, answer = 42}
            "#,
            ),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(output.error.is_none(), "{:?}", output.error);
        assert_eq!(output.printed, ["review me"]);
        assert_eq!(output.returned.as_ref().unwrap()["answer"], 42);
        assert_eq!(calls, ["sketch.new", "sketch.rect", "design.pad"]);
        assert_eq!(original.feature_tree().all_nodes().count(), 0);
        let body = preview.bodies().first().unwrap().id;
        let geometry = preview.derived().imported_geometry(body).unwrap();
        let (lo, hi) = geometry.bounds().unwrap();
        for (actual, expected) in lo.into_iter().zip([0.0, 0.0, 0.0]) {
            assert!((actual - expected).abs() < 1e-3);
        }
        for (actual, expected) in hi.into_iter().zip([20.0, 10.0, 5.0]) {
            assert!((actual - expected).abs() < 1e-3);
        }
        assert!(!preview.take_pending_ops().is_empty());
    }

    #[test]
    fn refuses_side_effects_and_permissions_before_execution_even_when_caught() {
        let path = std::env::temp_dir().join(format!("proposal-denied-{}", uuid::Uuid::new_v4()));
        let quoted = serde_json::to_string(&path.to_string_lossy()).unwrap();
        let source = format!(
            r#"
            local attempts = {{
                function() pc.doc.set_agent_rules{{rules = "changed"}} end,
                function() pc.doc.note_remove{{number = 1}} end,
                function() pc.file.save_as{{path = {quoted}}} end,
                function() pc.file.temp_path{{name = "denied", text = "denied"}} end,
                function() pc.doc.picture{{path = {quoted}}} end,
                function() pc.sketch.import_svg{{path = {quoted}}} end,
                function() pc.inspect.map_export{{path = {quoted}}} end,
                function() pc.inspect.report{{path = {quoted}}} end,
                function() pc.app.quit() end,
                function() pc.asm.select_joints() end,
                function() pc.sketch.section_view() end,
                function() pc.unreviewed.command() end,
            }}
            for _, attempt in ipairs(attempts) do assert(not pcall(attempt)) end
            return "caught"
        "#
        );
        let (mut preview, _, output, calls) = propose(
            Document::new("Live"),
            &Default::default(),
            script(&source),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(
            output
                .error
                .as_deref()
                .unwrap()
                .contains("does not let an agent")
        );
        assert_eq!(output.returned, Some(json!("caught")));
        assert!(calls.is_empty());
        assert!(preview.take_pending_ops().is_empty());
        assert!(!path.exists());
        for id in ["doc.picture", "sketch.import_svg"] {
            let (_, _, output, calls) = propose(
                Document::new("Live"),
                &Default::default(),
                Job::Command {
                    id: id.into(),
                    args: core_document::command::object(json!({"path": path})),
                },
                &AtomicBool::new(false),
            )
            .unwrap();
            assert!(
                output
                    .error
                    .unwrap()
                    .contains("needs the user's OK every time")
            );
            assert!(calls.is_empty());
        }
    }

    #[test]
    fn batch_uses_actual_results_and_does_not_reexecute_calls() {
        let (mut preview, _, output, calls) = propose(
            Document::new("Live"),
            &Default::default(),
            Job::Batch(vec![
                (
                    "doc.new_body".into(),
                    core_document::command::object(json!({"name": "One"})),
                ),
                (
                    "doc.rename".into(),
                    core_document::command::object(json!({"id": "$1", "name": "Reviewed"})),
                ),
            ]),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(output.error.is_none(), "{:?}", output.error);
        assert_eq!(calls, ["doc.new_body", "doc.rename"]);
        let body = preview.bodies().first().unwrap();
        assert_eq!(body.name, "Reviewed");
        assert_eq!(output.returned.as_ref().unwrap()[0], body.id.0.to_string());
        assert_eq!(preview.bodies().len(), 1);
        assert!(!preview.take_pending_ops().is_empty());
    }

    #[test]
    fn build_failures_and_lua_errors_keep_the_review_output() {
        let (preview, _, output, calls) = propose(
            Document::new("Live"),
            &Default::default(),
            script(
                r#"
            local s = pc.sketch.new{plane = "XY"}
            pc.sketch.line{sketch = s, x1 = 0, y1 = 0, x2 = 10, y2 = 0}
            pc.design.pad{sketch = s, length = 5}
            print("before failure")
            error("script failed")
        "#,
            ),
            &AtomicBool::new(false),
        )
        .unwrap();
        let error = output.error.unwrap();
        assert!(error.contains("script failed"), "{error}");
        assert!(error.contains("model build errors"), "{error}");
        assert_eq!(output.printed, ["before failure"]);
        assert_eq!(calls, ["sketch.new", "sketch.line", "design.pad"]);
        assert!(!crate::app::scripts::rebuild_failures(&preview).is_empty());
    }

    #[test]
    fn font_paths_are_refused_before_they_can_read_external_files() {
        let (_, _, output, calls) = propose(
            Document::new("Live"),
            &Default::default(),
            script(
                r#"
            local s = pc.sketch.new{plane = "XY"}
            assert(not pcall(function()
                pc.sketch.text{sketch = s, at = {0, 0}, text = "secret", font = "/not-a-font.ttf"}
            end))
            assert(not pcall(function()
                pc.sketch.restore{sketch = s, data = {texts = {{font = "/not-a-font.ttf"}}}}
            end))
        "#,
            ),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(output.error.unwrap().contains("only bundled fonts"));
        assert_eq!(calls, ["sketch.new"]);
    }

    #[test]
    fn stop_interrupts_lua_without_a_command_and_rejects_pre_cancelled_jobs() {
        let stop = AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                stop.store(true, Ordering::Relaxed);
            });
            propose(
                Document::new("Live"),
                &Default::default(),
                script("print('running'); while true do end"),
                &stop,
            )
        });
        let (_, _, output, calls) = result.unwrap();
        assert_eq!(output.printed, ["running"]);
        assert!(output.error.unwrap().contains(scripting::STOPPED));
        assert!(calls.is_empty());
        assert!(
            propose(
                Document::new("Live"),
                &Default::default(),
                script("return 1"),
                &stop
            )
            .is_err()
        );
    }
}
