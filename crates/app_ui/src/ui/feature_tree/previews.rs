//! Small, revision-scoped pictures of the last build. Meshing and rasterizing
//! run off the UI thread, with at most one request in flight per window.
use core_document::{Document, FeatureId};
use doc_render::thumbnail::{self, Look, Shape};
use egui::{ColorImage, TextureHandle, Ui};
use glam::Vec3;
use kernel_api::{StepHistory, StepMeshes};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const SIDE: u32 = 160;
const WAIT: f64 = 0.65;
type Key = (FeatureId, u64);
type Images = [Option<ColorImage>; 3];
type Textures = [Option<TextureHandle>; 3];

#[derive(Default)]
struct Cache {
    ready: VecDeque<(Key, Option<Textures>)>,
    pending: Option<std::sync::mpsc::Receiver<(Key, Option<Images>)>>,
}

fn pictures(step: StepMeshes) -> Option<Images> {
    let shape = |mesh| Shape {
        mesh: Arc::new(mesh),
        color: [0.52, 0.61, 0.72],
        vertex_colours: false,
    };
    let mut frames = vec![shape(step.result)];
    if let Some(before) = step.before {
        frames.push(shape(before));
    }
    let draw = |at: usize, look: &Look| {
        let frame = frames.get(at)?;
        let pixels = thumbnail::draw(
            std::slice::from_ref(frame),
            &frames,
            Vec3::new(-1., 1., -0.85),
            Vec3::Z,
            SIDE,
            SIDE,
            look,
        )?
        .rgba;
        Some(ColorImage::from_rgba_unmultiplied(
            [SIDE as usize; 2],
            &pixels,
        ))
    };
    let accent = Look {
        xray: true,
        face_paint: step
            .changed
            .into_iter()
            .map(|face| ((0, face), [1.0, 0.42, 0.05]))
            .collect(),
        ..Default::default()
    };
    let plain = Look::default();
    Some([
        draw(1, &plain),
        Some(draw(0, &accent)?),
        Some(draw(0, &plain)?),
    ])
}

impl Cache {
    fn lookup(&mut self, ui: &Ui, key: Key, history: &Arc<dyn StepHistory>) -> Option<&Textures> {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((done, images)) => {
                    self.pending = None;
                    let textures = images.map(|images| {
                        images.map(|image| {
                            image.map(|image| {
                                ui.ctx()
                                    .load_texture("feature preview", image, Default::default())
                            })
                        })
                    });
                    if self.ready.len() == 12 {
                        self.ready.pop_front();
                    }
                    self.ready.push_back((done, textures));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some((_, hit)) = self.ready.iter().find(|(id, _)| *id == key) {
            return hit.as_ref();
        }
        if self.pending.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = ui.ctx().clone();
            let source = Arc::clone(history);
            let (feature, _) = key;
            let tag = kernel_api::naming::name_of_id(feature.0.as_bytes());
            if std::thread::Builder::new()
                .name("feature-preview".into())
                .spawn(move || {
                    let images = source.sample(tag).and_then(pictures);
                    if tx.send((key, images)).is_ok() {
                        ctx.request_repaint();
                    }
                })
                .is_ok()
            {
                self.pending = Some(rx);
            }
        }
        None
    }
}

pub(super) fn show(ui: &mut Ui, document: &Document, id: FeatureId) {
    let Some(node) = document.get_feature_meta(id) else {
        return;
    };
    let Some(body) = node.body else { return };
    let Some(history) = document.derived().step_history(body) else {
        return;
    };
    let Some(geometry) = document.derived().imported_geometry(body) else {
        return;
    };
    if node.dirty || node.suppressed {
        return;
    }
    let now = ui.input(|i| i.time);
    let hover = egui::Id::new("tree preview hover");
    let frame = ui.ctx().cumulative_frame_nr();
    let start = ui.data_mut(|d| {
        let start = d
            .get_temp::<(FeatureId, u64, f64)>(hover)
            .filter(|(f, n, _)| *f == id && n.saturating_add(1) >= frame)
            .map_or(now, |(_, _, t)| t);
        d.insert_temp(hover, (id, frame, start));
        start
    });
    let remaining = WAIT - (now - start);
    if remaining > 0. {
        ui.ctx().request_repaint_after_secs(remaining as f32);
        return;
    }
    let dict = ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::new("tree preview images"))
            .clone()
    });
    let Ok(mut cache) = dict.lock() else { return };
    let Some(images) = cache.lookup(ui, (id, geometry.revision), history) else {
        return;
    };
    ui.separator();
    let row = ui.horizontal(|ui| {
        for (title, texture) in ["Before", "Contribution", "Result"].into_iter().zip(images) {
            ui.vertical(|ui| {
                ui.label(title);
                let size = egui::Vec2::splat(82.0);
                if let Some(texture) = texture {
                    ui.image((texture.id(), size));
                } else {
                    ui.add_sized(size, egui::Label::new("Empty"));
                }
            });
        }
    });
    super::super::widget_map::note(
        ui.ctx(),
        || "tree:feature-preview".into(),
        row.response.rect,
    );
}
