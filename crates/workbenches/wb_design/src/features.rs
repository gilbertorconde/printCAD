//! What the bench answers for its kinds: their info, cosmetic threads,
//! drawn and picked geometry, and the values they derive.

use crate::{DesignFeature, DesignWorkbench, borrow, build, datum_refs, viewport_out::datum_mesh};
use core_document::{BenchBuild, Document, FeatureId, FeatureInfo, WorkbenchFeature};

impl DesignWorkbench {
    pub(crate) fn info_of(&self, node: &core_document::FeatureNode) -> FeatureInfo {
        if node.workbench_id.as_str() == "core.datum" {
            let datum = node.read::<core_document::DatumFeature>();
            return FeatureInfo {
                icon: datum.as_ref().map(datum_icon).unwrap_or("datum-plane"),
                kind_label: "Datum".to_string(),
                family_label: "Datum".to_string(),
                builds_solid: false,
            };
        }
        let feature = node.read::<DesignFeature>();
        FeatureInfo {
            icon: feature.as_ref().map(|f| f.icon()).unwrap_or("tree-feature"),
            kind_label: feature
                .as_ref()
                .map(|f| match f.cosmetic_thread() {
                    Some(thread) => format!("{} · {thread} thread", f.kind_label()),
                    None => f.kind_label().to_string(),
                })
                .unwrap_or_else(|| "Design feature".to_string()),
            family_label: "Design feature".to_string(),
            builds_solid: !matches!(feature, Some(DesignFeature::Borrow { .. })),
        }
    }

    pub(crate) fn threads_of(
        &self,
        document: &Document,
        id: FeatureId,
        node: &core_document::FeatureNode,
    ) -> Vec<core_document::ThreadCallout> {
        let Some(body) = node.body else {
            return Vec::new();
        };
        // A cosmetic thread on a face: its face's starting end.
        if let Some(feature @ DesignFeature::Thread { cosmetic: true, .. }) =
            document.feature_as::<DesignFeature>(id)
        {
            let (Some(designation), Some(seat)) = (
                feature.cosmetic_thread(),
                build::thread_seat(document, id, &feature),
            ) else {
                return Vec::new();
            };
            return vec![core_document::ThreadCallout {
                feature: id,
                body,
                designation,
                mouth: seat.start,
                axis: seat.into,
                radius: seat.radius,
            }];
        }
        // Only a threaded hole or a copy of features has bores to thread.
        let threads_or_copies = document
            .feature_as::<DesignFeature>(id)
            .is_some_and(|f| f.cosmetic_thread().is_some() || f.originals().is_some());
        if !threads_or_copies {
            return Vec::new();
        }
        let hole = |hole: FeatureId| {
            let feature = document.feature_as::<DesignFeature>(hole)?;
            Some((
                feature.cosmetic_thread()?,
                build::threaded_bores(document, &feature)?.radius,
            ))
        };
        let mut callouts: Vec<core_document::ThreadCallout> =
            build::threaded_bores_of(document, body, id)
                .into_iter()
                .filter_map(|bore| {
                    let (designation, radius) = hole(bore.hole)?;
                    Some(core_document::ThreadCallout {
                        feature: id,
                        body,
                        designation,
                        mouth: bore.mouth,
                        axis: bore.into,
                        radius,
                    })
                })
                .collect();
        // The copies of cosmetic threads on faces: each at its face's
        // starting end, as the thread's own callout stands.
        callouts.extend(
            build::copied_thread_seats(document, body, id)
                .into_iter()
                .filter_map(|(thread, seat)| {
                    Some(core_document::ThreadCallout {
                        feature: id,
                        body,
                        designation: thread.cosmetic_thread()?,
                        mouth: seat.start,
                        axis: seat.into,
                        radius: seat.radius,
                    })
                }),
        );
        callouts
    }

    pub(crate) fn passive_of(
        &self,
        document: &Document,
        id: FeatureId,
        node: &core_document::FeatureNode,
    ) -> Option<core_document::PassiveGeometry> {
        // A hole's cosmetic thread: a helix down its bore.
        if let Some(feature @ DesignFeature::Hole { .. }) = document.feature_as::<DesignFeature>(id)
            && feature.cosmetic_thread().is_some()
        {
            let body = node.body;
            let mesh = build::cosmetic_thread_lines(document, id, &feature);
            return (!mesh.positions.is_empty()).then(|| core_document::PassiveGeometry {
                revision: core_document::data_revision(&feature.to_json())
                    ^ body
                        .and_then(|b| document.derived().imported_geometry(b))
                        .map_or(0, |g| g.revision),
                mesh,
                tint: core_document::PassiveTint::External,
                regions: Vec::new(),
            });
        }
        // A cosmetic thread on a face: a helix along it.
        if let (Some(body), Some(feature @ DesignFeature::Thread { cosmetic: true, .. })) =
            (node.body, document.feature_as::<DesignFeature>(id))
        {
            let mesh = build::thread_lines(document, id, &feature);
            return (!mesh.positions.is_empty()).then(|| core_document::PassiveGeometry {
                revision: core_document::data_revision(&feature.to_json())
                    ^ document
                        .derived()
                        .imported_geometry(body)
                        .map_or(0, |g| g.revision),
                mesh,
                tint: core_document::PassiveTint::External,
                regions: Vec::new(),
            });
        }
        // A mirror's or a pattern's copies of threaded holes and of cosmetic
        // threads on faces: their helices.
        if let (Some(body), Some(feature)) = (
            node.body,
            document
                .feature_as::<DesignFeature>(id)
                .filter(|f| f.originals().is_some()),
        ) {
            let bores = build::threaded_bores_of(document, body, id);
            let seats = build::copied_thread_seats(document, body, id);
            if bores.is_empty() && seats.is_empty() {
                return None;
            }
            let mut mesh = build::copied_thread_lines(document, body, id);
            for (thread, seat) in &seats {
                let lines = build::seat_lines(thread, seat);
                let base = mesh.positions.len() as u32;
                mesh.positions.extend(lines.positions);
                mesh.normals.extend(lines.normals);
                mesh.edges.extend(lines.edges.iter().map(|e| e + base));
            }
            // What the lines are drawn from: the copies' places, each hole
            // or thread copied (its size and depth) and the solid a through
            // hole runs to and a thread's face lies on.
            let mut holes: Vec<FeatureId> = bores.iter().map(|b| b.hole).collect();
            holes.dedup();
            let threads: Vec<serde_json::Value> =
                seats.iter().map(|(thread, _)| thread.to_json()).collect();
            let revision = holes
                .iter()
                .filter_map(|h| document.feature_values(*h))
                .chain(&threads)
                .fold(
                    core_document::data_revision(&feature.to_json()),
                    |r, data| r.rotate_left(7) ^ core_document::data_revision(data),
                )
                ^ document
                    .derived()
                    .imported_geometry(body)
                    .map_or(0, |g| g.revision);
            return (!mesh.positions.is_empty()).then_some(core_document::PassiveGeometry {
                revision,
                mesh,
                tint: core_document::PassiveTint::External,
                regions: Vec::new(),
            });
        }
        let borrow = borrow::borrow_of(document, id)?;
        let mesh = borrow::lines(document, &borrow);
        if mesh.positions.is_empty() {
            return None;
        }
        Some(core_document::PassiveGeometry {
            mesh,
            revision: borrow::lines_revision(document, id, &borrow),
            tint: core_document::PassiveTint::External,
            regions: Vec::new(),
        })
    }

    pub(crate) fn pick_of(
        &self,
        document: &Document,
        id: FeatureId,
        node: &core_document::FeatureNode,
        pick: &core_document::ViewportPick,
    ) -> Option<f32> {
        if node.workbench_id.as_str() != core_document::DATUM_KIND
            || node.body.is_none()
            || node.body != self.tab.datums_drawn
        {
            return None;
        }
        let datum = document.feature_as::<core_document::DatumFeature>(id)?;
        let mesh = datum_mesh(&datum);
        let on_screen = |i: u32| {
            core_document::runtime::world_to_viewport(
                pick.view_proj,
                pick.viewport,
                mesh.positions[i as usize],
            )
            .map(|(x, y)| glam::Vec2::new(x, y))
        };
        let cursor = glam::Vec2::new(pick.cursor.0, pick.cursor.1);
        mesh.edges
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|[a, b]| {
                let (a, b) = (on_screen(*a)?, on_screen(*b)?);
                Some(cursor.distance(core_document::mesh_query::nearest_on_segment(cursor, a, b)))
            })
            .min_by(f32::total_cmp)
    }

    pub(crate) fn follow_solid(
        &self,
        node: &core_document::FeatureNode,
        values: &mut std::borrow::Cow<'_, serde_json::Value>,
        probed: &core_document::rebuild::ProbedReferences,
    ) -> bool {
        use core_document::WorkbenchFeature;
        if node.workbench_id.as_str() != crate::KIND {
            return false;
        }
        let Ok(mut feature) = DesignFeature::from_json(values) else {
            return false;
        };
        let Ok(made) = DesignFeature::from_json(&node.data) else {
            return false;
        };
        // A feature placed by faces of the solid takes where they are now,
        // a projected sketch, text or a thread on any face it went on,
        // curved ones too, and text round a whole turn the cylinder's
        // radius as well.
        let asked: Vec<kernel_api::ShapeProbe> =
            made.placing_faces().iter().map(|f| f.probe()).collect();
        if !asked.is_empty() {
            let curved = matches!(
                made,
                DesignFeature::Project { .. }
                    | DesignFeature::Text { .. }
                    | DesignFeature::Thread { .. }
                    | DesignFeature::Pipe { .. }
            );
            let mut faces = feature.placing_faces_mut();
            // Measures a feature asks follow its face probes.
            if probed.probes.get(..asked.len()) != Some(&asked[..]) || faces.len() != asked.len() {
                return false;
            }
            let mut moved = false;
            for (face, answer) in faces.iter_mut().zip(&probed.answers) {
                let before = **face;
                if !face.take_answer(answer, curved) {
                    return false;
                }
                moved |= **face != before;
            }
            if made.turn_face().is_some() {
                let Some(Ok(kernel_api::ProbeAnswer::Face {
                    surface: kernel_api::FaceSurface::Cylinder { radius: now, .. },
                    ..
                })) = probed.answers.first()
                else {
                    return false;
                };
                if let DesignFeature::Text { radius, .. } = &mut feature {
                    moved |= *radius != *now;
                    *radius = *now;
                }
            }
            if !moved {
                return false;
            }
            *values = std::borrow::Cow::Owned(feature.to_json());
            return true;
        }
        let DesignFeature::Primitive {
            attached: Some(attached),
            ..
        } = &mut feature
        else {
            return false;
        };
        if probed.probes != attached.probes() {
            return false;
        }
        let mut datum = attached.datum();
        datum.take_answers(&probed.answers);
        let followed = crate::feature::Attached::from_datum(&datum);
        if followed == **attached {
            return false;
        }
        **attached = followed;
        *values = std::borrow::Cow::Owned(feature.to_json());
        true
    }

    pub(crate) fn derive_values(
        &self,
        node: &core_document::FeatureNode,
        values: &mut std::borrow::Cow<'_, serde_json::Value>,
        values_of: &dyn Fn(FeatureId) -> Option<serde_json::Value>,
        _document: &core_document::Document,
    ) -> bool {
        use core_document::{LineAnchor, PointAnchor, WorkbenchFeature};
        if node.workbench_id.as_str() == crate::KIND {
            let Ok(mut feature) = DesignFeature::from_json(values) else {
                return false;
            };
            let DesignFeature::Primitive {
                attached: Some(attached),
                ..
            } = &mut feature
            else {
                return false;
            };
            let mut datum = attached.datum();
            let mut datum_values = std::borrow::Cow::Owned(datum.to_json());
            if !self.derive(
                &core_document::FeatureNode {
                    workbench_id: core_document::WorkbenchId::from(core_document::DATUM_KIND),
                    ..node.clone()
                },
                &mut datum_values,
                values_of,
                _document,
            ) {
                datum.follow_datums(&|id| {
                    let data = values_of(id)?;
                    core_document::DatumFeature::from_json(&data)
                        .ok()
                        .map(|d| d.frame())
                });
            } else if let Ok(followed) = core_document::DatumFeature::from_json(&datum_values) {
                datum = followed;
                datum.follow_datums(&|id| {
                    let data = values_of(id)?;
                    core_document::DatumFeature::from_json(&data)
                        .ok()
                        .map(|d| d.frame())
                });
            }
            let followed = crate::feature::Attached::from_datum(&datum);
            if followed == **attached {
                return false;
            }
            **attached = followed;
            *values = std::borrow::Cow::Owned(feature.to_json());
            return true;
        }
        if node.workbench_id.as_str() != core_document::DATUM_KIND {
            return false;
        }
        let Ok(mut datum) = core_document::DatumFeature::from_json(values) else {
            return false;
        };
        let before = datum;
        let at = |sketch: FeatureId, element: uuid::Uuid| {
            let feature = sketch_model::SketchFeature::from_json(&values_of(sketch)?).ok()?;
            datum_refs::sketch_points_of(&feature, element)
        };
        for anchor in datum.sketch_points_mut() {
            if let PointAnchor::Sketch {
                sketch,
                element,
                point,
            } = anchor
                && let Some([now]) =
                    at(*sketch, *element).and_then(|p| <[[f32; 3]; 1]>::try_from(p).ok())
            {
                *point = now;
            }
        }
        for anchor in datum.sketch_lines_mut() {
            if let LineAnchor::Sketch {
                sketch,
                element,
                start,
                end,
            } = anchor
                && let Some([a, b]) =
                    at(*sketch, *element).and_then(|p| <[[f32; 3]; 2]>::try_from(p).ok())
            {
                *start = a;
                *end = b;
            }
        }
        if datum == before {
            return false;
        }
        *values = std::borrow::Cow::Owned(datum.to_json());
        true
    }
}

/// The design set's icon for a datum's shape.
pub(crate) fn datum_icon(datum: &core_document::DatumFeature) -> &'static str {
    match datum.shape {
        core_document::DatumShape::Plane { .. } => "datum-plane",
        core_document::DatumShape::Line { .. } => "datum-line",
        core_document::DatumShape::Point => "datum-point",
        core_document::DatumShape::CoordinateSystem { .. } => "coordinate-system",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{Document, WorkbenchFeature};
    use std::borrow::Cow;

    #[test]
    fn pipe_support_references_follow_curved_faces_without_changing_saved_picks() {
        for kind in ["SurfaceNormal", "FaceNormal"] {
            let mut doc = Document::new("pipe");
            let body = doc.create_body(None);
            let feature = DesignFeature::from_json(&serde_json::json!({"Pipe": {
                "spine": FeatureId::new(), "subtractive": false,
                "orientation": {kind: {"support": {
                    "point": [1.0, 0.0, 2.0], "normal": [1.0, 0.0, 0.0], "name": 73
                }}}, "certification": 0.001
            }}))
            .unwrap();
            let probe = feature.placing_faces()[0].probe();
            let saved = feature.to_json();
            let id = doc
                .add_feature_in_body(feature, "Pipe".into(), Some(body))
                .unwrap();
            let node = doc.get_feature_meta(id).unwrap();
            let mut values = Cow::Borrowed(node.data.as_ref());
            let answer = core_document::ProbedReferences {
                probes: vec![probe],
                answers: vec![Ok(kernel_api::ProbeAnswer::Face {
                    point: [3.0, 0.0, 2.0],
                    normal: [1.0, 0.0, 0.0],
                    surface: kernel_api::FaceSurface::Cylinder {
                        origin: [0.0; 3],
                        axis: [0.0, 0.0, 1.0],
                        radius: 3.0,
                    },
                })],
            };
            assert!(DesignWorkbench::default().follow_solid(node, &mut values, &answer));
            assert_eq!(
                values["Pipe"]["orientation"][kind]["support"]["point"],
                serde_json::json!([3.0, 0.0, 2.0])
            );
            assert_eq!(values["Pipe"]["orientation"][kind]["support"]["name"], 73);
            assert_eq!(doc.get_feature_data(id), Some(&saved));
            let mut values = Cow::Borrowed(node.data.as_ref());
            let lost = core_document::ProbedReferences {
                probes: answer.probes,
                answers: vec![Err("support face is gone".into())],
            };
            assert!(!DesignWorkbench::default().follow_solid(node, &mut values, &lost));
            assert_eq!(*values, saved);
        }
    }
}
