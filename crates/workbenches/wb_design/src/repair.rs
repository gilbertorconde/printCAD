//! Reconnect one input of a stored feature. Discovery and editing walk the
//! same slots, including individual picks in an ordered selection.

use core_document::repair::{Candidate, Pick, Target};
use core_document::{BodyId, Document, FeatureId, WorkbenchFeature, WorkbenchRuntimeContext};
use kernel_api::FaceSurface;

use crate::feature::{
    BorrowSource, BorrowedRef, DesignFeature, EdgePick, EdgeSel, ExtrudeDirection, ExtrudeMode,
    FacePick, FillArea, LoftSection, MirrorPlane, PatternAxis, PatternPath, PipeOrientation,
    PullRef, RevolveAxis, RevolveMode, TransformStep,
};
use crate::{borrow, build, references};

#[derive(Clone, Copy)]
enum Surface {
    Any,
    Flat,
    Cylinder,
    Round,
}

enum Source<'a> {
    Profile(Option<&'a mut Vec<String>>),
    SectionEnd,
    Centres,
    Path,
    Spine(&'a mut Vec<uuid::Uuid>),
    Points,
    Plane,
}

enum Input<'a> {
    Face(&'a mut FacePick, Surface),
    Support(&'a mut Option<FacePick>),
    Edge(&'a mut EdgePick),
    Straight(&'a mut EdgePick),
    Sketch(&'a mut FeatureId, Source<'a>),
    Section(&'a mut LoftSection, bool),
    Profile {
        sketch: &'a mut Option<FeatureId>,
        face: &'a mut Option<FacePick>,
        borrowed: Option<&'a mut Option<BorrowedRef>>,
        regions: Option<&'a mut Vec<String>>,
    },
}

type Visit<'a> = dyn FnMut(&str, &str, Input<'_>) + 'a;

fn faces(visit: &mut Visit<'_>, key: &str, label: &str, picks: &mut [FacePick]) {
    for (i, face) in picks.iter_mut().enumerate() {
        visit(
            &format!("{key}/{i}"),
            &format!("{label} {}", i + 1),
            Input::Face(face, Surface::Any),
        );
    }
}

fn edges(visit: &mut Visit<'_>, picks: &mut [EdgePick]) {
    for (i, edge) in picks.iter_mut().enumerate() {
        visit(
            &format!("edges/{i}"),
            &format!("Edge {}", i + 1),
            Input::Edge(edge),
        );
    }
}

fn axis(visit: &mut Visit<'_>, key: &str, label: &str, axis: &mut PatternAxis) {
    match axis {
        PatternAxis::Edge(edge) => visit(key, label, Input::Straight(edge)),
        PatternAxis::Sketch { sketch, .. } => {
            visit(key, label, Input::Sketch(sketch, Source::Plane))
        }
        _ => {}
    }
}

fn plane(visit: &mut Visit<'_>, key: &str, label: &str, plane: &mut MirrorPlane) {
    match plane {
        MirrorPlane::Face(face) => visit(key, label, Input::Face(face, Surface::Flat)),
        MirrorPlane::Sketch { sketch, .. } => {
            visit(key, label, Input::Sketch(sketch, Source::Plane))
        }
        _ => {}
    }
}

fn path(visit: &mut Visit<'_>, key: &str, label: &str, path: &mut PatternPath) {
    let input = match path {
        PatternPath::Edge(edge) => Input::Edge(edge),
        PatternPath::Sketch { sketch, .. } => Input::Sketch(sketch, Source::Path),
    };
    visit(key, label, input);
}

fn inputs(feature: &mut DesignFeature, visit: &mut Visit<'_>) {
    use DesignFeature as F;
    use Input::{Face, Profile, Sketch, Straight, Support};
    use Surface::{Any, Flat};

    match feature {
        F::Pad {
            sketch,
            profile_face,
            profile_borrowed,
            regions,
            direction,
            extras,
            up_to_face,
            up_to_face2,
            up_to_shape,
            up_to_shape2,
            mode,
            mode2,
            ..
        }
        | F::Pocket {
            sketch,
            profile_face,
            profile_borrowed,
            regions,
            direction,
            extras,
            up_to_face,
            up_to_face2,
            up_to_shape,
            up_to_shape2,
            mode,
            mode2,
            ..
        } => {
            visit(
                references::PROFILE,
                "Profile",
                Profile {
                    sketch,
                    face: profile_face,
                    borrowed: Some(profile_borrowed),
                    regions: Some(regions),
                },
            );
            if let ExtrudeDirection::Edge(edge) = direction {
                visit("direction", "Extrusion direction", Straight(edge));
            }
            if let Some(face) = &mut extras.start_face {
                visit("start", "Start face", Face(face, Flat));
            }
            let (first, second) = mode.sides(*mode2);
            if first == ExtrudeMode::UpToFace {
                visit("end", "End face", Support(up_to_face));
            } else if first == ExtrudeMode::UpToShape {
                faces(visit, "shape", "End face", up_to_shape);
            }
            if second == Some(ExtrudeMode::UpToFace) {
                visit("end2", "Second end face", Support(up_to_face2));
            } else if second == Some(ExtrudeMode::UpToShape) {
                faces(visit, "shape2", "Second end face", up_to_shape2);
            }
        }
        F::Revolution {
            sketch,
            profile_face,
            regions,
            axis,
            mode,
            up_to_face,
            ..
        }
        | F::Groove {
            sketch,
            profile_face,
            regions,
            axis,
            mode,
            up_to_face,
            ..
        } => {
            visit(
                references::PROFILE,
                "Profile",
                Profile {
                    sketch,
                    face: profile_face,
                    borrowed: None,
                    regions: Some(regions),
                },
            );
            if *mode == RevolveMode::UpToFace {
                visit("end", "End face", Support(up_to_face));
            }
            if let RevolveAxis::Edge(edge) = axis {
                visit("axis", "Axis", Straight(edge));
            }
        }
        F::Helix {
            sketch,
            profile_face,
            axis,
            ..
        } => {
            visit(
                references::PROFILE,
                "Profile",
                Profile {
                    sketch,
                    face: profile_face,
                    borrowed: None,
                    regions: None,
                },
            );
            if let RevolveAxis::Edge(edge) = axis {
                visit("axis", "Axis", Straight(edge));
            }
        }
        F::TwoRail {
            profile,
            first_rail,
            second_rail,
            ..
        } => {
            visit(
                references::PROFILE,
                "Profile",
                Sketch(profile, Source::Profile(None)),
            );
            visit("rail1", "First rail", Sketch(first_rail, Source::Path));
            visit("rail2", "Second rail", Sketch(second_rail, Source::Path));
        }
        F::Loft {
            sections, closed, ..
        } => {
            let count = sections.len();
            for (i, section) in sections.iter_mut().enumerate() {
                let end = !*closed && (i == 0 || i + 1 == count);
                visit(
                    &format!("section/{i}"),
                    &format!("Section {}", i + 1),
                    Input::Section(section, end),
                );
            }
        }
        F::Pipe {
            profile,
            profile_face,
            orientation,
            spine,
            sections,
            path_edges,
            path_borrowed,
            path_curves,
            ..
        } => {
            visit(
                references::PROFILE,
                "Profile",
                Profile {
                    sketch: profile,
                    face: profile_face,
                    borrowed: None,
                    regions: None,
                },
            );
            if path_edges.is_empty() && path_borrowed.is_empty() {
                visit("spine", "Spine", Sketch(spine, Source::Spine(path_curves)));
            }
            edges(visit, path_edges);
            match orientation {
                PipeOrientation::Auxiliary { path } => {
                    visit("auxiliary", "Auxiliary path", Sketch(path, Source::Path))
                }
                PipeOrientation::SurfaceNormal { support }
                | PipeOrientation::FaceNormal { support } => {
                    visit("support", "Support face", Support(support));
                }
                _ => {}
            }
            let count = sections.len();
            for (i, section) in sections.iter_mut().enumerate() {
                let source = if i + 1 == count {
                    Source::SectionEnd
                } else {
                    Source::Profile(None)
                };
                visit(
                    &format!("section/{i}"),
                    &format!("Further section {}", i + 1),
                    Sketch(section, source),
                );
            }
        }
        F::Hole { sketch, start, .. } => {
            visit(
                references::PROFILE,
                "Hole centres",
                Sketch(sketch, Source::Centres),
            );
            if let Some(face) = &mut start.face {
                visit("start", "Start face", Face(face, Flat));
            }
        }
        F::Rib { sketch, .. } => visit(
            references::PROFILE,
            "Rib path",
            Sketch(sketch, Source::Path),
        ),
        F::Thread { face, cosmetic, .. } => {
            visit(
                "face",
                "Thread face",
                Face(
                    face,
                    if *cosmetic {
                        Surface::Round
                    } else {
                        Surface::Cylinder
                    },
                ),
            );
        }
        F::Fillet {
            edges: selection, ..
        }
        | F::Chamfer {
            edges: selection, ..
        } => match selection {
            EdgeSel::All => {}
            EdgeSel::Faces(picks) => faces(visit, "faces", "Boundary face", picks),
            EdgeSel::BetweenFaces(picks) => faces(visit, "between", "Blend face", picks),
            EdgeSel::Edges(picks) => edges(visit, picks),
        },
        F::Draft {
            neutral,
            neutral_plane,
            pull,
            faces: picks,
            ..
        } => {
            if neutral_plane.is_none() {
                visit("neutral", "Neutral face", Face(neutral, Flat));
            }
            if let Some(PullRef::Edge(edge)) = pull {
                visit("pull", "Pull direction", Straight(edge));
            }
            faces(visit, "faces", "Draft face", picks);
        }
        F::DeleteFaces { faces: picks }
        | F::OffsetFaces { faces: picks, .. }
        | F::MoveFaces { faces: picks, .. }
        | F::Thickness { faces: picks, .. } => {
            faces(visit, "faces", "Face", picks);
        }
        F::Project {
            sketch,
            faces: picks,
            ..
        } => {
            visit(
                references::PROFILE,
                "Projection sketch",
                Sketch(sketch, Source::Profile(None)),
            );
            faces(visit, "faces", "Projection face", picks);
        }
        // Text owns its sketch. Redirecting it would let a later edit overwrite another sketch.
        F::Text {
            faces: picks,
            wrap,
            along,
            full_turn,
            ..
        } => {
            for (i, face) in picks.iter_mut().enumerate() {
                let surface = if i == 0 && *wrap && !*along && *full_turn {
                    Surface::Cylinder
                } else {
                    Any
                };
                visit(
                    &format!("faces/{i}"),
                    &format!("Text face {}", i + 1),
                    Face(face, surface),
                );
            }
        }
        F::Mirrored { plane: p, .. } => plane(visit, "plane", "Mirror plane", p),
        F::Split {
            sketch: None,
            plane: p,
            ..
        } => plane(visit, "plane", "Split plane", p),
        F::Split {
            sketch: Some(sketch),
            ..
        } => visit(
            references::PROFILE,
            "Cut profile",
            Sketch(sketch, Source::Profile(None)),
        ),
        F::LinearPattern { axis: a, .. } | F::PolarPattern { axis: a, .. } => {
            axis(visit, "axis", "Axis", a)
        }
        F::CircularPattern {
            axis: a, outward, ..
        } => {
            axis(visit, "axis", "Axis", a);
            axis(visit, "outward", "Outward direction", outward);
        }
        F::PointPattern { sketch, .. } => visit("points", "Points", Sketch(sketch, Source::Points)),
        F::PathPattern { path: p, .. } => path(visit, "path", "Pattern path", p),
        F::FillPattern { region, .. } => match region {
            FillArea::Face(face) => visit("region", "Fill face", Face(face, Flat)),
            FillArea::Sketch { sketch, regions } => visit(
                "region",
                "Fill region",
                Sketch(sketch, Source::Profile(Some(regions))),
            ),
        },
        F::MultiTransform { steps, .. } => {
            for (i, step) in steps.iter_mut().enumerate() {
                let key = format!("step/{i}");
                let label = format!("Step {}", i + 1);
                match step {
                    TransformStep::Linear { axis: a, .. }
                    | TransformStep::Polar { axis: a, .. } => {
                        axis(visit, &key, &format!("{label} axis"), a);
                    }
                    TransformStep::Circular {
                        axis: a, outward, ..
                    } => {
                        axis(visit, &key, &format!("{label} axis"), a);
                        axis(
                            visit,
                            &format!("{key}/outward"),
                            &format!("{label} outward direction"),
                            outward,
                        );
                    }
                    TransformStep::Mirror { plane: p } => {
                        plane(visit, &key, &format!("{label} mirror plane"), p)
                    }
                    TransformStep::Path { path: p, .. } => {
                        path(visit, &key, &format!("{label} path"), p)
                    }
                    TransformStep::Points { sketch } => visit(
                        &key,
                        &format!("{label} points"),
                        Sketch(sketch, Source::Points),
                    ),
                    TransformStep::Scale { .. } => {}
                }
            }
        }
        F::Borrow {
            source: BorrowSource::Solid {
                faces: f, edges: e, ..
            },
            frozen: None,
            ..
        } => {
            faces(visit, "faces", "Borrowed face", f);
            edges(visit, e);
        }
        _ => {}
    }
}

/// A live borrow stores its picks in the lending body's frame. A split
/// reads its cutting sketch from the body being split.
fn input_body(document: &Document, body: BodyId, feature: &DesignFeature) -> BodyId {
    match feature {
        DesignFeature::Borrow {
            source: BorrowSource::Solid { body, .. },
            ..
        } => *body,
        DesignFeature::Split { .. } => crate::split::source_of(document, body).unwrap_or(body),
        _ => body,
    }
}

fn origin(document: &Document, id: FeatureId) -> Option<[f32; 3]> {
    let node = document.get_feature_meta(id)?;
    if node.workbench_id.as_str() == core_document::DATUM_KIND {
        return Some(document.placed_datum(id)?.origin());
    }
    let sketch = build::load_sketch(document, id).ok()?;
    let p = sketch_model::boundary::narrow3(sketch.plane.origin);
    Some(
        node.body
            .map_or(p, |body| document.body_placement(body).point(p)),
    )
}

impl Input<'_> {
    fn previous(&self, document: &Document, body: BodyId) -> Option<[f32; 3]> {
        let p = match self {
            Self::Face(face, _) => face.point,
            Self::Support(face) => face.as_ref()?.point,
            Self::Edge(edge) | Self::Straight(edge) => edge.point,
            Self::Sketch(id, _) => return origin(document, **id),
            Self::Section(section, _) => match **section {
                LoftSection::Face(face) => face.point,
                LoftSection::Feature(id) => return origin(document, id),
            },
            Self::Profile {
                sketch,
                face,
                borrowed,
                ..
            } => {
                if let Some(r) = borrowed.as_ref().and_then(|r| r.as_ref()) {
                    borrow::lent_face(document, r.borrow, r.index)?.0
                } else if let Some(face) = face.as_ref() {
                    face.point
                } else {
                    return origin(document, (**sketch)?);
                }
            }
        };
        Some(document.body_placement(body).point(p))
    }
}

pub(crate) fn targets(document: &Document, id: FeatureId) -> Vec<Target> {
    let Some(node) = document
        .get_feature_meta(id)
        .filter(|n| n.workbench_id.as_str() == crate::KIND)
    else {
        return Vec::new();
    };
    let (Some(body), Some(mut feature)) = (node.body, node.read::<DesignFeature>()) else {
        return Vec::new();
    };
    let body = input_body(document, body, &feature);
    let mut targets = Vec::new();
    inputs(&mut feature, &mut |key, label, input| {
        targets.push(Target {
            key: key.into(),
            label: label.into(),
            previous: input.previous(document, body),
        });
    });
    targets
}

fn sketch_source(
    document: &Document,
    body: BodyId,
    before: u64,
    id: FeatureId,
    need: Source<'_>,
) -> Result<Candidate, String> {
    let node = document
        .get_feature_meta(id)
        .ok_or("The selected feature is gone")?;
    if node.body != Some(body) || node.seq >= before || node.suppressed {
        return Err("Choose an earlier, unsuppressed sketch in the input body".into());
    }
    if matches!(need, Source::SectionEnd)
        && node.workbench_id.as_str() == core_document::DATUM_KIND
        && let Some(datum) = document.placed_datum(id)
        && matches!(datum.feature.shape, core_document::DatumShape::Point)
    {
        return Ok(Candidate {
            reason: format!(
                "{} is an earlier point suitable for an end section",
                node.name
            ),
            point: Some(datum.origin()),
        });
    }
    if node.workbench_id.as_str() != sketch_model::KIND && !borrow::lends_sketch(document, id) {
        return Err("Choose a sketch or a borrow that supplies one".into());
    }
    let feature = build::load_sketch(document, id)?;
    let sketch = &feature.sketch;
    let kind = match need {
        Source::SectionEnd
            if matches!(
                sketch.geometry.as_slice(),
                [sketch_model::sketch::GeometryElement::Point(_)]
            ) =>
        {
            "a point for an end section"
        }
        Source::Profile(Some(regions))
            if !regions.is_empty()
                && sketch_model::profile::extract_regions(sketch, regions).is_ok() =>
        {
            "the selected closed regions"
        }
        Source::Profile(_) | Source::SectionEnd => {
            sketch_model::profile::extract_wires(sketch)
                .map_err(|e| format!("Choose a closed profile: {e}"))?;
            if let Source::Profile(Some(regions)) = need
                && !regions.is_empty()
            {
                regions.clear();
                "a closed profile (using the whole sketch because the selected regions are absent)"
            } else {
                "a closed profile"
            }
        }
        Source::Centres => {
            if build::hole_centers(sketch).is_empty() {
                return Err("The sketch has no hole centres".into());
            }
            "hole centres"
        }
        Source::Points => {
            if !sketch.geometry.iter().any(|g| matches!(g, sketch_model::sketch::GeometryElement::Point(p) if !sketch.is_construction(p.id))) {
                return Err("The sketch has no pattern points".into());
            }
            "pattern points"
        }
        Source::Path | Source::Spine(_) => {
            if !sketch.geometry.iter().any(|g| {
                !matches!(g, sketch_model::sketch::GeometryElement::Point(_))
                    && !sketch.is_construction(g.id())
            }) {
                return Err("The sketch has no path curves".into());
            }
            if let Source::Spine(chosen) = need
                && !chosen
                    .iter()
                    .all(|id| sketch.geometry.iter().any(|g| g.id() == *id))
            {
                chosen.clear();
                "path curves (using the whole sketch because the selected curves are absent)"
            } else {
                "path curves"
            }
        }
        Source::Plane => "a sketch plane",
    };
    Ok(Candidate {
        reason: format!("{} is earlier in the body and supplies {kind}", node.name),
        point: Some(
            document
                .body_placement(body)
                .point(sketch_model::boundary::narrow3(feature.plane.origin)),
        ),
    })
}

fn replace(
    document: &Document,
    body: BodyId,
    before: u64,
    slot: Input<'_>,
    pick: Pick,
) -> Result<Candidate, String> {
    let earlier = |name| {
        document
            .face_maker(body, name)
            .and_then(|id| document.get_feature_meta(id))
            .is_none_or(|n| n.seq < before)
    };
    let valid = |point: [f32; 3], direction: [f32; 3]| {
        point.into_iter().all(f32::is_finite)
            && glam::Vec3::from_array(direction).try_normalize().is_some()
    };
    let mesh = document
        .derived()
        .imported_geometry(body)
        .map(|geometry| &geometry.mesh);
    match pick {
        Pick::Face {
            body: picked,
            index,
            face,
        } => {
            if picked != body || !valid(face.point, face.normal) || !earlier(face.name) {
                return Err("Pick a face on the input body that exists before this feature".into());
            }
            let i = index as usize;
            if let Some(mesh) = mesh
                && ((!mesh.face_names.is_empty() && mesh.face_names.get(i) != Some(&face.name))
                    || (mesh.face_names.is_empty()
                        && !mesh.faces.is_empty()
                        && !mesh.faces.contains(&index)))
            {
                return Err("The selected face has changed; pick it again".into());
            }
            let required = match &slot {
                Input::Profile { .. } | Input::Section(..) => Surface::Flat,
                Input::Face(_, surface) => *surface,
                Input::Support(_) => Surface::Any,
                _ => return Err("This input does not take a face".into()),
            };
            let surface = mesh
                .and_then(|m| m.face_surfaces.get(i))
                .copied()
                .or(face.surface);
            let description = match required {
                Surface::Flat if !matches!(surface, None | Some(FaceSurface::Plane { .. })) => {
                    return Err("Choose a flat face".into());
                }
                Surface::Flat if surface.is_some() => "a flat face",
                Surface::Cylinder if !matches!(surface, Some(FaceSurface::Cylinder { .. })) => {
                    return Err("Choose a cylindrical face".into());
                }
                Surface::Cylinder => "a cylindrical face",
                Surface::Round
                    if !matches!(
                        surface,
                        Some(FaceSurface::Cylinder { .. } | FaceSurface::Cone { .. })
                    ) =>
                {
                    return Err("Choose a cylindrical or conical face".into());
                }
                Surface::Round => "a round face",
                _ => "a face",
            };
            let local = FacePick::of(face.moved(&document.body_placement(body).inverse()));
            match slot {
                Input::Face(target, _) => *target = local,
                Input::Support(target) => *target = Some(local),
                Input::Section(target, _) => *target = LoftSection::Face(local),
                Input::Profile {
                    sketch,
                    face,
                    borrowed,
                    regions,
                } => {
                    *sketch = None;
                    *face = Some(local);
                    if let Some(r) = borrowed {
                        *r = None;
                    }
                    if let Some(r) = regions {
                        r.clear();
                    }
                }
                _ => return Err("This input does not take a face".into()),
            }
            Ok(Candidate {
                reason: format!("Face {index} is {description} on the input body"),
                point: Some(face.point),
            })
        }
        Pick::Edge {
            body: picked,
            index,
            edge,
        } => {
            if picked != body
                || edge.body != body.0
                || !valid(edge.point, edge.direction)
                || !edge.faces.into_iter().all(earlier)
            {
                return Err(
                    "Pick an edge on the input body that exists before this feature".into(),
                );
            }
            let i = index as usize;
            if let Some(mesh) = mesh
                && ((!mesh.edge_faces.is_empty() && mesh.edge_faces.get(i) != Some(&edge.faces))
                    || (mesh.edge_faces.is_empty()
                        && !mesh.edge_ids.is_empty()
                        && !mesh.edge_ids.contains(&index)))
            {
                return Err("The selected edge has changed; pick it again".into());
            }
            let target = match slot {
                Input::Straight(_)
                    if edge.circle.is_some()
                        || mesh
                            .and_then(|m| m.edge_curves.get(i))
                            .is_some_and(|curve| {
                                !matches!(curve.kind, kernel_api::EdgeKind::Line)
                            }) =>
                {
                    return Err("Choose a straight edge for this direction".into());
                }
                Input::Edge(target) | Input::Straight(target) => target,
                _ => return Err("This input does not take an edge".into()),
            };
            *target = EdgePick::of(edge.moved(&document.body_placement(body).inverse()));
            Ok(Candidate {
                reason: format!(
                    "Edge {index} belongs to the input body; the other picks stay in order"
                ),
                point: Some(edge.point),
            })
        }
        Pick::Feature(id) => {
            let source = |need| sketch_source(document, body, before, id, need);
            match slot {
                Input::Sketch(target, need) => {
                    let candidate = source(need)?;
                    *target = id;
                    Ok(candidate)
                }
                Input::Section(target, end) => {
                    let candidate = source(if end {
                        Source::SectionEnd
                    } else {
                        Source::Profile(None)
                    })?;
                    *target = LoftSection::Feature(id);
                    Ok(candidate)
                }
                Input::Profile {
                    sketch,
                    face,
                    borrowed,
                    regions,
                } => {
                    let candidate = source(Source::Profile(regions))?;
                    *sketch = Some(id);
                    *face = None;
                    if let Some(r) = borrowed {
                        *r = None;
                    }
                    Ok(candidate)
                }
                _ => Err("This input needs a pick on the solid, not a feature".into()),
            }
        }
    }
}

pub(crate) fn reconnect(
    ctx: &mut WorkbenchRuntimeContext,
    id: FeatureId,
    key: &str,
    pick: Pick,
) -> Result<Candidate, String> {
    let document = &mut *ctx.document;
    let node = document
        .get_feature_meta(id)
        .filter(|n| n.workbench_id.as_str() == crate::KIND)
        .ok_or("The Design feature is gone")?;
    let body = node.body.ok_or("The feature has no body")?;
    let mut feature = node
        .read::<DesignFeature>()
        .ok_or("Cannot read the Design feature")?;
    let input_body = input_body(document, body, &feature);
    if document.body(body).is_none() || document.body(input_body).is_none() {
        return Err("The input body is gone".into());
    }
    let split = matches!(feature, DesignFeature::Split { .. }).then(|| feature.clone());
    let old = feature.sketches();
    let mut result = None;
    inputs(&mut feature, &mut |name, _, input| {
        if name == key {
            result = Some(replace(document, input_body, node.seq, input, pick));
        }
    });
    let candidate = result.ok_or("This input is no longer part of the feature")??;
    let deps = feature.dependencies_in(document, body, Some(id));
    document
        .update_feature_data(id, feature.to_json())
        .map_err(|e| e.to_string())?;
    if document.feature_tree().dependencies(id) != deps {
        document.set_feature_dependencies(id, deps);
    }
    if let Some(before) = split {
        crate::split::sync(document, id, &before, &feature);
    }
    let new = feature.sketches();
    for removed in old.iter().filter(|s| !new.contains(s)) {
        references::swap_consumed_sketch(document, id, Some(*removed), None);
    }
    for added in new.iter().filter(|s| !old.contains(s)) {
        references::swap_consumed_sketch(document, id, None, Some(*added));
    }
    document.mark_feature_dirty(id);
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{pad, rect_sketch};
    use core_document::testing::ctx;

    #[test]
    fn a_placed_chamfer_replaces_only_the_chosen_edge_in_local_coordinates() {
        let mut doc = Document::new("part");
        let body = doc.create_body(None);
        let other = doc.create_body(None);
        doc.set_body_placement(
            body,
            core_document::BodyPlacement::new(glam::Quat::IDENTITY, glam::Vec3::X * 20.0),
        );
        let first = EdgePick {
            point: [0.; 3],
            direction: [1., 0., 0.],
            faces: [1, 2],
        };
        let second = EdgePick {
            point: [1., 0., 0.],
            faces: [2, 3],
            ..first
        };
        let chamfer: DesignFeature = serde_json::from_value(serde_json::json!({"Chamfer": {
            "size": 2.5, "flip": true, "edges": EdgeSel::Edges(vec![first, second])
        }}))
        .unwrap();
        let id = doc
            .add_feature_in_body(chamfer, "Chamfer".into(), Some(body))
            .unwrap();
        let target = &targets(&doc, id)[1];
        assert_eq!(target.previous, Some([21., 0., 0.]));
        let pick = |body: BodyId| Pick::Edge {
            body,
            index: 4,
            edge: core_document::EdgeRef {
                body: body.0,
                point: [23., 1., 0.],
                direction: [0., 1., 0.],
                length_mm: 4.,
                circle: None,
                faces: [4, 5],
            },
        };
        let revision = doc.mutation_seq();
        assert!(reconnect(&mut ctx(&mut doc), id, &target.key, pick(other)).is_err());
        assert_eq!(doc.mutation_seq(), revision);
        let candidate = reconnect(&mut ctx(&mut doc), id, &target.key, pick(body)).unwrap();
        assert_eq!(candidate.point, Some([23., 1., 0.]));
        let DesignFeature::Chamfer {
            edges: EdgeSel::Edges(edges),
            size,
            flip,
            ..
        } = doc.feature_as::<DesignFeature>(id).unwrap()
        else {
            panic!()
        };
        assert!(flip && size == 2.5);
        assert_eq!(
            edges,
            [
                first,
                EdgePick {
                    point: [3., 1., 0.],
                    direction: [0., 1., 0.],
                    faces: [4, 5]
                }
            ]
        );
    }

    #[test]
    fn a_profile_cannot_read_forward_and_releases_its_old_sketch() {
        let mut doc = Document::new("part");
        let body = Some(doc.create_body(None));
        let old = doc
            .add_feature_in_body(rect_sketch(5., 6.), "Old".into(), body)
            .unwrap();
        let new = doc
            .add_feature_in_body(rect_sketch(7., 8.), "New".into(), body)
            .unwrap();
        let id = doc
            .add_feature_in_body(pad(old, 5.), "Pad".into(), body)
            .unwrap();
        let later = doc
            .add_feature_in_body(rect_sketch(8., 9.), "Later".into(), body)
            .unwrap();
        doc.set_feature_visible(old, false);
        let key = &targets(&doc, id)[0].key;
        assert!(reconnect(&mut ctx(&mut doc), id, key, Pick::Feature(later)).is_err());
        assert_eq!(doc.feature_tree().dependencies(id), [old]);
        reconnect(&mut ctx(&mut doc), id, key, Pick::Feature(new)).unwrap();
        assert_eq!(doc.feature_tree().dependencies(id), [new]);
        assert!(doc.get_feature_meta(old).unwrap().visible);
        assert!(!doc.get_feature_meta(new).unwrap().visible);
    }
}
