//! A package reaching what the examples leave out, for the host's tests: a
//! sketch's profile read in world space, a long job that its task's Escape
//! stops, an editable table cell, a number a formula drives, a file
//! handed to the save dialog, the host's geometry questions, a rod
//! built with a cosmetic thread, a settings page a finished job changes,
//! a frame that animates, its presses and releases said back, how its
//! job stands kept with its tab, a floating card holding a size until
//! OK, and a trap on request.

#![allow(clippy::needless_update)]

use printcad_bench_sdk::api::kernel_api::{BooleanOp, Placement, PrimitiveKind};
use printcad_bench_sdk::api::*;
use printcad_bench_sdk::{Bench, HeightField, Value, bench, host, json, serde_json};

const KIND: &str = "test.probe.thing";

#[derive(Default)]
struct Probe {
    /// The thing whose task is open.
    editing: Option<String>,
    /// The job the task started, until it is heard of.
    job: Option<u64>,
    /// How the last job stands: `running`, `stopped`, `finished`, `failed`.
    state: Option<&'static str>,
    /// The settings table's one cell.
    cell: String,
    /// The quick job reading a file for the settings page, and what it
    /// read.
    import_job: Option<u64>,
    imported: Option<String>,
    /// How many times the host asked for the settings page, and for the
    /// frame.
    pages: u64,
    frames: u64,
    /// The frame animates, drawing a coloured triangle.
    moving: bool,
    /// The files handed to it, as `name:length`.
    opened: Vec<String>,
    /// A 3 × 3 field of heights, drawn kept, with a hatched region over
    /// it.
    field: Option<HeightField>,
    /// The floating card's size as typed, while it is open, and the size
    /// its last OK kept.
    card: Option<String>,
    card_size: Option<f64>,
    /// The tag of the menu of its own whose entry was last picked.
    picked: Option<String>,
}

impl Bench for Probe {
    fn describe(&self) -> Registration {
        let command = |id: &str| Command {
            id: format!("test.probe.{id}"),
            summary: id.into(),
            ..Default::default()
        };
        Registration {
            label: "Probe".into(),
            tools: vec![Tool {
                id: "test.probe.card".into(),
                label: "Size card".into(),
                behavior: ToolBehavior::Action,
                disabled_hint: "Select two faces to compare.".into(),
                ..Default::default()
            }],
            commands: [
                "profile", "add", "size", "state", "cell", "save", "geom", "rod", "import",
                "counts", "animate", "open", "opened", "field", "dig", "card", "trap",
            ]
            .into_iter()
            .map(command)
            .collect(),
            ..Default::default()
        }
    }

    /// A thing whose data names a state shows it, running its job.
    fn feature_info(&self, node: &Node) -> FeatureInfo {
        let status = node.data.get("state").and_then(|s| {
            Some(FeatureStatus {
                state: serde_json::from_value(s.clone()).ok()?,
                job: self.import_job,
                note: Some(node.id.clone()),
                ..Default::default()
            })
        });
        FeatureInfo {
            kind_label: "Thing".into(),
            family_label: node.id.clone(),
            builds_solid: node.data.get("rod").is_some(),
            status,
            ..Default::default()
        }
    }

    /// A rod is a cylinder standing on its base, threaded from its top.
    fn rebuild(&mut self, request: RebuildRequest) -> Vec<Rebuild> {
        request
            .bodies
            .into_iter()
            .filter_map(|history| {
                let node = history
                    .features
                    .iter()
                    .find(|n| n.data.get("rod").is_some())?;
                let number = |key: &str| node.data["rod"][key].as_f64().unwrap_or_default();
                let (radius, height) = (number("radius"), number("height"));
                Some(Rebuild {
                    body: history.body.clone(),
                    plan: Plan::Ops {
                        ops: vec![SolidOp::Primitive {
                            kind: PrimitiveKind::Cylinder {
                                radius,
                                height,
                                angle_deg: 360.0,
                            },
                            placement: Placement::default(),
                            op: BooleanOp::NewSolid,
                        }],
                        op_features: vec![node.id.clone()],
                    },
                    threads: vec![CosmeticThread {
                        feature: node.id.clone(),
                        point: [radius, 0.0, height],
                        pitch: number("pitch"),
                        length: number("length"),
                        designation: Some("M10".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
            })
            .collect()
    }

    fn parameters(&self, _node: &Node) -> Vec<Parameter> {
        vec![Parameter {
            key: "/size".into(),
            name: Some("size".into()),
            label: "Size".into(),
            dim: Dim::Length,
            pointer: "/size".into(),
            ..Default::default()
        }]
    }

    fn run_command(&mut self, id: &str, args: Value) -> Result<Value, String> {
        let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
        match id {
            "test.probe.profile" => {
                let profile = host::profile(text("sketch")).ok_or("no closed profile")?;
                serde_json::to_value(profile).map_err(|e| e.to_string())
            }
            "test.probe.add" => {
                let mut data = json!({ "size": args.get("size").cloned().unwrap_or(json!(1.0)) });
                if let Some(state) = args.get("state") {
                    data["state"] = state.clone();
                }
                let body = args.get("body").and_then(Value::as_str);
                host::add_feature(KIND, "Thing", body, data).map(|f| json!(f))
            }
            "test.probe.size" => {
                let node = host::feature(text("id")).ok_or("no such thing")?;
                Ok(node.data["size"].clone())
            }
            "test.probe.geom" => host::call(
                text("command"),
                args.get("args").cloned().unwrap_or(Value::Null),
            ),
            // A rod in a body of its own standing at (100, 0, 0).
            "test.probe.rod" => {
                let body = host::create_body(Some("Rod"))?;
                let rod = json!({
                    "radius": args.get("radius").cloned().unwrap_or(json!(5.0)),
                    "height": args.get("height").cloned().unwrap_or(json!(20.0)),
                    "pitch": args.get("pitch").cloned().unwrap_or(json!(1.0)),
                    "length": args.get("length").cloned().unwrap_or(json!(0.0)),
                });
                let feature = host::add_feature(KIND, "Rod", Some(&body), json!({ "rod": rod }))?;
                let mut matrix = [0.0; 16];
                for i in 0..4 {
                    matrix[i * 5] = 1.0;
                }
                matrix[3] = 100.0;
                host::call(
                    calls::SET_PLACEMENT,
                    json!({"body": body, "matrix": matrix.to_vec()}),
                )?;
                Ok(json!({"body": body, "feature": feature}))
            }
            "test.probe.state" => Ok(json!(self.state.unwrap_or("none"))),
            "test.probe.import" => {
                self.import_job = Some(host::start_job("echo", text("text"))?);
                Ok(Value::Null)
            }
            "test.probe.counts" => Ok(json!({"pages": self.pages, "frames": self.frames})),
            "test.probe.card" => {
                self.card = Some("2".into());
                Ok(json!(self.card_size))
            }
            "test.probe.trap" => panic!("trapped on request"),
            "test.probe.animate" => {
                self.moving = args.get("on").and_then(Value::as_bool).unwrap_or(false);
                Ok(Value::Null)
            }
            "test.probe.cell" => Ok(json!(self.cell)),
            "test.probe.save" if args.get("several").is_some() => {
                let file = |name: &str| FileToWrite {
                    name: name.into(),
                    contents: text("text").as_bytes().to_vec(),
                };
                host::request(Request::SaveFiles {
                    files: vec![file("1001.nc"), file("1002.nc")],
                });
                Ok(Value::Null)
            }
            "test.probe.save" => {
                host::request(Request::SaveFile {
                    name: "probe.txt".into(),
                    kind: "Text".into(),
                    extension: "txt".into(),
                    contents: text("text").as_bytes().to_vec(),
                });
                Ok(Value::Null)
            }
            "test.probe.open" => {
                host::request(Request::OpenFile {
                    id: "tools".into(),
                    kinds: vec![FileKind {
                        label: "Tool library".into(),
                        extensions: vec!["csv".into()],
                    }],
                    multiple: true,
                });
                Ok(Value::Null)
            }
            "test.probe.opened" => Ok(json!(self.opened)),
            "test.probe.menu" => {
                host::request(Request::OpenMenu {
                    tag: "handle-7".into(),
                    items: vec![
                        MenuItem {
                            id: "test.probe.flip".into(),
                            label: "Flip".into(),
                            checked: true,
                            ..Default::default()
                        },
                        MenuItem {
                            id: "test.probe.keep".into(),
                            label: "Keep".into(),
                            ..Default::default()
                        },
                    ],
                });
                Ok(Value::Null)
            }
            "test.probe.picked" => Ok(json!(self.picked)),
            "test.probe.field" => {
                self.field = Some(HeightField::new([0.0; 3], 3, 3, 1.0, &[0.0; 9], &[])?);
                Ok(Value::Null)
            }
            // The middle point goes down one.
            "test.probe.dig" => {
                let field = self.field.as_ref().ok_or("no field")?;
                field.update(1, 1, 1, 1, &[-1.0], &[[1.0, 0.0, 0.0]])?;
                Ok(Value::Null)
            }
            _ => Err(format!("no command `{id}`")),
        }
    }

    fn menu_command(&mut self, id: &str, scope: &MenuScope) -> bool {
        match (id, scope) {
            ("test.probe.flip", MenuScope::Popup(tag)) => {
                self.picked = Some(tag.clone());
                true
            }
            _ => false,
        }
    }

    fn input(&mut self, input: &Input) -> bool {
        match &input.event {
            Event::EditFeature { feature } => {
                self.editing = Some(feature.clone());
                self.job = host::start_job("spin", "").ok();
                self.state = Some("running");
                true
            }
            // A thing dropped before another goes first; after, just after.
            Event::FeatureMoved {
                feature,
                target,
                before,
            } => {
                let mut args = json!({ "id": feature });
                if !before {
                    args["after"] = json!(target);
                }
                if let Err(e) = host::call(calls::MOVE_FEATURE, args) {
                    host::warn(&e);
                }
                true
            }
            Event::FileOpened { id, files } if id == "tools" => {
                self.opened = files
                    .iter()
                    .map(|f| format!("{}:{}", f.name, f.contents.len()))
                    .collect();
                true
            }
            Event::JobFinished { job, result } if Some(*job) == self.import_job => {
                self.import_job = None;
                self.imported = result.clone().ok();
                host::redraw();
                true
            }
            Event::JobFinished { job, result } if Some(*job) == self.job => {
                self.job = None;
                self.state = Some(match result {
                    Ok(_) => "finished",
                    Err(e) if e == "stopped" => {
                        host::warn("The job was stopped.");
                        "stopped"
                    }
                    Err(_) => "failed",
                });
                true
            }
            Event::Key { key, down: true } if key == "Escape" && self.editing.is_some() => {
                self.task_close(false);
                true
            }
            Event::ToolActivated if input.tool.as_deref() == Some("test.probe.card") => {
                self.card = Some("2".into());
                true
            }
            // Said back, so the host's tests see each press and release.
            Event::Press { .. } | Event::Release { .. } => {
                host::info(&format!("{:?}", input.event));
                false
            }
            _ => false,
        }
    }

    fn frame(&mut self, pointer: &Pointer) -> Frame {
        self.frames += 1;
        let mut frame = Frame {
            animating: self.moving,
            ..Default::default()
        };
        if pointer.faces.len() == 2 {
            frame.suggested.push("test.probe.card".into());
        } else {
            frame.disabled.push("test.probe.card".into());
        }
        if let Some(field) = &self.field {
            frame.kept.push(KeptMesh {
                handle: field.handle(),
                ..Default::default()
            });
            frame.regions.push(Region {
                outline: vec![
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 1.0],
                    [2.0, 2.0, 1.0],
                    [0.0, 2.0, 1.0],
                ],
                hatch: Some(0.5),
                ..Default::default()
            });
        }
        if self.moving {
            frame.transport.push(Widget::Button {
                id: "pause".into(),
                label: "Pause".into(),
                style: ButtonStyle::Small,
                enabled: true,
            });
            frame.meshes.push(Mesh {
                positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                indices: vec![0, 1, 2],
                colors: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                ..Default::default()
            });
        }
        if let Some(typed) = &self.card {
            let mut size = panel::entry_with("card.size", "Size", typed, "A size");
            size.live = true;
            let mut card = panel::floating_card(
                "probe.card",
                "Size",
                [1.0, 0.0, 0.0],
                Some("card.size"),
                [size.into()],
            );
            card.refusal = card_size(typed)
                .is_none()
                .then(|| "Enter a size above zero".into());
            frame.card = Some(card);
        }
        if let Some(id) = &self.editing {
            frame.editing = Some(id.clone());
            frame.task = Some(Task {
                title: "Probe".into(),
                confirmable: true,
                ..Default::default()
            });
            frame.panel.push(Widget::Progress {
                label: "Spinning".into(),
                fraction: None,
                job: self.job,
            });
        }
        frame
    }

    fn panel_event(&mut self, slot: PanelSlot, event: PanelEvent) {
        match (slot, event) {
            (PanelSlot::Settings, PanelEvent::Cell { id, value, .. }) if id == "cells" => {
                self.cell = value;
            }
            (PanelSlot::Card, PanelEvent::Text { id, value }) if id == "card.size" => {
                self.card = Some(value);
            }
            (PanelSlot::Card, PanelEvent::CardClose { accept, .. }) => {
                let typed = self.card.take().unwrap_or_default();
                if accept {
                    self.card_size = card_size(&typed).or(self.card_size);
                }
            }
            _ => {}
        }
    }

    /// How the last job stands is kept with its tab.
    fn suspend(&mut self) -> Option<Vec<u8>> {
        self.state.map(|s| s.as_bytes().to_vec())
    }

    fn resume(&mut self, state: Option<Vec<u8>>) {
        self.state = ["running", "stopped", "finished", "failed"]
            .into_iter()
            .find(|s| state.as_deref() == Some(s.as_bytes()));
    }

    fn task_close(&mut self, accept: bool) -> Option<String> {
        self.editing.take()?;
        if let Some(job) = self.job {
            host::cancel_job(job);
        }
        accept.then(|| "Probe".into())
    }

    fn settings_panel(&mut self) -> Vec<Widget> {
        self.pages += 1;
        let mut page = vec![Widget::Table {
            id: "cells".into(),
            columns: vec!["Value".into()],
            rows: vec![vec![self.cell.clone()]],
            selected: None,
            editable: vec![true],
        }];
        if let Some(imported) = &self.imported {
            page.push(Widget::Text {
                text: format!("Read {imported}"),
                mono: false,
            });
        }
        page
    }

    /// `echo` answers its input at once; any other spins until stopped,
    /// far longer than any test waits.
    fn job(entry: &str, input: &str) -> Result<String, String> {
        if entry == "echo" {
            return Ok(input.to_string());
        }
        let steps = 1_000_000_000u64;
        let mut sum = 0u64;
        for i in 0..steps {
            if host::cancelled() {
                return Err("stopped".into());
            }
            for k in 0..1000u64 {
                sum = std::hint::black_box(sum.wrapping_add(i ^ k));
            }
            host::progress(i + 1, steps);
        }
        Ok(sum.to_string())
    }
}

bench!(Probe);

/// The size a card's text gives, when it is one above zero.
fn card_size(typed: &str) -> Option<f64> {
    typed.trim().parse().ok().filter(|v: &f64| *v > 0.0)
}
