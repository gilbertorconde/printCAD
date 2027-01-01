//! Exact duplicate/zero predicates stay independent of the user's join
//! tolerance. Carrier overlap is diagnostic only, never a deletion proposal.

use glam::DVec2;

use super::CheckedCurve;
use crate::curves::Curve;
use crate::sketch::{GeometryElement, Sketch, Vec2D};

pub(super) fn location(sketch: &Sketch, element: &GeometryElement) -> Vec2D {
    Sketch::curve_point_ids(element)
        .into_iter()
        .filter_map(|id| sketch.point_position(id))
        .find(|p| p.x.is_finite() && p.y.is_finite())
        .unwrap_or(Vec2D::new(0.0, 0.0))
}

pub(super) fn valid_parameters(element: &GeometryElement) -> bool {
    match element {
        GeometryElement::Arc(a) => a.radius.is_finite() && a.radius > 0.0,
        GeometryElement::Circle(c) => c.radius.is_finite() && c.radius > 0.0,
        GeometryElement::Ellipse(e) => {
            e.major.to_glam().is_finite()
                && e.major.to_glam().length_squared() > 0.0
                && e.ratio.is_finite()
                && e.ratio > 0.0
                && e.ratio <= 1.0
        }
        GeometryElement::Conic(c) => {
            c.axis.to_glam().is_finite()
                && c.axis.to_glam().length_squared() > 0.0
                && c.minor.is_finite()
        }
        GeometryElement::BSpline(b) => {
            b.weights.iter().all(|w| w.is_finite() && *w > 0.0)
                && b.knots.iter().all(|k| k.is_finite())
        }
        _ => true,
    }
}

pub(super) fn zero_at(sketch: &Sketch, element: &GeometryElement) -> Option<DVec2> {
    let point = |id| {
        sketch
            .point_position(id)
            .map(Vec2D::to_glam)
            .filter(|p| p.is_finite())
    };
    match element {
        GeometryElement::Line(l) => {
            let (a, b) = (point(l.start)?, point(l.end)?);
            (a == b).then_some(a)
        }
        GeometryElement::Circle(c) if c.radius == 0.0 => point(c.center),
        GeometryElement::Arc(a) => {
            let center = point(a.center)?;
            (a.radius == 0.0 && point(a.start)? == center && point(a.end)? == center)
                .then_some(center)
        }
        GeometryElement::Ellipse(e) if e.major == Vec2D::new(0.0, 0.0) => point(e.center),
        GeometryElement::BSpline(b) if !b.control_points.is_empty() => {
            let first = point(b.control_points[0])?;
            b.control_points
                .iter()
                .all(|&id| point(id) == Some(first))
                .then_some(first)
        }
        GeometryElement::Conic(c) => {
            let (a, b) = (point(c.start)?, point(c.end)?);
            (a == b).then_some(a)
        }
        _ => None,
    }
}

pub(super) fn bounds(element: &GeometryElement, curve: &Curve) -> (DVec2, DVec2) {
    if matches!(element, GeometryElement::Line(_)) {
        let (a, b) = (curve.at(curve.span.0), curve.at(curve.span.1));
        return (a.min(b), a.max(b));
    }
    match curve.bound() {
        Some((center, radius)) => (center - DVec2::splat(radius), center + DVec2::splat(radius)),
        None => (DVec2::splat(f64::NEG_INFINITY), DVec2::splat(f64::INFINITY)),
    }
}

pub(super) fn duplicate(sketch: &Sketch, a: &GeometryElement, b: &GeometryElement) -> bool {
    let pos = |id| sketch.point_position(id);
    let same = |a, b| pos(a).is_some() && pos(a) == pos(b);
    let same_ends = |a, b, c, d| same(a, c) && same(b, d);
    match (a, b) {
        (GeometryElement::Line(a), GeometryElement::Line(b)) => {
            same_ends(a.start, a.end, b.start, b.end) || same_ends(a.start, a.end, b.end, b.start)
        }
        (GeometryElement::Circle(a), GeometryElement::Circle(b)) => {
            same(a.center, b.center) && a.radius == b.radius
        }
        (GeometryElement::Arc(a), GeometryElement::Arc(b)) => {
            same(a.center, b.center)
                && a.radius == b.radius
                && same_ends(a.start, a.end, b.start, b.end)
        }
        (GeometryElement::Ellipse(a), GeometryElement::Ellipse(b)) => {
            same(a.center, b.center)
                && (a.major == b.major || a.major.to_glam() == -b.major.to_glam())
                && a.ratio == b.ratio
                && match (a.arc, b.arc) {
                    (None, None) => true,
                    (Some(a), Some(b)) => same_ends(a.start, a.end, b.start, b.end),
                    _ => false,
                }
        }
        (GeometryElement::Conic(a), GeometryElement::Conic(b)) => {
            a.kind == b.kind
                && same(a.center, b.center)
                && a.axis == b.axis
                && a.minor == b.minor
                && (same_ends(a.start, a.end, b.start, b.end)
                    || same_ends(a.start, a.end, b.end, b.start))
        }
        (GeometryElement::BSpline(a), GeometryElement::BSpline(b)) => {
            if a.periodic != b.periodic
                || a.degree != b.degree
                || a.knots != b.knots
                || a.control_points.len() != b.control_points.len()
            {
                return false;
            }
            let forward = a.weights == b.weights
                && a.control_points
                    .iter()
                    .zip(&b.control_points)
                    .all(|(&a, &b)| same(a, b));
            let reversed = !a.periodic
                && a.knots.is_empty()
                && a.weights.iter().eq(b.weights.iter().rev())
                && a.control_points
                    .iter()
                    .zip(b.control_points.iter().rev())
                    .all(|(&a, &b)| same(a, b));
            forward || reversed
        }
        _ => false,
    }
}

pub(super) fn at_end(curve: &Curve, t: f64) -> bool {
    if curve.closed {
        return false;
    }
    let slack = (curve.span.1 - curve.span.0).abs() * 1e-8;
    (t - curve.span.0).abs() <= slack || (t - curve.span.1).abs() <= slack
}

fn same_carrier(sketch: &Sketch, a: &GeometryElement, b: &GeometryElement) -> bool {
    let pos = |id| sketch.point_position(id);
    let circular = |element: &GeometryElement| match element {
        GeometryElement::Circle(c) => Some((pos(c.center)?, c.radius)),
        GeometryElement::Arc(a) => {
            let (center, start) = (pos(a.center)?, pos(a.start)?);
            Some((center, (start - center).to_glam().length()))
        }
        _ => None,
    };
    if let (Some((a, ra)), Some((b, rb))) = (circular(a), circular(b)) {
        // This is a diagnostic tolerance in mm, not a repair tolerance.
        return (a - b).to_glam().length() <= 1e-9 && (ra - rb).abs() <= 1e-9;
    }
    match (a, b) {
        (GeometryElement::Ellipse(a), GeometryElement::Ellipse(b)) => {
            pos(a.center).is_some()
                && pos(a.center) == pos(b.center)
                && a.major == b.major
                && a.ratio == b.ratio
        }
        (GeometryElement::Conic(a), GeometryElement::Conic(b)) => {
            a.kind == b.kind
                && pos(a.center).is_some()
                && pos(a.center) == pos(b.center)
                && a.axis == b.axis
                && a.minor == b.minor
        }
        _ => false,
    }
}

pub(super) fn overlap(
    sketch: &Sketch,
    a: &CheckedCurve<'_>,
    b: &CheckedCurve<'_>,
) -> Option<(DVec2, f64)> {
    if matches!(
        (a.element, b.element),
        (GeometryElement::Line(_), GeometryElement::Line(_))
    ) {
        let start = a.curve.at(0.0);
        let delta = a.curve.at(1.0) - start;
        let length = delta.length();
        if length == 0.0 {
            return None;
        }
        let direction = delta / length;
        let (p, q) = (b.curve.at(0.0) - start, b.curve.at(1.0) - start);
        if p.perp_dot(direction).abs() > 1e-9 || q.perp_dot(direction).abs() > 1e-9 {
            return None;
        }
        let (p, q) = (p.dot(direction), q.dot(direction));
        let (lo, hi) = (0.0f64.max(p.min(q)), length.min(p.max(q)));
        return (hi > lo).then_some((start + direction * ((lo + hi) * 0.5), hi - lo));
    }
    if !same_carrier(sketch, a.element, b.element) {
        return spline_overlap(a, b);
    }
    let (a0, a1) = a.curve.span;
    let (b0, b1) = b.curve.span;
    let period = a.curve.period;
    let shift = if period > 0.0 {
        ((a0 - b0) / period).floor() * period
    } else {
        0.0
    };
    let mut total = 0.0;
    let mut at = None;
    for offset in 0..if period > 0.0 { 2 } else { 1 } {
        let offset = shift + offset as f64 * period;
        let (lo, hi) = (a0.max(b0 + offset), a1.min(b1 + offset));
        if hi <= lo + 1e-12 {
            continue;
        }
        // A short polyline measures only the displayed overlap length. The
        // carrier's analytical parameters determine whether an overlap exists.
        let mut previous = a.curve.at(lo);
        for i in 1..=32 {
            let next = a.curve.at(lo + (hi - lo) * i as f64 / 32.0);
            total += previous.distance(next);
            previous = next;
        }
        at.get_or_insert(a.curve.at((lo + hi) * 0.5));
    }
    Some((at?, total))
}

fn boundaries(checked: &CheckedCurve<'_>) -> Vec<f64> {
    let (lo, hi) = checked.curve.span;
    let mut parameters = vec![lo, hi];
    if let GeometryElement::BSpline(spline) = checked.element {
        if spline.knots.is_empty() {
            let spans = if spline.periodic {
                spline.control_points.len()
            } else {
                spline
                    .control_points
                    .len()
                    .saturating_sub(spline.degree as usize)
            };
            parameters.extend((1..spans).map(|i| lo + (hi - lo) * i as f64 / spans as f64));
        } else {
            parameters.extend(spline.knots.iter().copied().filter(|t| *t > lo && *t < hi));
        }
    }
    parameters.sort_by(f64::total_cmp);
    parameters.dedup();
    parameters
}

/// Splines may share only an interior knot span, including with a different
/// curve kind. Project both sets of span boundaries, then check a continuous,
/// monotone run of matching points. This numerical diagnostic never licenses
/// removal: only the exact representation predicates above do that.
fn spline_overlap(a: &CheckedCurve<'_>, b: &CheckedCurve<'_>) -> Option<(DVec2, f64)> {
    if !matches!(a.element, GeometryElement::BSpline(_))
        && !matches!(b.element, GeometryElement::BSpline(_))
    {
        return None;
    }
    const MATCH_MM: f64 = 1e-9;
    let mut matches = Vec::new();
    for ta in boundaries(a) {
        let p = a.curve.at(ta);
        let tb = b.curve.nearest(p, b.curve.span);
        if p.is_finite() && p.distance(b.curve.at(tb)) <= MATCH_MM {
            matches.push((ta, tb));
        }
    }
    for tb in boundaries(b) {
        let p = b.curve.at(tb);
        let ta = a.curve.nearest(p, a.curve.span);
        if p.is_finite() && p.distance(a.curve.at(ta)) <= MATCH_MM {
            matches.push((ta, tb));
        }
    }
    matches.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let a_slack = (a.curve.span.1 - a.curve.span.0) * 1e-10;
    let b_slack = (b.curve.span.1 - b.curve.span.0) * 1e-10;
    matches.dedup_by(|a, b| (a.0 - b.0).abs() <= a_slack && (a.1 - b.1).abs() <= b_slack);
    let mut length = 0.0;
    let mut at = None;
    for pair in matches.windows(2) {
        let [(a0, b0), (a1, b1)] = [pair[0], pair[1]];
        if a1 - a0 <= a_slack || (b1 - b0).abs() <= b_slack {
            continue;
        }
        let b_span = (b0.min(b1), b0.max(b1));
        let mut previous_point = a.curve.at(a0);
        let mut previous_parameter = b0;
        let mut shared_length = 0.0;
        let mut shared = true;
        for i in 1..=32 {
            let ta = a0 + (a1 - a0) * i as f64 / 32.0;
            let p = a.curve.at(ta);
            let tb = b.curve.nearest(p, b_span);
            if !p.is_finite()
                || p.distance(b.curve.at(tb)) > MATCH_MM
                || (tb - previous_parameter) * (b1 - b0) < -b_slack * (b1 - b0).abs()
            {
                shared = false;
                break;
            }
            shared_length += previous_point.distance(p);
            previous_point = p;
            previous_parameter = tb;
        }
        if shared && shared_length > MATCH_MM {
            length += shared_length;
            at.get_or_insert(a.curve.at((a0 + a1) * 0.5));
        }
    }
    Some((at?, length))
}
