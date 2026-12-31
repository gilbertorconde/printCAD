//! The Revolution, Groove, Loft, Pipe and Helix task panels: the axis
//! turned about, the sections lofted through, the path swept along and
//! how the profile turns on it.

use bench_api::{Dim, NoteKind, Quantity, Select};
use core_document::{BodyId, FeatureId, WorkbenchRuntimeContext};
use kernel_api::{LoftEnd, PipeTwist};

use crate::feature::{
    DesignFeature, EdgePick, FacePick, HelixMode, PipeCorner, PipeOrientation, RevolveAxis,
    RevolveMode,
};
use crate::form::Form;

use super::extrude::face_profile_row;
use super::{
    Bounds, CHOICE_WIDTH, Formulas, Kind, bare, choice_shown, coords, deg_drag, edge_pick_row,
    face_pick_row, label_row, mm_drag, mono_value, number_drag, offset_drag, pick, picked_edges,
    quantity, regions_rows, set_f32, sketch_combo, small_button, use_button,
};

/// Replace one section without leaving the editor to change the tree selection.
fn section_sketch<T: Copy + PartialEq>(
    f: &mut Form,
    sections: &mut [T],
    choices: &[(FeatureId, String)],
    make: impl Fn(FeatureId) -> T,
) -> bool {
    if sections.is_empty() || choices.is_empty() {
        return false;
    }
    let mut changed = false;
    for i in 0..sections.len() {
        let label = format!("Replace {}", i + 1);
        if let Some(at) = choice_shown(
            f,
            &label,
            "Choose sketch…".into(),
            choices.iter().map(|(_, n)| n.clone()).collect(),
            None,
        ) && let Some((id, _)) = choices.get(at)
        {
            let new = make(*id);
            if !sections.contains(&new) {
                sections[i] = new;
                changed = true;
            }
        }
    }
    changed
}

/// The Revolution, Groove, Loft, Pipe and Helix editors; `true` when it
/// changed the feature. Any other kind is left alone.
pub(super) fn sweep_editor(
    f: &mut Form,
    ctx: &WorkbenchRuntimeContext,
    fx: &mut Formulas,
    body: BodyId,
    feature_id: FeatureId,
    feature: &mut DesignFeature,
    first_feature: bool,
) -> bool {
    let mut changed = false;
    match feature {
        DesignFeature::TwoRail {
            profile,
            first_rail,
            second_rail,
            subtractive,
            ..
        } => {
            f.caption(
                "Required: profile and both rails",
                bench_api::Tone::Info,
                true,
                false,
            );
            for (label, input) in [
                ("Profile:", profile),
                ("First rail:", first_rail),
                ("Second rail:", second_rail),
            ] {
                if let Some(new) = sketch_combo(f, ctx, body, feature_id, Some(*input), label) {
                    *input = new;
                    changed = true;
                }
            }
            if !first_feature || *subtractive {
                changed |= f.check(
                    subtractive,
                    "Subtractive",
                    "Cut the sweep out of the existing solid",
                );
            }
            f.note(NoteKind::Info, None,
                "Use one complete closed profile and one open segment per rail. Rails keep their drawn start and order, start in the profile plane and advance together at matching heights.");
        }
        DesignFeature::Revolution {
            refine: _,
            boolean_tolerance: _,
            regions,
            sketch,
            profile_face,
            angle_deg,
            axis,
            project_axis,
            reversed,
            midplane,
            second_angle_deg,
            start_angle_deg,
            mode,
            up_to_face,
        }
        | DesignFeature::Groove {
            keep_inside: _,
            refine: _,
            boolean_tolerance: _,
            regions,
            sketch,
            profile_face,
            angle_deg,
            axis,
            project_axis,
            reversed,
            midplane,
            second_angle_deg,
            start_angle_deg,
            mode,
            up_to_face,
        } => {
            changed |= face_profile_row(f, ctx, body, profile_face);
            if let (Some(sketch), None) = (*sketch, profile_face.as_ref()) {
                changed |= regions_rows(f, ctx, sketch, regions);
            }
            // A face turned in place of a sketch has none of a sketch's axes.
            let sketch = sketch.filter(|_| profile_face.is_none());
            // Each face the body borrows is a target of its own.
            let targets: Vec<(RevolveMode, String)> =
                crate::borrow::faces_of_body(ctx.document, body)
                    .into_iter()
                    .map(|(r, name)| (RevolveMode::UpToBorrowed(r), format!("Up to {name}")))
                    .collect();
            let shown = targets
                .iter()
                .find(|(t, _)| t == mode)
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| mode.label().to_string());
            let offered: Vec<(RevolveMode, String)> = RevolveMode::ALL
                .iter()
                .map(|m| (*m, m.label().to_string()))
                .chain(targets.iter().cloned())
                // Every mode but an angle or a borrowed face stops on the body's own
                // material.
                .filter(|(candidate, _)| {
                    !first_feature
                        || matches!(candidate, RevolveMode::Angle | RevolveMode::UpToBorrowed(_))
                })
                .collect();
            let at = offered.iter().position(|(c, _)| c == mode);
            let names = offered.iter().map(|(_, n)| n.clone()).collect();
            if let Some(i) = choice_shown(f, "Type", shown, names, at) {
                *mode = offered[i].0;
                changed = true;
            }
            match mode {
                RevolveMode::Angle => {
                    changed |= deg_drag(f, fx, angle_deg, ("Angle:", "angle"), 0.1..=360.0);
                }
                RevolveMode::UpToFace => {
                    changed |= face_pick_row(f, ctx, up_to_face, "Target face:");
                }
                RevolveMode::ToFirst | RevolveMode::ToLast | RevolveMode::UpToBorrowed(_) => {}
            }
            changed |= revolve_axis_editor(f, ctx, body, sketch, axis, false);
            changed |= project_axis_row(f, axis, project_axis);
            if *mode == RevolveMode::Angle {
                changed |= f.check(midplane, "Midplane", "");
                // Midplane splits the angle half each way, leaving no
                // second angle to give.
                if !*midplane {
                    let mut two_sided = second_angle_deg.is_some();
                    if f.check(&mut two_sided, "Second angle", "") {
                        *second_angle_deg = two_sided.then_some(90.0);
                        changed = true;
                    }
                    if let Some(second) = second_angle_deg {
                        changed |= deg_drag(f, fx, second, ("Angle 2:", "angle2"), 0.1..=360.0);
                    }
                }
            }
            changed |= f.check(reversed, "Reversed", "");
            // A face turns from where it lies.
            if sketch.is_some() {
                changed |= deg_drag(
                    f,
                    fx,
                    start_angle_deg,
                    ("Start angle:", "start_angle"),
                    -360.0..=360.0,
                );
            }
        }
        DesignFeature::Loft {
            keep_inside: _,
            refine: _,
            boolean_tolerance: _,
            sections,
            ruled,
            closed,
            start,
            end,
            subtractive,
        } => {
            use crate::feature::LoftSection;
            label_row(f, "Sections");
            let choices = crate::build::sketch_choices(ctx.document, body, feature_id, None);
            let picked_faces = if ctx.selected_body_id.is_none_or(|on| on == body.0) {
                crate::DesignWorkbench::selected_flat_faces(ctx, body)
            } else {
                Vec::new()
            };
            let replacement = match picked_faces.as_slice() {
                [face] => Some(LoftSection::Face(*face)),

                _ => None,
            };
            let name = |section: &LoftSection| match section {
                LoftSection::Feature(id) => ctx
                    .document
                    .get_feature_meta(*id)
                    .map(|n| n.name.clone())
                    .unwrap_or_else(|| "(missing)".into()),
                LoftSection::Face(pick) => format!("Face at {}", coords(pick.point)),
            };
            f.caption(
                &format!("Required · {} supplied · minimum 2", sections.len()),
                bench_api::Tone::Muted,
                true,
                false,
            );
            if let Some(section) = replacement.filter(|v| !sections.contains(v)) {
                f.caption(
                    &format!("Replace a section with {}", name(&section)),
                    bench_api::Tone::Good,
                    true,
                    false,
                );
            }
            changed |= f.ordered_picks("Sections", sections, 1, replacement, name);
            let available: Vec<_> = choices
                .into_iter()
                .filter(|(id, _)| !sections.contains(&LoftSection::Feature(*id)))
                .collect();
            changed |= section_sketch(f, sections, &available, LoftSection::Feature);
            if !available.is_empty() {
                let names = available.iter().map(|(_, n)| n.clone()).collect();
                if let Some(i) =
                    choice_shown(f, "Add section:", "Choose sketch…".into(), names, None)
                    && let Some((id, _)) = available.get(i)
                {
                    sections.push(LoftSection::Feature(*id));
                    changed = true;
                }
            }
            // A datum point closes the loft to it, at either end.
            let points: Vec<(FeatureId, String)> =
                core_document::datums_of_body(ctx.document, body)
                    .into_iter()
                    .filter(|(_, _, d)| matches!(d.shape, core_document::DatumShape::Point))
                    .map(|(id, name, _)| (id, name))
                    .collect();
            if !points.is_empty() {
                let names = points.iter().map(|(_, n)| n.clone()).collect();
                if let Some(i) = choice_shown(f, "Add point:", "A datum point…".into(), names, None)
                {
                    let section = LoftSection::Feature(points[i].0);
                    if !sections.contains(&section) {
                        sections.push(section);
                        changed = true;
                    }
                }
            }
            // Every flat face picked, in the order picked, that is not a
            // section already.
            let picked: Vec<LoftSection> = picked_faces
                .into_iter()
                .map(LoftSection::Face)
                .filter(|section| !sections.contains(section))
                .collect();
            f.flow("Add faces", false, |f| {
                if use_button(
                    f,
                    "Use selected faces",
                    !picked.is_empty(),
                    "Click flat faces of the solid (Ctrl adds more), then press this",
                ) {
                    sections.extend(picked);
                    changed = true;
                }
            });
            if sections.len() < 2 {
                f.note(
                    NoteKind::Info,
                    None,
                    "A loft needs two sections or more: add a sketch, a datum point or a flat \
                     face of the solid",
                );
            }
            changed |= f.check(ruled, "Ruled (straight transitions)", "");
            changed |= f.check(closed, "Closed (loop back)", "");
            // End conditions shape a smooth, open loft; set ones stay in
            // view to be cleared.
            if !(*ruled || *closed) || !start.is_free() || !end.is_free() {
                let summary = format!(
                    "start {}, end {}",
                    loft_end_label(start).to_lowercase(),
                    loft_end_label(end).to_lowercase()
                );
                let open = !start.is_free() || !end.is_free();
                changed |= f.section("Ends", &summary, open, |f| {
                    if *ruled || *closed {
                        f.note(
                            NoteKind::Info,
                            None,
                            "Start and end conditions take a smooth loft that does not close: \
                             turn Ruled and Closed off, or set both ends free",
                        );
                    }
                    loft_end_editor(f, ctx, "Start", start) | loft_end_editor(f, ctx, "End", end)
                });
            }
            changed |= f.check(subtractive, "Subtractive", "");
        }
        DesignFeature::Pipe {
            keep_inside: _,
            refine: _,
            boolean_tolerance: _,
            profile,
            spine,
            orientation,
            twist,
            corner,
            certification,
            sections,
            subtractive,
            profile_face,
            path_edges,
            placed_edge_start: _,
            path_borrowed,
            path_curves,
        } => {
            let valid = |id| ctx.document.get_feature_meta(id).is_some();
            let have_profile = profile_face.is_some() || profile.is_some_and(valid);
            let have_path = !path_edges.is_empty() || !path_borrowed.is_empty() || valid(*spine);
            let next = if !have_profile {
                "Next: choose a profile"
            } else if !have_path {
                "Next: choose a path"
            } else {
                "Profile and path supplied · sections optional"
            };
            f.caption(next, bench_api::Tone::Info, true, false);
            let mut choices = crate::build::sketch_choices(ctx.document, body, feature_id, None);
            choices
                .retain(|(id, _)| Some(*id) != *profile && *id != *spine && !sections.contains(id));
            changed |= pipe_inputs_editor(
                f,
                ctx,
                (body, &choices),
                spine,
                (profile, profile_face),
                (path_edges, path_borrowed, path_curves),
            );
            let orientation_changed =
                pipe_orientation_editor(f, ctx, fx, (body, feature_id), *spine, orientation);
            let twist_changed = pipe_twist_editor(f, twist);
            if ((orientation_changed && orientation.requires_certification())
                || (twist_changed && !twist.is_zero()))
                && certification.is_none()
            {
                *certification = Some(0.001);
            }
            changed |= orientation_changed || twist_changed;
            changed |= pick(f, "Corners", &PipeCorner::ALL, corner, |candidate| {
                candidate.label()
            });
            let mut certified = certification.is_some();
            if f.check(
                &mut certified,
                "Certify sweep",
                "Require a geometric error bound; unsupported requests fail instead of using an ordinary sweep",
            ) {
                *certification = certified.then_some(0.001);
                changed = true;
            }
            if let Some(requested) = certification {
                if let Some(value) = f.quantity(Quantity {
                    label: "Maximum error".into(),
                    value: *requested,
                    dim: Dim::Length,
                    unit: Some("mm".into()),
                    decimals: 9,
                    speed: Some(0.0001),
                    drag_min: Some(f64::MIN_POSITIVE),
                    ..Default::default()
                }) {
                    *requested = value;
                    changed = true;
                }
                if !changed
                    && ctx
                        .document
                        .get_feature_meta(feature_id)
                        .is_some_and(|node| !node.dirty)
                    && ctx.document.derived().error(feature_id).is_none()
                    && let Some(error) = ctx.document.derived().pipe_error(feature_id)
                {
                    mono_value(f, &format!("Achieved bound: {error:e} mm"), true);
                }
                f.note(
                    NoteKind::Info,
                    None,
                    "The kernel must certify this maximum error in mm. Unsupported or invalid requests fail; they do not use an ordinary sweep.",
                );
            }
            f.caption(
                "Optional sections along the path",
                bench_api::Tone::Muted,
                true,
                false,
            );
            changed |= f.ordered_picks("Pipe sections", sections, 0, None, |section| {
                ctx.document
                    .get_feature_meta(*section)
                    .map(|n| n.name.clone())
                    .unwrap_or_else(|| "(missing)".into())
            });
            changed |= section_sketch(f, sections, &choices, |id| id);
            if !choices.is_empty()
                && let Some(i) = choice_shown(
                    f,
                    "Add section:",
                    "Choose sketch…".into(),
                    choices.iter().map(|(_, name)| name.clone()).collect(),
                    None,
                )
                && let Some((new, _)) = choices.get(i)
            {
                sections.push(*new);
                changed = true;
            }
            // A datum point last closes the pipe to it.
            let points: Vec<(FeatureId, String)> =
                core_document::datums_of_body(ctx.document, body)
                    .into_iter()
                    .filter(|(_, _, d)| matches!(d.shape, core_document::DatumShape::Point))
                    .map(|(id, name, _)| (id, name))
                    .collect();
            if !points.is_empty() {
                let names = points.iter().map(|(_, n)| n.clone()).collect();
                if let Some(i) =
                    choice_shown(f, "End at point:", "A datum point…".into(), names, None)
                    && !sections.contains(&points[i].0)
                {
                    sections.push(points[i].0);
                    changed = true;
                }
            }
            changed |= f.check(subtractive, "Subtractive", "");
        }
        DesignFeature::Helix {
            refine: _,
            boolean_tolerance: _,
            sketch,
            profile_face,
            axis,
            project_axis,
            mode,
            pitch,
            height,
            turns,
            left_handed,
            cone_angle_deg,
            reversed,
            subtractive,
            growth,
            keep_inside,
        } => {
            changed |= face_profile_row(f, ctx, body, profile_face);
            let sketch = sketch.filter(|_| profile_face.is_none());
            changed |= revolve_axis_editor(f, ctx, body, sketch, axis, true);
            changed |= project_axis_row(f, axis, project_axis);
            changed |= pick(f, "Mode", &HelixMode::ALL, mode, |candidate| {
                candidate.label()
            });
            match mode {
                HelixMode::PitchHeight => {
                    changed |= mm_drag(f, fx, pitch, ("Pitch:", "pitch"));
                    changed |= mm_drag(f, fx, height, ("Height:", "height"));
                }
                HelixMode::PitchTurns => {
                    changed |= mm_drag(f, fx, pitch, ("Pitch:", "pitch"));
                    changed |= turns_field(f, fx, turns);
                }
                HelixMode::HeightTurns => {
                    changed |= mm_drag(f, fx, height, ("Height:", "height"));
                    changed |= turns_field(f, fx, turns);
                }
                HelixMode::HeightTurnsGrowth => {
                    // A height of 0 is a flat spiral; below it is nothing.
                    if offset_drag(f, fx, height, ("Height:", "height")) {
                        *height = height.max(0.0);
                        changed = true;
                    }
                    changed |= turns_field(f, fx, turns);
                    changed |= offset_drag(f, fx, growth, ("Growth:", "growth"));
                }
            }
            if *mode != HelixMode::HeightTurnsGrowth {
                changed |= deg_drag(
                    f,
                    fx,
                    cone_angle_deg,
                    ("Cone angle:", "cone_angle"),
                    -85.0..=85.0,
                );
            }
            changed |= f.check(left_handed, "Left handed", "");
            changed |= f.check(reversed, "Reversed", "");
            changed |= f.check(subtractive, "Subtractive", "");
            if *subtractive {
                changed |= f.check(
                    keep_inside,
                    "Keep inside",
                    "Keep what the helix shares with the body instead of cutting it",
                );
            }
        }
        _ => {}
    }
    changed
}

/// A helix's turns, a formula field where it has the parameter.
fn turns_field(f: &mut Form, fx: &mut Formulas, turns: &mut f32) -> bool {
    let bounds = Bounds::within(0.1, 1000.0);
    if let Some((changed, v)) = fx.show_within(f, ("Turns:", "turns"), f64::from(*turns), bounds) {
        *turns = (v as f32).clamp(0.1, 1000.0);
        return changed;
    }
    let mut q = quantity("Turns", f64::from(*turns), Kind::Plain, 0.1);
    (q.min, q.max) = (Some(0.1), Some(1000.0));
    q.bare = true;
    match f.quantity(q) {
        Some(v) => {
            *turns = v as f32;
            true
        }
        None => false,
    }
}

/// The lines of a sketch and the datum lines of a body, as axis choices.
fn axis_choices(
    ctx: &WorkbenchRuntimeContext,
    body: BodyId,
    sketch: Option<FeatureId>,
) -> Vec<(RevolveAxis, String)> {
    let mut choices = Vec::new();
    if let Some(sketch) = sketch
        .and_then(|sketch| ctx.document.feature_values(sketch))
        .and_then(|data| {
            <sketch_model::SketchFeature as core_document::WorkbenchFeature>::from_json(data).ok()
        })
    {
        let mut n = 0;
        for element in &sketch.sketch.geometry {
            if let sketch_model::sketch::GeometryElement::Line(line) = element {
                n += 1;
                let kind = if sketch.sketch.is_construction(line.id) {
                    "construction line"
                } else {
                    "line"
                };
                choices.push((
                    RevolveAxis::SketchLine(line.id),
                    format!("Sketch {kind} {n}"),
                ));
            }
        }
    }
    for (id, name, datum) in core_document::datums_of_body(ctx.document, body) {
        if matches!(datum.shape, core_document::DatumShape::Line { .. }) {
            choices.push((RevolveAxis::Datum(id), name));
        }
    }
    for (r, name) in crate::borrow::edges_of_body(ctx.document, body) {
        choices.push((RevolveAxis::Borrowed(r), name));
    }
    choices
}

/// What a revolution or helix spins about: the sketch's axes, a custom
/// axis, a line of the sketch, a datum line or a picked edge. With no
/// `sketch` (a face turned in place of one) only those standing apart from
/// a sketch are offered.
fn revolve_axis_editor(
    f: &mut Form,
    ctx: &WorkbenchRuntimeContext,
    body: BodyId,
    sketch: Option<FeatureId>,
    axis: &mut RevolveAxis,
    helix: bool,
) -> bool {
    let mut changed = false;
    let references = axis_choices(ctx, body, sketch);
    let shown = references
        .iter()
        .find(|(choice, _)| choice == axis)
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| axis.label().to_string());
    let picked_edge = picked_edges(ctx).first().map(EdgePick::of);
    let mut candidates = vec![
        (
            RevolveAxis::SketchY,
            RevolveAxis::SketchY.label().to_string(),
        ),
        (
            RevolveAxis::SketchX,
            RevolveAxis::SketchX.label().to_string(),
        ),
        (
            RevolveAxis::Custom {
                origin: [0.0, 0.0],
                dir: [1.0, 1.0],
            },
            "Custom axis".to_string(),
        ),
    ];
    candidates.extend(
        crate::feature::BaseAxis::ALL
            .into_iter()
            .map(|a| (RevolveAxis::Base(a), a.label().to_string())),
    );
    if helix {
        candidates.push((
            RevolveAxis::SketchNormal,
            RevolveAxis::SketchNormal.label().to_string(),
        ));
    }
    candidates.extend(references.iter().cloned());
    candidates.push((
        RevolveAxis::Edge(picked_edge.unwrap_or(EdgePick {
            faces: [0, 0],
            point: [0.0; 3],
            direction: [0.0, 0.0, 1.0],
        })),
        "Picked edge".to_string(),
    ));
    if sketch.is_none() {
        candidates.retain(|(candidate, _)| !candidate.needs_sketch());
    }
    let at = candidates
        .iter()
        .position(|(candidate, _)| match (&*axis, candidate) {
            (RevolveAxis::SketchLine(_), RevolveAxis::SketchLine(_))
            | (RevolveAxis::Datum(_), RevolveAxis::Datum(_))
            | (RevolveAxis::Borrowed(_), RevolveAxis::Borrowed(_))
            | (RevolveAxis::Base(_), RevolveAxis::Base(_)) => axis == candidate,
            _ => std::mem::discriminant(axis) == std::mem::discriminant(candidate),
        });
    let names = candidates.iter().map(|(_, n)| n.clone()).collect();
    if let Some(i) = choice_shown(f, "Axis", shown, names, at) {
        *axis = candidates[i].0;
        changed = true;
    }
    if sketch.is_none() && axis.needs_sketch() {
        f.note(
            NoteKind::Info,
            None,
            "A face turns about an edge of the solid, a datum line or one of the body's axes: \
             click an edge and choose Picked edge, or choose a datum line",
        );
    }
    if let RevolveAxis::Edge(edge) = axis {
        let mut pick = Some(*edge);
        if edge_pick_row(f, ctx, &mut pick, "Edge:")
            && let Some(new) = pick
        {
            *edge = new;
            changed = true;
        }
    }
    if let RevolveAxis::Custom { origin, dir } = axis {
        f.flow("", false, |f| {
            f.flow("Origin", false, |f| {
                for v in origin.iter_mut() {
                    changed |= set_f32(v, bare(f, "", f64::from(*v), 0.5, ""));
                }
            });
            f.flow("Dir", false, |f| {
                for v in dir.iter_mut() {
                    changed |= set_f32(v, bare(f, "", f64::from(*v), 0.1, ""));
                }
            });
        });
    }
    changed
}

/// The axis taken as its shadow on the sketch plane, offered for the axes
/// from outside the sketch, which can stand tilted to it.
fn project_axis_row(f: &mut Form, axis: &RevolveAxis, project_axis: &mut bool) -> bool {
    matches!(
        axis,
        RevolveAxis::Edge(_)
            | RevolveAxis::Datum(_)
            | RevolveAxis::Borrowed(_)
            | RevolveAxis::Base(_)
    ) && f.check(
        project_axis,
        "Project onto the sketch",
        "An axis tilted to the sketch plane turns about its shadow on the plane",
    )
}

/// What a pipe sweeps and along what: its profile a sketch or a picked
/// face, its path a sketch (all its curves or those ticked), picked edges
/// of the solid or edges another body lends.
fn pipe_inputs_editor(
    f: &mut Form,
    ctx: &WorkbenchRuntimeContext,
    (body, choices): (BodyId, &[(FeatureId, String)]),
    spine: &mut FeatureId,
    (profile, profile_face): (&mut Option<FeatureId>, &mut Option<FacePick>),
    (path_edges, path_borrowed, path_curves): (
        &mut Vec<EdgePick>,
        &mut Vec<crate::feature::BorrowedRef>,
        &mut Vec<uuid::Uuid>,
    ),
) -> bool {
    let mut changed = false;
    let choose = |f: &mut Form, label: &str, current: Option<FeatureId>| {
        let shown = current
            .and_then(|id| ctx.document.get_feature_meta(id))
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "Choose sketch…".into());
        choice_shown(
            f,
            label,
            shown,
            choices.iter().map(|(_, name)| name.clone()).collect(),
            None,
        )
        .and_then(|i| choices.get(i))
        .map(|(id, _)| *id)
    };
    if !choices.is_empty()
        && let Some(new) = choose(f, "Profile sketch:", *profile)
    {
        *profile = Some(new);
        *profile_face = None;
        changed = true;
    }
    f.flow("Profile", true, |f| {
        let shown = match profile_face {
            Some(p) => format!("face at {}", coords(p.point)),
            None => profile
                .and_then(|id| ctx.document.get_feature_meta(id))
                .map(|n| n.name.clone())
                .unwrap_or_else(|| "Choose a sketch or face".into()),
        };
        mono_value(f, &shown, true);
        let picked = if ctx.selected_body_id.is_none_or(|on| on == body.0) {
            crate::DesignWorkbench::selected_profile_face(ctx, body)
        } else {
            None
        };
        if use_button(
            f,
            "Use selected face",
            picked.is_some(),
            "Click a flat face of the solid first, then press this",
        ) && let Some(pick) = picked
        {
            *profile_face = Some(pick);
            changed = true;
        }
        if profile_face.is_some() && profile.is_some() && small_button(f, "Use the sketch", "") {
            *profile_face = None;
            changed = true;
        }
    });
    let along_edges = !path_edges.is_empty() || !path_borrowed.is_empty();
    if !along_edges && let Some(new) = choose(f, "Path:", Some(*spine)) {
        *spine = new;
        path_curves.clear();
        changed = true;
    }
    if !along_edges {
        changed |= path_curves_editor(f, ctx, *spine, path_curves);
    }
    f.flow("Path edges", true, |f| {
        let shown = if !path_edges.is_empty() {
            format!("{} of the solid", path_edges.len())
        } else if !path_borrowed.is_empty() {
            format!("{} borrowed", path_borrowed.len())
        } else {
            "none: the path sketch".to_string()
        };
        mono_value(f, &shown, true);
        let into_body = ctx.document.body_placement(body).inverse();
        let picked: Vec<_> = ctx
            .selected_edges
            .iter()
            .filter(|edge| edge.body == body.0)
            .map(|edge| EdgePick::of(edge.moved(&into_body)))
            .collect();
        if use_button(
            f,
            "Use selected edges",
            !picked.is_empty(),
            "Click the edges of the solid in turn (Ctrl adds), then press this",
        ) {
            *path_edges = picked;
            path_borrowed.clear();
            changed = true;
        }
        if along_edges && small_button(f, "Use the sketch", "") {
            path_edges.clear();
            path_borrowed.clear();
            changed = true;
        }
    });
    if !path_edges.is_empty() {
        let replacement = match ctx.selected_edges.as_slice() {
            [edge] if edge.body == body.0 => Some(EdgePick::of(
                edge.moved(&ctx.document.body_placement(body).inverse()),
            )),
            _ => None,
        };
        changed |= f.ordered_picks("Path edges", path_edges, 1, replacement, |edge| {
            format!("Edge at {}", coords(edge.point))
        });
    }
    for (r, name) in &crate::borrow::edges_of_body(ctx.document, body) {
        let mut on = path_borrowed.contains(r);
        if f.check(&mut on, &format!("Along {name}"), "") {
            if on {
                path_borrowed.push(*r);
                path_edges.clear();
            } else {
                path_borrowed.retain(|b| b != r);
            }
            changed = true;
        }
    }
    changed
}

/// The curves of the path sketch a pipe runs along: a row for each, every
/// one ticked while the pipe takes the whole sketch. The last one ticked
/// stays.
fn path_curves_editor(
    f: &mut Form,
    ctx: &WorkbenchRuntimeContext,
    spine: FeatureId,
    path_curves: &mut Vec<uuid::Uuid>,
) -> bool {
    use sketch_model::sketch::GeometryElement;
    let Ok(drawn) = crate::build::load_sketch(ctx.document, spine) else {
        return false;
    };
    let sketch = &drawn.sketch;
    let curves: Vec<uuid::Uuid> = sketch
        .geometry
        .iter()
        .filter(|e| !matches!(e, GeometryElement::Point(_)) && !sketch.is_construction(e.id()))
        .map(|e| e.id())
        .collect();
    let mut changed = false;
    f.flow("Path curves", true, |f| {
        let shown = if path_curves.is_empty() {
            "the whole sketch".to_string()
        } else {
            format!("{} of {}", path_curves.len(), curves.len())
        };
        mono_value(f, &shown, true);
        if !path_curves.is_empty() && small_button(f, "Whole sketch", "") {
            path_curves.clear();
            changed = true;
        }
    });
    if curves.len() < 2 {
        return changed;
    }
    for id in &curves {
        let mut on = path_curves.is_empty() || path_curves.contains(id);
        let name = sketch_model::style::element_name(sketch, *id);
        if f.check(&mut on, &name, "") {
            let taken: Vec<uuid::Uuid> = curves
                .iter()
                .copied()
                .filter(|c| {
                    if c == id {
                        on
                    } else {
                        path_curves.is_empty() || path_curves.contains(c)
                    }
                })
                .collect();
            if taken.is_empty() {
                continue;
            }
            *path_curves = if taken.len() == curves.len() {
                Vec::new()
            } else {
                taken
            };
            changed = true;
        }
    }
    changed
}

fn loft_end_label(end: &LoftEnd) -> &'static str {
    match end {
        LoftEnd::Free => "Free",
        LoftEnd::Normal { .. } => "Square to section",
        LoftEnd::Direction { .. } => "Along a direction",
        LoftEnd::Tangent { .. } => "Tangent to face",
        LoftEnd::Curvature { .. } => "Curvature from face",
    }
}

/// A picked face as the kernel's probe finds it.
fn face_probe(pick: FacePick) -> kernel_api::FaceProbe {
    kernel_api::FaceProbe {
        point: pick.point.map(f64::from),
        normal: pick.normal.map(f64::from),
        name: pick.name,
    }
}

/// How a loft meets its first (`which` "Start") or last ("End") section:
/// free, square to it, along a direction or tangent to a face of the
/// solid, each with its strength.
fn loft_end_editor(
    f: &mut Form,
    ctx: &WorkbenchRuntimeContext,
    which: &str,
    end: &mut LoftEnd,
) -> bool {
    let picked = super::picked_face(ctx).map(|face| face_probe(FacePick::of(face)));
    let kinds = [
        LoftEnd::Free,
        LoftEnd::Normal { strength: 1.0 },
        LoftEnd::Direction {
            direction: [0.0, 0.0, 1.0],
            strength: 1.0,
        },
        LoftEnd::Tangent {
            face: picked,
            strength: 1.0,
        },
        LoftEnd::Curvature {
            face: picked,
            strength: 1.0,
        },
    ];
    let at = kinds
        .iter()
        .position(|k| std::mem::discriminant(end) == std::mem::discriminant(k));
    let hint = "Free lets the skin take its own slope; square to section leaves it at a \
                right angle to the section's plane; along a direction leaves it along a \
                direction in the body's frame; tangent to face carries on a face of the \
                solid whose edge the section lies on; curvature from face carries it on \
                curving as the face does";
    let mut changed = false;
    if let Some(i) = f.select_hinted(
        which,
        Select {
            label: which.into(),
            options: kinds
                .iter()
                .map(|k| loft_end_label(k).to_string())
                .collect(),
            selected: at.unwrap_or(kinds.len()),
            width: Some(CHOICE_WIDTH),
            text: Some(loft_end_label(end).to_string()),
            ..Default::default()
        },
        hint,
    ) {
        *end = kinds[i];
        changed = true;
    }
    let strength_hint = "How far the condition carries into the loft: 1 is a slope as long \
                         as the loft";
    match end {
        LoftEnd::Free => {}
        LoftEnd::Normal { strength } => {
            changed |= loft_end_number(f, &format!("{which} strength:"), strength, strength_hint);
        }
        LoftEnd::Direction {
            direction,
            strength,
        } => {
            for (value, axis) in direction.iter_mut().zip(["X", "Y", "Z"]) {
                changed |= loft_end_number(f, &format!("{which} direction {axis}:"), value, "");
            }
            changed |= loft_end_number(f, &format!("{which} strength:"), strength, strength_hint);
        }
        LoftEnd::Tangent { face, strength } | LoftEnd::Curvature { face, strength } => {
            f.flow(&format!("{which} face"), true, |f| {
                match face {
                    Some(p) => mono_value(f, &coords(p.point.map(|c| c as f32)), true),
                    None => mono_value(f, "(none)", false),
                }
                if use_button(
                    f,
                    "Use selected face",
                    picked.is_some(),
                    "Click the face of the solid the section lies on the edge of, then press \
                     this",
                ) && let Some(pick) = picked
                {
                    *face = Some(pick);
                    changed = true;
                }
            });
            changed |= loft_end_number(f, &format!("{which} strength:"), strength, strength_hint);
        }
    }
    changed
}

fn loft_end_number(f: &mut Form, label: &str, value: &mut f64, hint: &str) -> bool {
    match f.quantity_hinted(quantity(label, *value, Kind::Plain, 0.05), hint) {
        Some(v) => {
            *value = v;
            true
        }
        None => false,
    }
}

/// Signed, unwrapped offsets from the pipe's selected orientation frame.
fn pipe_twist_editor(f: &mut Form, twist: &mut PipeTwist) -> bool {
    let mut changed = false;
    let selected = match twist {
        PipeTwist::Linear(_) => 0,
        PipeTwist::Through(_) => 1,
    };
    if let Some(index) = f.select_hinted(
        "Twist",
        Select {
            label: "Twist".into(),
            options: vec!["Linear".into(), "Variable stations".into()],
            selected,
            width: Some(CHOICE_WIDTH),
            ..Default::default()
        },
        "Linear varies from 0° to the end angle. Switching modes keeps the last angle (0° for an empty station list); Reset twist clears it.",
    ) && index != selected
    {
        *twist = match twist {
            PipeTwist::Linear(angle) => PipeTwist::Through(vec![(1.0, *angle)]),
            PipeTwist::Through(stations) => match stations.last() {
                Some((_, angle)) => PipeTwist::Linear(*angle),
                None => PipeTwist::default(),
            },
        };
        changed = true;
    }
    f.note(
        NoteKind::Info,
        None,
        "Positive angles follow the right-hand rule around the direction of travel.",
    );
    let validation = twist.validate();
    match twist {
        PipeTwist::Linear(angle) => {
            if let Some(value) = f.quantity_hinted(
                quantity("End twist", *angle, Kind::Degrees, 1.0),
                "Turn uniformly per unit length from 0° to this angle relative to the selected frame. 720° is two turns.",
            ) {
                *angle = value;
                changed = true;
            }
        }
        PipeTwist::Through(stations) => {
            f.note(
                NoteKind::Info,
                None,
                "Share is the fraction of path length; (0, 0°) is implicit. Variable angles use shape-preserving cubic interpolation.",
            );
            let mut remove = None;
            for (i, (share, angle)) in stations.iter_mut().enumerate() {
                if let Some(value) = f.quantity_hinted(
                    Quantity {
                        label: format!("Twist share {}", i + 1),
                        value: *share,
                        dim: Dim::Number,
                        decimals: 6,
                        speed: Some(0.01),
                        drag_min: Some(0.000_001),
                        drag_max: Some(1.0),
                        ..Default::default()
                    },
                    "Shares must increase strictly in (0, 1], with the last exactly 1. Typed values are kept, never sorted or clamped; invalid requests fail.",
                ) {
                    *share = value;
                    changed = true;
                }
                if let Some(value) = f.quantity_hinted(
                    quantity(&format!("Twist angle {}", i + 1), *angle, Kind::Degrees, 1.0),
                    "Absolute offset from the selected frame, not added to previous angles. Unwrapped degrees: 720° is two turns. Shape-preserving cubic interpolation joins the stations.",
                ) {
                    *angle = value;
                    changed = true;
                }
                if small_button(f, &format!("Remove twist station {}", i + 1), "") {
                    remove = Some(i);
                }
            }
            if let Some(i) = remove {
                stations.remove(i);
                changed = true;
            }
            let insertion = if stations.is_empty() {
                Some((0, (1.0, 0.0)))
            } else if validation.is_ok() {
                let last = stations.len() - 1;
                let (share, angle) = stations[last];
                let (before_share, before_angle) = if last == 0 {
                    (0.0, 0.0)
                } else {
                    stations[last - 1]
                };
                let midpoint = before_share.midpoint(share);
                (midpoint > before_share && midpoint < share)
                    .then_some((last, (midpoint, before_angle.midpoint(angle))))
            } else {
                None
            };
            if f.button(
                "Add twist station",
                bench_api::ButtonStyle::Small,
                insertion.is_some(),
                "Insert halfway through the last interval using the mean of its endpoint angles. An empty list starts at the end station.",
            ) && let Some((index, station)) = insertion
            {
                stations.insert(index, station);
                changed = true;
            }
        }
    }
    if let Err(reason) = validation {
        f.note(NoteKind::Error, Some("Invalid twist"), reason);
    }
    if !twist.is_zero()
        && small_button(
            f,
            "Reset twist",
            "Restore the default linear 0° twist. Certification and its tolerance are kept; turn Certify sweep off for an ordinary sweep.",
        )
    {
        *twist = PipeTwist::default();
        changed = true;
    }
    changed
}

/// A pipe's orientation: which kind, and the path or direction it takes.
fn pipe_orientation_editor(
    f: &mut Form,
    ctx: &WorkbenchRuntimeContext,
    fx: &mut Formulas,
    (body, feature_id): (BodyId, FeatureId),
    spine: FeatureId,
    orientation: &mut PipeOrientation,
) -> bool {
    let mut changed = false;
    // A binormal starts square to the path's plane, where it holds.
    let normal = crate::build::sketch_normal(ctx.document, spine).unwrap_or([0.0, 0.0, 1.0]);
    let support = match orientation {
        PipeOrientation::SurfaceNormal { support } | PipeOrientation::FaceNormal { support } => {
            *support
        }
        _ => None,
    };
    let kinds = [
        PipeOrientation::Standard,
        PipeOrientation::Frenet,
        PipeOrientation::Auxiliary { path: spine },
        PipeOrientation::Binormal {
            x: normal[0],
            y: normal[1],
            z: normal[2],
        },
        PipeOrientation::Fixed,
        PipeOrientation::SurfaceNormal { support },
        PipeOrientation::FaceNormal { support },
    ];
    let at = kinds
        .iter()
        .position(|k| std::mem::discriminant(orientation) == std::mem::discriminant(k));
    let hint = "Standard keeps the section from twisting; Frenet turns it with the \
                path's curvature; an auxiliary path turns it to face a second path; \
                a binormal holds one direction of it fixed; fixed keeps it as drawn; \
                support normals follow a picked surface or its trimmed face and require certification";
    let picked = f.select_hinted(
        "Orientation",
        Select {
            label: "Orientation".into(),
            options: kinds.iter().map(|k| k.label().to_string()).collect(),
            selected: at.unwrap_or(kinds.len()),
            width: Some(CHOICE_WIDTH),
            text: Some(orientation.label().to_string()),
            ..Default::default()
        },
        hint,
    );
    if let Some(i) = picked {
        *orientation = kinds[i];
        changed = true;
    }
    match orientation {
        PipeOrientation::Auxiliary { path } => {
            if let Some(new) =
                sketch_combo(f, ctx, body, feature_id, Some(*path), "Auxiliary path:")
            {
                *path = new;
                changed = true;
            }
        }
        PipeOrientation::Binormal { x, y, z } => {
            for (value, label) in [
                (x, ("Binormal X:", "binormal_x")),
                (y, ("Binormal Y:", "binormal_y")),
                (z, ("Binormal Z:", "binormal_z")),
            ] {
                changed |= number_drag(f, fx, value, label);
            }
        }
        PipeOrientation::SurfaceNormal { support } | PipeOrientation::FaceNormal { support } => {
            f.flow("Support face", true, |f| {
                match support {
                    Some(face) => mono_value(f, &coords(face.point), true),
                    None => mono_value(f, "(none)", false),
                }
                let picked = ctx
                    .selected_face_in(body)
                    .filter(|_| ctx.selected_body_id.is_none_or(|id| id == body.0));
                if use_button(
                    f,
                    "Use selected support face",
                    picked.is_some(),
                    "Pick a face of this body's solid before the pipe",
                ) && let Some(face) = picked
                {
                    *support = Some(FacePick::of(face));
                    changed = true;
                }
            });
            if support.is_none() {
                f.note(
                    NoteKind::Info,
                    None,
                    "Pick a support face on the solid before this pipe",
                );
            }
        }
        PipeOrientation::Standard | PipeOrientation::Frenet | PipeOrientation::Fixed => {}
    }
    changed
}
