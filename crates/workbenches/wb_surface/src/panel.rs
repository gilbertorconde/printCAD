//! The task panels of the Surface bench, declared as widgets and drawn by
//! `bench_panel` as a package's panel is, and its Preferences
//! page.
//!
//! A step's inputs are lists: each row names a sketch or an edge, with a
//! cross to take it out; "Add the selection" takes what is selected now
//! (a sketch in the tree, edges and faces in the view; a list of curves or
//! edges takes a face's edges). Every edit writes the step at once and it
//! builds again.
//!
//! One walk serves both ends of a panel: a [`Form`] without an event lists
//! the widgets, and with one applies it to the values the walk passes, so
//! what is drawn and what a change does read the same code
//! (`bench_api::panel::Form`, which every bench's panels share).

use bench_api::panel;
use bench_api::{
    ButtonStyle, Caption, Cells, Check, Fill, Flow, GapSize, NoteKind, PanelEvent, Quantity,
    Select, Stack, Swatch, Swatches, Tone, Widget,
};
use core_document::Document;
use kernel_api::{Continuity, GuideCondition, LoftEnd};

use crate::feature::{Axis, CurveRef, Direction, EdgePick, FacePick, PlaneRef, SurfaceFeature};

/// What is selected now: curves and faces a step could take, and the
/// edges round the faces.
pub type Selection = (Vec<CurveRef>, Vec<FacePick>, Vec<CurveRef>);

/// One walk over a panel through `bench_api::panel::Form`: the widgets it
/// lists, and with an event, that event applied to the values it walks.
/// This wrapper keeps the Surface look: each field's label at the row's
/// start and its control at the end.
pub struct Form<'e> {
    form: panel::Form<'e>,
}

impl<'e> Form<'e> {
    pub fn new(event: Option<&'e PanelEvent>) -> Self {
        Self {
            form: panel::Form::new(event),
        }
    }

    /// The widgets, at the theme's close spacing.
    pub fn widgets(self) -> Vec<Widget> {
        vec![
            Stack {
                children: self.form.finish(),
                tight: true,
                ..Default::default()
            }
            .into(),
        ]
    }

    /// Whether the event changed a value.
    pub fn changed(&self) -> bool {
        self.form.changed()
    }

    fn push(&mut self, widget: impl Into<Widget>) {
        self.form.push(widget);
    }

    fn gap(&mut self) {
        self.push(bench_api::Gap {
            size: GapSize::Small,
        });
    }

    fn note(&mut self, kind: NoteKind, title: &str, text: &str) {
        self.push(Widget::Note {
            kind,
            title: Some(title.into()),
            text: text.into(),
        });
    }

    /// Dim small words, then a little room.
    fn hint(&mut self, text: &str) {
        self.push(Caption {
            text: text.into(),
            tone: Tone::Muted,
            small: true,
            ..Default::default()
        });
        self.gap();
    }

    /// `start` at the row's start and `end` at its end.
    fn row(&mut self, start: Vec<Widget>, end: Vec<Widget>) {
        let mut children = start;
        children.push(
            Fill {
                child: Box::new(Stack::default().into()),
            }
            .into(),
        );
        children.extend(end);
        self.push(Flow {
            children,
            no_wrap: true,
            ..Default::default()
        });
    }

    /// A field's label at the row's start, its control at the end.
    fn field(&mut self, label: &str, control: Widget) {
        let label = Caption {
            text: label.into(),
            ..Default::default()
        };
        self.row(vec![label.into()], vec![control]);
    }

    /// A number at the row's end, as `shape` says it; whether it changed.
    fn number(&mut self, label: &str, value: &mut f64, shape: Quantity) -> bool {
        let bound = self.form.number(label, value, shape);
        self.field(label, bound.widget.into());
        bound.set
    }

    fn length(&mut self, label: &str, value: &mut f32) -> bool {
        let mut v = f64::from(*value);
        let changed = self.number(label, &mut v, Quantity::default());
        if changed {
            *value = v as f32;
        }
        changed
    }

    fn check(&mut self, text: &str, on: &mut bool) -> bool {
        let shape = Check {
            text: text.into(),
            ..Default::default()
        };
        let bound = self.form.check(text, on, shape);
        self.form.put(bound)
    }

    /// One of `options` at the row's end; whether the choice changed.
    fn select<T: PartialEq + Copy>(
        &mut self,
        label: &str,
        value: &mut T,
        options: &[(T, &str)],
    ) -> bool {
        // A value none of the options names (set by a script) shows none.
        let shape = Select {
            selected: options.len(),
            ..Default::default()
        };
        let bound = self.form.choose(label, value, options, shape);
        self.field(label, bound.widget.into());
        bound.set
    }

    /// The required count, current choices and available edits for one input.
    fn list<T: Copy + PartialEq>(
        &mut self,
        minimum: usize,
        title: &str,
        items: &mut Vec<T>,
        selection: &[T],
        name: impl Fn(&T) -> String,
    ) -> bool {
        let key = self.form.id(title);
        let add = format!("{key}:add");
        let fresh: Vec<T> = selection
            .iter()
            .filter(|s| !items.contains(s))
            .copied()
            .collect();
        let mut changed = false;
        if self.form.pressed(&add) && !fresh.is_empty() {
            items.extend_from_slice(&fresh);
            changed = true;
        }
        let button = Widget::Button {
            id: add,
            label: "Add the selection".into(),
            style: ButtonStyle::Small,
            enabled: !fresh.is_empty(),
        };
        let button = if fresh.is_empty() {
            Widget::Hinted {
                hint: "Select a sketch in the tree, or edges or a face in the view".into(),
                widget: Box::new(button),
            }
        } else {
            button
        };
        let heading = Caption {
            text: title.into(),
            medium: true,
            primary: true,
            ..Default::default()
        };
        self.row(vec![heading.into()], vec![button]);
        if items.is_empty() {
            self.hint("Nothing picked yet.");
        }
        let replacement = if !changed && fresh.len() == 1 {
            fresh.first().copied()
        } else {
            None
        };
        let status = if minimum == 0 {
            format!("Optional · {} supplied", items.len())
        } else if items.len() < minimum {
            format!(
                "Required · {} of {minimum} · pick {} more",
                items.len(),
                minimum - items.len()
            )
        } else {
            format!("Required · {} supplied", items.len())
        };
        self.push(panel::caption(
            &status,
            if items.len() < minimum {
                Tone::Warning
            } else {
                Tone::Muted
            },
            true,
        ));
        if let Some(value) = replacement {
            let verb = if items.is_empty() {
                "Ready to add"
            } else {
                "Add or replace with"
            };
            self.push(panel::caption(
                &format!("{verb}: {}", name(&value)),
                Tone::Good,
                true,
            ));
        }
        changed |= self.form.ordered_picks(&key, items, 0, replacement, name);
        self.gap();
        if changed {
            self.form.mark_changed();
        }
        changed
    }
}

/// Walk the step's editor.
pub fn editor(
    form: &mut Form,
    document: &Document,
    error: Option<&str>,
    feature: &mut SurfaceFeature,
    selection: Option<Selection>,
) {
    let (picked, faces, outline) = selection.unwrap_or_default();
    // A list of curves or edges takes a picked face's edges too.
    let mut around = picked.clone();
    around.extend(outline.into_iter().filter(|c| !picked.contains(c)));
    if let Some(waits) = feature.kind().waits {
        form.note(
            NoteKind::Warning,
            "Waits on the geometry kernel",
            &format!("{waits}. The step keeps its settings and builds once the kernel can."),
        );
    }
    if let Some(error) = error {
        form.note(NoteKind::Error, "Does not build", error);
    }
    form.gap();
    let curve = |c: &CurveRef| curve_name(document, c);
    match feature {
        SurfaceFeature::Extrude {
            curves,
            direction,
            length,
            symmetric,
            reversed,
        } => {
            form.list(1, "Curves", curves, &around, curve);
            form.length("Length", length);
            direction_row(form, direction);
            form.check("Both ways, half each", symmetric);
            form.check("Reversed", reversed);
        }
        SurfaceFeature::Revolve {
            curves,
            axis,
            angle_deg,
        } => {
            form.list(1, "Curves", curves, &around, curve);
            axis_row(form, axis);
            let mut angle = f64::from(*angle_deg);
            let degrees = Quantity {
                dim: bench_api::Dim::Angle,
                speed: Some(0.5),
                min: Some(0.1),
                max: Some(360.0),
                ..Default::default()
            };
            if form.number("Angle", &mut angle, degrees) {
                *angle_deg = angle as f32;
            }
        }
        SurfaceFeature::PlanarFill { curves } => {
            form.hint("Closed loops in one plane; a loop inside another is a hole.");
            form.list(1, "Loops", curves, &around, curve);
        }
        SurfaceFeature::Fill {
            boundary,
            continuity,
        } => {
            form.hint(
                "Curves meeting end to end round the hole: four today. Pick edges of the \
                 body's sheets to fill between them.",
            );
            form.list(1, "Boundary", boundary, &around, curve);
            continuity_row(form, continuity);
        }
        SurfaceFeature::Ruled { first, second } => {
            one(form, "First curve", first, &first_of(&picked), curve);
            one(form, "Second curve", second, &first_of(&picked), curve);
        }
        SurfaceFeature::Loft {
            sections,
            closed,
            guides,
            start,
            end,
            first_guide,
            last_guide,
        } => {
            form.hint("One curve per section, in the order the surface passes them.");
            form.list(2, "Sections", sections, &picked, curve);
            form.hint(
                "Guides shape the surface between the sections: each crosses every \
                 section once, in order. A guided loft is one face, through sections of \
                 one curve each, and does not close.",
            );
            form.list(0, "Guides", guides, &picked, curve);
            form.check("Closed back to the first", closed);
            // End conditions shape a loft that does not close; set ones
            // stay in view to be cleared.
            if !*closed || !start.is_free() || !end.is_free() {
                form.hint(
                    "How the surface leaves its first section and arrives at its last: \
                     free, square to the section's plane, along a direction, or tangent \
                     to a face the section lies on the edge of, a strength of 1 a slope \
                     as long as the loft. With guides the strength stays 1, the guides \
                     setting the pace. Not with Closed.",
                );
                loft_end_rows(form, "Start", start, &faces);
                loft_end_rows(form, "End", end, &faces);
            }
            // Conditions along the side guides shape a guided loft; set
            // ones stay in view to be cleared.
            if !guides.is_empty() || !first_guide.is_free() || !last_guide.is_free() {
                form.hint(
                    "How the surface meets a face along its first guide (through every \
                     section's first point) and its last: tangent to the face, or curving \
                     on as it does, the face's edge holding the guide. Sections open, and \
                     both ends free.",
                );
                guide_condition_rows(form, "First guide", first_guide, &faces);
                guide_condition_rows(form, "Last guide", last_guide, &faces);
            }
        }
        SurfaceFeature::Sweep {
            profile,
            path,
            second_rail,
            start,
            end,
        } => {
            form.list(1, "Profile", profile, &picked, curve);
            form.list(1, "Path", path, &picked, curve);
            form.hint(
                "With a second rail, the profile runs from the path's start to the \
                 rail's and rides both, scaled to the width between them.",
            );
            form.list(0, "Second rail", second_rail, &picked, curve);
            // End conditions shape a sweep along one path; set ones stay in
            // view to be cleared.
            if second_rail.is_empty() || !start.is_free() || !end.is_free() {
                form.hint(
                    "How the surface leaves the profile and arrives at its far copy: free, \
                     square to the profile, along a direction, or tangent to a face the \
                     profile lies on the edge of. The strength is the share of the path \
                     the surface takes to run into the plain sweep. Not with a second rail.",
                );
                loft_end_rows(form, "Start", start, &faces);
                loft_end_rows(form, "End", end, &faces);
            }
        }
        SurfaceFeature::Offset { faces: f, distance } => {
            form.list(1, "Faces", f, &faces, face_name);
            form.length("Distance", distance);
        }
        SurfaceFeature::Extend {
            edges,
            length,
            continuity,
        } => {
            form.list(1, "Edges", edges, &edges_of(&around), edge_name);
            form.length("Length", length);
            continuity_row(form, continuity);
        }
        SurfaceFeature::Blend {
            first,
            second,
            continuity,
        } => {
            let one_edge: Vec<EdgePick> = edges_of(&picked).into_iter().take(1).collect();
            one(form, "First edge", first, &one_edge, edge_name);
            one(form, "Second edge", second, &one_edge, edge_name);
            continuity_row(form, continuity);
        }
        SurfaceFeature::Split { faces: f, curves } => {
            form.list(1, "Faces", f, &faces, face_name);
            form.list(1, "Cut along", curves, &picked, curve);
        }
        SurfaceFeature::Sew { gap } => {
            form.hint(
                "Joins the body's surfaces where their edges meet. A shell that closes \
                 becomes a solid.",
            );
            let mut v = f64::from(*gap);
            let shape = Quantity {
                min: Some(0.0),
                max: Some(5.0),
                ..Default::default()
            };
            if form.number("Close gaps up to", &mut v, shape) {
                *gap = v as f32;
            }
        }
        SurfaceFeature::Fillet { edges, radius } => {
            form.hint("Edges where two faces of the body's surfaces meet.");
            form.list(1, "Edges", edges, &edges_of(&around), edge_name);
            form.length("Radius", radius);
        }
        SurfaceFeature::FilletFaces {
            first,
            second,
            radius,
            flip_first,
            flip_second,
        } => {
            form.hint(
                "Two faces that share no edge, such as two separate surfaces. The round \
                 rolls on the side each face's normal points to; flip a face to roll it on \
                 the other.",
            );
            one(form, "First face", first, &first_of(&faces), face_name);
            form.check("Round on its other side", flip_first);
            // The second slot offers the face picked last.
            let last: Vec<FacePick> = faces.iter().rev().take(1).copied().collect();
            one(form, "Second face", second, &last, face_name);
            form.check("Round on its other side", flip_second);
            form.length("Radius", radius);
        }
        SurfaceFeature::Thicken {
            thickness,
            both_sides,
        } => {
            form.length("Thickness", thickness);
            form.check("Both sides, half each", both_sides);
        }
        SurfaceFeature::Trim {
            plane,
            offset,
            flip,
        } => {
            plane_row(form, plane);
            form.length("Offset", offset);
            form.check("Keep the other side", flip);
        }
        SurfaceFeature::Mirror { plane, offset } => {
            plane_row(form, plane);
            form.length("Offset", offset);
        }
        SurfaceFeature::TrimScan {
            tolerance, share, ..
        } => {
            form.hint(
                "The body's surfaces are cut where they cross, and each face kept where enough \
                 of it lies on the scan; what is kept is sewn, a closed shell a solid.",
            );
            let mut near = tolerance.unwrap_or(0.0);
            if form.length("Within (0: from the fits)", &mut near) {
                *tolerance = (near > 0.0).then_some(near);
            }
            let mut percent = f64::from(*share) * 100.0;
            if form.number("Of its area", &mut percent, percent_of(1.0, 100.0)) {
                *share = (percent / 100.0) as f32;
            }
        }
        SurfaceFeature::FitNetwork {
            curves,
            polylines,
            patches,
            chained,
            tolerance,
            ..
        } => {
            form.hint(&format!(
                "{} patches over {} curves, fitted to the scan together: they meet \
                 across every curve without a gap, tangent unless it is a crease.",
                patches.len() + chained.len(),
                curves.len() + polylines.len()
            ));
            form.length("Tolerance", tolerance);
        }
        SurfaceFeature::FitScanFree {
            points, tolerance, ..
        } => {
            form.hint(&format!(
                "A B-spline fitted to {} points of the scan, refined until it keeps within \
                 the tolerance of them or only noise is left.",
                points.len()
            ));
            form.length("Tolerance", tolerance);
        }
        SurfaceFeature::FitScan { sigma, extend, .. } => {
            form.hint(&format!(
                "Fitted to the scan's points within {sigma:.3} mm RMS; it reaches past them \
                 by the share below, so neighbouring fits cross and can be trimmed."
            ));
            let mut share = f64::from(*extend) * 100.0;
            if form.number("Extend", &mut share, percent_of(0.0, 200.0)) {
                *extend = (share / 100.0) as f32;
            }
        }
    }
}

/// A share in percent, from `min` to `max`.
fn percent_of(min: f64, max: f64) -> Quantity {
    Quantity {
        unit: Some("%".into()),
        min: Some(min),
        max: Some(max),
        ..Default::default()
    }
}

/// The first of `picked`, as a single slot offers it.
fn first_of<T: Copy>(picked: &[T]) -> Vec<T> {
    picked.iter().take(1).copied().collect()
}

/// A single slot as a list of one, filled from `offered`.
fn one<T: Copy + PartialEq>(
    form: &mut Form,
    title: &str,
    slot: &mut Option<T>,
    offered: &[T],
    name: impl Fn(&T) -> String,
) {
    let mut items: Vec<T> = slot.iter().copied().collect();
    if form.list(1, title, &mut items, offered, name) {
        *slot = items.last().copied();
    }
}

fn continuity_row(form: &mut Form, continuity: &mut Continuity) {
    form.select(
        "Continuity",
        continuity,
        &[
            (Continuity::G0, "Touching (G0)"),
            (Continuity::G1, "Tangent (G1)"),
            (Continuity::G2, "Curvature (G2)"),
        ],
    );
}

/// How a loft or a sweep meets its first (`which` "Start") or last
/// ("End") section, and the strength, direction or face the condition
/// takes; a tangent or curvature face is offered from the faces picked, the first.
fn loft_end_rows(form: &mut Form, which: &str, end: &mut LoftEnd, faces: &[FacePick]) {
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Free,
        Normal,
        Direction,
        Tangent,
        Curvature,
    }
    let mut kind = match end {
        LoftEnd::Free => Kind::Free,
        LoftEnd::Normal { .. } => Kind::Normal,
        LoftEnd::Direction { .. } => Kind::Direction,
        LoftEnd::Tangent { .. } => Kind::Tangent,
        LoftEnd::Curvature { .. } => Kind::Curvature,
    };
    let options = [
        (Kind::Free, "Free"),
        (Kind::Normal, "Square to the section"),
        (Kind::Direction, "Along a direction"),
        (Kind::Tangent, "Tangent to a face"),
        (Kind::Curvature, "Curvature from a face"),
    ];
    if form.select(which, &mut kind, &options) {
        *end = match kind {
            Kind::Free => LoftEnd::Free,
            Kind::Normal => LoftEnd::Normal { strength: 1.0 },
            Kind::Direction => LoftEnd::Direction {
                direction: [0.0, 0.0, 1.0],
                strength: 1.0,
            },
            Kind::Tangent => LoftEnd::Tangent {
                face: faces.first().map(probe_of),
                strength: 1.0,
            },
            Kind::Curvature => LoftEnd::Curvature {
                face: faces.first().map(probe_of),
                strength: 1.0,
            },
        };
    }
    match end {
        LoftEnd::Free => {}
        LoftEnd::Normal { strength } => {
            form.number(&format!("{which} strength"), strength, Quantity::default());
        }
        LoftEnd::Direction {
            direction,
            strength,
        } => {
            for (value, axis) in direction.iter_mut().zip(["X", "Y", "Z"]) {
                form.number(
                    &format!("{which} direction {axis}"),
                    value,
                    Quantity::default(),
                );
            }
            form.number(&format!("{which} strength"), strength, Quantity::default());
        }
        LoftEnd::Tangent { face, strength } | LoftEnd::Curvature { face, strength } => {
            let mut slot = face.map(|p| pick_of(&p));
            one(
                form,
                &format!("{which} face"),
                &mut slot,
                &first_of(faces),
                face_name,
            );
            *face = slot.as_ref().map(probe_of);
            form.number(&format!("{which} strength"), strength, Quantity::default());
        }
    }
}

/// The condition a guided loft holds along a side guide (`which`, "First
/// guide" or "Last guide"), and its face, offered from the faces picked.
fn guide_condition_rows(
    form: &mut Form,
    which: &str,
    condition: &mut GuideCondition,
    faces: &[FacePick],
) {
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Free,
        Tangent,
        Curvature,
    }
    let mut kind = match condition {
        GuideCondition::Free => Kind::Free,
        GuideCondition::Tangent { .. } => Kind::Tangent,
        GuideCondition::Curvature { .. } => Kind::Curvature,
    };
    let options = [
        (Kind::Free, "Free"),
        (Kind::Tangent, "Tangent to a face"),
        (Kind::Curvature, "Curvature from a face"),
    ];
    if form.select(which, &mut kind, &options) {
        let face = faces.first().map(probe_of);
        *condition = match kind {
            Kind::Free => GuideCondition::Free,
            Kind::Tangent => GuideCondition::Tangent { face },
            Kind::Curvature => GuideCondition::Curvature { face },
        };
    }
    if let GuideCondition::Tangent { face } | GuideCondition::Curvature { face } = condition {
        let mut slot = face.map(|p| pick_of(&p));
        one(
            form,
            &format!("{which} face"),
            &mut slot,
            &first_of(faces),
            face_name,
        );
        *face = slot.as_ref().map(probe_of);
    }
}

/// A picked face as the kernel's probe finds it.
fn probe_of(pick: &FacePick) -> kernel_api::FaceProbe {
    kernel_api::FaceProbe {
        point: pick.point.map(f64::from),
        normal: pick.normal.map(f64::from),
        name: pick.name,
    }
}

/// A probe's face as the panel lists picks.
fn pick_of(probe: &kernel_api::FaceProbe) -> FacePick {
    FacePick {
        point: probe.point.map(|c| c as f32),
        normal: probe.normal.map(|c| c as f32),
        name: probe.name,
    }
}

fn direction_row(form: &mut Form, direction: &mut Direction) {
    let mut choice = match *direction {
        Direction::Custom(_) => Direction::SketchNormal,
        other => other,
    };
    let custom = matches!(direction, Direction::Custom(_));
    let changed = form.select(
        "Direction",
        &mut choice,
        &[
            (Direction::SketchNormal, "Square to the sketch"),
            (Direction::X, "X"),
            (Direction::Y, "Y"),
            (Direction::Z, "Z"),
        ],
    );
    if changed || !custom {
        *direction = choice;
    }
}

fn axis_row(form: &mut Form, axis: &mut Axis) {
    if matches!(axis, Axis::Custom { .. }) {
        form.hint("A custom axis, set by a script.");
    }
    form.select(
        "Axis",
        axis,
        &[
            (Axis::SketchVertical, "Sketch's vertical"),
            (Axis::SketchHorizontal, "Sketch's horizontal"),
            (Axis::X, "X"),
            (Axis::Y, "Y"),
            (Axis::Z, "Z"),
        ],
    );
}

fn plane_row(form: &mut Form, plane: &mut PlaneRef) {
    if matches!(plane, PlaneRef::Custom { .. }) {
        form.hint("A custom plane, set by a script.");
    }
    form.select(
        "Plane",
        plane,
        &[
            (PlaneRef::YZ, "YZ"),
            (PlaneRef::XZ, "XZ"),
            (PlaneRef::XY, "XY"),
        ],
    );
}

fn curve_name(document: &Document, curve: &CurveRef) -> String {
    match curve {
        CurveRef::Sketch(id) => document
            .get_feature_meta(*id)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "A sketch that is gone".into()),
        CurveRef::Edge(edge) => edge_name(edge),
        CurveRef::BodyEdge { body, edge } => {
            let name = document
                .bodies()
                .iter()
                .find(|b| b.id == *body)
                .map(|b| b.name.clone())
                .unwrap_or_else(|| "a body that is gone".into());
            format!("{} of {name}", edge_name(edge))
        }
    }
}

fn edge_name(edge: &EdgePick) -> String {
    if edge.length > 0.0 {
        format!("Edge, {:.2} mm", edge.length)
    } else {
        "Edge".into()
    }
}

fn face_name(_: &FacePick) -> String {
    "Face".into()
}

/// The edges among `picked`.
fn edges_of(picked: &[CurveRef]) -> Vec<EdgePick> {
    picked
        .iter()
        .filter_map(|c| match c {
            CurveRef::Edge(e) => Some(*e),
            CurveRef::Sketch(_) | CurveRef::BodyEdge { .. } => None,
        })
        .collect()
}

/// A continuity check's findings: how many edges, how many meet tangent,
/// and each edge from the sharpest crease down.
pub fn continuity(
    body: &str,
    joins: &[([f32; 3], kernel_api::EdgeContinuity)],
    tangent_deg: f64,
    apart_mm: f64,
) -> Vec<Widget> {
    let apart = joins.iter().filter(|(_, j)| j.gap > apart_mm).count();
    let tangent = joins
        .iter()
        .filter(|(_, j)| j.gap <= apart_mm && j.angle_deg < tangent_deg)
        .count();
    let mut form = Form::new(None);
    form.hint(&format!(
        "{body}: {} shared edge(s); {tangent} tangent, {} creased, {apart} apart. \
         The view labels each edge.",
        joins.len(),
        joins.len() - tangent - apart,
    ));
    let mut sorted: Vec<&kernel_api::EdgeContinuity> = joins.iter().map(|(_, j)| j).collect();
    sorted.sort_by(|a, b| b.angle_deg.total_cmp(&a.angle_deg));
    let cell = |text: String, primary: bool| -> Widget {
        Caption {
            text,
            small: true,
            mono: true,
            primary,
            ..Default::default()
        }
        .into()
    };
    let mut children: Vec<Widget> = ["Edge at", "Crease", "Gap"]
        .into_iter()
        .map(|title| {
            Caption {
                text: title.into(),
                small: true,
                medium: true,
                ..Default::default()
            }
            .into()
        })
        .collect();
    for join in sorted {
        let [x, y, z] = join.point;
        children.push(cell(format!("{x:.1}, {y:.1}, {z:.1}"), false));
        children.push(cell(format!("{:.2}°", join.angle_deg), true));
        children.push(cell(format!("{:.4} mm", join.gap), true));
    }
    form.push(Cells {
        id: "surface_continuity".into(),
        columns: 3,
        children,
    });
    form.widgets()
}

/// Walk an analysis's settings and, for a curvature map, its legend.
pub fn analysis(
    form: &mut Form,
    body: &str,
    display: &mut crate::analysis::Display,
    range: Option<(f64, f64)>,
    palette: &core_document::SketchPalette,
) {
    use crate::analysis::{Display, Measure, StripeAxis};
    match display {
        Display::Curvature { measure, limit } => {
            let sign = if *measure == Measure::Gaussian {
                "positive on a dome or in a bowl, negative on a saddle, none where a \
                 surface unrolls flat"
            } else {
                "negative where they bulge out, positive in a hollow"
            };
            form.hint(&format!(
                "{body}, painted by how its surfaces bend: {sign}."
            ));
            let options: Vec<(Measure, &str)> =
                Measure::ALL.iter().map(|m| (*m, m.label())).collect();
            form.select("Curvature", measure, &options);
            let mut auto = *limit <= 0.0;
            if form.check("Colour range from the body", &mut auto) {
                *limit = if auto {
                    0.0
                } else {
                    range.map_or(0.1, |(lo, hi)| lo.abs().max(hi.abs()).max(1e-6))
                };
            }
            if !auto {
                let shape = Quantity {
                    unit: Some(measure.unit().into()),
                    min: Some(1e-6),
                    max: Some(1e3),
                    ..Default::default()
                };
                let mut value = f64::from(*limit as f32);
                if form.number("Colours reach", &mut value, shape) {
                    *limit = f64::from(value as f32);
                }
            }
            form.gap();
            let mut legend = Vec::new();
            for (color, text) in [
                (palette.analysis_low, "−"),
                (palette.analysis_mid, "0"),
                (palette.analysis_high, "+"),
            ] {
                let key = Swatch {
                    color: panel::srgb(color),
                    chosen: false,
                };
                legend.push(
                    Swatches {
                        swatches: vec![key],
                        keys: true,
                        ..Default::default()
                    }
                    .into(),
                );
                legend.push(
                    Caption {
                        text: text.into(),
                        small: true,
                        mono: true,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            form.push(Flow {
                children: legend,
                no_wrap: true,
                ..Default::default()
            });
            match range {
                Some((low, high)) => form.hint(&format!(
                    "From {low:.4} to {high:.4} {} over the body.",
                    measure.unit()
                )),
                None => form.hint("The kernel read no curvature of the body."),
            }
        }
        Display::Zebra { stripes, axis } => {
            form.hint(&format!(
                "{body}, striped by the way its surfaces face. A stripe kinks where \
                 faces meet at a crease (G0), bends sharply where they meet tangent \
                 (G1), and runs on smoothly where they bend alike (G2)."
            ));
            let mut count = f64::from(*stripes);
            let shape = Quantity {
                dim: bench_api::Dim::Number,
                min: Some(1.0),
                max: Some(64.0),
                ..Default::default()
            };
            if form.number("Stripes", &mut count, shape) {
                *stripes = count.round().clamp(1.0, 64.0) as u32;
            }
            let options: Vec<(StripeAxis, &str)> =
                StripeAxis::ALL.iter().map(|a| (*a, a.label())).collect();
            form.select("Along", axis, &options);
        }
    }
}

/// The Surface preferences page, declared.
#[cfg(feature = "egui")]
pub fn settings(options: &crate::Options) -> Vec<Widget> {
    vec![Widget::Settings(bench_api::SettingsGroup {
        title: "New surfaces".into(),
        children: vec![Widget::Hinted {
            hint: "Keep the sketches a new surface is built from out of the view".into(),
            widget: Box::new(
                bench_api::Check {
                    id: "hide_used_sketches".into(),
                    text: "Hide the sketch a surface uses".into(),
                    on: options.hide_used_sketches,
                    ..Default::default()
                }
                .into(),
            ),
        }],
    })]
}

/// What a change on the Preferences page sets.
#[cfg(feature = "egui")]
pub fn settings_event(options: &mut crate::Options, event: &PanelEvent) {
    if let PanelEvent::Toggle { id, on } = event
        && id == "hide_used_sketches"
    {
        options.hide_used_sketches = *on;
    }
}
