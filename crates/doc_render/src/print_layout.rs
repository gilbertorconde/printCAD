//! The print layout: every part to print laid on the face it rests on
//! best, as many copies as the parts list prints, packed on the bed. The
//! assembly stays where it is: a layout is placements for the copies,
//! which export and the slicer write and the Print layout task draws.
//!
//! The resting face is the kernel's first way for the part to lie on a
//! flat bed: a face of its convex hull, a stable one first, the largest
//! contact area, then the lowest centre of mass; a part the kernel finds
//! no rest for keeps its own frame's up. A body's `PrintRest` overrides that choice: a
//! flat face of its own or an explicit local direction turned down, or the
//! part unturned as modelled. A missing or non-flat chosen face, or an
//! invalid direction, leaves the choice to the layout and names the part.
//! Each part is then turned about the vertical to the smallest rectangle
//! around its footprint, its longer side along
//! X, and the copies go on in rows (shelves), tallest first, a gap
//! between them; what does not fit on the bed starts another plate,
//! drawn beside the first.

use std::sync::Arc;

use core_document::{BodyId, BodyPlacement, Document, DocumentService, PrintPart, PrintRest};
use glam::{DVec2, DVec3, Quat, Vec3};
use kernel_api::{KernelQueries, TriMesh};

pub mod orientations;

/// The bed and the gap a layout keeps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutSettings {
    /// Width, depth and build height, mm.
    pub bed_mm: [f32; 3],
    /// The bed's origin is at its centre rather than a corner.
    pub origin_center: bool,
    /// Between copies, and half of it from the bed's edges, mm.
    pub gap_mm: f32,
}

impl LayoutSettings {
    pub fn of(printing: &settings::PrintingSettings) -> Self {
        Self {
            bed_mm: printing.active.bed_mm,
            origin_center: printing.active.origin_center,
            gap_mm: printing.layout_gap_mm,
        }
    }

    /// The bed's corner nearest the origin, mm.
    fn corner(&self) -> [f64; 2] {
        if self.origin_center {
            [
                -f64::from(self.bed_mm[0]) / 2.0,
                -f64::from(self.bed_mm[1]) / 2.0,
            ]
        } else {
            [0.0, 0.0]
        }
    }

    /// How far each plate after the first sits to the right of the one
    /// before, mm.
    pub fn plate_step(&self) -> f64 {
        let width = f64::from(self.bed_mm[0]);
        width + (width * 0.1).max(20.0)
    }
}

/// One copy on the bed.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The body whose shape it is.
    pub body: BodyId,
    /// The part's name, numbered when there are several copies.
    pub name: String,
    /// The plate it is on, 0 the bed itself.
    pub plate: usize,
    /// From the body's own frame to the bed.
    pub placement: BodyPlacement,
}

/// A layout of the parts to print.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    pub pieces: Vec<Piece>,
    /// Plates used, at least one when there are pieces.
    pub plates: usize,
    /// Parts wider or deeper than the bed, each on a plate of its own.
    pub too_big: Vec<String>,
    /// Parts taller than the build height.
    pub too_tall: Vec<String>,
    /// Parts with no geometry yet, left out.
    pub unbuilt: Vec<String>,
    /// Parts whose chosen face is gone or not flat, or whose direction is
    /// invalid, laid on the rest the layout found instead.
    pub rest_lost: Vec<String>,
    /// Each part laid out: the body whose shape it prints and its name.
    pub parts: Vec<(BodyId, String)>,
}

/// The parts to print and how many of each: the first bench's parts list
/// that answers, a part left out when none of its bodies is visible;
/// without one, every visible body that is made, once.
pub fn parts_to_print(document: &Document, registry: &DocumentService) -> Vec<PrintPart> {
    let visible = |b: &BodyId| document.imported_body_effective_visible(*b);
    match registry.print_parts(document) {
        Some(parts) => parts
            .into_iter()
            .filter(|p| p.count > 0 && p.bodies.iter().any(visible))
            .map(|mut p| {
                // The visible body's shape is printed, its copies alike.
                if let Some(at) = p.bodies.iter().position(visible) {
                    p.bodies.swap(0, at);
                }
                p
            })
            .collect(),
        None => {
            let not_made = registry.not_printed(document);
            document
                .bodies()
                .iter()
                .filter(|b| visible(&b.id) && !not_made.contains(&b.id))
                .map(|b| PrintPart {
                    name: b.name.clone(),
                    bodies: vec![b.id],
                    count: 1,
                })
                .collect()
        }
    }
}

/// What a layout is made from, to tell when it is out of date.
pub fn layout_key(document: &Document, parts: &[PrintPart], settings: &LayoutSettings) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for part in parts {
        part.name.hash(&mut hasher);
        part.count.hash(&mut hasher);
        if let Some(body) = part.bodies.first() {
            body.hash(&mut hasher);
            document.body_print_rest(*body).hash(&mut hasher);
            document
                .derived()
                .imported_geometry(*body)
                .map(|g| g.revision)
                .hash(&mut hasher);
        }
    }
    settings.bed_mm.map(f32::to_bits).hash(&mut hasher);
    settings.origin_center.hash(&mut hasher);
    settings.gap_mm.to_bits().hash(&mut hasher);
    hasher.finish()
}

/// How one part lies on the bed: turned onto its resting face and about
/// the vertical, and the box of it so turned.
#[derive(Debug, Clone, Copy)]
struct Lying {
    turn: Quat,
    /// The box's lower and upper corners after the turn, mm.
    low: DVec3,
    high: DVec3,
}

impl Lying {
    fn size(&self) -> DVec3 {
        self.high - self.low
    }
}

/// The rests the kernel found for the meshes laid out before, each kept
/// while something besides it still holds its mesh: a layout made again
/// for another bed, gap or count asks the kernel only of meshes new to it.
#[derive(Debug, Default)]
pub struct RestCache {
    kept: Vec<(Arc<TriMesh>, Option<DVec3>)>,
}

impl RestCache {
    /// The outward normal of the face `mesh` rests on best, as `kernel`
    /// orders its rests; `None` when it finds none.
    fn resting(&mut self, mesh: &Arc<TriMesh>, kernel: &dyn KernelQueries) -> Option<DVec3> {
        if let Some((_, down)) = self.kept.iter().find(|(m, _)| Arc::ptr_eq(m, mesh)) {
            return *down;
        }
        let down = kernel
            .resting_faces(mesh)
            .ok()
            .and_then(|rests| rests.first().map(|r| DVec3::from_array(r.down)));
        self.kept.push((Arc::clone(mesh), down));
        down
    }
}

/// Lay out `parts` of `document` on the bed `settings` describes, each
/// resting as `kernel` finds it best lies (asked through `rests`).
pub fn lay_out(
    document: &Document,
    parts: &[PrintPart],
    settings: &LayoutSettings,
    kernel: &dyn KernelQueries,
    rests: &mut RestCache,
) -> Layout {
    rests.kept.retain(|(mesh, _)| Arc::strong_count(mesh) > 1);
    let mut layout = Layout::default();
    // Each copy to place: the part's index, its copy number, its lying.
    let mut copies: Vec<(usize, u32, Lying)> = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let Some(body) = part.bodies.first() else {
            continue;
        };
        let rest = document.body_print_rest(*body);
        let Some((lying, found)) = document
            .derived()
            .local_geometry(*body)
            .filter(|(mesh, _)| !mesh.indices.is_empty())
            .map(|(mesh, _)| lying_of(&mesh, rest, || rests.resting(&mesh, kernel)))
        else {
            layout.unbuilt.push(part.name.clone());
            continue;
        };
        if !found {
            layout.rest_lost.push(part.name.clone());
        }
        layout.parts.push((*body, part.name.clone()));
        if lying.size().z > f64::from(settings.bed_mm[2]) {
            layout.too_tall.push(part.name.clone());
        }
        for copy in 0..part.count {
            copies.push((index, copy, lying));
        }
    }
    // Tallest rows first, the deepest footprints leading each.
    copies.sort_by(|a, b| {
        let (sa, sb) = (a.2.size(), b.2.size());
        sb.y.total_cmp(&sa.y)
            .then(sb.x.total_cmp(&sa.x))
            .then(a.0.cmp(&b.0))
            .then(a.1.cmp(&b.1))
    });
    let gap = f64::from(settings.gap_mm.max(0.0));
    let bed = [f64::from(settings.bed_mm[0]), f64::from(settings.bed_mm[1])];
    let mut shelves = Shelves::new(bed);
    let corner = settings.corner();
    for (index, copy, lying) in copies {
        let part = &parts[index];
        let size = lying.size();
        let (spot, quarter) = match shelves.place(size.x + gap, size.y + gap) {
            Some(spot) => spot,
            None => {
                if !layout.too_big.contains(&part.name) {
                    layout.too_big.push(part.name.clone());
                }
                (shelves.alone(), false)
            }
        };
        let (plate, at) = spot;
        // A quarter turn makes the footprint's depth its width.
        let (turn, low) = if quarter {
            let q = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
            let low = DVec3::new(-lying.high.y, lying.low.x, lying.low.z);
            (q * lying.turn, low)
        } else {
            (lying.turn, lying.low)
        };
        let target = DVec3::new(
            corner[0] + plate as f64 * settings.plate_step() + at[0] + gap / 2.0,
            corner[1] + at[1] + gap / 2.0,
            0.0,
        );
        let offset = (target - low).as_vec3();
        let name = if part.count > 1 {
            format!("{} {}", part.name, copy + 1)
        } else {
            part.name.clone()
        };
        layout.pieces.push(Piece {
            body: part.bodies[0],
            name,
            plate,
            placement: BodyPlacement::new(turn, offset),
        });
    }
    layout.plates = shelves
        .plates
        .len()
        .max(usize::from(!layout.pieces.is_empty()));
    layout
}

/// Rows of rectangles on plates of one size, each row as tall as the
/// first rectangle put in it.
struct Shelves {
    bed: [f64; 2],
    /// Each plate's rows: where the row starts, how tall it is, how much
    /// of its width is taken.
    plates: Vec<Vec<(f64, f64, f64)>>,
}

impl Shelves {
    fn new(bed: [f64; 2]) -> Self {
        Self {
            bed,
            plates: Vec::new(),
        }
    }

    /// Where a `width` × `depth` rectangle goes: its plate and corner, and
    /// whether it goes a quarter turned. `None` when it fits on no bed.
    fn place(&mut self, width: f64, depth: f64) -> Option<((usize, [f64; 2]), bool)> {
        let fits = |w: f64, d: f64| w <= self.bed[0] + 1e-9 && d <= self.bed[1] + 1e-9;
        let quarter = match (fits(width, depth), fits(depth, width)) {
            (true, _) => false,
            (false, true) => true,
            (false, false) => return None,
        };
        let (w, d) = if quarter {
            (depth, width)
        } else {
            (width, depth)
        };
        for (plate, rows) in self.plates.iter_mut().enumerate() {
            for row in rows.iter_mut() {
                if row.2 + w <= self.bed[0] + 1e-9 && d <= row.1 + 1e-9 {
                    let at = [row.2, row.0];
                    row.2 += w;
                    return Some(((plate, at), quarter));
                }
            }
            let top = rows.last().map_or(0.0, |r| r.0 + r.1);
            if top + d <= self.bed[1] + 1e-9 {
                rows.push((top, d, w));
                return Some(((plate, [0.0, top]), quarter));
            }
        }
        self.plates.push(vec![(0.0, d, w)]);
        Some(((self.plates.len() - 1, [0.0, 0.0]), quarter))
    }

    /// A plate of its own for a rectangle no bed holds.
    fn alone(&mut self) -> (usize, [f64; 2]) {
        self.plates.push(vec![(0.0, self.bed[1], self.bed[0])]);
        (self.plates.len() - 1, [0.0, 0.0])
    }
}

/// How a part with this mesh, in its own frame, lies on the bed, as
/// `rest` asks when the user chose; and whether that choice is valid.
/// `resting` is the kernel's best rest, asked only when needed.
fn lying_of(
    mesh: &TriMesh,
    rest: Option<PrintRest>,
    resting: impl FnOnce() -> Option<DVec3>,
) -> (Lying, bool) {
    let (turn, found) = match rest {
        Some(PrintRest::AsModelled) => (Quat::IDENTITY, true),
        Some(PrintRest::Face(face)) => match face_normal(mesh, face) {
            Some(down) => (face_down(mesh, Some(down)), true),
            None => (face_down(mesh, resting()), false),
        },
        Some(rest @ PrintRest::Direction(_)) => match rest.down() {
            Some(down) => (face_down(mesh, Some(DVec3::from_array(down))), true),
            None => (face_down(mesh, resting()), false),
        },
        None => (face_down(mesh, resting()), true),
    };
    let mut low = DVec3::splat(f64::INFINITY);
    let mut high = DVec3::splat(f64::NEG_INFINITY);
    for p in &mesh.positions {
        let q = (turn * Vec3::from_array(*p)).as_dvec3();
        low = low.min(q);
        high = high.max(q);
    }
    (Lying { turn, low, high }, found)
}

/// The turn that puts `down` (the part's own up when `None`) facing the
/// bed, then turns the part about the vertical to its smallest footprint.
fn face_down(mesh: &TriMesh, down: Option<DVec3>) -> Quat {
    let down = down.unwrap_or(DVec3::NEG_Z);
    let onto = Quat::from_rotation_arc(down.as_vec3(), Vec3::NEG_Z);
    let points: Vec<Vec3> = mesh
        .positions
        .iter()
        .map(|p| onto * Vec3::from_array(*p))
        .collect();
    let about = smallest_footprint_turn(&points);
    Quat::from_rotation_z(about) * onto
}

/// The outward normal of `face` of `mesh` when it is flat: every one of
/// its triangles within a degree of the face's mean. `None` when the mesh
/// has no such face or it is curved.
pub fn face_normal(mesh: &TriMesh, face: core_document::FaceKey) -> Option<DVec3> {
    if mesh.faces.len() * 3 != mesh.indices.len() {
        return None;
    }
    let point = |i: u32| {
        mesh.positions
            .get(i as usize)
            .map(|p| DVec3::from_array(p.map(f64::from)))
    };
    let mut normals = Vec::new();
    for (t, index) in mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.faces) {
        if !face.is_face(mesh, *index) {
            continue;
        }
        let [Some(a), Some(b), Some(c)] = t.map(point) else {
            continue;
        };
        let cross = (b - a).cross(c - a);
        if cross.length() > 1e-12 {
            normals.push(cross);
        }
    }
    let mean = normals.iter().sum::<DVec3>().try_normalize()?;
    let flat = 1f64.to_radians().cos();
    normals
        .iter()
        .all(|n| n.normalize().dot(mean) >= flat)
        .then_some(mean)
}

/// The turn about the vertical, radians, that puts `points` in the
/// smallest rectangle along X and Y, its longer side along X.
fn smallest_footprint_turn(points: &[Vec3]) -> f32 {
    let hull = convex_hull(
        &points
            .iter()
            .map(|p| DVec2::new(f64::from(p.x), f64::from(p.y)))
            .collect::<Vec<_>>(),
    );
    if hull.len() < 3 {
        return 0.0;
    }
    let box_at = |angle: f64| {
        let (s, c) = angle.sin_cos();
        let (mut lo, mut hi) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
        for p in &hull {
            let q = DVec2::new(c * p.x - s * p.y, s * p.x + c * p.y);
            lo = lo.min(q);
            hi = hi.max(q);
        }
        hi - lo
    };
    // The smallest rectangle has a side along an edge of the hull.
    let mut best: (f64, f64) = (f64::INFINITY, 0.0);
    for (i, a) in hull.iter().enumerate() {
        let b = hull[(i + 1) % hull.len()];
        let edge = b - *a;
        if edge.length_squared() <= 1e-18 {
            continue;
        }
        let angle = -edge.y.atan2(edge.x);
        let size = box_at(angle);
        // Ties go to the turn nearest none, so a part already square to
        // the axes stays so.
        let area = size.x * size.y;
        let nearer = angle.abs() < best.1.abs();
        if area < best.0 * (1.0 - 1e-9) || (area <= best.0 * (1.0 + 1e-9) && nearer) {
            best = (area, angle);
        }
    }
    let mut angle = best.1;
    let size = box_at(angle);
    if size.y > size.x + 1e-9 {
        angle += std::f64::consts::FRAC_PI_2;
    }
    angle as f32
}

/// The convex hull of `points`, anticlockwise.
fn convex_hull(points: &[DVec2]) -> Vec<DVec2> {
    let mut sorted: Vec<DVec2> = points.to_vec();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    sorted.dedup_by(|a, b| (*a - *b).length_squared() <= 1e-18);
    if sorted.len() < 3 {
        return sorted;
    }
    let turn = |o: DVec2, a: DVec2, b: DVec2| (a - o).perp_dot(b - o);
    let mut hull: Vec<DVec2> = Vec::with_capacity(sorted.len() * 2);
    for pass in [false, true] {
        let start = hull.len();
        let mut walk: Box<dyn Iterator<Item = &DVec2>> = if pass {
            Box::new(sorted.iter().rev())
        } else {
            Box::new(sorted.iter())
        };
        for p in &mut walk {
            while hull.len() >= start + 2
                && turn(hull[hull.len() - 2], hull[hull.len() - 1], *p) <= 0.0
            {
                hull.pop();
            }
            hull.push(*p);
        }
        hull.pop();
    }
    hull
}

/// A piece's mesh where the layout puts it, from its body's own mesh.
pub fn piece_mesh(document: &Document, piece: &Piece) -> Option<Arc<TriMesh>> {
    let (local, _) = document.derived().local_geometry(piece.body)?;
    Some(Arc::new(piece.placement.mesh(&local)))
}

/// The build volume's twelve edges as lines, on the bed `printing` names.
pub fn print_bed_mesh(printing: &settings::PrintingSettings) -> TriMesh {
    let [w, d, h] = printing.active.bed_mm;
    let (x0, y0) = if printing.active.origin_center {
        (-w / 2.0, -d / 2.0)
    } else {
        (0.0, 0.0)
    };
    let (x1, y1) = (x0 + w, y0 + d);
    let positions = vec![
        [x0, y0, 0.0],
        [x1, y0, 0.0],
        [x1, y1, 0.0],
        [x0, y1, 0.0],
        [x0, y0, h],
        [x1, y0, h],
        [x1, y1, h],
        [x0, y1, h],
    ];
    let edges = vec![
        0, 1, 1, 2, 2, 3, 3, 0, // bed outline
        4, 5, 5, 6, 6, 7, 7, 4, // top
        0, 4, 1, 5, 2, 6, 3, 7, // uprights
    ];
    TriMesh {
        normals: vec![[0.0, 0.0, 1.0]; positions.len()],
        positions,
        edges,
        ..TriMesh::default()
    }
}

/// The build volume's twelve edges on each of `plates` plates.
pub fn plates_mesh(printing: &settings::PrintingSettings, plates: usize, step: f64) -> TriMesh {
    let one = print_bed_mesh(printing);
    let mut out = TriMesh::default();
    for plate in 0..plates.max(1) {
        let base = out.positions.len() as u32;
        let dx = (plate as f64 * step) as f32;
        out.positions
            .extend(one.positions.iter().map(|p| [p[0] + dx, p[1], p[2]]));
        out.normals.extend_from_slice(&one.normals);
        out.edges.extend(one.edges.iter().map(|i| i + base));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::block;

    fn part(name: &str, bodies: Vec<BodyId>, count: u32) -> PrintPart {
        PrintPart {
            name: name.into(),
            bodies,
            count,
        }
    }

    /// Two meshes as one.
    fn joined(a: TriMesh, b: TriMesh) -> TriMesh {
        let base = a.positions.len() as u32;
        let mut out = a;
        out.positions.extend(b.positions);
        out.indices.extend(b.indices.into_iter().map(|i| i + base));
        out
    }

    fn document_with(meshes: &[(&str, TriMesh)]) -> (Document, Vec<BodyId>) {
        let mut document = Document::new("t");
        let mut bodies = Vec::new();
        for (name, mesh) in meshes {
            let body = document.create_body(Some((*name).into()));
            document
                .derived_mut()
                .set_imported_geometry(body, crate::test_support::geometry(mesh.clone()));
            bodies.push(body);
        }
        (document, bodies)
    }

    fn bounds(mesh: &TriMesh) -> ([f32; 3], [f32; 3]) {
        mesh.bounds().unwrap()
    }

    const BED: LayoutSettings = LayoutSettings {
        bed_mm: [220.0, 220.0, 250.0],
        origin_center: false,
        gap_mm: 5.0,
    };

    /// A tall post stands up as modelled no more: it lies on a long side,
    /// the largest face it rests on, its longer side along X.
    #[test]
    fn a_part_lies_on_its_largest_face() {
        let (document, bodies) =
            document_with(&[("Post", block([10.0, 20.0, 60.0], [5.0, -3.0, 7.0]))]);
        let parts = [part("Post", bodies.clone(), 1)];
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        assert_eq!(layout.pieces.len(), 1);
        let mesh = piece_mesh(&document, &layout.pieces[0]).unwrap();
        let (lo, hi) = bounds(&mesh);
        let size = [0, 1, 2].map(|k| hi[k] - lo[k]);
        assert!(
            (size[2] - 10.0).abs() < 1e-3,
            "on its 20 × 60 side: {size:?}"
        );
        assert!((size[0] - 60.0).abs() < 1e-3 && (size[1] - 20.0).abs() < 1e-3);
        assert!(lo[2].abs() < 1e-3, "on the bed");
        assert!(
            (lo[0] - 2.5).abs() < 1e-3 && (lo[1] - 2.5).abs() < 1e-3,
            "half the gap in"
        );
    }

    /// A flange on a boss: the boss's end is small, the flange's face is
    /// large but the boss stands out past it; the part rests on the
    /// flange's other face, the one with nothing beyond it.
    #[test]
    fn a_part_rests_only_on_a_face_nothing_stands_past() {
        let flange = block([40.0, 40.0, 4.0], [0.0, 0.0, 0.0]);
        let boss = block([10.0, 10.0, 20.0], [15.0, 15.0, 4.0]);
        let (document, bodies) = document_with(&[("Flange", joined(flange, boss))]);
        let parts = [part("Flange", bodies, 1)];
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        let mesh = piece_mesh(&document, &layout.pieces[0]).unwrap();
        let (lo, hi) = bounds(&mesh);
        assert!(
            (hi[2] - lo[2] - 24.0).abs() < 1e-3,
            "standing on the flange"
        );
        // The flange's full face lies on the bed.
        let on_bed = mesh
            .positions
            .iter()
            .filter(|p| (p[2] - lo[2]).abs() < 1e-3)
            .count();
        assert_eq!(on_bed, 4, "the flange's four corners");
        let (x0, x1) = mesh
            .positions
            .iter()
            .filter(|p| (p[2] - lo[2]).abs() < 1e-3)
            .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
        assert!((x1 - x0 - 40.0).abs() < 1e-3);
    }

    /// A wide arm with a heavy block hanging off its end: the arm's
    /// underside is the largest face the part could lie on, but the block
    /// would tip it over; it lies on the block's end instead, the largest
    /// face it stays on.
    #[test]
    fn a_part_does_not_rest_where_it_would_tip_over() {
        let arm = block([100.0, 30.0, 2.0], [0.0, 0.0, 0.0]);
        let weight = block([40.0, 10.0, 60.0], [100.0, 10.0, 2.0]);
        let (document, bodies) = document_with(&[("Arm", joined(arm, weight))]);
        let parts = [part("Arm", bodies, 1)];
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        let mesh = piece_mesh(&document, &layout.pieces[0]).unwrap();
        let (lo, hi) = bounds(&mesh);
        assert!(
            (hi[2] - lo[2] - 140.0).abs() < 1e-3,
            "standing on the block's end: {lo:?} {hi:?}"
        );
    }

    /// The kernel's rests, counting how often it is asked.
    #[derive(Default)]
    struct Counting(std::sync::atomic::AtomicUsize);

    impl KernelQueries for Counting {
        fn resting_faces(
            &self,
            mesh: &TriMesh,
        ) -> kernel_api::KernelResult<Vec<kernel_api::RestingFace>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            kernel_ogeom::QUERIES.resting_faces(mesh)
        }

        fn project_edge(
            &self,
            brep: &[u8],
            near: [f64; 3],
            plane: &kernel_api::ProfilePlane,
        ) -> kernel_api::KernelResult<kernel_api::ProjectedEdge> {
            kernel_ogeom::QUERIES.project_edge(brep, near, plane)
        }
    }

    /// A layout made again for another bed asks the kernel nothing new; a
    /// part built again is asked of afresh, and the cache lets its old
    /// mesh go.
    #[test]
    fn rests_are_asked_once_per_mesh() {
        let (mut document, bodies) =
            document_with(&[("Post", block([10.0, 20.0, 60.0], [0.0; 3]))]);
        let parts = [part("Post", bodies.clone(), 2)];
        let kernel = Counting::default();
        let mut rests = RestCache::default();
        let asked = || kernel.0.load(std::sync::atomic::Ordering::Relaxed);
        lay_out(&document, &parts, &BED, &kernel, &mut rests);
        let wider = LayoutSettings {
            bed_mm: [300.0, 300.0, 250.0],
            ..BED
        };
        lay_out(&document, &parts, &wider, &kernel, &mut rests);
        assert_eq!(asked(), 1);
        document.derived_mut().set_imported_geometry(
            bodies[0],
            crate::test_support::geometry(block([10.0, 20.0, 30.0], [0.0; 3])),
        );
        let layout = lay_out(&document, &parts, &BED, &kernel, &mut rests);
        assert_eq!(asked(), 2);
        assert_eq!(rests.kept.len(), 1, "the old mesh's rest let go");
        let (lo, hi) = bounds(&piece_mesh(&document, &layout.pieces[0]).unwrap());
        assert!((hi[2] - lo[2] - 10.0).abs() < 1e-3, "on a long side");
    }

    /// Copies go on in rows, a gap apart, none overlapping, all on the
    /// bed; what the bed cannot hold goes on a second plate.
    #[test]
    fn copies_pack_on_the_bed_without_touching() {
        let (document, bodies) = document_with(&[("Tile", block([50.0, 40.0, 3.0], [0.0; 3]))]);
        let parts = [part("Tile", bodies, 20)];
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        assert_eq!(layout.pieces.len(), 20);
        assert_eq!(layout.pieces[3].name, "Tile 4");
        let boxes: Vec<(usize, [f32; 3], [f32; 3])> = layout
            .pieces
            .iter()
            .map(|p| {
                let (lo, hi) = bounds(&piece_mesh(&document, p).unwrap());
                (p.plate, lo, hi)
            })
            .collect();
        // Four across (4 × 55 = 220) and five deep (5 × 45 = 225 > 220,
        // so four): sixteen on the bed, four on a second plate.
        assert_eq!(layout.plates, 2);
        assert_eq!(boxes.iter().filter(|b| b.0 == 0).count(), 16);
        let step = BED.plate_step() as f32;
        for (i, (plate, lo, hi)) in boxes.iter().enumerate() {
            let x0 = *plate as f32 * step;
            assert!(lo[0] >= x0 + 2.5 - 1e-3 && hi[0] <= x0 + 220.0 - 2.5 + 1e-3);
            assert!(lo[1] >= 2.5 - 1e-3 && hi[1] <= 220.0 - 2.5 + 1e-3);
            assert!(lo[2].abs() < 1e-3);
            for (other_plate, olo, ohi) in &boxes[i + 1..] {
                if other_plate != plate {
                    continue;
                }
                let apart =
                    (0..2).any(|k| lo[k] >= ohi[k] + 5.0 - 1e-3 || olo[k] >= hi[k] + 5.0 - 1e-3);
                assert!(apart, "{lo:?}..{hi:?} and {olo:?}..{ohi:?}");
            }
        }
    }

    /// A part wider than the bed one way fits turned; one too big either
    /// way gets a plate of its own and is named, as is one too tall.
    #[test]
    fn what_the_bed_cannot_hold_is_named() {
        let (document, bodies) = document_with(&[
            ("Rail", block([230.0, 30.0, 10.0], [0.0; 3])),
            ("Slab", block([300.0, 300.0, 5.0], [0.0; 3])),
        ]);
        let small = LayoutSettings {
            bed_mm: [100.0, 240.0, 4.0],
            ..BED
        };
        let parts = [
            part("Rail", vec![bodies[0]], 1),
            part("Slab", vec![bodies[1]], 1),
        ];
        let layout = lay_out(
            &document,
            &parts,
            &small,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        assert_eq!(layout.too_big, ["Slab"]);
        assert_eq!(layout.too_tall, ["Rail", "Slab"]);
        let rail = layout.pieces.iter().find(|p| p.name == "Rail").unwrap();
        let (lo, hi) = bounds(&piece_mesh(&document, rail).unwrap());
        assert!(
            (hi[1] - lo[1] - 230.0).abs() < 1e-3,
            "turned to lie along the bed's depth"
        );
        let slab = layout.pieces.iter().find(|p| p.name == "Slab").unwrap();
        assert_ne!(slab.plate, rail.plate);
    }

    /// A centred bed puts the layout about the origin.
    #[test]
    fn a_centred_bed_starts_at_its_corner() {
        let (document, bodies) = document_with(&[("Cube", block([10.0; 3], [100.0; 3]))]);
        let centred = LayoutSettings {
            origin_center: true,
            ..BED
        };
        let parts = [part("Cube", bodies, 1)];
        let layout = lay_out(
            &document,
            &parts,
            &centred,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        let (lo, _) = bounds(&piece_mesh(&document, &layout.pieces[0]).unwrap());
        assert!(
            (lo[0] + 107.5).abs() < 1e-3 && (lo[1] + 107.5).abs() < 1e-3,
            "{lo:?}"
        );
    }

    /// `block`'s six faces numbered, two triangles each: 0 the bottom,
    /// 1 the top.
    fn faced(mut mesh: TriMesh) -> TriMesh {
        mesh.faces = (0..6).flat_map(|f| [f, f]).collect();
        mesh
    }

    /// A post told to stand on its end does, the end on the bed, though
    /// a long side is the largest face; and the layout is made again for
    /// the choice.
    #[test]
    fn a_chosen_face_goes_down() {
        let (mut document, bodies) =
            document_with(&[("Post", faced(block([10.0, 20.0, 60.0], [5.0, -3.0, 7.0])))]);
        let parts = [part("Post", bodies.clone(), 1)];
        let before = layout_key(&document, &parts, &BED);
        let top = core_document::FaceKey { name: 0, index: 1 };
        document.set_body_print_rest(bodies[0], Some(PrintRest::Face(top)));
        assert_ne!(layout_key(&document, &parts, &BED), before);
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        assert!(layout.rest_lost.is_empty());
        let piece = &layout.pieces[0];
        let (lo, hi) = bounds(&piece_mesh(&document, piece).unwrap());
        assert!(
            (hi[2] - lo[2] - 60.0).abs() < 1e-3,
            "standing: {lo:?} {hi:?}"
        );
        assert!(lo[2].abs() < 1e-3, "on the bed");
        for corner in [[5.0, -3.0, 67.0], [15.0, 17.0, 67.0]] {
            let on_bed = piece.placement.point(corner);
            assert!(on_bed[2].abs() < 1e-3, "the end is down: {on_bed:?}");
        }
    }

    /// Dropped to the bed, a part keeps the turn it is modelled with: only
    /// moved, its lowest point on the bed.
    #[test]
    fn a_part_dropped_to_the_bed_is_not_turned() {
        let (mut document, bodies) =
            document_with(&[("Post", block([10.0, 20.0, 60.0], [5.0, -3.0, 7.0]))]);
        document.set_body_print_rest(bodies[0], Some(PrintRest::AsModelled));
        let parts = [part("Post", bodies, 1)];
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        let piece = &layout.pieces[0];
        assert!(
            piece.placement.quat().angle_between(Quat::IDENTITY) < 1e-5,
            "{:?}",
            piece.placement.quat()
        );
        let (lo, hi) = bounds(&piece_mesh(&document, piece).unwrap());
        assert!(lo[2].abs() < 1e-3 && (hi[2] - 60.0).abs() < 1e-3);
        assert!((hi[0] - lo[0] - 10.0).abs() < 1e-3 && (hi[1] - lo[1] - 20.0).abs() < 1e-3);
    }

    /// A chosen face the part no longer has, or one that is not flat,
    /// leaves the layout to choose, and the part is named.
    #[test]
    fn a_chosen_face_that_is_gone_is_named() {
        let (mut document, bodies) =
            document_with(&[("Post", faced(block([10.0, 20.0, 60.0], [0.0; 3])))]);
        let gone = core_document::FaceKey { name: 0, index: 9 };
        document.set_body_print_rest(bodies[0], Some(PrintRest::Face(gone)));
        let parts = [part("Post", bodies, 1)];
        let layout = lay_out(
            &document,
            &parts,
            &BED,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        assert_eq!(layout.rest_lost, ["Post"]);
        let (lo, hi) = bounds(&piece_mesh(&document, &layout.pieces[0]).unwrap());
        assert!((hi[2] - lo[2] - 10.0).abs() < 1e-3, "on its largest face");
    }

    #[test]
    fn a_footprint_turns_square_to_the_axes() {
        // A 40 × 10 rectangle at 30°.
        let (s, c) = 30f32.to_radians().sin_cos();
        let points: Vec<Vec3> = [[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]]
            .iter()
            .map(|[x, y]| Vec3::new(c * x - s * y, s * x + c * y, 0.0))
            .collect();
        let turn = smallest_footprint_turn(&points);
        let q = Quat::from_rotation_z(turn);
        let turned: Vec<Vec3> = points.iter().map(|p| q * *p).collect();
        let (lo, hi) = turned.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(l, h), p| (l.min(*p), h.max(*p)),
        );
        assert!((hi.x - lo.x - 40.0).abs() < 1e-3 && (hi.y - lo.y - 10.0).abs() < 1e-3);
    }
}
