//! Screen-space overlay generation for the sketch under edit.
//!
//! While a sketch is being edited its geometry is drawn as constant-width
//! 2D lines (crisp at any zoom); the 3D tessellation is used only for
//! sketches *not* being edited. Colors come from the runtime context's
//! sketch palette.

#[cfg(feature = "egui")]
pub(crate) mod freedom;

use std::collections::HashSet;

use core_document::{ScreenSpaceMark, ScreenSpaceOverlay, SketchPalette, WorkbenchRuntimeContext};
use uuid::Uuid;

use crate::appearance::Appearance;
use crate::geom2d;
use crate::geom2d::arc_angles;
use crate::sketch::{GeometryElement, Sketch, SketchPlane, Vec2D};
use crate::snap::SnapTarget;
use crate::tools::{
    self, Similarity, ToolParams, ToolState, arc_slot_shape, polygon_corners, slot_corners,
};

pub(crate) const CIRCLE_SEGMENTS: usize = 48;
const ARC_SEGMENTS: usize = 32;
/// Point marker radius in pixels; centers of circles and arcs draw smaller.
const POINT_RADIUS_PX: f32 = 3.5;
const CENTER_RADIUS_PX: f32 = 3.0;
const AXIS_EXTENT_UNITS: f64 = 1.0e3;
const AXIS_ALPHA: f32 = 0.55;
/// Dash pattern for construction geometry, in viewport pixels (the painter
/// dashes after projection so it is zoom-independent).
const CONSTRUCTION_DASH: (f32, f32) = (5.0, 4.0);
/// Dash pattern for guides: the selection box, transform anchors.
const GUIDE_DASH: (f32, f32) = (6.0, 4.0);
/// An arc's circle past its ends while drawing: short dashes, close set,
/// wider than a hint line so the whole circle reads at a glance.
const ARC_HELPER_DASH: (f32, f32) = (4.0, 3.0);
const ARC_HELPER_WIDTH_PX: f32 = 1.5;
/// The dot at the middle of a snap onto an extension, where the point lands.
const EXTENSION_DOT_PX: f32 = 3.0;
const CROSSHAIR_PX: f32 = 20.0;
/// The ring round a loose end.
const LOOSE_END_PX: f32 = 7.0;

/// Everything the sketch draws in one frame: lines, and point or icon
/// marks on top of them.
#[derive(Debug, Default, Clone)]
pub struct Overlays {
    pub lines: Vec<ScreenSpaceOverlay>,
    pub marks: Vec<ScreenSpaceMark>,
    pub labels: Vec<core_document::ScreenSpaceLabel>,
}

/// How one element draws: color, width and dash pattern.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementStyle {
    pub color: [f32; 3],
    pub thickness: f32,
    pub dash: Option<(f32, f32)>,
}

/// Projects sketch-plane coordinates into viewport-local pixels.
pub struct SketchProjector<'a> {
    ctx: &'a WorkbenchRuntimeContext<'a>,
    plane: SketchPlane,
    /// [`Self::visible_extent`], worked out at its first use.
    extent: std::cell::OnceCell<Option<(Vec2D, Vec2D)>>,
}

impl<'a> SketchProjector<'a> {
    pub fn new(ctx: &'a WorkbenchRuntimeContext<'a>, plane: SketchPlane) -> Self {
        Self {
            ctx,
            plane,
            extent: std::cell::OnceCell::new(),
        }
    }

    pub(super) fn viewport_size(&self) -> glam::Vec2 {
        glam::vec2(self.ctx.viewport.2 as f32, self.ctx.viewport.3 as f32)
    }

    /// Whether anything in the sketch box `lo..hi` can be on screen: it
    /// meets the view's extent, or the view has none.
    fn may_show(&self, lo: Vec2D, hi: Vec2D) -> bool {
        match *self.extent.get_or_init(|| self.visible_extent()) {
            Some((vlo, vhi)) => lo.x <= vhi.x && hi.x >= vlo.x && lo.y <= vhi.y && hi.y >= vlo.y,
            None => true,
        }
    }

    /// Segments a full turn of radius `radius` about `center` takes to
    /// stay within a third of a pixel of the true circle on screen, at
    /// most [`CIRCLE_SEGMENTS`].
    fn turn_segments(&self, center: Vec2D, radius: f64) -> usize {
        const MIN: usize = 12;
        const TOLERANCE_PX: f32 = 0.33;
        let px = |p: Vec2D| self.to_px(p);
        let (Some(c), Some(x), Some(y)) = (
            px(center),
            px(Vec2D::new(center.x + radius, center.y)),
            px(Vec2D::new(center.x, center.y + radius)),
        ) else {
            return CIRCLE_SEGMENTS;
        };
        let r = (x[0] - c[0])
            .hypot(x[1] - c[1])
            .max((y[0] - c[0]).hypot(y[1] - c[1]));
        if r <= TOLERANCE_PX {
            return MIN;
        }
        let step = 2.0 * (1.0 - TOLERANCE_PX / r).acos();
        ((std::f32::consts::TAU / step).ceil() as usize).clamp(MIN, CIRCLE_SEGMENTS)
    }

    pub fn to_world(&self, pos: Vec2D) -> [f64; 3] {
        let x_axis = glam::DVec3::from_array(self.plane.x_axis);
        let y_axis = glam::DVec3::from_array(self.plane.y_axis);
        let origin = glam::DVec3::from_array(self.plane.origin);
        (origin + x_axis * pos.x + y_axis * pos.y).to_array()
    }

    pub fn to_px(&self, pos: Vec2D) -> Option<[f32; 2]> {
        let (x, y) = self
            .ctx
            .world_to_viewport(crate::boundary::narrow3(self.to_world(pos)))?;
        Some([x, y])
    }

    /// Intersect a viewport-local pixel with this sketch's plane.
    pub fn sketch_at(&self, pos: [f32; 2]) -> Option<Vec2D> {
        let world = crate::boundary::ctx_cursor_on_plane(
            self.ctx,
            (pos[0], pos[1]),
            self.plane.origin,
            self.plane.normal,
        )?;
        let rel = glam::DVec3::from_array(world) - glam::DVec3::from_array(self.plane.origin);
        Some(Vec2D::new(
            rel.dot(glam::DVec3::from_array(self.plane.x_axis)),
            rel.dot(glam::DVec3::from_array(self.plane.y_axis)),
        ))
    }

    /// The box in sketch coordinates that holds what the viewport shows of
    /// the plane, a margin around it; `None` when a corner of the view
    /// does not meet the plane (seen edge on, or past its horizon).
    pub fn visible_extent(&self) -> Option<(Vec2D, Vec2D)> {
        let (_, _, w, h) = self.ctx.viewport;
        let (w, h) = (w as f32, h as f32);
        let corners = [[0.0, 0.0], [w, 0.0], [0.0, h], [w, h]]
            .into_iter()
            .map(|c| self.sketch_at(c))
            .collect::<Option<Vec<_>>>()?;
        let (mut lo, mut hi) = (corners[0], corners[0]);
        for c in &corners[1..] {
            lo = Vec2D::new(lo.x.min(c.x), lo.y.min(c.y));
            hi = Vec2D::new(hi.x.max(c.x), hi.y.max(c.y));
        }
        let margin = (hi.x - lo.x).max(hi.y - lo.y) * 0.1;
        Some((
            Vec2D::new(lo.x - margin, lo.y - margin),
            Vec2D::new(hi.x + margin, hi.y + margin),
        ))
    }

    /// Sketch units per screen pixel at the plane origin; used to convert
    /// pixel-based tolerances into sketch units. Falls back to a small
    /// constant when the projection is degenerate.
    pub fn units_per_px(&self) -> f64 {
        let origin = self.to_px(Vec2D::new(0.0, 0.0));
        let unit_x = self.to_px(Vec2D::new(1.0, 0.0));
        match (origin, unit_x) {
            (Some(o), Some(ux)) => {
                let px_per_unit =
                    f64::from(((ux[0] - o[0]).powi(2) + (ux[1] - o[1]).powi(2)).sqrt());
                if px_per_unit > 1e-6 {
                    1.0 / px_per_unit
                } else {
                    0.01
                }
            }
            _ => 0.01,
        }
    }
}

/// Emit one projected segment; the painter applies `dash`.
fn push_segment_px(
    out: &mut Vec<ScreenSpaceOverlay>,
    a: [f32; 2],
    b: [f32; 2],
    color: [f32; 3],
    thickness: f32,
    dash: Option<(f32, f32)>,
) {
    let mut seg = ScreenSpaceOverlay::new(a, b, color, thickness);
    seg.dash = dash;
    out.push(seg);
}

/// A polyline's dash pattern: `true` is the guide dash, `false` solid, and
/// an element style passes its own pattern.
#[derive(Debug, Clone, Copy)]
pub struct Dash(pub Option<(f32, f32)>);

impl From<bool> for Dash {
    fn from(on: bool) -> Self {
        Dash(on.then_some(GUIDE_DASH))
    }
}

impl From<Option<(f32, f32)>> for Dash {
    fn from(dash: Option<(f32, f32)>) -> Self {
        Dash(dash)
    }
}

/// Emit a polyline between sketch points as overlay segments.
fn push_polyline(
    out: &mut Vec<ScreenSpaceOverlay>,
    proj: &SketchProjector,
    pts: impl Iterator<Item = Vec2D>,
    color: [f32; 3],
    thickness: f32,
    dash: impl Into<Dash>,
) {
    out.extend(ScreenSpaceOverlay::polyline(
        pts.map(|p| proj.to_px(p)),
        color,
        thickness,
        dash.into().0,
    ));
}

/// A filled dot at a sketch point.
fn push_point_marker(out: &mut Overlays, proj: &SketchProjector, pos: Vec2D, color: [f32; 3]) {
    push_dot(out, proj, pos, color, POINT_RADIUS_PX);
}

/// How far a node's square reaches from its middle, in pixels.
const NODE_HALF_PX: f32 = 4.0;

/// The picked node's handles, each a thin line from its node.
fn push_handle_lines(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    view: &crate::node_edit::NodeView,
) {
    for (handle, node) in &view.handles {
        let ends = [*handle, *node].map(|id| sketch.point_position(id).and_then(|p| proj.to_px(p)));
        if let [Some(a), Some(b)] = ends {
            out.lines
                .push(ScreenSpaceOverlay::new(a, b, pal.construction, 1.0).with_alpha(0.9));
        }
    }
}

/// A square round each node of the path under node edit, filled in the
/// selection colour on the picked one.
fn push_node_squares(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    view: &crate::node_edit::NodeView,
    selected: &HashSet<Uuid>,
    hovered: Option<Uuid>,
) {
    for (node, picked) in &view.nodes {
        let Some(c) = sketch.point_position(*node).and_then(|p| proj.to_px(p)) else {
            continue;
        };
        let color = if *picked || selected.contains(node) {
            pal.selected
        } else if hovered == Some(*node) {
            pal.preselect
        } else {
            pal.geometry
        };
        let h = NODE_HALF_PX;
        let corners = [[-h, -h], [h, -h], [h, h], [-h, h]].map(|[x, y]| [c[0] + x, c[1] + y]);
        for i in 0..4 {
            out.lines.push(ScreenSpaceOverlay::new(
                corners[i],
                corners[(i + 1) % 4],
                color,
                1.5,
            ));
        }
        if *picked {
            out.marks.push(ScreenSpaceMark::dot(c, h - 1.0, color));
        }
    }
}

fn push_dot(out: &mut Overlays, proj: &SketchProjector, pos: Vec2D, color: [f32; 3], radius: f32) {
    if let Some(px) = proj.to_px(pos) {
        out.marks.push(ScreenSpaceMark::dot(px, radius, color));
    }
}

fn circle_points(center: Vec2D, radius: f64) -> impl Iterator<Item = Vec2D> {
    circle_points_n(center, radius, CIRCLE_SEGMENTS)
}

fn circle_points_n(center: Vec2D, radius: f64, segments: usize) -> impl Iterator<Item = Vec2D> {
    (0..=segments).map(move |i| {
        let a = (i as f64 / segments as f64) * std::f64::consts::TAU;
        Vec2D::new(center.x + radius * a.cos(), center.y + radius * a.sin())
    })
}

fn arc_points(center: Vec2D, start: Vec2D, end: Vec2D) -> impl Iterator<Item = Vec2D> {
    arc_points_n(center, start, end, None)
}

/// An arc's samples: [`ARC_SEGMENTS`] of them, or with `per_turn` that
/// share of a full turn's segments its sweep is.
fn arc_points_n(
    center: Vec2D,
    start: Vec2D,
    end: Vec2D,
    per_turn: Option<usize>,
) -> impl Iterator<Item = Vec2D> {
    let sv = (start - center).to_glam();
    let ev = (end - center).to_glam();
    let radius = sv.length();
    let (start_angle, sweep) = arc_angles(sv, ev);
    let segments = per_turn.map_or(ARC_SEGMENTS, |n| {
        ((n as f64 * sweep.abs() / std::f64::consts::TAU).ceil() as usize).clamp(4, ARC_SEGMENTS)
    });
    (0..=segments).map(move |i| {
        let a = start_angle + sweep * (i as f64 / segments as f64);
        Vec2D::new(center.x + radius * a.cos(), center.y + radius * a.sin())
    })
}

/// Color, width and dashing for one element. Selection and preselection
/// win; external geometry takes its own colour, dashed like construction
/// while it only guides and solid once it counts in the profile;
/// construction geometry is thinner and dashed; everything else takes
/// the fully-constrained color once the sketch has no freedom left, and
/// before that the locked color where `locked` holds it (nothing left free
/// can move it).
pub fn element_style(
    sketch: &Sketch,
    id: Uuid,
    selected: &HashSet<Uuid>,
    hovered: Option<Uuid>,
    locked: &HashSet<Uuid>,
    pal: &SketchPalette,
) -> ElementStyle {
    let (color, thickness, dash) = if selected.contains(&id) {
        (pal.selected, 2.5, None)
    } else if hovered == Some(id) {
        (pal.preselect, 2.0, Some((6., 3.)))
    } else if let Some(source) = sketch.external.get(&id) {
        if source.defining {
            (pal.external, 2.0, None)
        } else {
            (pal.external, 1.5, Some(CONSTRUCTION_DASH))
        }
    } else if sketch.is_construction(id) {
        (pal.construction, 1.5, Some(CONSTRUCTION_DASH))
    } else if sketch.is_fully_constrained {
        (pal.fully_constrained, 2.0, None)
    } else if locked.contains(&id) {
        (pal.locked, 2.0, None)
    } else {
        (pal.geometry, 2.0, None)
    };
    ElementStyle {
        color,
        thickness,
        dash,
    }
}

/// Half the size of a snap marker, in pixels.
const SNAP_MARK_PX: f32 = POINT_RADIUS_PX + 3.0;

/// The cue for where a click will land: a mark shaped for what it snapped
/// to (a square on an endpoint, a ring on a centre, a ringed cross on the
/// origin, an X on a crossing, a triangle on a midpoint, a square corner
/// at a perpendicular's foot, a ring and a touching line at a tangent
/// point, a diamond on a curve or an axis, two strokes for a parallel, an
/// upturned T for a square direction, a ringed dash on an extension), its
/// name above and beside it, and with `hint_lines` its guide: dashed back to the point being drawn
/// from when level or plumb with it, dashed along a parallel or square
/// direction with the line it follows lit, dashed from a line's end out
/// along its extension.
#[allow(clippy::too_many_arguments)]
fn push_snap_marker(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    snap: &crate::snap::Snap,
    from: Option<Vec2D>,
    hint_lines: bool,
) {
    use crate::snap::SnapKind;
    let Some(kind) = snap.kind else {
        return;
    };
    let Some([x, y]) = proj.to_px(snap.pos) else {
        return;
    };
    let color = pal.preselect;
    let h = SNAP_MARK_PX;
    let mut path = |points: &[[f32; 2]]| {
        for pair in points.windows(2) {
            out.lines
                .push(ScreenSpaceOverlay::new(pair[0], pair[1], color, 2.0));
        }
    };
    let ring = |r: f32| -> Vec<[f32; 2]> {
        (0..=24)
            .map(|i| {
                let t = i as f32 / 24.0 * std::f32::consts::TAU;
                [x + r * t.cos(), y + r * t.sin()]
            })
            .collect()
    };
    match kind {
        SnapKind::Endpoint => path(&[
            [x - h, y - h],
            [x + h, y - h],
            [x + h, y + h],
            [x - h, y + h],
            [x - h, y - h],
        ]),
        SnapKind::Center => path(&ring(h)),
        SnapKind::Origin => {
            path(&ring(h));
            path(&[[x - h, y], [x + h, y]]);
            path(&[[x, y - h], [x, y + h]]);
        }
        SnapKind::Intersection => {
            path(&[[x - h, y - h], [x + h, y + h]]);
            path(&[[x - h, y + h], [x + h, y - h]]);
        }
        // Screen y runs down: the apex is above.
        SnapKind::Midpoint => path(&[
            [x, y - h],
            [x + h, y + h * 0.8],
            [x - h, y + h * 0.8],
            [x, y - h],
        ]),
        // A square corner: the foot of a perpendicular.
        SnapKind::Perpendicular => {
            path(&[[x - h, y + h], [x + h, y + h]]);
            path(&[[x, y + h], [x, y - h]]);
            path(&[
                [x, y + h * 0.4],
                [x + h * 0.6, y + h * 0.4],
                [x + h * 0.6, y + h],
            ]);
        }
        // A ring with a line touching its top.
        SnapKind::Tangent => {
            path(&ring(h * 0.7));
            path(&[[x - h * 1.3, y - h * 0.7], [x + h * 1.3, y - h * 0.7]]);
        }
        SnapKind::OnCurve | SnapKind::OnAxis => {
            path(&[[x - h, y], [x, y - h], [x + h, y], [x, y + h], [x - h, y]]);
        }
        SnapKind::Horizontal | SnapKind::Vertical => {}
        SnapKind::Parallel => {
            path(&[[x - h, y + h * 0.7], [x - h * 0.2, y - h * 0.7]]);
            path(&[[x + h * 0.2, y + h * 0.7], [x + h, y - h * 0.7]]);
        }
        SnapKind::PerpendicularTo => {
            path(&[[x - h, y + h], [x + h, y + h]]);
            path(&[[x, y + h], [x, y - h]]);
        }
        SnapKind::OnExtension => {
            path(&ring(h * 0.8));
            path(&[[x - h * 1.4, y], [x + h * 1.4, y]]);
            out.marks
                .push(ScreenSpaceMark::dot([x, y], EXTENSION_DOT_PX, color));
        }
    }
    // A direction carried onto a curve marks the curve too.
    if snap.on.is_some() {
        path(&[[x - h, y], [x, y - h], [x + h, y], [x, y + h], [x - h, y]]);
    }
    if hint_lines {
        push_snap_guide(out, proj, pal, sketch, snap, kind, from, [x, y]);
    }
    // Above the marker; the readout card by the cursor stands aside from
    // it.
    let label_y = y - h - 8.0;
    let label = match snap.on {
        Some(on) => format!("{} · {}", kind.label(), on.label()),
        None => kind.label().to_string(),
    };
    out.labels.push(
        core_document::ScreenSpaceLabel::new([x + h + 30.0, label_y], label, color, 11.0).pill(),
    );
}

/// The rest of each arc's circle, past its ends, as a dashed guide in the
/// snap guides' colour beneath the geometry: where a point snaps on to the
/// arc's continuation.
fn push_arc_helpers(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
) {
    for geom in &sketch.geometry {
        let GeometryElement::Arc(arc) = geom else {
            continue;
        };
        let (Some(c), Some(s), Some(e)) = (
            sketch.point_position(arc.center),
            sketch.point_position(arc.start),
            sketch.point_position(arc.end),
        ) else {
            continue;
        };
        push_polyline(
            &mut out.lines,
            proj,
            arc_points(c, e, s),
            pal.preselect,
            ARC_HELPER_WIDTH_PX,
            Some(ARC_HELPER_DASH),
        );
    }
}

/// How far a parallel or square direction's guide runs past the point
/// drawn from and the point drawn to, in pixels.
const GUIDE_REACH_PX: f32 = 60.0;

/// The dashed guide a snap of `kind` at `at` (pixels) draws, if any.
#[allow(clippy::too_many_arguments)]
fn push_snap_guide(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    snap: &crate::snap::Snap,
    kind: crate::snap::SnapKind,
    from: Option<Vec2D>,
    at: [f32; 2],
) {
    use crate::snap::SnapKind;
    let color = pal.preselect;
    let start = from.and_then(|f| proj.to_px(f));
    let line_ends = snap.curve.and_then(|id| match sketch.get_geometry(id) {
        Some(GeometryElement::Line(l)) => sketch
            .point_position(l.start)
            .zip(sketch.point_position(l.end)),
        _ => None,
    });
    match kind {
        SnapKind::Horizontal | SnapKind::Vertical => {
            if let Some(start) = start {
                push_segment_px(&mut out.lines, start, at, color, 1.0, Some(GUIDE_DASH));
            }
        }
        SnapKind::Parallel | SnapKind::PerpendicularTo => {
            if let Some(start) = start {
                let (a, b) = (glam::Vec2::from(start), glam::Vec2::from(at));
                let u = (b - a).normalize_or_zero() * GUIDE_REACH_PX;
                push_segment_px(
                    &mut out.lines,
                    (a - u).into(),
                    (b + u).into(),
                    color,
                    1.0,
                    Some(GUIDE_DASH),
                );
            }
            if let Some((a, b)) = line_ends
                && let (Some(a), Some(b)) = (proj.to_px(a), proj.to_px(b))
            {
                push_segment_px(&mut out.lines, a, b, color, 2.0, None);
            }
        }
        SnapKind::OnExtension => {
            if let Some(GeometryElement::Arc(arc)) =
                snap.curve.and_then(|id| sketch.get_geometry(id))
                && let (Some(c), Some(s), Some(e)) = (
                    sketch.point_position(arc.center),
                    sketch.point_position(arc.start),
                    sketch.point_position(arc.end),
                )
            {
                // Round the circle from the nearer end to the point.
                let p = snap.pos;
                let (ps, pe) = ((p - s).to_glam().length(), (p - e).to_glam().length());
                let path = if pe <= ps {
                    arc_points(c, e, p)
                } else {
                    arc_points(c, p, s)
                };
                push_polyline(&mut out.lines, proj, path, color, 1.0, true);
            }
            if let Some((a, b)) = line_ends {
                let p = snap.pos;
                let near = if (a - p).to_glam().length() < (b - p).to_glam().length() {
                    a
                } else {
                    b
                };
                if let Some(end) = proj.to_px(near) {
                    push_segment_px(&mut out.lines, end, at, color, 1.0, Some(GUIDE_DASH));
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn push_element(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    geom: &GeometryElement,
    style: ElementStyle,
    centers: &HashSet<Uuid>,
    polygon: bool,
) {
    let ElementStyle {
        color,
        thickness,
        dash,
    } = style;
    let dashed = dash;
    match geom {
        // Centers of circles and arcs draw a little smaller than vertices.
        GeometryElement::Point(p) => {
            let radius = if centers.contains(&p.id) {
                CENTER_RADIUS_PX
            } else {
                POINT_RADIUS_PX
            };
            push_dot(out, proj, p.position, color, radius);
        }
        GeometryElement::Line(l) => {
            if let (Some(a), Some(b)) =
                (sketch.point_position(l.start), sketch.point_position(l.end))
                && proj.may_show(
                    Vec2D::new(a.x.min(b.x), a.y.min(b.y)),
                    Vec2D::new(a.x.max(b.x), a.y.max(b.y)),
                )
            {
                push_polyline(
                    &mut out.lines,
                    proj,
                    [a, b].into_iter(),
                    color,
                    thickness,
                    dashed,
                );
            }
        }
        // Round curves off screen are left out, and those on it take as
        // many segments as their size there needs.
        GeometryElement::Circle(c) => {
            if let Some(center) = sketch.point_position(c.center)
                && let reach = Vec2D::new(c.radius, c.radius)
                && proj.may_show(center - reach, center + reach)
            {
                push_polyline(
                    &mut out.lines,
                    proj,
                    circle_points_n(center, c.radius, proj.turn_segments(center, c.radius)),
                    color,
                    thickness,
                    dashed,
                );
            }
        }
        GeometryElement::Arc(a) => {
            if let (Some(c), Some(s), Some(e)) = (
                sketch.point_position(a.center),
                sketch.point_position(a.start),
                sketch.point_position(a.end),
            ) {
                let radius = (s - c).to_glam().length();
                let reach = Vec2D::new(radius, radius);
                if proj.may_show(c - reach, c + reach) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points_n(c, s, e, Some(proj.turn_segments(c, radius))),
                        color,
                        thickness,
                        dashed,
                    );
                }
            }
        }
        GeometryElement::Ellipse(e) => {
            if let Some(points) = e.points(sketch, CIRCLE_SEGMENTS) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    points.into_iter(),
                    color,
                    thickness,
                    dashed,
                );
            }
        }
        GeometryElement::Conic(c) => {
            if let Some(points) = c.points(sketch, CIRCLE_SEGMENTS) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    points.into_iter(),
                    color,
                    thickness,
                    dashed,
                );
            }
        }
        GeometryElement::BSpline(b) => {
            let ctrl: Option<Vec<Vec2D>> = b
                .control_points
                .iter()
                .map(|id| sketch.point_position(*id))
                .collect();
            if let (Some(ctrl), Some(curve)) = (ctrl, b.polyline(sketch, 64)) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    curve.into_iter(),
                    color,
                    thickness,
                    dashed,
                );
                // Control polygon, while shown: dashed guide-style (visual
                // only).
                if polygon {
                    let mut poly = ctrl.clone();
                    if b.periodic {
                        poly.extend(ctrl.first().copied());
                    }
                    push_polyline(
                        &mut out.lines,
                        proj,
                        poly.into_iter(),
                        pal.construction,
                        1.0,
                        true,
                    );
                }
            }
        }
    }
}

/// The sketch's reference geometry: the two axes and the origin they cross
/// at. Faint until picked: they take constraints like anything else, so
/// selection and hover have to read.
fn push_axes(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    selected: &HashSet<Uuid>,
    hovered: Option<Uuid>,
    look: &Appearance,
) {
    let width = look.axis_width;
    let state = |id: Uuid, base: [f32; 3]| {
        if selected.contains(&id) {
            (pal.selected, width + 1.0, 1.0)
        } else if hovered == Some(id) {
            (pal.preselect, width + 0.5, 1.0)
        } else {
            (base, width, AXIS_ALPHA)
        }
    };
    // Each axis runs across the part of the plane the view shows, so both
    // its ends stay in front of the camera however close or turned it is;
    // a fixed far extent can put one behind it and lose the line.
    let (lo, hi) = proj.visible_extent().unwrap_or((
        Vec2D::new(-AXIS_EXTENT_UNITS, -AXIS_EXTENT_UNITS),
        Vec2D::new(AXIS_EXTENT_UNITS, AXIS_EXTENT_UNITS),
    ));
    let axes = [
        (
            crate::sketch::X_AXIS_ID,
            Vec2D::new(lo.x, 0.0),
            Vec2D::new(hi.x, 0.0),
            pal.axis_x,
            lo.y <= 0.0 && 0.0 <= hi.y,
        ),
        (
            crate::sketch::Y_AXIS_ID,
            Vec2D::new(0.0, lo.y),
            Vec2D::new(0.0, hi.y),
            pal.axis_y,
            lo.x <= 0.0 && 0.0 <= hi.x,
        ),
    ];
    for (id, a, b, base, shown) in axes {
        let picked = selected.contains(&id) || hovered == Some(id);
        if !shown || !(look.origin_lines || picked) {
            continue;
        }
        let (color, thickness, alpha) = state(id, base);
        if let (Some(pa), Some(pb)) = (proj.to_px(a), proj.to_px(b)) {
            let mut line = ScreenSpaceOverlay::new(pa, pb, color, thickness).with_alpha(alpha);
            line.dash = Appearance::dash(look.axis_dashed);
            out.lines.push(line);
        }
    }
    let (color, _, alpha) = state(crate::sketch::ORIGIN_ID, pal.reference);
    if let Some(p) = proj.to_px(Vec2D::new(0.0, 0.0)) {
        let picked = selected.contains(&crate::sketch::ORIGIN_ID)
            || hovered == Some(crate::sketch::ORIGIN_ID);
        out.marks
            .push(ScreenSpaceMark::dot(p, if picked { 4.5 } else { 3.0 }, color).with_alpha(alpha));
    }
}

/// Ghost of every selected element under a similarity transform (previews
/// for the translate/rotate/scale/mirror tools).
fn push_ghost(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    selected: &HashSet<Uuid>,
    xf: &Similarity,
) {
    let pt = |id: Uuid| sketch.point_position(id).map(|p| xf.apply(p));
    for geom in &sketch.geometry {
        if !selected.contains(&geom.id()) {
            continue;
        }
        match geom {
            GeometryElement::Point(p) => {
                push_point_marker(out, proj, xf.apply(p.position), pal.preview);
            }
            GeometryElement::Line(l) => {
                if let (Some(a), Some(b)) = (pt(l.start), pt(l.end)) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        [a, b].into_iter(),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
            }
            GeometryElement::Circle(c) => {
                if let Some(center) = pt(c.center) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        circle_points(center, c.radius * xf.scale_factor()),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
            }
            GeometryElement::Arc(a) => {
                if let (Some(c), Some(s), Some(e)) = (pt(a.center), pt(a.start), pt(a.end)) {
                    // Mirrored arcs read CW: swap the endpoints to draw CCW.
                    let (s, e) = if xf.flips_orientation() {
                        (e, s)
                    } else {
                        (s, e)
                    };
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(c, s, e),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
            }
            // The curve's own samples carried by the transform: exact for an
            // arc too, and for a mirror, which turns an arc's direction.
            GeometryElement::Ellipse(e) => {
                if let Some(points) = e.points(sketch, CIRCLE_SEGMENTS) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        points.into_iter().map(|p| xf.apply(p)),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
            }
            GeometryElement::Conic(c) => {
                if let Some(points) = c.points(sketch, CIRCLE_SEGMENTS) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        points.into_iter().map(|p| xf.apply(p)),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
            }
            GeometryElement::BSpline(b) => {
                if let Some(points) = b.polyline(sketch, 48) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        points.into_iter().map(|p| xf.apply(p)),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
            }
        }
    }
}

/// The shape a click at the cursor would add, as the tool's runtime
/// proposes it: the lines the preview draws, dashed when the click would
/// refuse it.
#[derive(Debug, Clone, Default)]
pub struct Proposed {
    pub outlines: Vec<Vec<Vec2D>>,
    pub refused: bool,
}

/// Preview of the in-progress tool shape from its anchors to `cursor`.
#[allow(clippy::too_many_arguments)]
fn push_preview(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    state: &ToolState,
    cursor: Vec2D,
    params: &ToolParams,
    selected: &HashSet<Uuid>,
    proposed: Option<&Proposed>,
) {
    let pos = |t: &SnapTarget| t.position(sketch);
    match state {
        ToolState::Idle | ToolState::CornerFirst { .. } => {}
        // The proposal the click would apply, as the runtime resolves it.
        ToolState::LineFrom { .. }
        | ToolState::PolylineFrom { .. }
        | ToolState::RectFrom { .. }
        | ToolState::RectCenterAt { .. }
        | ToolState::Rect3B { .. }
        | ToolState::RectCenter3Corner { .. } => {
            let outlines = proposed.map_or(&[][..], |p| &p.outlines[..]);
            let refused = proposed.is_some_and(|p| p.refused);
            for points in outlines {
                let (width, dashed) = if refused { (1.0, true) } else { (1.5, false) };
                push_polyline(
                    &mut out.lines,
                    proj,
                    points.iter().copied(),
                    pal.preview,
                    width,
                    dashed,
                );
            }
            // A rectangle not yet a shape: its first edge, or the line
            // from its centre to the corner.
            let rubber = match state {
                ToolState::Rect3B { a, b } => pos(a).zip(pos(b)),
                ToolState::RectCenter3Corner { center, corner } => pos(center).zip(pos(corner)),
                _ => None,
            };
            if outlines.is_empty()
                && let Some((a, b)) = rubber
            {
                push_polyline(
                    &mut out.lines,
                    proj,
                    [a, b].into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
            }
            let centre = match state {
                ToolState::RectCenterAt { center } => Some(*center),
                ToolState::RectCenter3Corner { center, .. } => pos(center),
                _ => None,
            };
            if let Some(c) = centre {
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::TextFrame { corner: a } => {
            let (a, b, d) = (*a, Vec2D::new(cursor.x, a.y), Vec2D::new(a.x, cursor.y));
            push_polyline(
                &mut out.lines,
                proj,
                [a, b, cursor, d, a].into_iter(),
                pal.preview,
                1.5,
                false,
            );
        }
        ToolState::Rect3A { a } | ToolState::RectCenter3At { center: a } => {
            if let Some(a) = pos(a) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    [a, cursor].into_iter(),
                    pal.preview,
                    1.5,
                    false,
                );
                push_point_marker(out, proj, a, pal.preview);
            }
        }
        ToolState::CircleFrom { center } => {
            if let Some(c) = pos(center) {
                let r = (cursor - c).to_glam().length();
                if r > 1e-6 {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        circle_points(c, r),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::ArcCenter { center } => {
            if let Some(c) = pos(center) {
                push_point_marker(out, proj, c, pal.preview);
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, cursor].into_iter(),
                    pal.preview,
                    1.0,
                    false,
                );
            }
        }
        ToolState::ArcStart { center, start } => {
            if let (Some(c), Some(s)) = (pos(center), pos(start)) {
                let r = (s - c).to_glam().length();
                let dir = (cursor - c).to_glam();
                if r > 1e-6 && dir.length() > 1e-6 {
                    let end = Vec2D::from_glam(c.to_glam() + dir.normalize() * r);
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(c, s, end),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::PolygonCenter { center } => {
            if let Some(c) = pos(center) {
                if (cursor - c).to_glam().length() > 1e-6 {
                    // The polygon rotates with the cursor: the first vertex
                    // follows it exactly, like the committed shape will.
                    let verts =
                        polygon_corners(c, cursor, params.polygon_sides, params.polygon_flats);
                    let closed = verts.iter().copied().chain(verts.first().copied());
                    push_polyline(&mut out.lines, proj, closed, pal.preview, 1.5, false);
                }
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::SlotFrom { from } => {
            if let Some(a) = pos(from) {
                if let Some((p1, p2, p3, p4)) = slot_corners(a, cursor, params.slot_width) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        [p1, p2].into_iter(),
                        pal.preview,
                        1.5,
                        false,
                    );
                    push_polyline(
                        &mut out.lines,
                        proj,
                        [p3, p4].into_iter(),
                        pal.preview,
                        1.5,
                        false,
                    );
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(cursor, p3, p2),
                        pal.preview,
                        1.5,
                        false,
                    );
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(a, p1, p4),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
                push_point_marker(out, proj, a, pal.preview);
            }
        }
        ToolState::Circle3One { a } => {
            push_polyline(
                &mut out.lines,
                proj,
                [*a, cursor].into_iter(),
                pal.preview,
                1.0,
                false,
            );
        }
        ToolState::Circle3Two { a, b } => {
            match geom2d::circumcenter(a.to_glam(), b.to_glam(), cursor.to_glam()) {
                Some(c) => {
                    let center = Vec2D::from_glam(c);
                    let r = (a.to_glam() - c).length();
                    push_polyline(
                        &mut out.lines,
                        proj,
                        circle_points(center, r),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
                None => {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        [*a, *b].into_iter(),
                        pal.preview,
                        1.0,
                        false,
                    );
                }
            }
        }
        ToolState::Arc3Start { start } => {
            if let Some(s) = pos(start) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    [s, cursor].into_iter(),
                    pal.preview,
                    1.0,
                    false,
                );
            }
        }
        ToolState::Arc3End { start, end } => {
            if let (Some(s), Some(e)) = (pos(start), pos(end)) {
                match geom2d::circumcenter(s.to_glam(), e.to_glam(), cursor.to_glam()) {
                    Some(c) => {
                        let center = Vec2D::from_glam(c);
                        // The rim point picks the side, exactly like the tool.
                        let (a, b) = if geom2d::point_on_arc(
                            c,
                            s.to_glam(),
                            e.to_glam(),
                            cursor.to_glam(),
                        ) {
                            (s, e)
                        } else {
                            (e, s)
                        };
                        push_polyline(
                            &mut out.lines,
                            proj,
                            arc_points(center, a, b),
                            pal.preview,
                            1.5,
                            false,
                        );
                    }
                    None => {
                        push_polyline(
                            &mut out.lines,
                            proj,
                            [s, e].into_iter(),
                            pal.preview,
                            1.0,
                            false,
                        );
                    }
                }
            }
        }
        ToolState::ArcSlotCenter { center } => {
            if let Some(c) = pos(center) {
                push_point_marker(out, proj, c, pal.preview);
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, cursor].into_iter(),
                    pal.preview,
                    1.0,
                    false,
                );
            }
        }
        ToolState::ArcSlotStart { center, start } => {
            if let (Some(c), Some(s)) = (pos(center), pos(start)) {
                if let Some(shape) = arc_slot_shape(c, s, cursor, params.slot_width) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(c, shape.outer_a, shape.outer_b),
                        pal.preview,
                        1.5,
                        false,
                    );
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(c, shape.inner_a, shape.inner_b),
                        pal.preview,
                        1.5,
                        false,
                    );
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(shape.cap_b, shape.outer_b, shape.inner_b),
                        pal.preview,
                        1.5,
                        false,
                    );
                    push_polyline(
                        &mut out.lines,
                        proj,
                        arc_points(shape.cap_a, shape.inner_a, shape.outer_a),
                        pal.preview,
                        1.5,
                        false,
                    );
                } else {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        [c, s].into_iter(),
                        pal.preview,
                        1.0,
                        false,
                    );
                }
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::EllipseCenter { center } => {
            if let Some(c) = pos(center) {
                push_point_marker(out, proj, c, pal.preview);
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, cursor].into_iter(),
                    pal.preview,
                    1.0,
                    false,
                );
            }
        }
        ToolState::EllipseMajor { center, major_pos } => {
            if let Some(c) = pos(center) {
                let major = (*major_pos - c).to_glam();
                let minor = if major.length() > 1e-6 {
                    (major / major.length())
                        .perp_dot((cursor - c).to_glam())
                        .abs()
                } else {
                    0.0
                };
                if minor > 1e-6 {
                    let (major, ratio) = geom2d::ellipse_axes(major, minor);
                    push_polyline(
                        &mut out.lines,
                        proj,
                        geom2d::ellipse_points(c, Vec2D::from_glam(major), ratio, CIRCLE_SEGMENTS)
                            .into_iter(),
                        pal.preview,
                        1.5,
                        false,
                    );
                }
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, *major_pos].into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::Ellipse3A { a } => {
            push_point_marker(out, proj, *a, pal.preview);
            push_polyline(
                &mut out.lines,
                proj,
                [*a, cursor].into_iter(),
                pal.preview,
                1.0,
                true,
            );
        }
        ToolState::Ellipse3B { a, b } => {
            let center = Vec2D::from_glam((a.to_glam() + b.to_glam()) * 0.5);
            if let Some((major, ratio)) = geom2d::ellipse_through(center, *b, cursor) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    geom2d::ellipse_points(center, major, ratio, CIRCLE_SEGMENTS).into_iter(),
                    pal.preview,
                    1.5,
                    false,
                );
            }
            push_polyline(
                &mut out.lines,
                proj,
                [*a, *b].into_iter(),
                pal.preview,
                1.0,
                true,
            );
            push_point_marker(out, proj, *a, pal.preview);
            push_point_marker(out, proj, *b, pal.preview);
        }
        ToolState::EllipseArcCenter { center } => {
            if let Some(c) = pos(center) {
                push_point_marker(out, proj, c, pal.preview);
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, cursor].into_iter(),
                    pal.preview,
                    1.0,
                    false,
                );
            }
        }
        ToolState::EllipseArcMajor { center, major_pos } => {
            if let Some(c) = pos(center) {
                if let Some((major, ratio)) = geom2d::ellipse_through(c, *major_pos, cursor) {
                    push_polyline(
                        &mut out.lines,
                        proj,
                        geom2d::ellipse_points(c, major, ratio, CIRCLE_SEGMENTS).into_iter(),
                        pal.preview,
                        1.0,
                        true,
                    );
                    push_point_marker(out, proj, cursor, pal.preview);
                }
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, *major_pos].into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::EllipseArcStart {
            center,
            major,
            ratio,
            start,
        } => {
            if let Some(c) = pos(center) {
                // The whole ellipse faintly, the arc it will keep firmly.
                push_polyline(
                    &mut out.lines,
                    proj,
                    geom2d::ellipse_points(c, *major, *ratio, CIRCLE_SEGMENTS).into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
                let probe = crate::sketch::Ellipse::new(uuid::Uuid::nil(), *major, *ratio);
                let t0 = probe.param_at(c, *start);
                let mut t1 = probe.param_at(c, cursor);
                while t1 <= t0 {
                    t1 += std::f64::consts::TAU;
                }
                push_polyline(
                    &mut out.lines,
                    proj,
                    geom2d::ellipse_arc_points(c, *major, *ratio, t0, t1, CIRCLE_SEGMENTS)
                        .into_iter(),
                    pal.preview,
                    1.5,
                    false,
                );
                // Where the commit puts the start: on the rim at its angle.
                let on_rim = geom2d::ellipse_arc_points(c, *major, *ratio, t0, t0, 1)
                    .first()
                    .copied()
                    .unwrap_or(*start);
                push_point_marker(out, proj, on_rim, pal.preview);
            }
        }
        ToolState::ConicAt { center, .. } => {
            if let Some(c) = pos(center) {
                push_point_marker(out, proj, c, pal.preview);
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, cursor].into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
            }
        }
        ToolState::ConicAxis { kind, center, axis } => {
            if let Some(c) = pos(center) {
                let minor = match kind {
                    crate::sketch::ConicKind::Parabola => Some(0.0),
                    crate::sketch::ConicKind::Hyperbola => {
                        crate::conic::hyperbola_minor(c, c + *axis, cursor)
                    }
                };
                if let Some(shape) =
                    minor.and_then(|m| crate::conic::Shape::new(*kind, c, *axis, m))
                {
                    let t = shape.param([cursor.x, cursor.y]);
                    let reach = t.abs().max(1.0) * 1.5;
                    push_polyline(
                        &mut out.lines,
                        proj,
                        shape.sample(-reach, reach, CIRCLE_SEGMENTS).into_iter(),
                        pal.preview,
                        1.0,
                        true,
                    );
                    let [x, y] = shape.point(t);
                    push_point_marker(out, proj, Vec2D::new(x, y), pal.preview);
                }
                push_polyline(
                    &mut out.lines,
                    proj,
                    [c, c + *axis].into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
                push_point_marker(out, proj, c, pal.preview);
            }
        }
        ToolState::ConicStart {
            kind,
            center,
            axis,
            minor,
            start,
        } => {
            if let Some(shape) =
                pos(center).and_then(|c| crate::conic::Shape::new(*kind, c, *axis, *minor))
            {
                let param = |p: Vec2D| shape.param([p.x, p.y]);
                let (t0, t1) = (param(*start), param(cursor));
                let reach = t0.abs().max(t1.abs()).max(1.0) * 1.5;
                // The whole curve faintly, the arc it will keep firmly.
                push_polyline(
                    &mut out.lines,
                    proj,
                    shape.sample(-reach, reach, CIRCLE_SEGMENTS).into_iter(),
                    pal.preview,
                    1.0,
                    true,
                );
                push_polyline(
                    &mut out.lines,
                    proj,
                    shape.sample(t0, t1, CIRCLE_SEGMENTS).into_iter(),
                    pal.preview,
                    1.5,
                    false,
                );
                push_point_marker(out, proj, *start, pal.preview);
            }
        }
        ToolState::BSplineDraw { points } => {
            let mut ctrl: Vec<Vec2D> = points.iter().filter_map(pos).collect();
            ctrl.push(cursor);
            // Dashed polygon through the clicks + the spline they would
            // produce, as the finished spline will be.
            push_polyline(
                &mut out.lines,
                proj,
                ctrl.iter().copied(),
                pal.construction,
                1.0,
                true,
            );
            if let Some(curve) = crate::tools::bspline_preview(&ctrl, params) {
                push_polyline(
                    &mut out.lines,
                    proj,
                    curve.into_iter(),
                    pal.preview,
                    1.5,
                    false,
                );
            }
        }
        ToolState::PathDraw { nodes } => {
            // While a drag pulls the last node's handle the pointer is that
            // handle, not the next node.
            let pulling = nodes.last().and_then(|n| n.out) == Some(cursor);
            let next = (!pulling).then_some(cursor);
            let (curve, handles) = crate::tools::path_preview(sketch, nodes, next);
            push_polyline(
                &mut out.lines,
                proj,
                curve.into_iter(),
                pal.preview,
                1.5,
                false,
            );
            for [node, handle] in handles {
                push_polyline(
                    &mut out.lines,
                    proj,
                    [node, handle].into_iter(),
                    pal.construction,
                    1.0,
                    false,
                );
                push_point_marker(out, proj, handle, pal.preview);
            }
            for node in nodes.iter().filter_map(|n| pos(&n.at)) {
                push_point_marker(out, proj, node, pal.preview);
            }
        }
        ToolState::TranslateFrom { base } => {
            push_polyline(
                &mut out.lines,
                proj,
                [*base, cursor].into_iter(),
                pal.preview,
                1.0,
                true,
            );
            // One ghost per copy, as the click makes them (the moved
            // selection itself when there are none).
            let delta = (cursor - *base).to_glam();
            for m in crate::tools::pattern_multiples(params).unwrap_or_else(|| vec![1.0]) {
                push_ghost(
                    out,
                    proj,
                    pal,
                    sketch,
                    selected,
                    &Similarity::translation(delta * m),
                );
            }
        }
        ToolState::RotateCenter { center } => {
            push_point_marker(out, proj, *center, pal.preview);
            push_polyline(
                &mut out.lines,
                proj,
                [*center, cursor].into_iter(),
                pal.preview,
                1.0,
                true,
            );
        }
        ToolState::RotateRef { center, reference } => {
            let c = center.to_glam();
            let to = cursor.to_glam() - c;
            push_polyline(
                &mut out.lines,
                proj,
                [*center, cursor].into_iter(),
                pal.preview,
                1.0,
                true,
            );
            if to.length() > 1e-6 && (reference.to_glam() - c).length() > 1e-6 {
                let angle = (reference.to_glam() - c).angle_to(to);
                for m in crate::tools::pattern_multiples(params).unwrap_or_else(|| vec![1.0]) {
                    push_ghost(
                        out,
                        proj,
                        pal,
                        sketch,
                        selected,
                        &Similarity::rotation_about(c, angle * m),
                    );
                }
            }
        }
        ToolState::ScaleBase { base } => {
            push_point_marker(out, proj, *base, pal.preview);
            push_polyline(
                &mut out.lines,
                proj,
                [*base, cursor].into_iter(),
                pal.preview,
                1.0,
                true,
            );
        }
        ToolState::ScaleRef { base, reference } => {
            let b = base.to_glam();
            let ref_len = (reference.to_glam() - b).length();
            if ref_len > 1e-6 {
                let factor = (cursor.to_glam() - b).length() / ref_len;
                if factor > 1e-4 {
                    push_ghost(
                        out,
                        proj,
                        pal,
                        sketch,
                        selected,
                        &Similarity::scale_about(b, factor),
                    );
                }
            }
        }
        ToolState::MirrorAxisFrom { a } => {
            push_polyline(
                &mut out.lines,
                proj,
                [*a, cursor].into_iter(),
                pal.preview,
                1.0,
                true,
            );
            if (cursor - *a).to_glam().length() > 1e-6 {
                push_ghost(
                    out,
                    proj,
                    pal,
                    sketch,
                    selected,
                    &Similarity::mirror_about(a.to_glam(), cursor.to_glam()),
                );
            }
        }
    }
}

/// Dashed rectangle for an in-progress box selection (corners in sketch
/// coordinates, drawn in the preview color).
/// Whether a box from `anchor` to `current` was drawn right to left on
/// screen: one that takes whatever it touches, not only what it holds.
pub fn is_crossing(proj: &SketchProjector, anchor: Vec2D, current: Vec2D) -> bool {
    matches!((proj.to_px(anchor), proj.to_px(current)), (Some(a), Some(b)) if b[0] < a[0])
}

/// The box being drawn: solid while it takes what it holds whole, dashed
/// while it takes whatever it touches.
fn push_selection_box(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    a: Vec2D,
    b: Vec2D,
) {
    let corners = [a, Vec2D::new(b.x, a.y), b, Vec2D::new(a.x, b.y), a];
    push_polyline(
        &mut out.lines,
        proj,
        corners.into_iter(),
        pal.preview,
        1.0,
        is_crossing(proj, a, b),
    );
}

/// A ring in the conflict colour round every loose end of the profile's
/// curves: the points the profile leaves out with their curves.
fn push_loose_ends(
    out: &mut Overlays,
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
) {
    // Drawn round the end's place on screen: a ring of a few pixels needs
    // few segments, and one off screen none.
    const SEGMENTS: usize = 16;
    let (_, _, w, h) = proj.ctx.viewport;
    let r = LOOSE_END_PX;
    for id in crate::profile::loose_ends(sketch) {
        let Some(c) = sketch.point_position(id).and_then(|p| proj.to_px(p)) else {
            continue;
        };
        if c[0] < -r || c[1] < -r || c[0] > w as f32 + r || c[1] > h as f32 + r {
            continue;
        }
        let ring = (0..=SEGMENTS).map(|i| {
            let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            Some([c[0] + r * a.cos(), c[1] + r * a.sin()])
        });
        out.lines
            .extend(ScreenSpaceOverlay::polyline(ring, pal.conflict, 1.5, None));
    }
}

/// Which of a B-spline's facts draw as labels on the view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SplineLabels {
    /// The degree, by the curve's middle.
    pub degree: bool,
    /// Each interior knot's multiplicity, by the knot.
    pub multiplicity: bool,
    /// Each control point's weight, by the point.
    pub weights: bool,
}

/// Where a spline's labels stand off what they name, in logical pixels,
/// each kind to its own side so they keep apart: a weight above right of
/// its point, a multiplicity above left of its knot, the degree below the
/// curve's middle.
const WEIGHT_OFFSET: [f32; 2] = [12.0, -12.0];
const MULTIPLICITY_OFFSET: [f32; 2] = [-12.0, -12.0];
const DEGREE_OFFSET: [f32; 2] = [0.0, 18.0];

/// The labels `show` asks for on every B-spline of `sketch`, `size`
/// pixels high (`scale` the UI's pixels per point), in the constraint
/// colour.
pub fn spline_labels(
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    show: SplineLabels,
    size: f32,
    scale: f32,
) -> Vec<core_document::ScreenSpaceLabel> {
    let mut out = Vec::new();
    if show == SplineLabels::default() {
        return out;
    }
    let label = |at: Vec2D, offset: [f32; 2], text: String| {
        proj.to_px(at).map(|[x, y]| {
            core_document::ScreenSpaceLabel::new(
                [x + offset[0] * scale, y + offset[1] * scale],
                text,
                pal.constraint,
                size,
            )
            .pill()
            .mono()
        })
    };
    for geom in &sketch.geometry {
        let GeometryElement::BSpline(b) = geom else {
            continue;
        };
        if show.degree
            && let Some(curve) = b.points(sketch, 64)
            && let Some(middle) = curve.get(curve.len() / 2)
        {
            out.extend(label(
                *middle,
                DEGREE_OFFSET,
                format!("Degree {}", b.degree),
            ));
        }
        if show.multiplicity {
            for (at, multiplicity) in crate::spline_edit::knot_points(sketch, b.id) {
                out.extend(label(at, MULTIPLICITY_OFFSET, format!("×{multiplicity}")));
            }
        }
        if show.weights {
            for (i, id) in b.control_points.iter().enumerate() {
                let weight = b.weights.get(i).copied().unwrap_or(1.0);
                if let Some(at) = sketch.point_position(*id) {
                    out.extend(label(
                        at,
                        WEIGHT_OFFSET,
                        format!("w {}", short_number(weight)),
                    ));
                }
            }
        }
    }
    keep_apart(&mut out, scale);
    out
}

/// Moves each label up or down, away from an earlier one it covers, until
/// it covers none: a knot's label and a control point's beside it both
/// stay readable. `scale` is the UI's pixels per point.
fn keep_apart(labels: &mut [core_document::ScreenSpaceLabel], scale: f32) {
    let half = |l: &core_document::ScreenSpaceLabel| {
        (
            l.text.chars().count() as f32 * l.size * 0.32 + 6.0 * scale,
            l.size * 0.7 + 3.0 * scale,
        )
    };
    for i in 1..labels.len() {
        let (w, h) = half(&labels[i]);
        for _ in 0..labels.len() {
            let hit = labels[..i].iter().find(|o| {
                let (ow, oh) = half(o);
                (o.pos[0] - labels[i].pos[0]).abs() < w + ow
                    && (o.pos[1] - labels[i].pos[1]).abs() < h + oh
            });
            let Some(o) = hit else {
                break;
            };
            let gap = half(o).1 + h + scale;
            labels[i].pos[1] = if labels[i].pos[1] <= o.pos[1] {
                o.pos[1] - gap
            } else {
                o.pos[1] + gap
            };
        }
    }
}

/// A number to at most three decimals, trailing zeros dropped.
fn short_number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// What the sketch draws wherever the pointer is: the axes, the arc
/// helpers while a drawing tool is in hand (`drawing`), every element in
/// its style, a path's nodes under node edit, and the loose ends while no
/// shape is being drawn (`idle`).
#[allow(clippy::too_many_arguments)]
pub fn build_base(
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    selected: &HashSet<Uuid>,
    referenced: &HashSet<Uuid>,
    locked: &HashSet<Uuid>,
    hovered: Option<Uuid>,
    idle: bool,
    drawing: bool,
    construction_on_top: bool,
    look: &Appearance,
    arc_helpers: bool,
    spline_polygon: bool,
    nodes: Option<&crate::node_edit::NodeView>,
) -> Overlays {
    let mut out = Overlays::default();
    push_axes(&mut out, proj, pal, selected, hovered, look);
    if arc_helpers && drawing {
        push_arc_helpers(&mut out, proj, pal, sketch);
    }

    let centers: HashSet<Uuid> = sketch
        .geometry
        .iter()
        .filter_map(|g| match g {
            GeometryElement::Circle(c) => Some(c.center),
            GeometryElement::Arc(a) => Some(a.center),
            _ => None,
        })
        .collect();

    // Curves first, then points on top so vertices stay visible; within
    // each, whichever of construction and normal geometry is on top draws
    // last.
    let mut order: Vec<&GeometryElement> = sketch.geometry.iter().collect();
    order.sort_by_key(|g| sketch.is_construction(g.id()) == construction_on_top);
    // A text's outlines light with its point, and show no points of their
    // own.
    let (mut lit, mut glow) = (HashSet::new(), HashSet::new());
    for block in &sketch.texts {
        if selected.contains(&block.anchor) {
            lit.extend(block.elements.iter().copied());
        } else if hovered == Some(block.anchor) {
            glow.extend(block.elements.iter().copied());
        }
    }
    let node_points: HashSet<Uuid> = nodes
        .map(|v| v.nodes.iter().map(|(p, _)| *p).collect())
        .unwrap_or_default();
    for pass_points in [false, true] {
        if pass_points && let Some(view) = nodes {
            push_handle_lines(&mut out, proj, pal, sketch, view);
        }
        for geom in order.iter().copied() {
            if matches!(geom, GeometryElement::Point(_)) != pass_points {
                continue;
            }
            if pass_points && sketch.derived.contains(&geom.id()) {
                continue;
            }
            // A path under node edit shows its nodes as squares and only
            // the picked node's handles.
            if pass_points
                && (node_points.contains(&geom.id())
                    || nodes.is_some_and(|v| v.hidden.contains(&geom.id())))
            {
                continue;
            }
            let mut style = element_style(sketch, geom.id(), selected, hovered, locked, pal);
            if lit.contains(&geom.id()) {
                style.color = pal.selected;
                style.thickness = 2.5;
            } else if glow.contains(&geom.id()) {
                style.color = pal.preselect;
                style.thickness = 2.0;
            }
            if referenced.contains(&geom.id()) && !selected.contains(&geom.id()) {
                style.color = pal.constraint;
                style.thickness = 2.5;
            }
            let polygon = spline_polygon && nodes.is_none_or(|v| v.spline != geom.id());
            push_element(&mut out, proj, pal, sketch, geom, style, &centers, polygon);
        }
    }
    if let Some(view) = nodes {
        push_node_squares(&mut out, proj, pal, sketch, view, selected, hovered);
    }

    // Where the profile stops: each loose end ringed, while no shape is
    // being drawn (mid-shape, the end drawn from is always loose).
    if idle {
        push_loose_ends(&mut out, proj, pal, sketch);
    }
    out
}

/// What follows the pointer, drawn over [`build_base`]: an in-progress
/// box selection (anchor, current corner, in sketch coordinates), else
/// the tool's preview to where a click at `cursor` lands, the trim span
/// a click would remove (`snap_tol` its reach), the snap's marker and
/// the crosshair.
#[allow(clippy::too_many_arguments)]
pub fn build_pointer(
    proj: &SketchProjector,
    pal: &SketchPalette,
    sketch: &Sketch,
    selected: &HashSet<Uuid>,
    tool_state: &ToolState,
    cursor: Option<Vec2D>,
    params: &ToolParams,
    selection_box: Option<(Vec2D, Vec2D)>,
    active_tool: Option<&str>,
    snap_tol: f64,
    snap: Option<crate::snap::Snap>,
    hint_lines: bool,
    proposed: Option<&Proposed>,
) -> Overlays {
    let mut out = Overlays::default();
    if let Some((a, b)) = selection_box {
        push_selection_box(&mut out, proj, pal, a, b);
    } else if let Some(raw) = cursor {
        // The preview runs to where the click would land.
        let cursor = snap.map_or(raw, |s| s.pos);
        push_preview(
            &mut out, proj, pal, sketch, tool_state, cursor, params, selected, proposed,
        );
        // A full turn is made at the centre's click: its copies show
        // about the cursor before it.
        if active_tool == Some("sketch.rotate")
            && params.rotate_full_turn
            && tool_state.is_idle()
            && let Some(angles) = tools::full_turn_angles(params)
        {
            push_point_marker(&mut out, proj, cursor, pal.preview);
            for angle in angles {
                let turn = Similarity::rotation_about(cursor.to_glam(), angle);
                push_ghost(&mut out, proj, pal, sketch, selected, &turn);
            }
        }
        if active_tool == Some("sketch.trim")
            && let Some(span) = tools::trim_preview(sketch, cursor, snap_tol, params.cut_at_axes)
        {
            push_polyline(&mut out.lines, proj, span.into_iter(), pal.trim, 3.0, false);
        }
        if let Some(snap) = &snap {
            let from = crate::tools::snap_context(tool_state, sketch).from;
            push_snap_marker(&mut out, proj, pal, sketch, snap, from, hint_lines);
        }
        // A crosshair follows the cursor while a drawing tool is armed.
        if active_tool.is_some_and(|t| t != "sketch.select")
            && let Some(px) = proj.to_px(cursor)
        {
            out.marks
                .push(ScreenSpaceMark::crosshair(px, CROSSHAIR_PX, pal.geometry));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{ExternalReference, ExternalSource, GeometryElement, Line, Point, Vec2D};

    /// Labels that would cover each other end up apart, each moved only
    /// along the vertical; one clear of the rest stays where it is.
    #[test]
    fn spline_labels_keep_apart() {
        let at = |x: f32, y: f32, text: &str| {
            core_document::ScreenSpaceLabel::new([x, y], text, [1.0; 3], 11.0)
        };
        let mut labels = vec![
            at(100.0, 100.0, "w 1"),
            at(108.0, 104.0, "×2"),
            at(104.0, 98.0, "w 2.5"),
            at(300.0, 100.0, "w 1"),
        ];
        keep_apart(&mut labels, 1.0);
        let rows: Vec<f32> = labels[..3].iter().map(|l| l.pos[1]).collect();
        for (i, a) in rows.iter().enumerate() {
            for b in &rows[i + 1..] {
                assert!((a - b).abs() >= 2.0 * (11.0 * 0.7 + 3.0), "{rows:?}");
            }
        }
        assert_eq!(labels[0].pos, [100.0, 100.0]);
        assert_eq!(labels[1].pos[0], 108.0);
        assert_eq!(labels[3].pos, [300.0, 100.0]);
    }

    /// Projected geometry reads as what it is: dashed like construction
    /// while it only guides, solid once it counts in the profile.
    #[test]
    fn projected_geometry_is_dashed_until_it_counts() {
        let mut sketch = Sketch::new("s");
        let a = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(0.0, 0.0))));
        let b = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(5.0, 0.0))));
        let line = sketch.add_geometry(GeometryElement::Line(Line::new(a, b)));
        let source = ExternalSource::of_reference(ExternalReference::Datum {
            datum: Uuid::new_v4(),
        });
        sketch.external.insert(line, source);
        let pal = SketchPalette::default();
        let none = HashSet::new();
        let style = |sketch: &Sketch| element_style(sketch, line, &none, None, &none, &pal);
        assert!(style(&sketch).dash.is_some(), "a guide is dashed");
        sketch.external.get_mut(&line).unwrap().defining = true;
        assert!(style(&sketch).dash.is_none(), "counting, it is solid");
    }
}
