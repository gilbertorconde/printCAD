//! Joint-row indicators use the same evaluated anchors, limits and local
//! degrees of freedom as the solver and the joint settings.
use crate::{AssemblyWorkbench, Drive, Joint, JointKind, Motion, Rigid, Task, solve};
use core_document::{
    ScreenSpaceLabel as Label, ScreenSpaceMark as Mark, ScreenSpaceOverlay as Line, ViewportOutput,
    WorkbenchRuntimeContext as Context,
};
use glam::{DVec3, Vec2};
use std::fmt::Write;

type Ink = [f32; 3];
fn project(ctx: &Context, p: DVec3) -> Option<Vec2> {
    let (x, y) = ctx.world_to_viewport(p.as_vec3().to_array())?;
    let point = Vec2::new(x, y);
    point.is_finite().then_some(point)
}
fn stroke(out: &mut ViewportOutput, a: Vec2, b: Vec2, color: Ink) {
    out.overlays
        .push(Line::new(a.to_array(), b.to_array(), color, 2.));
}
fn tip(out: &mut ViewportOutput, point: Vec2, forward: Vec2, color: Ink, stop: bool) {
    let Some(d) = forward.try_normalize() else {
        return;
    };
    let side = d.perp() * 4.;
    if stop {
        stroke(out, point - side, point + side, color);
    } else {
        for wing in [side, -side] {
            stroke(out, point, point - d * 8. + wing, color);
        }
    }
}

fn draw_motion(ctx: &Context, out: &mut ViewportOutput, p: DVec3, motion: &Motion) {
    let color = ctx.sketch_palette.constraint;
    match *motion {
        Motion::Slide {
            direction,
            at_limit,
        } => {
            let Some(origin) = project(ctx, p) else {
                return;
            };
            let Some(unit) = project(ctx, p + DVec3::from_array(direction)) else {
                return;
            };
            let Some(d) = (unit - origin).try_normalize() else {
                out.marks
                    .push(Mark::crosshair(origin.to_array(), 12., color));
                return;
            };
            let extent = d * 42.;
            stroke(out, origin - extent, origin + extent, color);
            for end in [extent, -extent] {
                tip(out, origin + end, end, color, at_limit);
            }
        }
        Motion::Turn {
            axis,
            through,
            at_limit,
        } => {
            let axis = DVec3::from_array(axis).normalize_or_zero();
            if axis == DVec3::ZERO {
                return;
            }
            let through = DVec3::from_array(through);
            let centre = through + axis * (p - through).dot(axis);
            let Some(o) = project(ctx, centre) else {
                return;
            };
            let (a, b) = axis.any_orthonormal_pair();
            let (Some(u), Some(v)) = (project(ctx, centre + a), project(ctx, centre + b)) else {
                return;
            };
            let (u, v) = (u - o, v - o);
            let k = 32. / u.length().max(v.length()).max(1e-6);
            let point = |i: usize| {
                let (s, c) = (i as f32 * std::f32::consts::FRAC_PI_2 / 10.).sin_cos();
                o + (u * c + v * s) * k
            };
            for i in 0..30 {
                stroke(out, point(i), point(i + 1), color);
            }
            tip(out, point(30), point(30) - point(29), color, at_limit);
            tip(out, point(0), point(0) - point(1), color, at_limit);
        }
    }
}

fn travel(joint: &Joint, moving: &Rigid, fixed: &Rigid) -> String {
    let mut text = String::new();
    let mut add = |drive: Drive, now: f64, angle: bool| {
        let unit = if angle { "°" } else { " mm" };
        if let Some([lo, hi]) = drive.limits {
            let _ = write!(text, " · {now:.2}{unit} [{lo}…{hi}]");
            if drive.to.is_none() && drive.at_limit(now, angle, solve::AT_LIMIT) {
                text.push_str(" At limit");
            }
        }
        if let Some(value) = drive.to {
            let _ = write!(text, " · Drive {value}{unit}");
        }
    };
    let f = &joint.feature;
    match f.kind {
        JointKind::Hinge { drive, .. } | JointKind::Slider { drive, .. } => {
            if let Some(now) = f.travel(moving, fixed) {
                add(drive, now, matches!(f.kind, JointKind::Hinge { .. }));
            }
        }
        JointKind::Align { turn, slide, .. } => {
            if let Some((angle, mm)) = f.align_travel(moving, fixed) {
                add(turn, angle, true);
                add(slide, mm, false);
            }
        }
        _ => {}
    }
    text
}

fn locks(locked: [bool; 6]) -> String {
    let mut text = String::new();
    for (name, axes) in [("T", &locked[3..]), ("R", &locked[..3])] {
        if axes.iter().any(|v| *v) {
            if text.is_empty() {
                text.push_str("Locked");
            }
            let _ = write!(text, " {name}:");
            for (axis, held) in ['X', 'Y', 'Z'].into_iter().zip(axes) {
                if *held {
                    text.push(axis);
                }
            }
        }
    }
    text
}

impl AssemblyWorkbench {
    pub(crate) fn draw_diagnostics(&self, ctx: &Context, out: &mut ViewportOutput) {
        let active = match &self.tab.task {
            Some(Task::Joint { id, .. } | Task::Coupling { id, .. }) => Some(*id),
            Some(_) => return,
            None => {
                Self::selected_joint(ctx).or_else(|| Self::selected_of(ctx, crate::COUPLING_KIND))
            }
        };
        if ctx.view_proj.is_none() || (active.is_none() && ctx.selected_features.is_empty()) {
            return;
        }
        let doc = &*ctx.document;
        let selected = |id| active == Some(id) || ctx.selected_features.contains(&id);
        let all = solve::usable(doc);
        let freedom = self.freedom_now(ctx);
        let unmet = self.unmet_now(ctx);
        let redundant = self.redundant_now(ctx);
        let mut used: Vec<(f32, f32, f32, f32)> = Vec::new();
        let mut shown = Vec::new();
        let mut draw = |joint: &Joint, id: core_document::FeatureId, name: &str| {
            let f = &joint.feature;
            let moving: Rigid = doc.body_placement(joint.body).into();
            let fixed: Rigid = doc.body_placement(f.other_body).into();
            let ground = f.kind == JointKind::Ground;
            let (start, end) = if ground {
                let centre =
                    crate::exploded::centre(doc, joint.body, &doc.body_placement(joint.body))
                        .map(|v| glam::Vec3::from_array(v).as_dvec3())
                        .unwrap_or(moving.translation);
                (centre, centre)
            } else {
                (f.moving.placed(&moving).0, f.fixed.placed(&fixed).0)
            };
            let Some(origin) = project(ctx, start).or_else(|| project(ctx, end)) else {
                return;
            };
            let conflict = unmet.iter().any(|(key, _)| *key == id);
            let extra = redundant.iter().any(|(key, _)| *key == id);
            let color = if conflict {
                ctx.sketch_palette.conflict
            } else if extra {
                ctx.sketch_palette.reference
            } else {
                ctx.sketch_palette.selected
            };
            if let Some((mut lines, dots)) = Self::joint_drawing(ctx, joint) {
                for line in &mut lines {
                    line.color = color;
                }
                out.overlays.extend(lines);
                out.marks
                    .extend(dots.into_iter().map(|p| Mark::dot(p, 4., color)));
            } else {
                out.marks
                    .push(Mark::crosshair(origin.to_array(), 13., color));
            }
            let state = if conflict {
                " · Conflict"
            } else if extra {
                " · Redundant"
            } else {
                ""
            };
            let mut rows = vec![format!("{name}{state}{}", travel(joint, &moving, &fixed))];
            for (body, p) in [(joint.body, start), (f.other_body, end)] {
                if body == crate::WORLD || shown.contains(&body) {
                    continue;
                }
                let Some(b) = doc.body(body) else { continue };
                let grounded = all
                    .iter()
                    .any(|j| j.body == body && j.feature.kind == JointKind::Ground);
                let degrees = freedom.iter().find(|d| d.body == body);
                if !grounded && degrees.is_none() {
                    continue;
                }
                shown.push(body);
                let locked = degrees.map_or([true; 6], |d| d.locked);
                let motions = degrees.map_or(&[][..], |d| d.motions.as_slice());
                let mut info = if grounded {
                    "Grounded".to_string()
                } else {
                    motions
                        .iter()
                        .map(Motion::describe)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let held = locks(locked);
                if !held.is_empty() {
                    if !info.is_empty() {
                        info.push_str(" · ");
                    }
                    info.push_str(&held);
                }
                rows.push(format!("{}: {info}", b.name));
                for motion in motions {
                    draw_motion(ctx, out, p, motion);
                }
                if ground {
                    break;
                }
            }
            let height = rows.len() as f32 * 19.;
            let width =
                rows.iter().map(|s| s.chars().count()).max().unwrap_or(0) as f32 * 6.5 + 18.;
            let (w, h) = (ctx.viewport.2 as f32, ctx.viewport.3 as f32);
            let margin = (width * 0.5).min(w * 0.5);
            let x = origin.x.clamp(margin, (w - margin).max(margin));
            let mut y = (origin.y - 48. - height).clamp(12., (h - height).max(12.));
            for &(px, py, pw, ph) in &used {
                if f32::abs(x - px) < (width + pw) * 0.5 && y < py + ph && y + height > py {
                    y = py + ph + 4.;
                }
            }
            if y + height > h {
                y = (origin.y + 52.).min((h - height).max(12.));
            }
            used.push((x, y, width, height));
            out.overlays.push(
                Line::new(origin.to_array(), [x, y + height - 19.], color, 1.).with_alpha(0.65),
            );
            for (i, row) in rows.into_iter().enumerate() {
                out.labels
                    .push(Label::new([x, y + 19. * i as f32], row, color, 11.).pill());
            }
        };
        for joint in &all {
            if selected(joint.id)
                && doc
                    .get_feature_meta(joint.id)
                    .is_some_and(|n| n.workbench_id.as_str() == crate::JOINT_KIND)
            {
                draw(joint, joint.id, &joint.name);
            }
        }
        if active
            .into_iter()
            .chain(ctx.selected_features.iter().copied())
            .any(|id| {
                doc.get_feature_meta(id)
                    .is_some_and(|n| n.workbench_id.as_str() == crate::COUPLING_KIND)
            })
        {
            for link in crate::coupling::links(doc, &all, &solve::rigid_placements(doc)) {
                if selected(link.id) {
                    for j in [&link.driver, &link.driven] {
                        draw(j, link.id, &format!("{} · {}", link.name, j.name));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Anchor, BenchTools,
        test_support::{context, hinge, joint},
        tests::scene,
    };
    use core_document::{BodyPlacement, Document, FeatureId};
    fn view(wb: &AssemblyWorkbench, doc: &mut Document, id: FeatureId) -> ViewportOutput {
        let mut ctx = context(doc);
        ctx.selected_features = vec![id];
        ctx.view_proj = Some(glam::Mat4::from_scale(glam::Vec3::splat(0.01)).to_cols_array_2d());
        wb.viewport(&ctx)
    }
    fn axis() -> Anchor {
        Anchor::Axis {
            point: [0.; 3],
            direction: [1., 0., 0.],
        }
    }
    #[test]
    fn a_slider_at_its_stop_shows_the_remaining_axis_until_a_drive_locks_it() {
        let (mut doc, base, part) = scene();
        doc.set_body_placement(part, BodyPlacement::default());
        let kind = JointKind::Slider {
            turn: glam::DQuat::IDENTITY.to_array(),
            drive: Drive {
                to: None,
                limits: Some([0., 20.]),
            },
        };
        let id = doc
            .add_feature_in_body(
                joint(kind, axis(), base, axis()),
                "Runner".into(),
                Some(part),
            )
            .unwrap();
        let wb = AssemblyWorkbench::default();
        let first = view(&wb, &mut doc, id);
        assert!(
            first
                .labels
                .iter()
                .any(|l| l.text.contains("Runner") && l.text.contains("At limit"))
        );
        assert!(first.labels.iter().any(|l| l.text.contains("T:YZ R:XYZ")));
        assert!(
            first
                .overlays
                .iter()
                .any(|l| (l.start[0] - l.end[0]).abs() > 80.
                    && l.start[1] == l.end[1]
                    && l.dash.is_none())
        );
        doc.set_body_placement(
            part,
            BodyPlacement::new(glam::Quat::IDENTITY, glam::Vec3::X * 10.),
        );
        let middle = view(&wb, &mut doc, id);
        assert!(middle.labels.iter().any(|l| l.text.contains("10.00 mm")));
        assert!(!middle.labels.iter().any(|l| l.text.contains("At limit")));
        let driven = JointKind::Slider {
            turn: glam::DQuat::IDENTITY.to_array(),
            drive: Drive {
                to: Some(10.),
                limits: None,
            },
        };
        doc.add_feature_in_body(
            joint(driven, axis(), base, axis()),
            "Drive".into(),
            Some(part),
        )
        .unwrap();
        let held = view(&wb, &mut doc, id);
        assert!(held.labels.iter().any(|l| l.text.contains("T:XYZ R:XYZ")));
        assert!(
            held.labels
                .iter()
                .any(|l| l.text.contains("Runner · Redundant"))
        );
    }
    #[test]
    fn a_hinge_arc_is_projected_about_the_pin_and_an_unmet_row_is_named() {
        let (mut doc, base, part) = scene();
        doc.set_body_placement(part, BodyPlacement::default());
        let pin = Anchor::Axis {
            point: [0.; 3],
            direction: [0., 0., 1.],
        };
        let id = doc
            .add_feature_in_body(
                joint(hinge(0.), pin, base, pin),
                "Knuckle".into(),
                Some(part),
            )
            .unwrap();
        let wb = AssemblyWorkbench::default();
        let held = view(&wb, &mut doc, id);
        assert!(
            held.labels
                .iter()
                .any(|l| l.text.contains("R:XY") && l.text.contains("turn about Z"))
        );
        let centre = Vec2::new(400., 300.);
        for sign in [-1., 1.] {
            assert!(held.overlays.iter().any(|line| {
                (Vec2::from_array(line.start) - (centre + Vec2::X * 32. * sign)).length() < 0.1
            }));
        }
        doc.set_body_placement(
            part,
            BodyPlacement::new(glam::Quat::IDENTITY, glam::Vec3::X * 5.),
        );
        let apart = view(&wb, &mut doc, id);
        assert!(
            apart
                .labels
                .iter()
                .any(|l| l.text.contains("Knuckle · Conflict"))
        );
        assert!(!held.labels.iter().any(|l| l.text.contains("Conflict")));
    }
}
