//! Real packages through the host: the Gear and Peg examples, a package that
//! misbehaves on request and one reaching what the example leaves out,
//! all built from `sdk/` for wasm32-wasip2.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use bench_api::PanelEvent;
use core_document::{
    BenchFeatures, Document, DocumentService, FeatureInfo, Workbench, WorkbenchId,
    WorkbenchRuntimeContext,
};
use serde_json::{Value, json};
use wb_wasm::{Capabilities, Package};

/// The SDK workspace's release build for wasm32-wasip2, built once. The
/// packages' compiled components are kept under the build's own folder,
/// shared by every test and the next run.
fn guests() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        wb_wasm::set_compiled_cache(
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("compiled-packages"),
        );
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../sdk");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        // Its own target folder, whatever CARGO_TARGET_DIR the tests run
        // with, so the components are where they are read from.
        let target = sdk.join("target");
        let status = std::process::Command::new(cargo)
            .current_dir(&sdk)
            .args([
                "build",
                "--release",
                "--target",
                "wasm32-wasip2",
                "-p",
                "gear",
                "-p",
                "peg",
                "-p",
                "rogue",
                "-p",
                "probe",
            ])
            .arg("--target-dir")
            .arg(&target)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .status()
            .expect("run cargo for the SDK");
        assert!(
            status.success(),
            "the SDK's packages build for wasm32-wasip2"
        );
        target.join("wasm32-wasip2/release")
    })
}

/// A fresh folder under the system's temporary one.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "printcad-wasm-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Package folder `source` (under `sdk/`) with its component, packed into
/// an archive once a run and shared by every test, which only reads it.
fn archive(source: &str, component: &str) -> PathBuf {
    static PACKED: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let mut packed = PACKED.get_or_init(Default::default).lock().unwrap();
    if let Some(archive) = packed.get(source) {
        return archive.clone();
    }
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../sdk");
    let work = std::env::temp_dir().join(format!(
        "printcad-wasm-packed-{}/{}",
        std::process::id(),
        source.replace('/', "-")
    ));
    let _ = std::fs::remove_dir_all(&work);
    let folder = work.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(
        sdk.join(source).join("bench.toml"),
        folder.join("bench.toml"),
    )
    .unwrap();
    std::fs::copy(guests().join(component), folder.join("bench.wasm")).unwrap();
    let icons = sdk.join(source).join("icons");
    if icons.is_dir() {
        std::fs::create_dir_all(folder.join("icons")).unwrap();
        for entry in std::fs::read_dir(icons).unwrap().flatten() {
            std::fs::copy(entry.path(), folder.join("icons").join(entry.file_name())).unwrap();
        }
    }
    let archive = work.join("package.pcbench");
    wb_wasm::pack(&folder, &archive).expect("packs");
    packed.insert(source.to_string(), archive.clone());
    archive
}

/// [`archive`], installed under a fresh root of its own.
fn installed(source: &str, component: &str, name: &str) -> Package {
    let archive = archive(source, component);
    wb_wasm::install(&archive, &scratch(name).join("installed")).expect("installs")
}

fn registry_with(package: &Package, granted: Capabilities) -> DocumentService {
    let bench = wb_wasm::load(package, &granted).expect("loads");
    let mut registry = DocumentService::default();
    registry
        .register_workbench(Box::new(bench))
        .expect("registers");
    bench_panel::attach::<wb_wasm::WasmWorkbench>(&mut registry);
    registry
}

fn run(
    registry: &mut DocumentService,
    document: &mut Document,
    bench: &str,
    command: &str,
    args: Value,
) -> Result<Value, String> {
    let mut ctx =
        WorkbenchRuntimeContext::new(document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    let args = args.as_object().cloned().unwrap_or_default();
    registry
        .workbench_mut(&WorkbenchId::new(bench))
        .unwrap()
        .run_command(command, &args, &mut ctx)
        .map_err(|e| e.to_string())
}

fn volume(ops: &[kernel_api::SolidOp]) -> f64 {
    let mut kernel = kernel_ogeom::OgeomKernel::new();
    let built = kernel
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(
            ops,
            &kernel_api::TessellationSettings::default(),
        ))
        .expect("the plan builds");
    kernel
        .physical_properties(&built.brep_blob)
        .expect("measures")
        .volume_mm3
        .expect("a closed solid")
}

/// The registry's commands, run from a script against one document.
struct Scripted<'a> {
    registry: &'a mut DocumentService,
    document: Document,
}

impl scripting::Host for Scripted<'_> {
    fn commands(&self) -> Vec<core_document::CommandSpec> {
        self.registry
            .commands()
            .into_iter()
            .map(|(_, c)| c.clone())
            .collect()
    }

    fn call(&mut self, id: &str, args: core_document::CommandArgs) -> core_document::CommandResult {
        let (bench, spec) = self
            .registry
            .command(id)
            .ok_or_else(|| core_document::CommandError::Unknown(id.to_string()))?;
        spec.check(&args)?;
        let mut ctx = WorkbenchRuntimeContext::new(
            &mut self.document,
            [0.0, 0.0, 100.0],
            [0.0; 3],
            (0, 0, 800, 600),
        );
        self.registry
            .workbench_mut(&bench)
            .unwrap()
            .run_command(id, &args, &mut ctx)
    }
}

/// The SDK carries its own copy of the WIT world, so its published crate
/// builds alone. To bring it in step with the host's:
/// `cp crates/bench_api/wit/workbench.wit sdk/printcad-bench-sdk/wit/`.
#[test]
fn the_sdk_s_wit_world_is_the_host_s() {
    let copy = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../sdk/printcad-bench-sdk/wit/workbench.wit");
    let copy = std::fs::read_to_string(copy).expect("the SDK's WIT file");
    assert!(
        copy == bench_api::WIT,
        "sdk/printcad-bench-sdk/wit/workbench.wit is not crates/bench_api/wit/workbench.wit; \
         copy it over: cp crates/bench_api/wit/workbench.wit sdk/printcad-bench-sdk/wit/"
    );
}

/// The three published crates are versioned by the contract they speak
/// (0.1.x is `printcad:workbench@0.1`), each asking for its own release of
/// the crate beneath it.
#[test]
fn the_published_crates_are_versioned_by_the_contract() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let manifest = |path: &str| -> toml::Table {
        toml::from_str(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap()
    };
    let contract = |version: &str| version.split('.').take(2).collect::<Vec<_>>().join(".");
    for path in [
        "crates/kernel_api/Cargo.toml",
        "crates/bench_api/Cargo.toml",
        "sdk/printcad-bench-sdk/Cargo.toml",
    ] {
        let package = &manifest(path)["package"];
        let version = package["version"].as_str().unwrap();
        assert_eq!(contract(version), bench_api::API_VERSION, "{path}");
    }
    // Each crate asks for its own release of the one beneath it, so
    // updating the SDK alone brings the contract it was written against.
    let wants = |path: &str, dependency: &str| -> String {
        manifest(path)["dependencies"][dependency]["version"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let version = |path: &str| -> String {
        manifest(path)["package"]["version"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        wants("sdk/printcad-bench-sdk/Cargo.toml", "bench_api"),
        version("crates/bench_api/Cargo.toml"),
        "the SDK's bench_api requirement"
    );
    assert_eq!(
        wants("crates/bench_api/Cargo.toml", "kernel_api"),
        version("crates/kernel_api/Cargo.toml"),
        "bench_api's kernel_api requirement"
    );
}

/// A package's commands carry their notes and examples to the host, and
/// each example runs, from an empty document, as it says.
#[test]
fn a_package_s_command_examples_reach_the_host_and_run() {
    let package = installed("examples/gear", "gear.wasm", "gear-examples");
    let mut registry = registry_with(&package, Capabilities::default());
    let command = "example.gear.make";
    let (_, spec) = registry.command(command).unwrap();
    assert!(!spec.notes.is_empty(), "{command}'s notes");
    let examples = spec.examples.clone();
    assert!(!examples.is_empty(), "{command}'s examples");
    for example in examples {
        let mut host = Scripted {
            registry: &mut registry,
            document: Document::new("example"),
        };
        let out =
            scripting::ScriptEngine::new().run_script(&example.script, &example.title, &mut host);
        assert_eq!(out.error, None, "{command}, {}", example.title);
    }
}

#[test]
fn a_gear_package_installs_registers_and_builds_a_parametric_gear() {
    use bench_panel::BenchUi;
    let package = installed("examples/gear", "gear.wasm", "gear");
    assert_eq!(package.manifest.id, "example.gear");
    let mut registry = registry_with(
        &package,
        Capabilities {
            save_dialog: true,
            ..Default::default()
        },
    );
    let id = WorkbenchId::new("example.gear");

    let tools = registry.tools_for(&id).unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].id, "example.gear.new");
    assert_eq!(tools[0].icon, Some("example.gear/gear"));
    assert!(
        ui_kit::icon::exists("example.gear/gear"),
        "the package's icon is drawable"
    );
    assert!(registry.command("example.gear.make").is_some());

    let mut document = Document::new("gears");
    let made = run(
        &mut registry,
        &mut document,
        "example.gear",
        "example.gear.make",
        json!({"teeth": 20, "module": 2.0, "thickness": 8.0, "bore": 5.0}),
    )
    .expect("makes a gear");
    let feature = core_document::FeatureId(made["feature"].as_str().unwrap().parse().unwrap());
    let node = document.get_feature_meta(feature).unwrap().clone();
    assert_eq!(node.workbench_id.as_str(), "example.gear.gear");
    assert_eq!(node.made_by.as_deref(), Some("example.gear 0.1.0"));

    let info = registry.feature_info(&node).unwrap();
    assert_eq!(info.kind_label, "Spur gear, 20 teeth");
    assert_eq!(info.icon, "example.gear/gear");
    assert_eq!(registry.parameters(&node).len(), 4);

    let jobs = registry.rebuild_jobs(&mut document);
    assert_eq!(jobs.len(), 1, "one body to build");
    let plan = jobs.into_iter().next().unwrap().plan.expect("a plan");
    assert_eq!(plan.op_features, vec![feature]);
    let v20 = volume(&plan.ops);
    // Between the root circle and the tip circle, less the bore.
    let (root, tip, bore) = (20.0 - 2.5, 22.0, 2.5f64);
    let pi = std::f64::consts::PI;
    assert!(v20 > pi * (root * root - bore * bore) * 8.0, "{v20}");
    assert!(v20 < pi * (tip * tip - bore * bore) * 8.0, "{v20}");
    assert!(
        registry.rebuild_jobs(&mut document).is_empty(),
        "the plan settled the dirty flags"
    );

    // A formula drives it like any built-in feature.
    document
        .set_feature_formula(feature, "/teeth", Some("20 + 4".into()))
        .unwrap();
    let jobs = registry.rebuild_jobs(&mut document);
    assert_eq!(jobs.len(), 1, "the formula marked it for rebuilding");
    let v24 = volume(&jobs.into_iter().next().unwrap().plan.unwrap().ops);
    assert!(v24 > v20 * 1.2, "more teeth, a bigger gear: {v20} → {v24}");

    // A double click on its row opens its task; selecting it does not.
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    let bench = registry.workbench_mut(&id).unwrap();
    assert!(bench.task(&ctx).is_none());
    bench.edit_feature(&mut ctx, feature);
    // A frame that ran out of time on a loaded machine is asked again on
    // the next refresh, as the app's next frame would.
    let task = (0..5).find_map(|_| bench.task(&ctx));
    let task = task.expect("a double click opens the gear");
    assert_eq!(
        (task.title.as_str(), task.subtitle.as_str()),
        ("Gear", "z 24 · m 2")
    );
    assert_eq!(task.status.map(|s| s.text), Some("Builds".into()));

    // Its panel is drawn from blocks; the pointer on a measure's row is
    // told to the package, which draws that circle on the part.
    let ui = egui::Context::default();
    ui_kit::theme::apply_theme(&ui);
    let panel =
        |bench: &mut dyn Workbench, ctx: &mut WorkbenchRuntimeContext, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            let bench = (bench as &mut dyn std::any::Any)
                .downcast_mut::<wb_wasm::WasmWorkbench>()
                .expect("a package's bench");
            let mut output = ui.run_ui(input, |ui| {
                bench.ui_task_panel(ui, ctx, Default::default());
            });
            output.textures_delta.clear();
            output.shapes
        };
    let named = |bench: &dyn Workbench, ctx: &WorkbenchRuntimeContext| {
        bench.viewport(ctx).status.and_then(|s| s.selection)
    };
    let bench = bench.as_mut();
    let shapes = (0..3)
        .map(|_| panel(bench, &mut ctx, Vec::new()))
        .last()
        .unwrap();
    let row = shapes
        .iter()
        .find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.job.text == "Pitch diameter" => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("the measures are listed");
    panel(bench, &mut ctx, vec![egui::Event::PointerMoved(row)]);
    assert_eq!(
        named(bench, &ctx).as_deref(),
        Some("Pitch diameter 48.00 mm"),
        "the package lights the measure under the pointer"
    );
}

/// Wait for the probe's jobs to end, each told to it by the frames the
/// host gives a bench off screen; what it logged.
fn finish_jobs(registry: &mut DocumentService, document: &mut Document) -> Vec<String> {
    let bench = registry
        .workbench_mut(&WorkbenchId::new("test.probe"))
        .unwrap();
    told_while_away(bench, document)
}

/// Give `bench`, not the active one, the frames the host gives it while it
/// is busy, until it is not; what it logged meanwhile.
fn told_while_away(bench: &mut Box<dyn Workbench>, document: &mut Document) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut logs = Vec::new();
    while bench.busy() {
        assert!(Instant::now() < deadline, "the job ends and is told");
        let mut ctx =
            WorkbenchRuntimeContext::new(document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
        bench.on_background_frame(&mut ctx);
        logs.extend(ctx.drain_logs().into_iter().map(|l| l.message));
        std::thread::sleep(Duration::from_millis(10));
    }
    logs
}

fn feature_of(made: &Value) -> core_document::FeatureId {
    core_document::FeatureId(made.as_str().unwrap().parse().unwrap())
}

/// A square sketch, `side` across from its corner at the origin, on a body
/// placed at `at`.
fn square_sketch(document: &mut Document, side: f64, at: [f32; 3]) -> core_document::FeatureId {
    use sketch_model::sketch::{GeometryElement, Line, Point, Sketch, Vec2D};
    let body = document.create_body(Some("Stock".into()));
    document.set_body_placement(
        body,
        core_document::BodyPlacement::new(glam::Quat::IDENTITY, glam::Vec3::from_array(at)),
    );
    let mut sketch = Sketch::new("Outline");
    let corners: Vec<_> = [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]]
        .into_iter()
        .map(|[x, y]| sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, y)))))
        .collect();
    for i in 0..4 {
        sketch.add_geometry(GeometryElement::Line(Line::new(
            corners[i],
            corners[(i + 1) % 4],
        )));
    }
    let plane = sketch.plane;
    document
        .add_feature_in_body(
            sketch_model::SketchFeature::new(sketch, plane),
            "Outline".into(),
            Some(body),
        )
        .unwrap()
}

/// A package reads a sketch's closed loops placed in world space: the
/// square drawn from the origin of a body standing at (100, 0, 10).
#[test]
fn a_package_reads_a_sketch_s_profile_in_world_space() {
    wb_wasm::set_profile_source(sketch_model::profile::closed_profile);
    let package = installed("tests/probe", "probe.wasm", "probe-profile");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let sketch = square_sketch(&mut document, 40.0, [100.0, 0.0, 10.0]);
    let profile = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.profile",
        json!({"sketch": sketch.0.to_string()}),
    )
    .expect("the square closes");
    let profile: kernel_api::Profile = serde_json::from_value(profile).unwrap();
    assert_eq!(profile.wires.len(), 1, "one loop");
    let plane = &profile.plane;
    let corners: Vec<[f64; 3]> = profile.wires[0]
        .segments
        .iter()
        .map(|segment| {
            let kernel_api::ProfileSegment::Line { start, .. } = segment else {
                panic!("a square of lines: {segment:?}");
            };
            std::array::from_fn(|i| {
                plane.origin[i] + start[0] * plane.x_axis[i] + start[1] * plane.y_axis[i]
            })
        })
        .collect();
    assert_eq!(corners.len(), 4);
    for want in [
        [100.0, 0.0, 10.0],
        [140.0, 0.0, 10.0],
        [140.0, 40.0, 10.0],
        [100.0, 40.0, 10.0],
    ] {
        assert!(
            corners
                .iter()
                .any(|c| (0..3).all(|i| (c[i] - want[i]).abs() < 1e-6)),
            "{want:?} among {corners:?}"
        );
    }

    let thing = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.add",
        json!({}),
    )
    .unwrap();
    assert!(
        run(
            &mut registry,
            &mut document,
            "test.probe",
            "test.probe.profile",
            json!({"sketch": thing}),
        )
        .is_err(),
        "a feature closing no area has no profile"
    );
}

/// A geometry question the probe relays to the host, with the kernel at
/// hand as it is while a command runs in the app.
fn ask(
    registry: &mut DocumentService,
    document: &mut Document,
    command: &str,
    args: Value,
) -> Value {
    let mut ctx =
        WorkbenchRuntimeContext::new(document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    ctx.kernel = Some(&kernel_ogeom::QUERIES);
    let args = json!({"command": command, "args": args});
    registry
        .workbench_mut(&WorkbenchId::new("test.probe"))
        .unwrap()
        .run_command(
            "test.probe.geom",
            &args.as_object().cloned().unwrap(),
            &mut ctx,
        )
        .unwrap_or_else(|e| panic!("{command}: {e}"))
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// A package's rod (radius 5, 20 tall, its body standing at (100, 0, 0))
/// built as the host builds it: the package asks where a plane crosses
/// it and what bounds its faces, each answer where the body sits and
/// with the kernel's names, a face found again by its name; the thread
/// its plan declares winds round the rod from its top, whichever bench is
/// open.
#[test]
fn a_package_sections_its_rod_reads_its_faces_and_threads_it() {
    let package = installed("tests/probe", "probe.wasm", "probe-geometry");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let made = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.rod",
        json!({"radius": 5.0, "height": 20.0, "pitch": 2.0, "length": 10.0}),
    )
    .expect("makes a rod");
    let body = core_document::BodyId(made["body"].as_str().unwrap().parse().unwrap());
    let feature = feature_of(&made["feature"]);
    let jobs = registry.rebuild_jobs(&mut document);
    let plan = jobs.into_iter().next().unwrap().plan.expect("a plan");
    let tags: Vec<_> = plan
        .op_features
        .iter()
        .map(|f| kernel_api::naming::name_of_id(f.0.as_bytes()))
        .collect();
    // The plan asks the thread's round face of the solid it builds.
    let asked: Vec<kernel_api::ChainProbe> = plan.probes.iter().map(|p| p.probe).collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(plan.probes[0].feature, feature);
    let built = kernel_ogeom::OgeomKernel::new()
        .execute_solid_chain(
            kernel_ogeom::ChainRequest::new(
                &plan.ops,
                &kernel_api::TessellationSettings::default(),
            )
            .tags(&tags)
            .probes(&asked),
        )
        .expect("the rod builds");
    document
        .derived_mut()
        .store_probe_answers(&plan.probes, &built.probes);
    document
        .derived_mut()
        .set_imported_brep_data(body, built.brep_blob, Vec::new());
    document.derived_mut().set_imported_geometry(
        body,
        core_document::ImportedGeometry {
            mesh: std::sync::Arc::new(built.mesh),
            source_asset: None,
            revision: 0,
            bounds_mm: built.bounds_mm,
            brep_blob_path: None,
            mesh_path: None,
            face_colors_path: None,
            health: None,
        },
    );
    let axis = |z: f64| [100.0, 0.0, z];

    // Across the rod halfway up: one closed circle round its axis.
    let section: bench_api::Section = serde_json::from_value(ask(
        &mut registry,
        &mut document,
        "geom.section",
        json!({"body": made["body"], "plane": {
            "origin": [0, 0, 10], "normal": [0, 0, 1], "x_axis": [1, 0, 0]
        }}),
    ))
    .expect("a section");
    let [cut] = section.loops.as_slice() else {
        panic!("{section:?}");
    };
    assert!(cut.closed);
    let side_name = cut.curves[0].face.expect("the side is named");
    for curve in &cut.curves {
        let kernel_api::ProjectedEdge::Circle { centre, radius, .. } = curve.curve else {
            panic!("{curve:?}");
        };
        assert!((centre[0] - 100.0).abs() < 1e-4 && centre[1].abs() < 1e-4);
        assert!((radius - 5.0).abs() < 1e-6);
        assert!(
            curve
                .points
                .iter()
                .all(|p| (distance(*p, axis(10.0)) - 5.0).abs() < 1e-3)
        );
        assert_eq!(curve.face, Some(side_name));
    }

    // The top's one loop is its rim, between the top and the side.
    let top: bench_api::FaceLoops = serde_json::from_value(ask(
        &mut registry,
        &mut document,
        "geom.face_loops",
        json!({"body": made["body"], "point": [101, 1, 20]}),
    ))
    .unwrap();
    let top_name = top.name.expect("the top is named");
    assert_ne!(top_name, side_name);
    let [rim] = top.loops.as_slice() else {
        panic!("{top:?}");
    };
    let circle = rim[0].circle.expect("the rim is round");
    assert!((circle.radius - 5.0).abs() < 1e-3);
    assert!((circle.center[0] - 100.0).abs() < 1e-3 && (circle.center[2] - 20.0).abs() < 1e-3);
    let length: f64 = rim.iter().map(|e| e.length).sum();
    assert!(
        (length - 10.0 * std::f64::consts::PI).abs() < 0.5,
        "{length}"
    );
    for edge in rim {
        let mut faces = edge.faces.expect("the rim is named");
        faces.sort_unstable();
        let mut want = [top_name, side_name];
        want.sort_unstable();
        assert_eq!(faces, want);
    }

    // The side found by its name alone has its seam twice.
    let side: bench_api::FaceLoops = serde_json::from_value(ask(
        &mut registry,
        &mut document,
        "geom.face_loops",
        json!({"body": made["body"], "name": side_name}),
    ))
    .unwrap();
    assert_eq!(side.name, Some(side_name));
    assert_eq!(side.loops.iter().flatten().filter(|e| e.seam).count(), 2);

    // The thread: just outside the side, from the top 10 mm down at 2 mm
    // a turn, where the body sits.
    let thread = registry
        .feature_geometry(&document, feature)
        .expect("the rod's thread draws");
    let points = &thread.mesh.positions;
    assert_eq!(points.len(), 5 * 24 + 1);
    for p in points {
        let off = distance(p.map(f64::from), axis(f64::from(p[2])));
        assert!(off > 5.0 && off < 5.2, "{p:?}");
    }
    assert!((points[0][2] - 20.0).abs() < 1e-3);
    assert!((points[points.len() - 1][2] - 10.0).abs() < 1e-3);

    // Its designation reaches the document, at the top of the side and
    // down the rod, in the body's frame.
    registry.evaluate(&mut document);
    let [thread] = document.derived().cosmetic_threads() else {
        panic!("{:?}", document.derived().cosmetic_threads());
    };
    assert_eq!((thread.feature, thread.body), (feature, body));
    assert_eq!(thread.label(), "M10 thread");
    assert!(
        distance(thread.mouth, [0.0, 0.0, 20.0]) < 1e-3,
        "{thread:?}"
    );
    assert!(distance(thread.axis, [0.0, 0.0, -1.0]) < 1e-6, "{thread:?}");
    assert!((thread.radius - 5.0).abs() < 1e-3);
}

#[test]
fn a_package_job_stops_when_its_task_is_cancelled() {
    let package = installed("tests/probe", "probe.wasm", "probe-cancel");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("test.probe");
    let mut document = Document::new("probe");
    let made = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.add",
        json!({}),
    )
    .unwrap();
    let bench = registry.workbench_mut(&id).unwrap();
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    bench.edit_feature(&mut ctx, feature_of(&made));
    assert_eq!(
        (0..5).find_map(|_| bench.task(&ctx)).map(|t| t.title),
        Some("Probe".into())
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(bench.busy(), "still working");
    let escape = core_document::WorkbenchInputEvent::KeyPress {
        key: core_document::runtime::KeyCode::Escape,
    };
    bench.on_input(&escape, None, &mut ctx);
    assert!(
        (0..5).any(|_| bench.task(&ctx).is_none()),
        "Escape closed the task"
    );
    drop(ctx);
    let stopped = Instant::now();
    let mut logs = finish_jobs(&mut registry, &mut document);
    // Uncancelled, the job runs for minutes; a stop is seen at its next
    // step, which a loaded machine can still take seconds to reach.
    assert!(
        stopped.elapsed() < Duration::from_secs(30),
        "it stopped long before it would have finished"
    );
    let state = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.state",
            json!({}),
        )
        .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while state(&mut registry, &mut document) == "running" && Instant::now() < deadline {
        logs.extend(finish_jobs(&mut registry, &mut document));
        std::thread::sleep(Duration::from_millis(10));
    }
    let now = state(&mut registry, &mut document);
    // On a loaded machine a call can run past its frame budget, which
    // starts the package afresh with nothing running: the job ended
    // either way, and never as a finished one.
    assert!(now == "stopped" || now == "none", "{now} {logs:?}");
    if now == "stopped" {
        assert!(logs.iter().any(|l| l.contains("stopped")), "{logs:?}");
    }
}

#[test]
fn a_formula_drives_a_package_s_number() {
    let package = installed("tests/probe", "probe.wasm", "probe-formula");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let made = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.add",
        json!({"size": 3.0}),
    )
    .unwrap();
    let thing = feature_of(&made);
    let node = document.get_feature_meta(thing).unwrap().clone();
    assert_eq!(registry.parameters(&node).len(), 1);
    let size = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.size",
            json!({"id": made}),
        )
        .unwrap()
    };
    assert_eq!(size(&mut registry, &mut document), json!(3.0));

    document
        .set_feature_formula(thing, "/size", Some("2 * 5 mm".into()))
        .unwrap();
    registry.evaluate(&mut document);
    assert_eq!(document.feature_values(thing).unwrap()["size"], json!(10.0));
    assert_eq!(
        size(&mut registry, &mut document),
        json!(10.0),
        "the package reads the formula's value"
    );
}

/// A cell typed into on a package's settings page reaches the package
/// once it is left.
#[test]
fn an_edited_table_cell_reaches_the_package() {
    let package = installed("tests/probe", "probe.wasm", "probe-cell");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("test.probe");
    assert!(registry.workbench_mut(&id).unwrap().has_settings());
    let ui = egui::Context::default();
    ui_kit::theme::apply_theme(&ui);
    let cell =
        egui::Id::new(("bench_settings", "test.probe")).with(("cell", "cells", 0usize, 0usize));
    let frame = |registry: &mut DocumentService, events: Vec<egui::Event>| {
        let bench = bench_panel::bench_ui(registry, &id).expect("drawn");
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut output = ui.run_ui(input, |ui| bench.ui_settings(ui, ""));
        output.textures_delta.clear();
    };
    frame(&mut registry, Vec::new());
    ui.memory_mut(|m| m.request_focus(cell));
    frame(&mut registry, Vec::new());
    frame(&mut registry, vec![egui::Event::Text("6 mm".into())]);
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    frame(&mut registry, vec![enter(true), enter(false)]);
    let mut document = Document::new("probe");
    let value = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.cell",
        json!({}),
    )
    .unwrap();
    assert_eq!(value, json!("6 mm"));
}

/// A settings page is asked of the package once and kept, until the
/// package asks to be drawn again: here once a job it started from
/// another bench's view has ended and been told to it.
#[test]
fn a_settings_page_shows_what_a_job_brought_once_the_package_redraws() {
    let package = installed("tests/probe", "probe.wasm", "probe-page");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("test.probe");
    let mut document = Document::new("probe");
    let ui = egui::Context::default();
    ui_kit::theme::apply_theme(&ui);
    let draw = |registry: &mut DocumentService| {
        let bench = bench_panel::bench_ui(registry, &id).expect("drawn");
        let mut output = ui.run_ui(egui::RawInput::default(), |ui| bench.ui_settings(ui, ""));
        output.textures_delta.clear();
    };
    let pages = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.counts",
            json!({}),
        )
        .unwrap()["pages"]
            .clone()
    };
    run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.import",
        json!({"text": "tools.csv"}),
    )
    .unwrap();
    draw(&mut registry);
    let before = pages(&mut registry, &mut document);
    draw(&mut registry);
    assert_eq!(
        pages(&mut registry, &mut document),
        before,
        "kept while nothing asks for it again"
    );
    told_while_away(registry.workbench_mut(&id).unwrap(), &mut document);
    draw(&mut registry);
    assert_eq!(
        pages(&mut registry, &mut document),
        json!(before.as_u64().unwrap() + 1),
        "asked again once the job's end redrew the package"
    );
}

/// A package's feature shows how its work stands, with the job's progress
/// while it runs, and is placed its own way when dragged in the tree.
#[test]
fn a_package_feature_shows_its_status_and_moves_its_own_way() {
    let package = installed("tests/probe", "probe.wasm", "probe-tree");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let rod = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.rod",
        json!({}),
    )
    .unwrap();
    let thing = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.add",
        json!({"body": rod["body"], "state": "running"}),
    )
    .unwrap();
    let (rod, thing) = (feature_of(&rod["feature"]), feature_of(&thing));
    let twin = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.add",
        json!({"state": "running"}),
    )
    .unwrap();
    let twin = feature_of(&twin);
    let node = document.get_feature_meta(thing).unwrap().clone();
    assert_eq!(node.data, document.get_feature_meta(twin).unwrap().data);
    for id in [thing, twin, thing, twin] {
        let node = document.get_feature_meta(id).unwrap();
        let info = registry.feature_info(node).expect("feature info");
        let status = registry.feature_status(node).expect("a status");
        assert_eq!(info.family_label, id.0.to_string());
        assert_eq!(status.state, core_document::FeatureState::Running);
        assert_eq!(status.note, Some(id.0.to_string()));
    }
    let mut data = serde_json::Value::clone(&node.data);
    data["state"] = json!("done");
    document.update_feature_data(thing, data).unwrap();
    for (node, expected) in [
        (
            document.get_feature_meta(thing).unwrap(),
            core_document::FeatureState::Done,
        ),
        (
            document.get_feature_meta(twin).unwrap(),
            core_document::FeatureState::Running,
        ),
        (&node, core_document::FeatureState::Running),
    ] {
        let status = registry.feature_status(node).expect("a status");
        assert_eq!(status.state, expected);
        assert_eq!(status.note, Some(node.id.0.to_string()));
    }
    assert!(
        registry
            .feature_status(document.get_feature_meta(rod).unwrap())
            .is_none()
    );

    let history = |document: &Document| document.body_history_of(rod);
    assert_eq!(history(&document), [rod, thing]);
    let bench = registry
        .workbench_mut(&WorkbenchId::new("test.probe"))
        .unwrap();
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    assert!(
        bench.feature_dropped(&mut ctx, thing, rod, true),
        "the package took it"
    );
    drop(ctx);
    assert_eq!(
        history(&document),
        [thing, rod],
        "moved first, as the package said"
    );
}

/// A kept mesh crosses once and is drawn under its own revision, which
/// changes only when the package updates it; a region is filled by the
/// kernel.
#[test]
fn a_kept_mesh_is_drawn_by_handle_and_updated_in_part() {
    let package = installed("tests/probe", "probe.wasm", "probe-kept");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("test.probe");
    let mut document = Document::new("probe");
    run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.field",
        json!({}),
    )
    .unwrap();
    let draw = |registry: &mut DocumentService, document: &mut Document| {
        let mut ctx =
            WorkbenchRuntimeContext::new(document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
        ctx.kernel = Some(&kernel_ogeom::QUERIES);
        registry.workbench_mut(&id).unwrap().viewport(&ctx).meshes
    };
    let [field, fill] = draw(&mut registry, &mut document).try_into().unwrap();
    assert_eq!(field.mesh.positions.len(), 9);
    assert_eq!(field.mesh.indices.len(), 24);
    assert!(
        fill.mesh.positions.iter().all(|p| p[2] == 1.0),
        "the region filled where it is"
    );
    let [again, _] = draw(&mut registry, &mut document).try_into().unwrap();
    assert_eq!(
        again.revision, field.revision,
        "unchanged, nothing to send again"
    );

    run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.dig",
        json!({}),
    )
    .unwrap();
    let [dug, _] = draw(&mut registry, &mut document).try_into().unwrap();
    assert_ne!(dug.revision, field.revision);
    assert_eq!(dug.mesh.positions[4], [1.0, 1.0, -1.0]);
    assert_eq!(dug.mesh.colors[4], [1.0, 0.0, 0.0]);
}

#[test]
fn a_package_tool_tracks_the_entire_face_selection_not_only_the_last_hit() {
    let package = installed("tests/probe", "probe.wasm", "probe-tools");
    let registry = registry_with(&package, Capabilities::default());
    let bench = registry.workbench(&WorkbenchId::new("test.probe")).unwrap();
    let mut document = Document::new("probe");
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    let face = core_document::FaceRef {
        point: [0.0; 3],
        normal: [0.0, 0.0, 1.0],
        surface: None,
        name: 1,
    };
    ctx.selected_face = Some(face);
    let id = "test.probe.card";
    let blocked = bench.tool_state(id, &ctx);
    assert!(blocked.reason.is_some());
    assert_eq!(blocked.relevance, 0);
    ctx.selected_faces = vec![core_document::FaceRef { name: 2, ..face }, face];
    let ready = bench.tool_state(id, &ctx);
    assert!(ready.reason.is_none() && ready.relevance > 0);
    ctx.selected_faces.remove(0);
    assert_eq!(bench.tool_state(id, &ctx), blocked);
}

/// A frame that animates is asked for at every refresh and keeps the host
/// drawing while its bench is on screen; its mesh keeps a colour per
/// vertex.
#[test]
fn an_animating_frame_is_asked_for_each_frame_while_its_bench_is_on_screen() {
    let package = installed("tests/probe", "probe.wasm", "probe-animate");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("test.probe");
    let mut document = Document::new("probe");
    let frames = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.counts",
            json!({}),
        )
        .unwrap()["frames"]
            .as_u64()
            .unwrap()
    };
    let animate = |registry: &mut DocumentService, document: &mut Document, on: bool| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.animate",
            json!({"on": on}),
        )
        .unwrap();
    };
    let draw = |registry: &mut DocumentService, document: &mut Document| {
        let bench = registry.workbench_mut(&id).unwrap();
        let ctx =
            WorkbenchRuntimeContext::new(document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
        let meshes = bench.viewport(&ctx).meshes;
        (meshes, bench.busy())
    };
    {
        let bench = registry.workbench_mut(&id).unwrap();
        let mut ctx = WorkbenchRuntimeContext::new(
            &mut document,
            [0.0, 0.0, 100.0],
            [0.0; 3],
            (0, 0, 800, 600),
        );
        bench.on_activate(&mut ctx);
    }
    animate(&mut registry, &mut document, true);
    let start = frames(&mut registry, &mut document);
    let (meshes, busy) = draw(&mut registry, &mut document);
    let (next, _) = draw(&mut registry, &mut document);
    draw(&mut registry, &mut document);
    assert_eq!(frames(&mut registry, &mut document), start + 3);
    assert_ne!(
        meshes[0].revision, next[0].revision,
        "each frame drawn anew gives its mesh a revision of its own"
    );
    assert!(busy, "the host keeps drawing an animating bench");
    assert!(
        registry.workbench_mut(&id).unwrap().has_viewport_strip(),
        "its transport strip shows under the view"
    );
    let [mesh] = meshes.as_slice() else {
        panic!("{meshes:?}");
    };
    assert_eq!(mesh.mesh.colors[1], [0.0, 1.0, 0.0]);

    animate(&mut registry, &mut document, false);
    draw(&mut registry, &mut document);
    let (meshes, busy) = draw(&mut registry, &mut document);
    assert_eq!(
        frames(&mut registry, &mut document),
        start + 4,
        "still, it is kept"
    );
    assert!(!busy && meshes.is_empty());

    // A floating card: its field has the keys, a refused size holds OK
    // back, and OK keeps what was typed while Cancel keeps nothing.
    let card = |registry: &mut DocumentService,
                document: &mut Document,
                event: Option<PanelEvent>| {
        let bench = registry.workbench_mut(&id).unwrap();
        let mut ctx =
            WorkbenchRuntimeContext::new(document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
        if let Some(event) = event {
            bench.card_event(&mut ctx, &event);
        }
        bench.floating_card(&ctx)
    };
    let typed = |value: &str| PanelEvent::Text {
        id: "card.size".into(),
        value: value.into(),
    };
    let close = |accept| PanelEvent::CardClose {
        id: "probe.card".into(),
        accept,
    };
    let open = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.card",
            json!({}),
        )
        .unwrap()
    };
    assert!(card(&mut registry, &mut document, None).is_none());
    open(&mut registry, &mut document);
    let shown = card(&mut registry, &mut document, None).expect("the card shows");
    assert_eq!(
        (shown.at, shown.focus.as_deref(), shown.refusal),
        (Some([1.0, 0.0, 0.0]), Some("card.size"), None)
    );
    let refused = card(&mut registry, &mut document, Some(typed("-1"))).unwrap();
    assert!(refused.refusal.is_some(), "a size below zero holds OK back");
    card(&mut registry, &mut document, Some(typed("5")));
    assert!(card(&mut registry, &mut document, Some(close(true))).is_none());
    assert_eq!(open(&mut registry, &mut document), json!(5.0), "OK kept 5");
    card(&mut registry, &mut document, Some(typed("7")));
    card(&mut registry, &mut document, Some(close(false)));
    assert_eq!(
        open(&mut registry, &mut document),
        json!(5.0),
        "Cancel kept nothing"
    );
}

/// A menu a package opens for something of its own reaches the host as
/// the host's request, its entries and the ticked one as the package
/// gave them, and the entry picked comes back to the package with the
/// menu's tag.
#[test]
fn a_package_s_own_menu_opens_and_its_pick_comes_back() {
    use core_document::runtime::HostRequest;
    let package = installed("tests/probe", "probe.wasm", "probe-menu");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let bench = WorkbenchId::new("test.probe");
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    let wb = registry.workbench_mut(&bench).unwrap();
    wb.run_command("test.probe.menu", &Default::default(), &mut ctx)
        .unwrap();
    let requests = ctx.take_requests();
    let [
        HostRequest::OpenMenu {
            bench: from,
            tag,
            items,
        },
    ] = requests.as_slice()
    else {
        panic!("one menu: {requests:?}");
    };
    assert_eq!((from, tag.as_str()), (&bench, "handle-7"));
    let entries: Vec<(&str, &str, bool)> = items
        .iter()
        .map(|i| (i.id.as_str(), i.label.as_str(), i.checked))
        .collect();
    assert_eq!(
        entries,
        [
            ("test.probe.flip", "Flip", true),
            ("test.probe.keep", "Keep", false)
        ]
    );
    let scope = core_document::MenuScope::Popup(tag.clone());
    assert!(
        wb.on_command("test.probe.flip", &scope, &mut ctx),
        "the package's entry"
    );
    assert!(
        !wb.on_command("test.probe.other", &scope, &mut ctx),
        "not one of its"
    );
    let picked = wb
        .run_command("test.probe.picked", &Default::default(), &mut ctx)
        .unwrap();
    assert_eq!(picked, json!("handle-7"));
}

/// Files a package makes reach the save dialogs, and the files a user
/// picks for it reach the package, only as the user allowed.
#[test]
fn a_package_s_files_reach_the_dialogs_only_when_allowed() {
    let ask = |granted: Capabilities, name: &str, command: &str, args: Value| {
        let package = installed("tests/probe", "probe.wasm", name);
        let mut registry = registry_with(&package, granted);
        let mut document = Document::new("probe");
        let mut ctx = WorkbenchRuntimeContext::new(
            &mut document,
            [0.0, 0.0, 100.0],
            [0.0; 3],
            (0, 0, 800, 600),
        );
        let args = args.as_object().cloned().unwrap_or_default();
        registry
            .workbench_mut(&WorkbenchId::new("test.probe"))
            .unwrap()
            .run_command(command, &args, &mut ctx)
            .unwrap();
        let logs: Vec<String> = ctx.drain_logs().into_iter().map(|l| l.message).collect();
        (ctx.take_requests(), logs)
    };
    let allowed = Capabilities {
        save_dialog: true,
        open_dialog: true,
        ..Default::default()
    };
    use core_document::runtime::HostRequest;
    let (requests, _) = ask(
        allowed.clone(),
        "probe-save",
        "test.probe.save",
        json!({"text": "kept"}),
    );
    match requests.as_slice() {
        [
            HostRequest::SaveFile {
                name,
                extension,
                contents,
                ..
            },
        ] => {
            assert_eq!(name, "probe.txt");
            assert_eq!(extension, "txt");
            assert_eq!(contents, b"kept");
        }
        other => panic!("one save request: {other:?}"),
    }
    let (requests, _) = ask(
        allowed.clone(),
        "probe-save-all",
        "test.probe.save",
        json!({"text": "G0", "several": true}),
    );
    match requests.as_slice() {
        [HostRequest::SaveFiles(files)] => {
            let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(names, ["1001.nc", "1002.nc"]);
            assert_eq!(files[1].1, b"G0");
        }
        other => panic!("one folder request: {other:?}"),
    }
    let (requests, _) = ask(allowed, "probe-open", "test.probe.open", json!({}));
    match requests.as_slice() {
        [
            HostRequest::OpenFile {
                bench,
                id,
                kinds,
                multiple,
            },
        ] => {
            assert_eq!(
                bench.as_str(),
                "test.probe",
                "answered to the package asking"
            );
            assert_eq!(id, "tools");
            assert_eq!(kinds[0].1, ["csv"]);
            assert!(*multiple);
        }
        other => panic!("one open request: {other:?}"),
    }
    let refused = |command: &str, args: Value, name: &str| {
        let (requests, logs) = ask(Capabilities::default(), name, command, args);
        assert!(requests.is_empty(), "{requests:?}");
        logs
    };
    let logs = refused(
        "test.probe.save",
        json!({"several": true}),
        "probe-save-refused",
    );
    assert!(
        logs.iter().any(|l| l.contains("not been allowed to save")),
        "{logs:?}"
    );
    let logs = refused("test.probe.open", json!({}), "probe-open-refused");
    assert!(
        logs.iter().any(|l| l.contains("not been allowed to open")),
        "{logs:?}"
    );

    // What the user picked reaches the package under its request's id.
    let package = installed("tests/probe", "probe.wasm", "probe-opened");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    {
        let bench = registry
            .workbench_mut(&WorkbenchId::new("test.probe"))
            .unwrap();
        let mut ctx = WorkbenchRuntimeContext::new(
            &mut document,
            [0.0, 0.0, 100.0],
            [0.0; 3],
            (0, 0, 800, 600),
        );
        bench.files_opened(&mut ctx, "tools", vec![("lib.csv".into(), b"a,b".to_vec())]);
    }
    let opened = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.opened",
        json!({}),
    );
    assert_eq!(opened.unwrap(), json!(["lib.csv:3"]));
}

#[test]
fn a_bench_that_overruns_traps_or_overgrows_costs_the_app_nothing() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-limits");
    let mut registry = registry_with(&package, Capabilities::default());
    assert!(
        registry
            .tools_for(&WorkbenchId::new("test.rogue"))
            .unwrap()
            .is_empty(),
        "a tool whose id is not the package's is left out"
    );
    let mut document = Document::new("rogue");
    let mut call = |command: &str| {
        run(
            &mut registry,
            &mut document,
            "test.rogue",
            command,
            json!({}),
        )
    };
    assert_eq!(call("test.rogue.count"), Ok(json!(1)));

    let started = Instant::now();
    assert!(
        call("test.rogue.spin").is_err(),
        "an endless loop is stopped"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "within its budget"
    );
    assert_eq!(
        call("test.rogue.count"),
        Ok(json!(1)),
        "a fresh instance answers"
    );

    assert!(call("test.rogue.panic").is_err());
    assert_eq!(call("test.rogue.count"), Ok(json!(1)));

    assert!(
        call("test.rogue.grow").is_err(),
        "memory stops at the package's cap"
    );
    assert!(
        call("test.rogue.count").is_err(),
        "three failures turn the bench off"
    );
}

#[test]
fn a_call_is_timed_from_its_own_start_however_the_clock_jumps() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-clock");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    // The clock jumping by many ticks at a time, as it catches up on a
    // loaded machine, all through every call below.
    let jumping = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let jumper = std::thread::spawn({
        let jumping = jumping.clone();
        move || {
            while jumping.load(std::sync::atomic::Ordering::Relaxed) {
                wb_wasm::advance_clock(1000);
            }
        }
    });
    let mut call = |command: &str| {
        run(
            &mut registry,
            &mut document,
            "test.rogue",
            command,
            json!({}),
        )
    };
    for n in 1..=20 {
        assert_eq!(call("test.rogue.count"), Ok(json!(n)), "never stopped");
    }
    let started = Instant::now();
    assert!(call("test.rogue.spin").is_err(), "a long call is stopped");
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(1), "not before its budget");
    assert!(took < Duration::from_secs(5), "near its budget: {took:?}");
    assert_eq!(call("test.rogue.count"), Ok(json!(1)), "and restarted");
    jumping.store(false, std::sync::atomic::Ordering::Relaxed);
    jumper.join().unwrap();
}

#[test]
fn a_bench_reaches_its_own_folder_and_nothing_else() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-files");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    let answer = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.files",
        json!({}),
    )
    .expect("files");
    assert_eq!(answer["back"], "kept");
    assert_eq!(
        answer["outside"], false,
        "the file system beyond its folder is not there"
    );
    assert_eq!(
        std::fs::read_to_string(package.data_dir().join("note.txt")).unwrap(),
        "kept"
    );
}

#[test]
fn a_bench_changes_only_its_own_kinds() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-kinds");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    let id = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.add",
        json!({}),
    )
    .expect("its own kind");
    assert!(id.as_str().is_some());
    let refused = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.outside",
        json!({}),
    )
    .unwrap_err();
    assert!(refused.contains("does not own"), "{refused}");
    assert_eq!(document.feature_tree().all_nodes().count(), 1);
}

/// A package declares which of its kinds are bought parts (a kind it does
/// not own is left out) and what its radial menu offers.
#[test]
fn a_package_declares_its_own_kinds_bought_and_its_radial_menu() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-bought");
    let registry = registry_with(&package, Capabilities::default());
    assert_eq!(
        registry.bought_kinds(),
        [WorkbenchId::new("test.rogue.thing")]
    );
    let descriptor = registry
        .descriptor(&WorkbenchId::new("test.rogue"))
        .unwrap();
    assert_eq!(descriptor.radial, ["test.rogue.count", "test.rogue.spin"]);
}

#[test]
fn a_bench_removes_the_body_it_made_but_not_one_holding_anothers_feature() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-bodies");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    let made = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.body",
        json!({}),
    )
    .expect("a body with a thing on it");
    let body = made["body"].as_str().unwrap().to_string();
    assert_eq!(document.bodies().len(), 1);
    let removal = |id: &str| json!({"command": "doc.remove_body", "args": {"id": id}});
    // Its own body, with its own feature on it, goes: what a cancelled
    // part leaves behind must not stay in the tree.
    run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        removal(&body),
    )
    .expect("its own body");
    assert!(document.bodies().is_empty());
    assert_eq!(document.feature_tree().all_nodes().count(), 0);
    let gone = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        removal(&body),
    )
    .unwrap_err();
    assert!(gone.contains("no body"), "{gone}");

    // A body holding another workbench's feature is not the package's to
    // remove.
    let other = document.create_body(Some("Other".into()));
    document.add_feature_of_kind(
        WorkbenchId::new("wb.design"),
        "Pad".into(),
        Some(other),
        Vec::new(),
        json!({}),
        core_document::FeatureOrigin::default(),
    );
    let refused = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        removal(&other.0.to_string()),
    )
    .unwrap_err();
    assert!(refused.contains("does not own"), "{refused}");
    assert_eq!(document.bodies().len(), 1);

    // Nor is an imported part, which holds no feature at all.
    let imported = document.create_body(Some("Imported".into()));
    let asset = document.add_asset_with_data(
        core_document::AssetReference::new(
            "assets/part.step",
            core_document::AssetType::Step,
            json!({}),
        ),
        b"ISO-10303-21;".to_vec(),
    );
    document.derived_mut().set_imported_geometry(
        imported,
        core_document::ImportedGeometry {
            mesh: Default::default(),
            source_asset: Some(asset),
            revision: 0,
            bounds_mm: None,
            brep_blob_path: None,
            mesh_path: None,
            face_colors_path: None,
            health: None,
        },
    );
    let refused = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        removal(&imported.0.to_string()),
    )
    .unwrap_err();
    assert!(refused.contains("an import"), "{refused}");
    assert_eq!(document.bodies().len(), 2);
}

#[test]
fn a_bench_moves_the_body_it_made_but_not_anothers_nor_one_that_is_not_there() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-placement");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    let made = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.body",
        json!({}),
    )
    .expect("a body with a thing on it");
    let body = made["body"].as_str().unwrap().to_string();
    let mut matrix = vec![0.0; 16];
    for i in 0..4 {
        matrix[i * 5] = 1.0;
    }
    matrix[3] = 25.0;
    let placing =
        |id: &str| json!({"command": "doc.set_placement", "args": {"body": id, "matrix": matrix}});
    run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        placing(&body),
    )
    .expect("its own body");
    let own = document.bodies()[0].id;
    assert_eq!(document.body_placement(own).translation[0], 25.0);

    let other = document.create_body(Some("Other".into()));
    document.add_feature_of_kind(
        WorkbenchId::new("wb.design"),
        "Pad".into(),
        Some(other),
        Vec::new(),
        json!({}),
        core_document::FeatureOrigin::default(),
    );
    let refused = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        placing(&other.0.to_string()),
    )
    .unwrap_err();
    assert!(refused.contains("does not own"), "{refused}");
    assert!(document.body_placement(other).is_identity());

    let missing = uuid::Uuid::new_v4().to_string();
    let refused = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.call",
        placing(&missing),
    )
    .unwrap_err();
    assert!(refused.contains("no body"), "{refused}");
}

#[test]
fn a_job_runs_away_from_the_window_and_reports_whichever_bench_is_on_screen() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-job");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    let job = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.job",
        json!({"steps": 300}),
    )
    .expect("starts");
    assert_eq!(job, json!(1));
    let bench = registry
        .workbench_mut(&WorkbenchId::new("test.rogue"))
        .unwrap();
    let logs = told_while_away(bench, &mut document);
    assert!(
        logs.iter().any(|l| l.starts_with("job 1: Ok(")),
        "the bench, never activated, is told how its job ended: {logs:?}"
    );
}

/// A job is told only in the tab it was started in, with the document it
/// was started for: held while that tab is off screen, let go once the tab
/// closes or holds another document.
#[test]
fn a_job_is_told_only_in_the_tab_and_document_it_started_in() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-tabs");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("test.rogue");
    let [mut a, mut b, mut c] = ["a", "b", "c"].map(Document::new);
    let start = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.rogue",
            "test.rogue.job",
            json!({"steps": 50}),
        )
        .expect("starts")
    };
    start(&mut registry, &mut a);
    let bench = registry.workbench_mut(&id).unwrap();
    let kept_a = bench.suspend_session();
    bench.resume_session(None);
    let told = told_while_away(bench, &mut b);
    assert!(told.is_empty(), "tab B hears nothing of A's job: {told:?}");
    let kept_b = bench.suspend_session();
    bench.resume_session(kept_a);
    let told = told_while_away(bench, &mut a);
    assert!(
        told.len() == 1 && told[0].starts_with("job 1: Ok("),
        "tab A back on screen hears it: {told:?}"
    );

    // Job 2 in A, whose tab then closes; job 3 in B, whose tab then holds
    // another document.
    start(&mut registry, &mut a);
    let bench = registry.workbench_mut(&id).unwrap();
    drop(bench.suspend_session());
    bench.resume_session(kept_b);
    start(&mut registry, &mut b);
    let bench = registry.workbench_mut(&id).unwrap();
    let told = told_while_away(bench, &mut c);
    assert!(told.is_empty(), "neither is told anywhere: {told:?}");
    let kept_c = bench.suspend_session();
    bench.resume_session(kept_c);
    assert!(told_while_away(bench, &mut b).is_empty(), "nor later");
}

/// A package unloaded while a tab off screen kept its state: loaded again,
/// that tab gets nothing of the earlier load, neither its state nor its
/// job.
#[test]
fn a_tab_kept_off_screen_gets_nothing_of_an_unloaded_package() {
    let package = installed("tests/probe", "probe.wasm", "probe-unload");
    let id = WorkbenchId::new("test.probe");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let state = |registry: &mut DocumentService, document: &mut Document| {
        run(
            registry,
            document,
            "test.probe",
            "test.probe.state",
            json!({}),
        )
        .unwrap()
    };
    let made = run(
        &mut registry,
        &mut document,
        "test.probe",
        "test.probe.add",
        json!({}),
    );
    let bench = registry.workbench_mut(&id).unwrap();
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    bench.edit_feature(&mut ctx, feature_of(&made.unwrap()));
    drop(ctx);
    let kept = bench.suspend_session();
    bench.resume_session(kept);
    assert_eq!(
        state(&mut registry, &mut document),
        "running",
        "kept and given back"
    );
    let kept = registry.workbench_mut(&id).unwrap().suspend_session();
    drop(registry);
    let mut registry = registry_with(&package, Capabilities::default());
    let bench = registry.workbench_mut(&id).unwrap();
    bench.resume_session(kept);
    let told = told_while_away(bench, &mut document);
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(state(&mut registry, &mut document), "none");
}

/// A press the window loses the release of reaches the package as a
/// release when the window loses focus, once.
#[test]
fn a_press_held_when_focus_goes_is_released() {
    use core_document::runtime::MouseButton;
    let package = installed("tests/probe", "probe.wasm", "probe-focus");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("probe");
    let bench = registry
        .workbench_mut(&WorkbenchId::new("test.probe"))
        .unwrap();
    let mut ctx =
        WorkbenchRuntimeContext::new(&mut document, [0.0, 0.0, 100.0], [0.0; 3], (0, 0, 800, 600));
    let pointer = |press: bool, button| match press {
        true => core_document::WorkbenchInputEvent::MousePress {
            button,
            viewport_pos: (10.0, 10.0),
        },
        false => core_document::WorkbenchInputEvent::MouseRelease {
            button,
            viewport_pos: (10.0, 10.0),
        },
    };
    for (press, button) in [
        (true, MouseButton::Left),
        (true, MouseButton::Right),
        (false, MouseButton::Right),
    ] {
        bench.on_input(&pointer(press, button), None, &mut ctx);
    }
    bench.cancel_pointer_gesture(&mut ctx);
    bench.cancel_pointer_gesture(&mut ctx);
    let said: Vec<String> = ctx.drain_logs().into_iter().map(|l| l.message).collect();
    assert_eq!(
        said,
        [
            "Press { button: Left }",
            "Press { button: Right }",
            "Release { button: Right }",
            "Release { button: Left }",
        ]
    );
}

/// Run the rogue's helper job and answer how it ended, as the bench was
/// told. The helper is a shell script, so this runs where one does.
#[cfg(unix)]
fn helper_job(granted: Capabilities, name: &str) -> String {
    rogue_helper_job(granted, name, "test.rogue.helper", "upper", "tr a-z A-Z")
}

/// Run the rogue's `command`, a job using helper `helper`, a shell script
/// running `script`; how the job ended, as the bench was told.
#[cfg(unix)]
fn rogue_helper_job(
    granted: Capabilities,
    name: &str,
    command: &str,
    helper: &str,
    script: &str,
) -> String {
    let package = installed("tests/rogue", "rogue.wasm", name);
    let helpers = package.dir.join("helpers").join(format!(
        "{}-{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    std::fs::create_dir_all(&helpers).unwrap();
    let script_path = helpers.join(helper);
    std::fs::write(&script_path, format!("#!/bin/sh\n{script}\n")).unwrap();
    let script = script_path;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut registry = registry_with(&package, granted);
    let mut document = Document::new("rogue");
    run(
        &mut registry,
        &mut document,
        "test.rogue",
        command,
        json!({}),
    )
    .unwrap();
    let bench = registry
        .workbench_mut(&WorkbenchId::new("test.rogue"))
        .unwrap();
    told_while_away(bench, &mut document)
        .into_iter()
        .find(|m| m.starts_with("job "))
        .expect("the bench heard of its job")
}

/// A helper kept running answers a job line by line, only when the user
/// allowed helpers.
#[cfg(unix)]
#[test]
fn a_helper_session_answers_a_job_line_by_line() {
    let talk = |granted, name| {
        rogue_helper_job(
            granted,
            name,
            "test.rogue.talk",
            "talker",
            "while read line; do echo \"heard $line\"; done",
        )
    };
    let allowed = Capabilities {
        helper: true,
        ..Default::default()
    };
    assert_eq!(
        talk(allowed, "rogue-talk-on"),
        "job 1: Ok(\"heard hello / heard again\")"
    );
    let refused = talk(Capabilities::default(), "rogue-talk-off");
    assert!(refused.contains("not been allowed"), "{refused}");
}

#[cfg(unix)]
#[test]
fn a_helper_runs_only_when_the_user_allowed_it() {
    let allowed = helper_job(
        Capabilities {
            helper: true,
            ..Default::default()
        },
        "rogue-helper-on",
    );
    assert_eq!(allowed, "job 1: Ok(\"HELLO\")");
    let refused = helper_job(Capabilities::default(), "rogue-helper-off");
    assert!(refused.contains("not been allowed"), "{refused}");
}

#[test]
fn a_package_writing_a_feature_stamps_its_own_version_on_it() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-stamp");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    let id = run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.add",
        json!({}),
    )
    .unwrap();
    let feature = core_document::FeatureId(id.as_str().unwrap().parse().unwrap());
    // As an older version of the package left it.
    document
        .set_feature_origin(
            feature,
            core_document::FeatureOrigin::new("test.rogue 0.0.9", None),
        )
        .unwrap();
    run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.touch",
        json!({ "id": id }),
    )
    .unwrap();
    let node = document.get_feature_meta(feature).unwrap();
    assert_eq!(*node.data, json!({"touched": true}));
    assert_eq!(
        node.made_by.as_deref(),
        Some("test.rogue 0.1.0"),
        "the writer's version"
    );
    assert_eq!(node.package_source, None, "installed from a file");
}

#[test]
fn a_feature_whose_package_is_missing_names_it_and_keeps_its_data() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-missing");
    let mut registry = registry_with(&package, Capabilities::default());
    let mut document = Document::new("rogue");
    run(
        &mut registry,
        &mut document,
        "test.rogue",
        "test.rogue.add",
        json!({}),
    )
    .unwrap();
    let node = document
        .feature_tree()
        .all_nodes()
        .next()
        .unwrap()
        .1
        .clone();

    let without = DocumentService::default();
    assert!(without.feature_info(&node).is_none());
    assert_eq!(
        FeatureInfo::unowned(&node).family_label,
        "Needs test.rogue 0.1.0"
    );
    assert!(
        FeatureInfo::missing_package(&node)
            .unwrap()
            .contains("not installed")
    );
}

#[test]
fn reinstalling_keeps_the_data_folder_and_uninstalling_removes_it() {
    let package = installed("tests/rogue", "rogue.wasm", "rogue-reinstall");
    let root = package.dir.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(package.data_dir()).unwrap();
    std::fs::write(package.data_dir().join("keep.txt"), "mine").unwrap();
    let archive = archive("tests/rogue", "rogue.wasm");
    let again = wb_wasm::install(&archive, &root).expect("reinstalls");
    assert_eq!(
        std::fs::read_to_string(again.data_dir().join("keep.txt")).unwrap(),
        "mine"
    );
    assert_eq!(wb_wasm::discover(&root).len(), 1);
    wb_wasm::uninstall(&root, "test.rogue").unwrap();
    assert!(wb_wasm::discover(&root).is_empty());
}

/// GitHub as the tests see it: one repository whose latest release holds
/// `asset` with `bytes`, and a record of what was asked.
struct FakeGithub {
    tag: std::cell::RefCell<String>,
    bytes: std::cell::RefCell<Vec<u8>>,
    digest: std::cell::RefCell<Option<String>>,
}

impl FakeGithub {
    fn publish(&self, tag: &str, bytes: Vec<u8>, digest: Option<String>) {
        *self.tag.borrow_mut() = tag.into();
        *self.bytes.borrow_mut() = bytes;
        *self.digest.borrow_mut() = digest;
    }
}

impl wb_wasm::remote::Fetch for FakeGithub {
    fn json(&self, url: &str) -> Result<Value, String> {
        let tag = self.tag.borrow().clone();
        let known = url == "https://api.github.com/repos/acme/gears/releases/latest"
            || url == format!("https://api.github.com/repos/acme/gears/releases/tags/{tag}");
        if !known {
            return Err(format!("{url} was not found"));
        }
        Ok(json!({
            "tag_name": tag,
            "assets": [
                {"name": "notes.txt", "browser_download_url": "https://example.invalid/notes"},
                {
                    "name": "gears.pcbench",
                    "browser_download_url": format!("https://example.invalid/{tag}/gears.pcbench"),
                    "digest": *self.digest.borrow(),
                }
            ]
        }))
    }

    fn bytes(&self, url: &str, _limit: u64) -> Result<Vec<u8>, String> {
        assert!(url.ends_with("/gears.pcbench"), "{url}");
        Ok(self.bytes.borrow().clone())
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    let hex: String = sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

#[test]
fn a_package_installs_from_a_github_release_and_takes_its_updates() {
    use wb_wasm::remote;
    let gear = std::fs::read(archive("examples/gear", "gear.wasm")).unwrap();
    let rogue = std::fs::read(archive("tests/rogue", "rogue.wasm")).unwrap();
    let root = scratch("github-root");
    let github = FakeGithub {
        tag: Default::default(),
        bytes: Default::default(),
        digest: Default::default(),
    };
    github.publish("v0.1.0", gear.clone(), Some(sha256(&gear)));

    let package = remote::install_from_github(&github, "https://github.com/acme/gears", &root)
        .expect("installs from the release");
    assert_eq!(package.manifest.id, "example.gear");
    let source = remote::source_of(&package).unwrap();
    assert_eq!(
        (source.repo.as_str(), source.tag.as_str()),
        ("acme/gears", "v0.1.0")
    );
    assert_eq!(remote::check(&github, &package), Ok(None), "up to date");
    std::fs::create_dir_all(package.data_dir()).unwrap();
    std::fs::write(package.data_dir().join("tools.json"), "[]").unwrap();

    // A release whose bytes do not match its checksum is refused.
    github.publish("v0.2.0", gear.clone(), Some(sha256(b"something else")));
    let release = remote::check(&github, &package)
        .unwrap()
        .expect("a newer release");
    assert_eq!(release.tag, "v0.2.0");
    let refused = remote::update(&github, &package, &release).unwrap_err();
    assert!(refused.contains("checksum"), "{refused}");

    // A repository that starts shipping another package is refused.
    github.publish("v0.3.0", rogue.clone(), None);
    let release = remote::check(&github, &package).unwrap().unwrap();
    let refused = remote::update(&github, &package, &release).unwrap_err();
    assert!(refused.contains("not example.gear"), "{refused}");
    assert_eq!(wb_wasm::discover(&root).len(), 1, "nothing was replaced");

    github.publish("v0.4.0", gear.clone(), Some(sha256(&gear)));
    let release = remote::check(&github, &package).unwrap().unwrap();
    let updated = remote::update(&github, &package, &release).expect("updates");
    assert_eq!(remote::source_of(&updated).unwrap().tag, "v0.4.0");
    assert_eq!(
        std::fs::read_to_string(updated.data_dir().join("tools.json")).unwrap(),
        "[]",
        "the package's data stays"
    );
    assert_eq!(remote::check(&github, &updated), Ok(None));

    // The features it makes say where to get it.
    let mut registry = registry_with(&updated, Capabilities::default());
    let mut document = Document::new("gears");
    let made = run(
        &mut registry,
        &mut document,
        "example.gear",
        "example.gear.make",
        json!({"teeth": 12, "module": 1.0}),
    )
    .unwrap();
    let feature = core_document::FeatureId(made["feature"].as_str().unwrap().parse().unwrap());
    let node = document.get_feature_meta(feature).unwrap();
    assert_eq!(node.package_source.as_deref(), Some("acme/gears"));
    assert_eq!(
        FeatureInfo::needed_package(node),
        Some(("example.gear".into(), Some("acme/gears".into())))
    );
    assert!(
        FeatureInfo::missing_package(node)
            .unwrap()
            .contains("github.com/acme/gears")
    );

    // A repository with no such release says so.
    let missing = remote::install_from_github(&github, "acme/other", &root).unwrap_err();
    assert!(missing.contains("no published release"), "{missing}");
}

#[test]
fn a_running_package_is_replaced_in_place_and_rebuilds_what_it_owns() {
    let package = installed("examples/gear", "gear.wasm", "gear-reload");
    let mut registry = registry_with(&package, Capabilities::default());
    let id = WorkbenchId::new("example.gear");
    let mut document = Document::new("gears");
    run(
        &mut registry,
        &mut document,
        "example.gear",
        "example.gear.make",
        json!({"teeth": 12, "module": 2.0}),
    )
    .unwrap();
    assert_eq!(registry.rebuild_jobs(&mut document).len(), 1);

    // Taken out: its gear stays in the document, owned by nothing.
    let old = registry.unregister_workbench(&id).expect("was registered");
    drop(old);
    let node = document
        .feature_tree()
        .all_nodes()
        .next()
        .unwrap()
        .1
        .clone();
    assert!(registry.feature_info(&node).is_none());
    assert!(registry.command("example.gear.make").is_none());
    assert!(registry.rebuild_jobs(&mut document).is_empty());

    // A fresh load takes its place, and rebuilds the gear it finds.
    let bench = wb_wasm::load(&package, &Capabilities::default()).expect("loads again");
    registry
        .register_workbench(Box::new(bench))
        .expect("registers again");
    assert!(registry.command("example.gear.make").is_some());
    registry
        .workbench(&id)
        .unwrap()
        .invalidate_all(&mut document);
    let jobs = registry.rebuild_jobs(&mut document);
    assert_eq!(jobs.len(), 1, "the new instance plans the gear");
    assert!(jobs[0].plan.is_ok());
}

/// The Peg example in a window-free harness, the Peg tool in hand.
fn pegs(name: &str) -> (Package, wb_wasm::testing::Harness) {
    let package = installed("examples/peg", "peg.wasm", name);
    let mut harness =
        wb_wasm::testing::Harness::load(&package, &Capabilities::default()).expect("loads");
    harness.tool(Some("example.peg.place"));
    (package, harness)
}

/// The pegs in the document on screen, as `(diameter, height)`.
fn pegs_in(harness: &wb_wasm::testing::Harness) -> Vec<(f64, f64)> {
    let tree = harness.document().feature_tree();
    tree.all_nodes()
        .map(|(_, n)| {
            let d = &n.data;
            (
                d["diameter"].as_f64().unwrap(),
                d["height"].as_f64().unwrap(),
            )
        })
        .collect()
}

/// A drag from the origin out to 6 mm: the card for a 12 mm peg.
fn drag_out(harness: &mut wb_wasm::testing::Harness) -> String {
    use wb_wasm::testing::pixel;
    harness.drag(pixel(0.0, 0.0), pixel(6.0, 0.0), 3);
    harness.card().expect("the release opens the card").id
}

/// The drag previews the peg and writes nothing; the card's preview
/// follows what is typed; OK is one undo step, Cancel and Escape leave
/// nothing, not even a step.
#[test]
fn a_package_gesture_previews_applies_in_one_step_and_cancels_to_nothing() {
    use wb_wasm::testing::pixel;
    let (_, mut h) = pegs("peg-gesture");
    h.press(pixel(0.0, 0.0));
    h.move_to(pixel(6.0, 0.0));
    let frame = h.frame();
    assert_eq!(frame.labels[0].text, "Ø 12.0", "the drag previews its size");
    assert!(h.card().is_none() && pegs_in(&h).is_empty());
    h.release(pixel(6.0, 0.0));
    let card = h.card().expect("the card opens");
    assert_eq!(
        (card.at, card.focus.as_deref()),
        (Some([0.0; 3]), Some("diameter"))
    );
    h.type_text("height", "5");
    assert_eq!(h.frame().lines.len(), 6, "a cylinder's outline previews");
    h.type_text("diameter", "-1");
    assert!(!h.ok(), "a refused size holds OK back");
    h.type_text("diameter", "12");
    assert!(pegs_in(&h).is_empty(), "nothing written before OK");
    assert!(h.ok());
    assert_eq!(pegs_in(&h), [(12.0, 5.0)]);
    assert!(h.undo().is_some(), "OK is one step");
    assert!(pegs_in(&h).is_empty() && h.document().bodies().is_empty());
    assert!(!h.can_undo(), "and only one");

    drag_out(&mut h);
    assert!(h.cancel());
    assert!(
        pegs_in(&h).is_empty() && !h.can_undo(),
        "Cancel leaves no step"
    );

    h.press(pixel(0.0, 0.0));
    h.move_to(pixel(3.0, 0.0));
    h.key(core_document::runtime::KeyCode::Escape);
    h.release(pixel(3.0, 0.0));
    assert!(
        h.card().is_none() && h.frame().lines.is_empty(),
        "Escape drops the drag"
    );

    drag_out(&mut h);
    h.tool(None);
    assert!(
        h.card().is_none() && pegs_in(&h).is_empty(),
        "a tool change drops the card"
    );
}

/// A close naming a card the package does not show never reaches it,
/// whichever tab it comes in; a card's draft goes with its tab; a peg
/// removed while its card is open is not written back.
#[test]
fn a_package_card_takes_no_stale_or_other_tab_s_close() {
    use bench_api::PanelEvent::CardClose;
    let (_, mut h) = pegs("peg-sessions");
    let close = |id: &str| CardClose {
        id: id.into(),
        accept: true,
    };
    let first = drag_out(&mut h);
    h.card_event(close("example.peg.card-0"));
    assert_eq!(
        h.card().map(|c| c.id),
        Some(first.clone()),
        "a stale close is refused"
    );

    h.open_tab();
    assert!(h.card().is_none(), "the other tab shows no card");
    h.card_event(close(&first));
    assert!(pegs_in(&h).is_empty(), "nor takes the first tab's close");
    h.switch_tab(0);
    assert_eq!(h.card().map(|c| c.id), Some(first), "the draft comes back");
    assert!(h.ok());
    assert_eq!(pegs_in(&h).len(), 1);
    h.switch_tab(1);
    assert!(pegs_in(&h).is_empty(), "written in its own tab only");
    drag_out(&mut h);
    h.switch_tab(0);
    h.close_tab(1);
    assert_eq!(pegs_in(&h).len(), 1, "a closed tab's card writes nothing");

    let made = h
        .run(
            "example.peg.make",
            json!({"x": 0, "y": 0, "diameter": 4, "height": 4}),
        )
        .expect("makes");
    let peg = feature_of(&made["feature"]);
    h.with(|bench, ctx| bench.edit_feature(ctx, peg));
    assert!(h.card().is_some(), "a double click opens the peg's card");
    h.document_mut().remove_feature(peg).unwrap();
    h.logs();
    assert!(h.ok());
    assert!(
        h.logs().iter().any(|l| l.contains("not kept")),
        "the removed peg's id is refused"
    );
    assert!(h.document().get_feature_meta(peg).is_none());
}

/// A trap or an unload while a card is open takes the card with it and
/// writes nothing; a tab's kept draft does not outlive its load.
#[test]
fn a_trap_or_an_unload_drops_an_open_card_unwritten() {
    let probe = installed("tests/probe", "probe.wasm", "probe-trap");
    let mut h = wb_wasm::testing::Harness::load(&probe, &Capabilities::default()).unwrap();
    h.run("test.probe.card", json!({})).unwrap();
    assert!(h.card().is_some());
    assert!(h.run("test.probe.trap", json!({})).is_err());
    assert!(
        h.card().is_none() && !h.can_undo(),
        "the fresh instance shows none"
    );
    h.run("test.probe.card", json!({})).unwrap();
    assert!(h.card().is_some(), "and opens one again");

    let (package, mut h) = pegs("peg-unload");
    drag_out(&mut h);
    h.open_tab();
    drag_out(&mut h);
    h.unload();
    assert!(h.card().is_none() && pegs_in(&h).is_empty() && !h.can_undo());
    h.reload(&package, &Capabilities::default()).unwrap();
    h.switch_tab(0);
    assert!(h.card().is_none(), "the earlier load's draft is gone");
    assert!(pegs_in(&h).is_empty());
}
