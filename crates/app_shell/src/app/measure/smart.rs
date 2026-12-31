//! Measurements stay in world millimetres and degrees until display. The first
//! result is the dimension to draw; the others remain available as quantities.

use core_document::expr::{Dim, Quantity};
use glam::{DVec2, DVec3};
use kernel_api::FaceSurface;

use super::{MeasureChain, MeasurePick, Reading};
use crate::contract::{MeasureMode as Mode, MeasureRow};

type Point = [f32; 3];
type Ends = [DVec3; 2];

fn world(p: Point) -> DVec3 {
    DVec3::from_array(p.map(f64::from))
}

/// Emit in Auto order. An explicit mode promotes its first applicable result
/// without discarding the other measurements or substituting a different kind.
struct Rows {
    mode: Mode,
    primary: Option<usize>,
    item: Option<usize>,
    rows: Vec<MeasureRow>,
}

impl Rows {
    fn add(&mut self, mode: Mode, label: &str, quantity: Quantity) {
        if !quantity.value.is_finite() {
            return;
        }
        if self.mode == Mode::Auto || self.mode == mode {
            self.primary.get_or_insert(self.rows.len());
        }
        self.rows.push(MeasureRow {
            label: match self.item {
                Some(i) => format!("{i} · {label}"),
                None => label.into(),
            },
            quantity,
            referenceable: false,
        });
    }

    fn span(&mut self, span: Span) {
        let [a, b] = span.ends;
        self.add(Mode::Distance, span.label, Quantity::length(a.distance(b)));
    }
}

pub(crate) fn readings(chain: &MeasureChain, mode: Mode) -> Vec<MeasureRow> {
    let picks = &chain.picks;
    if picks.is_empty() || matches!(mode, Mode::Thickness | Mode::Clearance | Mode::Bounds) {
        return Vec::new();
    }
    let mut out = Rows {
        mode,
        primary: None,
        item: None,
        rows: Vec::new(),
    };
    let n = picks.len();
    if n > 1 {
        let latest = [n - 2, n - 1];
        let [i, j] = chain.pair.unwrap_or(latest);
        let (a, b) = (&picks[i].pick, &picks[j].pick);
        let paired_first = [i, j] != latest || mode == Mode::Distance;
        if paired_first {
            pair(&mut out, chain, a, b);
        }
        totals(&mut out, picks);
        if !paired_first {
            pair(&mut out, chain, a, b);
        }
    }
    // A mode can also target an individual pick, e.g. the most recent bore.
    for (i, reading) in picks.iter().enumerate().rev() {
        out.item = (n > 1).then_some(i + 1);
        individual(&mut out, &reading.pick, n == 1);
    }
    let Some(i) = out.primary else {
        return Vec::new();
    };
    out.rows[..=i].rotate_right(1);
    out.rows
}

fn individual(out: &mut Rows, pick: &MeasurePick, single: bool) {
    if let Some(r) = radius(pick) {
        out.add(Mode::Diameter, "Diameter", Quantity::length(2.0 * r));
        out.add(Mode::Auto, "Radius", Quantity::length(r));
    }
    match pick {
        MeasurePick::Edge { length, .. } => {
            let role = if single && out.mode == Mode::Distance {
                Mode::Distance
            } else {
                Mode::Path
            };
            out.add(role, "Length", Quantity::length(f64::from(*length)));
        }
        MeasurePick::Face { surface, area, .. } => {
            match *surface {
                Some(FaceSurface::Cone { half_angle, .. }) if half_angle > 0.0 => {
                    let half = f64::from(half_angle).to_degrees();
                    out.add(Mode::Angle, "Cone angle", Quantity::angle(2.0 * half));
                    out.add(Mode::Angle, "Half angle", Quantity::angle(half));
                }
                Some(FaceSurface::Torus {
                    major_radius,
                    minor_radius,
                    ..
                }) if major_radius > 0.0 => {
                    if minor_radius > 0.0 {
                        out.add(
                            Mode::Diameter,
                            "Tube diameter",
                            Quantity::length(2.0 * f64::from(minor_radius)),
                        );
                        out.add(
                            Mode::Auto,
                            "Minor radius",
                            Quantity::length(f64::from(minor_radius)),
                        );
                    }
                    out.add(
                        Mode::Auto,
                        "Major radius",
                        Quantity::length(f64::from(major_radius)),
                    );
                }
                _ => {}
            }
            out.add(Mode::Area, "Area", Quantity::new(*area, Dim::AREA));
        }
        _ if single || pick.is_point() => {
            for (axis, value) in ["X", "Y", "Z"].into_iter().zip(pick.point()) {
                out.add(Mode::Auto, axis, Quantity::length(f64::from(value)));
            }
        }
        _ => {}
    }
}

fn center(pick: &MeasurePick) -> Option<DVec3> {
    match pick {
        MeasurePick::Edge {
            circle: Some(c), ..
        } => Some(world(c.center)),
        MeasurePick::Face {
            surface: Some(FaceSurface::Sphere { center, .. } | FaceSurface::Torus { center, .. }),
            ..
        } => Some(world(*center)),
        _ => None,
    }
}

fn axis(pick: &MeasurePick) -> Option<(DVec3, DVec3)> {
    let (o, d) = pick.axis()?;
    Some((o.as_dvec3(), d.as_dvec3().try_normalize()?))
}

fn plane(pick: &MeasurePick) -> Option<(DVec3, DVec3)> {
    let (o, n) = pick.plane()?;
    Some((o.as_dvec3(), n.as_dvec3().try_normalize()?))
}

fn project(p: DVec3, (origin, normal): (DVec3, DVec3)) -> DVec3 {
    p - normal * (p - origin).dot(normal)
}

fn foot(p: DVec3, (origin, dir): (DVec3, DVec3)) -> DVec3 {
    origin + dir * (p - origin).dot(dir)
}

fn radius(pick: &MeasurePick) -> Option<f64> {
    let r = match pick {
        MeasurePick::Edge {
            circle: Some(c), ..
        } => c.radius,
        MeasurePick::Face {
            surface: Some(FaceSurface::Cylinder { radius, .. } | FaceSurface::Sphere { radius, .. }),
            ..
        } => *radius,
        _ => return None,
    };
    (r > 0.0).then_some(f64::from(r))
}

/// A cylinder's diameter belongs at the height of the hit, not at the
/// arbitrary origin of its axis. A hit on a tessellated chord is inside it.
fn round(pick: &MeasurePick) -> Option<(DVec3, DVec3)> {
    let hit = world(pick.point());
    let radius = radius(pick)?;
    let (origin, normal) = match axis(pick) {
        Some(line) => (center(pick).unwrap_or_else(|| foot(hit, line)), line.1),
        None => (center(pick)?, DVec3::ZERO),
    };
    let radial = (project(hit, (origin, normal)) - origin)
        .try_normalize()
        .unwrap_or_else(|| {
            if normal == DVec3::ZERO {
                DVec3::X
            } else {
                normal.any_orthonormal_vector()
            }
        });
    Some((origin, radial * radius))
}

#[derive(Clone, Copy)]
struct Span {
    label: &'static str,
    ends: Ends,
}

/// Closest pair on the two infinite axes. Parallel axes have infinitely
/// many such pairs; put the first witness beside the first hit.
fn across_axes((a, u): (DVec3, DVec3), (b, v): (DVec3, DVec3), hit: DVec3) -> Ends {
    let cross = u.cross(v);
    let p = if cross.length_squared() < 1e-12 {
        foot(hit, (a, u))
    } else {
        a + u * ((b - a).cross(v).dot(cross) / cross.length_squared())
    };
    [p, foot(p, (b, v))]
}

/// Analytic distances are independent of the finite parts' kernel minimum.
fn spans(a: &MeasurePick, b: &MeasurePick) -> [Option<Span>; 2] {
    let one = |label, p, q| {
        [
            Some(Span {
                label,
                ends: [p, q],
            }),
            None,
        ]
    };
    let pa = world(a.point());
    let pb = world(b.point());
    if let (Some(first), Some(second)) = (plane(a), plane(b)) {
        if first.1.cross(second.1).length() < 1e-6 {
            let p = project(pa, first);
            return one("Plane separation", p, project(p, second));
        }
        return [None; 2];
    }
    if a.is_point() && b.is_point() {
        return one("Distance", pa, pb);
    }
    for (p, other) in [(a, b), (b, a)] {
        if p.is_point() {
            let at = world(p.point());
            if let Some(flat) = plane(other) {
                return one("Distance to plane", at, project(at, flat));
            }
            if let Some(c) = center(other) {
                let mut result = one("Distance to center", at, c);
                if let Some(line) = axis(other) {
                    result[1] = Some(Span {
                        label: "Distance to axis",
                        ends: [at, foot(at, line)],
                    });
                }
                return result;
            }
            if let Some(line) = axis(other) {
                return one("Distance to axis", at, foot(at, line));
            }
        }
        if let Some(flat) = plane(other) {
            if let Some(c) = center(p) {
                return one("Center to plane", c, project(c, flat));
            }
            if let Some(line) = axis(p)
                && line.1.dot(flat.1).abs() < 1e-6
            {
                let at = foot(world(p.point()), line);
                let on_plane = project(at, flat);
                let mut spans = one("Axis to plane", at, on_plane);
                if let Some(radius) = radius(p)
                    && at.distance(on_plane) >= radius
                {
                    spans[1] = Some(Span {
                        label: "Cylinder to plane",
                        ends: [at + (on_plane - at).normalize() * radius, on_plane],
                    });
                }
                return spans;
            }
        }
    }
    let centers = center(a).zip(center(b)).map(|(p, q)| Span {
        label: "Center distance",
        ends: [p, q],
    });
    let axes = axis(a).zip(axis(b)).map(|(u, v)| Span {
        label: "Axis distance",
        ends: across_axes(u, v, pa),
    });
    if centers.is_some() {
        [centers, axes]
    } else {
        [axes, None]
    }
}

fn pair(out: &mut Rows, chain: &MeasureChain, a: &MeasurePick, b: &MeasurePick) {
    let [first, second] = spans(a, b);
    let (pa, pb) = (world(a.point()), world(b.point()));
    let both_points = a.is_point() && b.is_point();
    let two_pick_path = chain.picks.len() == 2 && out.mode == Mode::Path && out.primary.is_none();
    if both_points && two_pick_path {
        out.add(Mode::Path, "Distance", Quantity::length(pa.distance(pb)));
    } else {
        for span in [first, second].into_iter().flatten() {
            out.span(span);
        }
    }
    let angle = a.direction().zip(b.direction()).map(|(u, v)| {
        let (u, v) = (u.as_dvec3(), v.as_dvec3());
        let dot = u.dot(v);
        let cross = u.cross(v).length();
        if plane(a).is_some() != plane(b).is_some() {
            ("Angle to plane", dot.abs().atan2(cross))
        } else {
            ("Angle", cross.atan2(dot))
        }
    });
    let angle_first = plane(a).is_some() || plane(b).is_some();
    if let Some((label, radians)) = angle.filter(|_| angle_first) {
        out.add(Mode::Angle, label, Quantity::angle(radians.to_degrees()));
    }
    let gap = chain
        .gap
        .as_ref()
        .and_then(|g| g.found.as_ref()?.as_ref().ok());
    if let Some(&(distance, ..)) = gap
        && distance.is_finite()
    {
        let coplanar = first
            .is_some_and(|s| s.label == "Plane separation" && s.ends[0].distance(s.ends[1]) < 1e-6);
        if out.mode == Mode::Distance || (out.mode == Mode::Auto && coplanar && distance > 0.) {
            out.primary = Some(out.rows.len());
        }
        out.add(Mode::Distance, "Least distance", Quantity::length(distance));
    }
    let measured_hits = first.is_some_and(|s| s.ends == [pa, pb] || s.ends == [pb, pa]);
    let show_hits = !measured_hits && (first.is_none() || (!a.is_point() && !b.is_point()));
    if !both_points && (two_pick_path || show_hits) {
        out.add(
            if two_pick_path {
                Mode::Path
            } else {
                Mode::Distance
            },
            "Picked points",
            Quantity::length(pa.distance(pb)),
        );
    }
    if let Some((label, radians)) = angle.filter(|_| !angle_first) {
        out.add(Mode::Angle, label, Quantity::angle(radians.to_degrees()));
    }
    for (axis, delta) in ["ΔX", "ΔY", "ΔZ"].into_iter().zip((pb - pa).to_array()) {
        out.add(Mode::Auto, axis, Quantity::length(delta));
    }
}

fn totals(out: &mut Rows, picks: &[Reading]) {
    let n = picks.len();
    let mut edges = 0;
    let mut faces = 0;
    let mut length = 0.0;
    let mut area = 0.0;
    for reading in picks {
        match &reading.pick {
            MeasurePick::Edge { length: l, .. } => {
                edges += 1;
                length += f64::from(*l);
            }
            MeasurePick::Face { area: a, .. } => {
                faces += 1;
                area += a;
            }
            _ => {}
        }
    }
    let points = n >= 3 && picks.iter().all(|p| p.pick.is_point());
    let connected = if edges == n && picks.iter().all(|p| p.ends.is_some()) {
        trace(picks)
    } else {
        None
    };
    let prior = out.primary;
    let mut closed_path = false;
    if let Some(vertices) = &connected
        && vertices.len() >= 4
        && same(vertices[0], vertices[n])
        && let Some(enclosed) = simple_area(&vertices[..n])
    {
        out.add(Mode::Path, "Perimeter", Quantity::length(length));
        out.add(
            Mode::Area,
            "Enclosed area",
            Quantity::new(enclosed, Dim::AREA),
        );
    } else if edges > 1 {
        out.add(
            if edges == n { Mode::Path } else { Mode::Auto },
            "Total length",
            Quantity::length(length),
        );
    }
    if faces > 1 {
        out.add(Mode::Area, "Total area", Quantity::new(area, Dim::AREA));
    }
    if n > 2 {
        let path = picks
            .windows(2)
            .map(|pair| world(pair[0].pick.point()).distance(world(pair[1].pick.point())))
            .sum::<f64>();
        if points {
            if n == 3 {
                let [a, b, c] = std::array::from_fn(|i| world(picks[i].pick.point()));
                if let (Some(u), Some(v)) = ((a - b).try_normalize(), (c - b).try_normalize()) {
                    let angle = u.cross(v).length().atan2(u.dot(v));
                    out.add(
                        Mode::Angle,
                        "Vertex angle",
                        Quantity::angle(angle.to_degrees()),
                    );
                }
                if let Some(center) = circumcenter(a, b, c) {
                    let radius = center.distance(a);
                    out.add(
                        Mode::Diameter,
                        "Circle diameter",
                        Quantity::length(radius * 2.0),
                    );
                    out.add(Mode::Auto, "Circle radius", Quantity::length(radius));
                }
            }
            if n >= 4 || out.mode == Mode::Area {
                let mut vertices: Vec<_> = picks.iter().map(|p| world(p.pick.point())).collect();
                let closing = vertices[0].distance(vertices[n - 1]);
                let closed = same(vertices[0], vertices[n - 1]);
                if closed {
                    vertices.pop();
                }
                if let Some(enclosed) = simple_area(&vertices) {
                    out.add(
                        Mode::Area,
                        "Enclosed area",
                        Quantity::new(enclosed, Dim::AREA),
                    );
                    closed_path = closed;
                    out.add(
                        if closed { Mode::Path } else { Mode::Auto },
                        "Perimeter",
                        Quantity::length(if closed { path } else { path + closing }),
                    );
                }
            }
        }
        if !closed_path {
            out.add(Mode::Path, "Path", Quantity::length(path));
        }
    }
    // Ordinary mixed selections compare their current pair first.
    if out.mode == Mode::Auto && !points && connected.is_none() {
        out.primary = prior;
    }
}

fn circumcenter(a: DVec3, b: DVec3, c: DVec3) -> Option<DVec3> {
    let u = (b - a).try_normalize()?;
    let normal = u.cross((c - a).try_normalize()?);
    if normal.length() < 1e-6 {
        return None;
    }
    let v = normal.normalize().cross(u);
    let ([x, y], _) = kernel_api::arc::circumcircle(
        [0.0; 2],
        [a.distance(b), 0.0],
        [(c - a).dot(u), (c - a).dot(v)],
    )?;
    Some(a + u * x + v * y)
}

fn same(a: DVec3, b: DVec3) -> bool {
    a.distance_squared(b) <= kernel_api::JOIN_MM.powi(2)
}

/// Grow both ends of one walk, consuming each straight edge once. A fork,
/// a second component or an early return cannot close the selected outline.
fn trace(picks: &[Reading]) -> Option<Vec<DVec3>> {
    let mut pending = Vec::with_capacity(picks.len());
    for reading in picks {
        let [a, b] = reading.ends?.map(world);
        if same(a, b) {
            return None;
        }
        pending.push([a, b]);
    }
    let mut path = Vec::with_capacity(picks.len() + 1);
    path.extend(pending.pop()?);
    for _ in 0..2 {
        path.reverse();
        while !pending.is_empty() {
            let last = *path.last()?;
            if same(last, path[0]) {
                return None;
            }
            let mut next = None;
            for (i, &[a, b]) in pending.iter().enumerate() {
                if same(last, a) || same(last, b) {
                    if next.is_some() {
                        return None;
                    }
                    next = Some((i, if same(last, a) { b } else { a }));
                }
            }
            let Some((i, end)) = next else { break };
            pending.swap_remove(i);
            path.push(end);
        }
        if pending.is_empty() {
            return Some(path);
        }
    }
    None
}

/// A signed polygon sum alone also gives an area for a twisted or crossing
/// walk. Project only after checking planarity, then reject non-simple walks.
fn simple_area(vertices: &[DVec3]) -> Option<f64> {
    if vertices.len() < 3 {
        return None;
    }
    let origin = vertices[0];
    let u = (vertices[1] - origin).try_normalize()?;
    let normal = vertices[2..]
        .iter()
        .map(|&p| u.cross(p - origin))
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))?
        .try_normalize()?;
    let v = normal.cross(u);
    let mut flat = Vec::with_capacity(vertices.len());
    for &point in vertices {
        let d = point - origin;
        if d.dot(normal).abs() > kernel_api::JOIN_MM {
            return None;
        }
        flat.push([d.dot(u), d.dot(v)]);
    }
    let n = flat.len();
    let at = |i| DVec2::from_array(flat[i % n]);
    for i in 0..n {
        let (a, b, c) = (at(i), at(i + 1), at(i + 2));
        if same(vertices[i], vertices[(i + 1) % n])
            || ((a - b).perp_dot(c - b).abs() < 1e-12 && (a - b).dot(c - b) > 0.0)
        {
            return None;
        }
        for j in i + 2..n {
            if i == 0 && j + 1 == n {
                continue;
            }
            let (c, d) = (at(j), at(j + 1));
            if a.max(b).cmplt(c.min(d)).any() || c.max(d).cmplt(a.min(b)).any() {
                continue;
            }
            let straddles = |p: DVec2, q: DVec2, r: DVec2, s: DVec2| {
                (q - p).perp_dot(r - p) * (q - p).perp_dot(s - p) <= 0.0
            };
            if straddles(a, b, c, d) && straddles(c, d, a, b) {
                return None;
            }
        }
    }
    let area = kernel_api::polygon::signed_area(&flat).abs();
    (area > 0.0).then_some(area)
}

/// The extension points of a linear dimension; a repeated point is a leader.
pub fn anchors(chain: &MeasureChain, label: &str) -> [Point; 2] {
    let picks = &chain.picks;
    let Some(last) = picks.last() else {
        return [[0.0; 3]; 2];
    };
    let to_world = |ends: Ends| ends.map(|p| p.as_vec3().to_array());
    let indexed = label.split_once(" · ").and_then(|(number, name)| {
        Some((
            picks.get(number.parse::<usize>().ok()?.checked_sub(1)?)?,
            name,
        ))
    });
    if picks.len() == 1 || indexed.is_some() {
        let (reading, name) = indexed.unwrap_or((last, label));
        let leader = [reading.pick.point(); 2];
        if name == "Length" {
            return reading.ends.unwrap_or(leader);
        }
        if matches!(name, "Diameter" | "Radius")
            && let Some((c, r)) = round(&reading.pick)
        {
            return to_world([if name == "Diameter" { c - r } else { c }, c + r]);
        }
        return leader;
    }
    if label == "Least distance"
        && let Some((_, a, b)) = chain.gap.as_ref().and_then(|g| g.in_world())
    {
        return [a.to_array(), b.to_array()];
    }
    if let [a, b, c] = picks.as_slice() {
        if label == "Vertex angle" {
            return [b.pick.point(); 2];
        }
        if matches!(label, "Circle diameter" | "Circle radius") {
            let start = world(a.pick.point());
            if let Some(center) = circumcenter(start, world(b.pick.point()), world(c.pick.point()))
            {
                return to_world([
                    start,
                    if label == "Circle radius" {
                        center
                    } else {
                        2.0 * center - start
                    },
                ]);
            }
        }
    }
    let [i, j] = chain.pair.unwrap_or([picks.len() - 2, picks.len() - 1]);
    let (a, b) = (&picks[i].pick, &picks[j].pick);
    if label == "Picked points" {
        return [a.point(), b.point()];
    }
    if let Some(axis) = ["ΔX", "ΔY", "ΔZ"].iter().position(|&s| s == label) {
        let mut end = a.point();
        end[axis] = b.point()[axis];
        return [a.point(), end];
    }
    if let Some(span) = spans(a, b).into_iter().flatten().find(|s| s.label == label) {
        return to_world(span.ends);
    }
    [b.point(); 2]
}

#[cfg(test)]
mod tests {
    use super::super::MeasureGap;
    use super::*;

    fn reading(pick: MeasurePick) -> Reading {
        Reading {
            pick,
            ends: None,
            part: None,
            source: None,
        }
    }

    fn chain(picks: impl IntoIterator<Item = Reading>) -> MeasureChain {
        let mut chain = MeasureChain::default();
        for pick in picks {
            chain.push(pick);
        }
        chain
    }

    fn segment([a, b]: [Point; 2]) -> Reading {
        let ab = world(b) - world(a);
        Reading {
            ends: Some([a, b]),
            ..reading(MeasurePick::Edge {
                point: a,
                direction: ab.normalize().as_vec3().to_array(),
                length: ab.length() as f32,
                circle: None,
                body: None,
            })
        }
    }

    #[test]
    fn a_vertical_outline_uses_each_edge_once_in_either_direction() {
        let [a, b, c, d] = [[7., 0., 0.], [7., 3., 0.], [7., 3., 4.], [7., 0., 4.]];
        let mut outline = chain([[b, a], [d, c], [a, d]].map(segment));
        assert_eq!(
            readings(&outline, Mode::Auto)[0].quantity,
            Quantity::length(10.)
        );
        assert!(readings(&outline, Mode::Area).is_empty());
        outline.push(segment([b, c]));
        assert_eq!(
            readings(&outline, Mode::Auto)[0].quantity,
            Quantity::length(14.)
        );
        assert_eq!(
            readings(&outline, Mode::Area)[0].quantity,
            Quantity::new(12., Dim::AREA)
        );
        outline.push(segment([c, a]));
        assert!(
            readings(&outline, Mode::Area).is_empty(),
            "a diagonal makes two branches"
        );
    }

    #[test]
    fn diameter_and_axis_spacing_are_not_measured_from_the_faceted_hit() {
        let mut picks = chain([reading(MeasurePick::Face {
            point: [8.9, 1., 12.],
            normal: [1., 0., 0.],
            area: 50.,
            body: None,
            surface: Some(FaceSurface::Cylinder {
                origin: [6., 1., -5.],
                axis: [0., 0., 1.],
                radius: 3.,
            }),
        })]);
        let diameter = &readings(&picks, Mode::Auto)[0];
        assert_eq!(diameter.quantity, Quantity::length(6.));
        assert_eq!(
            anchors(&picks, &diameter.label),
            [[3., 1., 12.], [9., 1., 12.]]
        );
        picks.push(reading(MeasurePick::Face {
            point: [2., 5., 3.],
            normal: [1., 0., 0.],
            area: 20.,
            body: None,
            surface: Some(FaceSurface::Plane {
                origin: [2., 0., 0.],
                normal: [1., 0., 0.],
            }),
        }));
        let offset = &readings(&picks, Mode::Auto)[0];
        assert_eq!(offset.quantity, Quantity::length(4.));
        assert_eq!(
            anchors(&picks, &offset.label),
            [[6., 1., 12.], [2., 1., 12.]]
        );
        let clearance = readings(&picks, Mode::Auto)
            .into_iter()
            .find(|r| r.label == "Cylinder to plane")
            .unwrap();
        assert_eq!(clearance.quantity, Quantity::length(1.));
    }

    #[test]
    fn point_area_closes_the_walk_but_path_and_circumcircle_use_the_picks() {
        let [a, b, c, d] = [[3., 0., 0.], [3., 3., 0.], [3., 3., 4.], [3., 0., 4.]];
        let point = |p| reading(MeasurePick::Point(p));
        let mut picks = chain([a, b, c].map(point));
        assert_eq!(
            readings(&picks, Mode::Auto)[0].quantity,
            Quantity::angle(90.)
        );
        let diameter = &readings(&picks, Mode::Diameter)[0];
        assert_eq!(diameter.quantity, Quantity::length(5.));
        assert_eq!(anchors(&picks, &diameter.label), [a, c]);
        picks.push(point(d));
        assert_eq!(
            readings(&picks, Mode::Path)[0].quantity,
            Quantity::length(10.)
        );
        assert_eq!(
            readings(&picks, Mode::Area)[0].quantity,
            Quantity::new(12., Dim::AREA)
        );
        for invalid in [[a, b, c, [4., 0., 4.]], [a, c, [3., 1., 4.], b]] {
            assert!(
                readings(&chain(invalid.map(point)), Mode::Area).is_empty(),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn an_offset_face_pair_has_different_plane_and_finite_witnesses() {
        let face = |point, normal| {
            reading(MeasurePick::Face {
                point,
                normal,
                area: 1.,
                body: None,
                surface: Some(FaceSurface::Plane {
                    origin: point,
                    normal,
                }),
            })
        };
        let mut picks = chain([
            face([0.; 3], [0., 0., 1.]),
            face([6., 0., 4.], [0., 0., -1.]),
        ]);
        picks.gap = Some(MeasureGap {
            token: 1,
            first_placement: Default::default(),
            found: Some(Ok((5., [1., 0., 0.], [4., 0., 4.]))),
        });
        let auto = &readings(&picks, Mode::Auto)[0];
        assert_eq!(auto.quantity, Quantity::length(4.));
        assert_eq!(anchors(&picks, &auto.label), [[0.; 3], [0., 0., 4.]]);
        let minimum = &readings(&picks, Mode::Distance)[0];
        assert_eq!(minimum.quantity, Quantity::length(5.));
        assert_eq!(
            anchors(&picks, &minimum.label),
            [[1., 0., 0.], [4., 0., 4.]]
        );
        picks.picks[1] = face([6., 0., 0.], [0., 0., -1.]);
        picks.gap.as_mut().unwrap().found = Some(Ok((3., [1., 0., 0.], [4., 0., 0.])));
        let rows = readings(&picks, Mode::Auto);
        assert_eq!(rows[0].quantity, Quantity::length(3.));
        assert!(
            rows.iter()
                .any(|r| r.label == "Picked points" && r.quantity == Quantity::length(6.))
        );
    }
}
