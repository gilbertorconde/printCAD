//! SVG element traversal, inherited construction styles and user-space viewports.

use std::collections::{HashMap, HashSet};

use glam::{DAffine2, DVec2};
use roxmltree::{Node, NodeId};
use svgtypes::{Align, AspectRatio, Length, LengthUnit, PointsParser, Transform, ViewBox};

use super::{Pen, SvgDrawing};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
const MM_PER_PX: f64 = 25.4 / 96.0;
const MAX_VISITS: usize = 1_000_000;
const MAX_EXPANDED_BYTES: usize = 64 * 1024 * 1024;
const MAX_NESTING: usize = 256;
const MAX_USE_DEPTH: usize = 16;
pub(super) const MAX_CURVES: usize = 1_000_000;

#[derive(Clone, Copy, Default)]
struct Style {
    display_none: bool,
    hidden: bool,
    dashed: bool,
}

impl Style {
    fn at(self, node: Node<'_, '_>) -> Self {
        let display_none = self.display_none
            || property(node, "display").is_some_and(|v| v.eq_ignore_ascii_case("none"));
        let hidden = match property(node, "visibility") {
            Some(v) if v.eq_ignore_ascii_case("visible") => false,
            Some(v) if v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse") => {
                true
            }
            _ => self.hidden,
        };
        let dashed = match property(node, "stroke-dasharray") {
            Some(v) if v.eq_ignore_ascii_case("none") => false,
            Some(v) if v.eq_ignore_ascii_case("inherit") || v.eq_ignore_ascii_case("unset") => {
                self.dashed
            }
            Some(v) if !v.is_empty() => true,
            _ => self.dashed,
        };
        Self {
            display_none,
            hidden,
            dashed,
        }
    }

    fn construction(self) -> bool {
        self.display_none || self.hidden || self.dashed
    }
}

fn property<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let mut value = node.attribute(name).map(str::trim);
    if let Some(style) = node.attribute("style") {
        for declaration in style.split(';') {
            if let Some((key, declaration)) = declaration.split_once(':')
                && key.trim().eq_ignore_ascii_case(name)
            {
                let declaration = declaration.trim();
                let declaration = declaration
                    .strip_suffix("!important")
                    .unwrap_or(declaration)
                    .trim();
                if !declaration.is_empty() {
                    value = Some(declaration);
                }
            }
        }
    }
    value
}

#[derive(Clone, Copy)]
struct Context {
    map: DAffine2,
    viewport: DVec2,
    style: Style,
}

#[derive(Clone, Copy, Default)]
struct UseSize {
    width: Option<f64>,
    height: Option<f64>,
}

struct Visit<'a, 'input> {
    node: Node<'a, 'input>,
    context: Context,
    use_depth: usize,
    root: bool,
    referenced: bool,
    size: UseSize,
}

struct Frame<'a, 'input> {
    node: Node<'a, 'input>,
    context: Context,
    next: Option<Node<'a, 'input>>,
    only_one: bool,
    child_use_depth: usize,
    referenced_child: bool,
    size: UseSize,
}

impl<'a, 'input> Frame<'a, 'input> {
    fn children(node: Node<'a, 'input>, context: Context, use_depth: usize) -> Self {
        Self {
            node,
            context,
            next: node.first_element_child(),
            only_one: false,
            child_use_depth: use_depth,
            referenced_child: false,
            size: UseSize::default(),
        }
    }

    fn next(&mut self) -> Option<Visit<'a, 'input>> {
        let node = self.next?;
        self.next = if self.only_one {
            None
        } else {
            node.next_sibling_element()
        };
        Some(Visit {
            node,
            context: self.context,
            use_depth: self.child_use_depth,
            root: false,
            referenced: self.referenced_child,
            size: self.size,
        })
    }
}

struct Walker<'a, 'input> {
    ids: HashMap<&'a str, Node<'a, 'input>>,
    active: HashSet<NodeId>,
    drawing: SvgDrawing,
    visits: usize,
    expanded_bytes: usize,
}

pub(super) fn read(text: &str, given_scale: Option<f64>) -> Result<SvgDrawing, String> {
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 1_000_000,
            ..Default::default()
        },
    )
    .map_err(|error| format!("the file is not an SVG: {error}"))?;
    let root = document.root_element();
    if !is_svg(root) || root.tag_name().name() != "svg" {
        return Err(format!(
            "the file is not an SVG: its root is {}",
            root.tag_name().name()
        ));
    }
    if given_scale.is_some_and(|scale| !scale.is_finite() || scale <= 0.0) {
        return Err("scale must be more than zero".to_owned());
    }
    let (scales, viewport) = root_mapping(root, given_scale);
    let mut ids = HashMap::new();
    for node in root.descendants().filter(|node| is_svg(*node)) {
        if let Some(id) = node.attribute("id") {
            ids.entry(id).or_insert(node);
        }
    }
    let mut walker = Walker {
        ids,
        active: HashSet::new(),
        drawing: SvgDrawing {
            scale: scales.x,
            ..Default::default()
        },
        visits: 0,
        expanded_bytes: 0,
    };
    let mut next = Some(Visit {
        node: root,
        context: Context {
            map: DAffine2::from_scale(DVec2::new(scales.x, -scales.y)),
            viewport,
            style: Style::default(),
        },
        use_depth: 0,
        root: true,
        referenced: false,
        size: UseSize::default(),
    });
    let mut stack = Vec::new();
    while let Some(visit) = next.take() {
        if walker.active.contains(&visit.node.id()) {
            walker.drawing.skipped.uses += 1;
        } else if let Some(frame) = walker.visit(visit)? {
            if stack.len() >= MAX_NESTING {
                return Err("the SVG drawing exceeds the element nesting limit".to_owned());
            }
            walker.active.insert(frame.node.id());
            stack.push(frame);
        }
        if walker.drawing.curves.len() > MAX_CURVES {
            return Err("the SVG drawing exceeds the curve limit".to_owned());
        }
        while let Some(frame) = stack.last_mut() {
            if let Some(visit) = frame.next() {
                next = Some(visit);
                break;
            }
            let finished = stack.pop().expect("the traversal has an active frame");
            walker.active.remove(&finished.node.id());
        }
    }
    Ok(walker.drawing)
}

impl<'a, 'input> Walker<'a, 'input> {
    fn visit(&mut self, visit: Visit<'a, 'input>) -> Result<Option<Frame<'a, 'input>>, String> {
        let Visit {
            node,
            mut context,
            use_depth,
            root,
            referenced,
            size,
        } = visit;
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err("the SVG drawing exceeds the element expansion limit".to_owned());
        }
        if !is_svg(node) {
            return Ok(None);
        }
        for attribute in node.attributes() {
            self.expanded_bytes = self.expanded_bytes.saturating_add(attribute.value().len());
        }
        if self.expanded_bytes > MAX_EXPANDED_BYTES {
            return Err("the SVG drawing exceeds the expanded data limit".to_owned());
        }
        let name = node.tag_name().name();
        match name {
            "defs" | "clipPath" | "mask" | "marker" | "pattern" | "linearGradient"
            | "radialGradient" | "filter" | "style" | "script" | "title" | "desc" | "metadata" => {
                return Ok(None);
            }
            "symbol" if !referenced => return Ok(None),
            "text" | "tspan" | "textPath" => {
                self.drawing.skipped.text += 1;
                return Ok(None);
            }
            "image" => {
                self.drawing.skipped.images += 1;
                return Ok(None);
            }
            "foreignObject" => {
                self.drawing.skipped.other += 1;
                return Ok(None);
            }
            _ => {}
        }
        context.style = context.style.at(node);
        if let Some(value) = node.attribute("transform") {
            match value.parse::<Transform>() {
                Ok(transform) => {
                    context.map *= DAffine2::from_cols_array(&[
                        transform.a,
                        transform.b,
                        transform.c,
                        transform.d,
                        transform.e,
                        transform.f,
                    ]);
                }
                Err(error) => self.drawing.warnings.push(format!(
                    "SVG element '{}': invalid transform: {error}",
                    node.attribute("id").unwrap_or(name)
                )),
            }
        }
        if !regular(context.map) {
            self.drawing.skipped.degenerate += 1;
            return Ok(None);
        }
        match name {
            "svg" | "symbol" => {
                if !root {
                    let Some(viewport) = nested_viewport(node, context.viewport, size) else {
                        self.drawing.skipped.degenerate += 1;
                        return Ok(None);
                    };
                    context.map *= viewport.0;
                    context.viewport = viewport.1;
                    if !regular(context.map) {
                        self.drawing.skipped.degenerate += 1;
                        return Ok(None);
                    }
                }
                Ok(Some(Frame::children(node, context, use_depth)))
            }
            "g" | "a" => Ok(Some(Frame::children(node, context, use_depth))),
            "switch" => {
                let mut frame = Frame::children(node, context, use_depth);
                frame.only_one = true;
                Ok(Some(frame))
            }
            "use" => {
                if use_depth >= MAX_USE_DEPTH {
                    self.drawing.skipped.uses += 1;
                    return Ok(None);
                }
                let href = node
                    .attribute("href")
                    .or_else(|| node.attribute((XLINK_NS, "href")));
                let target = href
                    .and_then(|href| href.strip_prefix('#'))
                    .filter(|id| !id.is_empty())
                    .and_then(|id| self.ids.get(id).copied());
                let Some(target) = target else {
                    self.drawing.skipped.uses += 1;
                    return Ok(None);
                };
                let lengths = Lengths(context.viewport);
                context.map *= DAffine2::from_translation(DVec2::new(
                    lengths.get(node, "x", Axis::X),
                    lengths.get(node, "y", Axis::Y),
                ));
                let size = UseSize {
                    width: lengths.optional(node, "width", Axis::X),
                    height: lengths.optional(node, "height", Axis::Y),
                };
                Ok(Some(Frame {
                    node,
                    context,
                    next: Some(target),
                    only_one: true,
                    child_use_depth: use_depth + 1,
                    referenced_child: true,
                    size,
                }))
            }
            "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse" => {
                self.shape(node, context)?;
                Ok(None)
            }
            _ => {
                self.drawing.skipped.other += 1;
                Ok(None)
            }
        }
    }

    fn shape(&mut self, node: Node<'_, '_>, context: Context) -> Result<(), String> {
        let pen = Pen {
            map: context.map,
            construction: context.style.construction(),
        };
        let lengths = Lengths(context.viewport);
        let point = |x, y| DVec2::new(lengths.get(node, x, Axis::X), lengths.get(node, y, Axis::Y));
        match node.tag_name().name() {
            "path" => pen.path(
                &mut self.drawing,
                node.attribute("d").unwrap_or_default(),
                node.attribute("id").unwrap_or("path"),
            ),
            "line" => pen.line(&mut self.drawing, point("x1", "y1"), point("x2", "y2")),
            "polyline" | "polygon" => {
                let mut points = PointsParser::from(node.attribute("points").unwrap_or_default());
                let Some((x, y)) = points.next() else {
                    self.drawing.skipped.degenerate += 1;
                    return Ok(());
                };
                let first = DVec2::new(x, y);
                let mut previous = first;
                for (x, y) in points {
                    let current = DVec2::new(x, y);
                    pen.line(&mut self.drawing, previous, current);
                    previous = current;
                    if self.drawing.curves.len() > MAX_CURVES {
                        return Err("the SVG drawing exceeds the curve limit".to_owned());
                    }
                }
                if node.tag_name().name() == "polygon" && previous != first {
                    pen.line(&mut self.drawing, previous, first);
                }
            }
            "rect" => {
                let origin = point("x", "y");
                let width = lengths.get(node, "width", Axis::X);
                let height = lengths.get(node, "height", Axis::Y);
                if width <= 0.0 || height <= 0.0 {
                    self.drawing.skipped.degenerate += 1;
                    return Ok(());
                }
                let rx = lengths.optional(node, "rx", Axis::X);
                let ry = lengths.optional(node, "ry", Axis::Y);
                let radii = DVec2::new(
                    rx.or(ry).unwrap_or(0.0).clamp(0.0, width * 0.5),
                    ry.or(rx).unwrap_or(0.0).clamp(0.0, height * 0.5),
                );
                self.rect(pen, origin, DVec2::new(width, height), radii);
            }
            "circle" | "ellipse" => {
                let centre = point("cx", "cy");
                let radii = if node.tag_name().name() == "circle" {
                    DVec2::splat(lengths.get(node, "r", Axis::Other))
                } else {
                    DVec2::new(
                        lengths.get(node, "rx", Axis::X),
                        lengths.get(node, "ry", Axis::Y),
                    )
                };
                if radii.x <= 0.0 || radii.y <= 0.0 {
                    self.drawing.skipped.degenerate += 1;
                } else {
                    pen.ellipse(&mut self.drawing, centre, radii, 0.0, None);
                }
            }
            _ => unreachable!("only supported shapes reach the geometry reader"),
        }
        Ok(())
    }

    fn rect(&mut self, pen: Pen, origin: DVec2, size: DVec2, radii: DVec2) {
        let DVec2 { x, y } = origin;
        let DVec2 { x: w, y: h } = size;
        let DVec2 { x: rx, y: ry } = radii;
        if rx == 0.0 || ry == 0.0 {
            let corners = [
                origin,
                origin + DVec2::new(w, 0.0),
                origin + size,
                origin + DVec2::new(0.0, h),
            ];
            for index in 0..4 {
                pen.line(&mut self.drawing, corners[index], corners[(index + 1) % 4]);
            }
            return;
        }
        let arcs = [
            (
                DVec2::new(x + w - rx, y + ry),
                DVec2::new(x + w - rx, y),
                DVec2::new(x + w, y + ry),
            ),
            (
                DVec2::new(x + w - rx, y + h - ry),
                DVec2::new(x + w, y + h - ry),
                DVec2::new(x + w - rx, y + h),
            ),
            (
                DVec2::new(x + rx, y + h - ry),
                DVec2::new(x + rx, y + h),
                DVec2::new(x, y + h - ry),
            ),
            (
                DVec2::new(x + rx, y + ry),
                DVec2::new(x, y + ry),
                DVec2::new(x + rx, y),
            ),
        ];
        let mut previous = arcs[3].2;
        for (centre, start, end) in arcs {
            if previous != start {
                pen.line(&mut self.drawing, previous, start);
            }
            pen.ellipse(
                &mut self.drawing,
                centre,
                radii,
                0.0,
                Some((start, end, true)),
            );
            previous = end;
        }
    }
}

fn is_svg(node: Node<'_, '_>) -> bool {
    node.is_element() && matches!(node.tag_name().namespace(), None | Some(SVG_NS))
}

fn regular(map: DAffine2) -> bool {
    let columns = map.to_cols_array();
    if !columns.iter().all(|value| value.is_finite()) {
        return false;
    }
    let magnitude = columns[..4]
        .iter()
        .fold(0.0_f64, |magnitude, value| magnitude.max(value.abs()));
    if magnitude == 0.0 {
        return false;
    }
    let determinant = (columns[0] / magnitude) * (columns[3] / magnitude)
        - (columns[1] / magnitude) * (columns[2] / magnitude);
    determinant.is_finite() && determinant.abs() > f64::EPSILON
}

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
    Other,
}

struct Lengths(DVec2);

impl Lengths {
    fn get(&self, node: Node<'_, '_>, name: &str, axis: Axis) -> f64 {
        self.optional(node, name, axis).unwrap_or(0.0)
    }

    fn optional(&self, node: Node<'_, '_>, name: &str, axis: Axis) -> Option<f64> {
        self.resolve(node.attribute(name)?.parse().ok()?, axis)
    }

    fn resolve(&self, length: Length, axis: Axis) -> Option<f64> {
        let factor = match length.unit {
            LengthUnit::None | LengthUnit::Px => 1.0,
            LengthUnit::Em => 16.0,
            LengthUnit::Ex => 8.0,
            LengthUnit::Percent => {
                let reference = match axis {
                    Axis::X => self.0.x,
                    Axis::Y => self.0.y,
                    Axis::Other => self.0.x.hypot(self.0.y) / std::f64::consts::SQRT_2,
                };
                reference / 100.0
            }
            unit => mm_per_unit(unit)? / MM_PER_PX,
        };
        let value = length.number * factor;
        value.is_finite().then_some(value)
    }
}

fn view_box(node: Node<'_, '_>) -> Option<ViewBox> {
    let view_box = node.attribute("viewBox")?.parse::<ViewBox>().ok()?;
    [view_box.x, view_box.y, view_box.w, view_box.h]
        .iter()
        .all(|value| value.is_finite())
        .then_some(view_box)
}

fn aspect_ratio(node: Node<'_, '_>) -> AspectRatio {
    node.attribute("preserveAspectRatio")
        .and_then(|value| value.parse().ok())
        .unwrap_or_default()
}

fn aspect_scales(mut scales: DVec2, aspect: AspectRatio) -> DVec2 {
    if aspect.align != Align::None {
        let scale = if aspect.slice {
            scales.x.max(scales.y)
        } else {
            scales.x.min(scales.y)
        };
        scales = DVec2::splat(scale);
    }
    scales
}

fn mm_per_unit(unit: LengthUnit) -> Option<f64> {
    Some(match unit {
        LengthUnit::None | LengthUnit::Px => MM_PER_PX,
        LengthUnit::Mm => 1.0,
        LengthUnit::Cm => 10.0,
        LengthUnit::In => 25.4,
        LengthUnit::Pt => 25.4 / 72.0,
        LengthUnit::Pc => 25.4 / 6.0,
        LengthUnit::Percent | LengthUnit::Em | LengthUnit::Ex => return None,
    })
}

fn absolute_mm(node: Node<'_, '_>, name: &str) -> Option<f64> {
    let length = node.attribute(name)?.parse::<Length>().ok()?;
    let mm = length.number * mm_per_unit(length.unit)?;
    mm.is_finite().then_some(mm)
}

fn root_mapping(node: Node<'_, '_>, given_scale: Option<f64>) -> (DVec2, DVec2) {
    let view_box = view_box(node);
    let page = Lengths(DVec2::new(300.0, 150.0));
    let viewport = view_box.map_or_else(
        || {
            DVec2::new(
                page.optional(node, "width", Axis::X).unwrap_or(300.0),
                page.optional(node, "height", Axis::Y).unwrap_or(150.0),
            )
        },
        |view_box| DVec2::new(view_box.w, view_box.h),
    );
    let scales = if let Some(scale) = given_scale {
        DVec2::splat(scale)
    } else if let Some(view_box) = view_box {
        let width = absolute_mm(node, "width");
        let height = absolute_mm(node, "height");
        if width.is_some() || height.is_some() {
            let width = width.unwrap_or_else(|| height.unwrap() * view_box.w / view_box.h);
            let height = height.unwrap_or(width * view_box.h / view_box.w);
            aspect_scales(
                DVec2::new(width / view_box.w, height / view_box.h),
                aspect_ratio(node),
            )
        } else {
            DVec2::splat(MM_PER_PX)
        }
    } else {
        DVec2::splat(MM_PER_PX)
    };
    // The root keeps the document's user-space origin, independent of its viewBox minimum.
    (scales, viewport)
}

fn nested_viewport(node: Node<'_, '_>, parent: DVec2, size: UseSize) -> Option<(DAffine2, DVec2)> {
    let lengths = Lengths(parent);
    let origin = DVec2::new(
        lengths.get(node, "x", Axis::X),
        lengths.get(node, "y", Axis::Y),
    );
    let size = DVec2::new(
        size.width
            .or_else(|| lengths.optional(node, "width", Axis::X))
            .unwrap_or(parent.x),
        size.height
            .or_else(|| lengths.optional(node, "height", Axis::Y))
            .unwrap_or(parent.y),
    );
    if size.x <= 0.0 || size.y <= 0.0 || !size.is_finite() {
        return None;
    }
    let Some(view_box) = view_box(node) else {
        return Some((DAffine2::from_translation(origin), size));
    };
    let aspect = aspect_ratio(node);
    let scales = aspect_scales(size / DVec2::new(view_box.w, view_box.h), aspect);
    let align = match aspect.align {
        Align::None | Align::XMinYMin => DVec2::ZERO,
        Align::XMidYMin => DVec2::new(0.5, 0.0),
        Align::XMaxYMin => DVec2::new(1.0, 0.0),
        Align::XMinYMid => DVec2::new(0.0, 0.5),
        Align::XMidYMid => DVec2::splat(0.5),
        Align::XMaxYMid => DVec2::new(1.0, 0.5),
        Align::XMinYMax => DVec2::new(0.0, 1.0),
        Align::XMidYMax => DVec2::new(0.5, 1.0),
        Align::XMaxYMax => DVec2::ONE,
    };
    let offset = origin + (size - scales * DVec2::new(view_box.w, view_box.h)) * align
        - scales * DVec2::new(view_box.x, view_box.y);
    Some((
        DAffine2::from_translation(offset) * DAffine2::from_scale(scales),
        DVec2::new(view_box.w, view_box.h),
    ))
}
