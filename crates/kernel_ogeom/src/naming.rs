//! The names of the faces of the solid a chain builds, carried from op to
//! op (see `kernel_api::naming`).
//!
//! A feature's tool names its faces by what made them: the wall a profile
//! segment sweeps by the segment's name (the kernel's record of the sweep
//! says which segment that is, else the wall holds the segment's middle),
//! the ends by where they stand along the profile's normal, the rest by
//! their kind of surface and which way they face, ties broken by the
//! order the kernel built the tool's faces in. Any other face an op adds
//! is named the same way, ties broken by where it is, so a box keeps its
//! names when it grows. After an op, each face of
//! the result takes the names of every face it came from: the faces of the
//! solid before and of the tool that it shares ground with (a piece a
//! boolean cut from a face lies on that face; a face refine merged covers
//! the faces it merged).
//!
//! While an op runs, the chain sets the names of the solid it works on
//! ([`set_current`]); looking up a face or an edge by a reference's names
//! goes through [`find_face`] and [`find_edge`], which fall back to the
//! reference's point when the names find nothing.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use kernel_api::{Profile, ProfileSegment, TopoName, naming, nearest};
use ogeom::algo::History;
use ogeom::math::{Point, Vector};
use ogeom::mesh::{Deflection, triangulate_face};
use ogeom::topo::{Model, NodeData, SameKey, Shape, ShapeType, explore_unique};

use crate::convert::{array, point, vector};
use crate::profile::BuiltProfile;
use crate::tess;

/// How fine a face is drawn to tell which faces lie on which: this part of
/// its size, within [`FINEST`, `COARSEST`] mm. A flat face is drawn exactly
/// whatever the chord; a curved one strays from its surface by the chord.
const CHORD_PART: f64 = 2e-3;
const FINEST: f64 = 0.005;
const COARSEST: f64 = 0.25;
/// Slack on top of two faces' chords for a point to lie on a face.
const SLACK: f64 = 1e-4;
/// How much smaller than a face's largest triangle, as a part of it, a
/// triangle may be and still count as alike in size: far above rounding,
/// far below the steps a mesh's sizes take.
const AREA_TIE: f64 = 1e-9;
/// Which triangle a face is sampled on: of every triangle within `tie`
/// of the largest, as a part of it, the `nth` from the last (wrapping).
#[derive(Clone, Copy)]
struct Pick {
    tie: f64,
    nth: usize,
}

const PICK: Pick = Pick {
    tie: AREA_TIE,
    nth: 0,
};

#[cfg(not(test))]
fn pick() -> Pick {
    PICK
}

#[cfg(test)]
thread_local! {
    /// The pick a test sets, on its thread.
    static TEST_PICK: std::cell::Cell<Pick> = const { std::cell::Cell::new(PICK) };
}

#[cfg(test)]
fn pick() -> Pick {
    TEST_PICK.get()
}

/// How near, in mm, two faces' samples are along an axis to count as
/// level on it when faces alike are put in order.
const LEVEL: f64 = 1e-3;

/// One face with its names, and what telling it apart takes, worked out
/// when first asked: most faces take their names from the kernel's history
/// and never need either.
#[derive(Debug, Clone)]
pub(crate) struct NamedFace {
    pub face: Shape,
    pub names: Vec<TopoName>,
    /// The tag of the op that made the face: a face a later op splits,
    /// trims or leaves alone keeps its maker; zero until given one.
    pub maker: TopoName,
    drawing: OnceCell<Drawing>,
    print: OnceCell<Print>,
}

/// A face drawn finely enough to tell which points lie on it.
#[derive(Debug, Clone)]
struct Drawing {
    /// A point well inside the face, and its normal there.
    sample: Option<(Point, Vector)>,
    triangles: Vec<[Point; 3]>,
    min: Point,
    max: Point,
    /// The chord it was drawn to.
    chord: f64,
}

/// A face at a glance: its kind of surface, how many vertices and edges
/// bound it, and where its vertices lie. An op that leaves a face as it
/// was, whatever it calls it, leaves its print as it was; one that trims
/// the face changes its edges or its vertices.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Print {
    kind: u8,
    vertices: usize,
    edges: usize,
    /// The bounds of the vertices, in micrometres.
    bounds: [i64; 6],
}

impl Print {
    fn of(model: &Model, face: &Shape) -> Self {
        let vertices = explore_unique(model, face, ShapeType::Vertex).unwrap_or_default();
        let edges = explore_unique(model, face, ShapeType::Edge)
            .map(|e| e.len())
            .unwrap_or(0);
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for vertex in &vertices {
            let Some(NodeData::Vertex(data)) = model.node(vertex).map(|n| n.data()) else {
                continue;
            };
            let Ok(placement) = vertex.transform(model.datums()) else {
                continue;
            };
            let p = placement.apply(data.point);
            for (i, c) in array(p).into_iter().enumerate() {
                lo[i] = lo[i].min(c);
                hi[i] = hi[i].max(c);
            }
        }
        let um = |c: f64| (c * 1000.0).round() as i64;
        Self {
            kind: surface_kind(model, face),
            vertices: vertices.len(),
            edges,
            bounds: [
                um(lo[0]),
                um(lo[1]),
                um(lo[2]),
                um(hi[0]),
                um(hi[1]),
                um(hi[2]),
            ],
        }
    }
}

/// The chord `face` is drawn to: [`CHORD_PART`] of its size, within
/// [`FINEST`, `COARSEST`].
fn chord_of(model: &Model, face: &Shape) -> f64 {
    tess::guaranteed_bounds(model, face)
        .map_or(COARSEST, |(lo, hi)| (hi - lo).magnitude() * CHORD_PART)
        .clamp(FINEST, COARSEST)
}

impl Drawing {
    fn of(model: &Model, face: &Shape) -> Self {
        let tol = tess::tolerances();
        let chord = chord_of(model, face);
        let triangles: Vec<[Point; 3]> = Deflection::with_chord(chord)
            .ok()
            .and_then(|d| triangulate_face(model, face, d, tol).ok())
            .map(|mesh| {
                mesh.triangles
                    .iter()
                    .map(|t| t.map(|i| mesh.positions[i as usize]))
                    .collect()
            })
            .unwrap_or_default();
        // The face is sampled on its largest triangle. Triangles alike in
        // size (as along a helix) differ only by rounding, which differs
        // from one platform's maths to another's, so of every triangle
        // within `AREA_TIE` of the largest the last is taken.
        let areas: Vec<f64> = triangles
            .iter()
            .map(|[a, b, c]| ((*b - *a).cross(*c - *a)).magnitude())
            .collect();
        let largest = areas.iter().copied().fold(0.0, f64::max);
        let pick = pick();
        let alike: Vec<usize> = (0..areas.len())
            .rev()
            .filter(|&i| areas[i] >= largest * (1.0 - pick.tie))
            .collect();
        let sample = alike
            .get(pick.nth % alike.len().max(1))
            .copied()
            .filter(|_| largest > 0.0)
            .map(|i| {
                let [a, b, c] = triangles[i];
                let centre = Point::new(
                    (a.x + b.x + c.x) / 3.0,
                    (a.y + b.y + c.y) / 3.0,
                    (a.z + b.z + c.z) / 3.0,
                );
                let n = (b - a).cross(c - a);
                (centre, n * (1.0 / n.magnitude()))
            });
        let mut min = Point::new(f64::MAX, f64::MAX, f64::MAX);
        let mut max = Point::new(f64::MIN, f64::MIN, f64::MIN);
        for p in triangles.iter().flatten() {
            min = Point::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
            max = Point::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
        }
        Self {
            sample,
            triangles,
            min,
            max,
            chord,
        }
    }

    /// Whether `p`, a point drawn to `chord`, lies on the face.
    fn holds(&self, p: Point, chord: f64) -> bool {
        self.distance_to(p, chord).is_some()
    }

    /// How far `p`, a point drawn to `chord`, lies from the face's drawing,
    /// when near enough for the face to hold it.
    fn distance_to(&self, p: Point, chord: f64) -> Option<f64> {
        let reach = 2.0 * (self.chord + chord) + SLACK;
        if p.x < self.min.x - reach
            || p.y < self.min.y - reach
            || p.z < self.min.z - reach
            || p.x > self.max.x + reach
            || p.y > self.max.y + reach
            || p.z > self.max.z + reach
        {
            return None;
        }
        self.triangles
            .iter()
            .map(|t| point_triangle_distance(p, t))
            .filter(|d| *d <= reach)
            .min_by(f64::total_cmp)
    }
}

impl NamedFace {
    fn new(face: Shape) -> Self {
        Self {
            face,
            names: Vec::new(),
            maker: 0,
            drawing: OnceCell::new(),
            print: OnceCell::new(),
        }
    }

    fn drawing(&self, model: &Model) -> &Drawing {
        self.drawing.get_or_init(|| Drawing::of(model, &self.face))
    }

    fn print(&self, model: &Model) -> &Print {
        self.print.get_or_init(|| Print::of(model, &self.face))
    }

    /// [`Self::drawing`], taken from `twin`, the very same face, when it
    /// is drawn, and given to it when not.
    fn drawing_shared(&self, model: &Model, twin: Option<&NamedFace>) -> &Drawing {
        if let Some(drawn) = twin.and_then(|t| t.drawing.get()) {
            return self.drawing.get_or_init(|| drawn.clone());
        }
        let drawn = self.drawing(model);
        if let Some(twin) = twin {
            twin.drawing.get_or_init(|| drawn.clone());
        }
        drawn
    }

    /// `face`, the same face as this one under another shape: its maker,
    /// drawing and print as they are, no names yet.
    fn as_face(&self, face: Shape) -> Self {
        Self {
            face,
            names: Vec::new(),
            maker: self.maker,
            drawing: self.drawing.clone(),
            print: self.print.clone(),
        }
    }
}

/// The names of the faces of one solid.
#[derive(Debug, Clone, Default)]
pub(crate) struct NameMap {
    faces: Vec<NamedFace>,
    /// Where each face stands in `faces`: the first, of faces that are the
    /// same.
    index: HashMap<SameKey, usize>,
}

impl NameMap {
    /// The entry of `face`, when it is one of this solid's.
    fn named(&self, face: &Shape) -> Option<&NamedFace> {
        self.index
            .get(&SameKey(face.clone()))
            .map(|&i| &self.faces[i])
    }

    /// The names of `face`, when it is one of this solid's.
    pub fn names_of(&self, face: &Shape) -> &[TopoName] {
        self.named(face).map_or(&[], |f| f.names.as_slice())
    }

    /// The tag of the op that made `face`; zero when it is none of this
    /// solid's.
    pub fn maker_of(&self, face: &Shape) -> TopoName {
        self.named(face).map_or(0, |f| f.maker)
    }

    /// The one name a pick keeps of `face`: the least of its names.
    pub fn primary(&self, face: &Shape) -> TopoName {
        self.names_of(face).iter().copied().min().unwrap_or(0)
    }

    /// The names of `face` other than [`Self::primary`], ascending.
    pub fn others_of(&self, face: &Shape) -> Vec<TopoName> {
        let primary = self.primary(face);
        let mut others: Vec<TopoName> = self.names_of(face).to_vec();
        others.retain(|n| *n != 0 && *n != primary);
        others.sort_unstable();
        others.dedup();
        others
    }

    /// The faces of `root`, each named by `name`; faces left without a
    /// name are named afresh under `fresh`.
    pub fn assign(
        model: &Model,
        root: &Shape,
        fresh: TopoName,
        name: impl FnMut(&mut NamedFace) -> Vec<TopoName>,
    ) -> Self {
        Self::assign_reusing(model, root, fresh, &[], name)
    }

    /// [`Self::assign`], a face that is one of `known`'s keeping that
    /// face's names and drawing as they are.
    fn assign_reusing(
        model: &Model,
        root: &Shape,
        fresh: TopoName,
        known: &[&NameMap],
        mut name: impl FnMut(&mut NamedFace) -> Vec<TopoName>,
    ) -> Self {
        let faces = explore_unique(model, root, ShapeType::Face).unwrap_or_default();
        let mut map = NameMap {
            faces: Vec::with_capacity(faces.len()),
            index: HashMap::with_capacity(faces.len()),
        };
        for face in faces {
            let key = SameKey(face.clone());
            let kept = known.iter().find_map(|m| m.named(&face));
            let mut named = match kept {
                Some(f) => {
                    let mut same = f.as_face(face);
                    same.names = f.names.clone();
                    same
                }
                None => NamedFace::new(face),
            };
            if named.names.is_empty() {
                named.names = name(&mut named);
            }
            map.index.entry(key).or_insert(map.faces.len());
            map.faces.push(named);
        }
        map.name_the_rest(model, fresh);
        map.give_makers(known, fresh);
        map
    }

    /// Each face without a maker takes the maker of the face of `sources`
    /// it came from, the one whose names it carries most of (all of them);
    /// a face that came from none was made by the op tagged `fresh`.
    fn give_makers(&mut self, sources: &[&NameMap], fresh: TopoName) {
        let makers: Vec<&NamedFace> = sources
            .iter()
            .flat_map(|m| m.faces.iter())
            .filter(|g| g.maker != 0 && !g.names.is_empty())
            .collect();
        // A face carries all of a maker's names, so its first one: the
        // makers to look at are those whose first name the face carries.
        let mut by_first: HashMap<TopoName, Vec<usize>> = HashMap::new();
        for (i, g) in makers.iter().enumerate() {
            by_first.entry(g.names[0]).or_default().push(i);
        }
        for f in self.faces.iter_mut().filter(|f| f.maker == 0) {
            let mut candidates: Vec<usize> = f
                .names
                .iter()
                .filter_map(|n| by_first.get(n))
                .flatten()
                .copied()
                .collect();
            // In the sources' order, as the last of equals wins.
            candidates.sort_unstable();
            candidates.dedup();
            f.maker = candidates
                .into_iter()
                .map(|i| makers[i])
                .filter(|g| g.names.iter().all(|n| f.names.contains(n)))
                .max_by_key(|g| g.names.len())
                .map_or(fresh, |g| g.maker);
        }
    }

    /// The faces of `result`, each named after every face of `sources` it
    /// came from: as the kernel's `histories` of the op say, else as a
    /// face it looks just like or lies on, a face named by where it lies
    /// also after those it covers when the histories name no face; faces
    /// that came from none are named afresh under `fresh`.
    pub fn carry(
        model: &Model,
        result: &Shape,
        sources: &[&NameMap],
        fresh: TopoName,
        histories: &[History],
    ) -> Self {
        // Each source edge's two faces' names, for faces a kernel operation
        // generated from an edge (a fillet's blend).
        let source_faces = || sources.iter().flat_map(|s| s.faces.iter());
        let edges = OnceCell::new();
        let edge_names = |edge: &Shape| -> Option<TopoName> {
            let edges = edges.get_or_init(|| {
                let mut by_edge: HashMap<SameKey, Vec<TopoName>> = HashMap::new();
                for g in source_faces() {
                    let Some(least) = g.names.iter().copied().min() else {
                        continue;
                    };
                    for e in explore_unique(model, &g.face, ShapeType::Edge).unwrap_or_default() {
                        by_edge.entry(SameKey(e)).or_default().push(least);
                    }
                }
                by_edge
            });
            let mut faces: Vec<TopoName> = edges
                .get(&SameKey(edge.clone()))
                .cloned()
                .unwrap_or_default();
            faces.sort_unstable();
            faces.dedup();
            match faces.as_slice() {
                [a, b, ..] => {
                    let mut bytes = a.to_le_bytes().to_vec();
                    bytes.extend_from_slice(&b.to_le_bytes());
                    Some(naming::child(fresh, &bytes))
                }
                _ => None,
            }
        };
        let histories: Vec<Sources> = histories.iter().map(sources_of).collect();
        // Each print among the sources' faces: the first face with it, and
        // how many have it.
        let prints: OnceCell<HashMap<Print, (&NamedFace, usize)>> = OnceCell::new();
        let mut by_history = false;
        // How many faces each way named, for the chain's log.
        let mut counts = Counts::default();
        // The faces named by where they lie, the only ones a merge's cover
        // may add to.
        let mut lying: HashSet<SameKey> = HashSet::new();
        let map = Self::assign_reusing(model, result, fresh, sources, |f| {
            counts.asked += 1;
            // What the kernel says the face came from, first.
            if !histories.is_empty() {
                let came_from = ancestors(&f.face, &histories);
                let mut names: Vec<TopoName> = Vec::new();
                for shape in &came_from[1..] {
                    if let Some(g) = sources.iter().find_map(|s| s.named(shape)) {
                        names.extend(&g.names);
                    } else if model.kind_of(shape) == Ok(ShapeType::Edge)
                        && let Some(name) = edge_names(shape)
                    {
                        names.push(name);
                    }
                }
                if !names.is_empty() {
                    by_history = true;
                    counts.history += 1;
                    names.sort_unstable();
                    names.dedup();
                    return names;
                }
            }
            // A face the op left as it was, under another shape.
            let prints = prints.get_or_init(|| {
                let mut prints: HashMap<Print, (&NamedFace, usize)> = HashMap::new();
                for g in source_faces() {
                    prints
                        .entry(g.print(model).clone())
                        .and_modify(|(_, count)| *count += 1)
                        .or_insert((g, 1));
                }
                prints
            });
            if let Some(&(g, 1)) = prints.get(f.print(model)) {
                counts.print += 1;
                let names = g.names.clone();
                *f = g.as_face(f.face.clone());
                return names;
            }
            // Else where it lies: a piece lies on the face it was cut from.
            lying.insert(SameKey(f.face.clone()));
            let Some((p, _)) = f.drawing(model).sample else {
                counts.unplaced += 1;
                return Vec::new();
            };
            let chord = f.drawing(model).chord;
            let mut names: Vec<TopoName> = Vec::new();
            for g in source_faces() {
                if !g.names.is_empty() && g.drawing(model).holds(p, chord) {
                    names.extend(&g.names);
                }
            }
            if names.is_empty() {
                counts.unplaced += 1;
            } else {
                counts.lying += 1;
            }
            names
        });
        // Without the kernel's word, a face named by where it lies and
        // merged from others covers them.
        let covering = !by_history && !lying.is_empty();
        tracing::debug!(
            target: "printcad.chain",
            "faces {}: kept {}, by history {}, by print {}, by where they lie {}, afresh {}{}",
            map.faces.len(),
            map.faces.len() - counts.asked,
            counts.history,
            counts.print,
            counts.lying,
            counts.unplaced,
            if covering { ", with what they cover" } else { "" }
        );
        if covering {
            map.with_covered(model, sources, &lying)
        } else {
            map
        }
    }

    /// Names every face of `self` also after each source face whose
    /// inside it covers: what a merge of faces keeps. A source face's
    /// inside is covered by the faces it lies nearest (more than one only
    /// where it lies on their shared rim): a face's drawing reaches past
    /// its rim by its chord, which on a wide flat face takes in the inside
    /// of a narrow face beside it.
    /// Only the faces in `lying` take names this way; every face counts
    /// toward which lies nearest.
    fn with_covered(
        mut self,
        model: &Model,
        sources: &[&NameMap],
        lying: &HashSet<SameKey>,
    ) -> Self {
        // How far each source face's inside lies from the faces that hold
        // it, and from the nearest of them.
        let mut near: Vec<Vec<((usize, usize), f64)>> = vec![Vec::new(); self.faces.len()];
        let mut least: HashMap<(usize, usize), f64> = HashMap::new();
        for (fi, f) in self.faces.iter().enumerate() {
            // A face the op kept as it was is drawn once, for it and for
            // the source face it is.
            let twin = sources
                .iter()
                .find_map(|s| s.named(&f.face).filter(|g| g.face == f.face));
            for (si, source) in sources.iter().enumerate() {
                for (gi, g) in source.faces.iter().enumerate() {
                    if g.names.is_empty() {
                        continue;
                    }
                    let drawn = g.drawing(model);
                    let Some(d) = drawn.sample.and_then(|(p, _)| {
                        f.drawing_shared(model, twin).distance_to(p, drawn.chord)
                    }) else {
                        continue;
                    };
                    near[fi].push(((si, gi), d));
                    let best = least.entry((si, gi)).or_insert(f64::INFINITY);
                    *best = best.min(d);
                }
            }
        }
        for (f, near) in self.faces.iter_mut().zip(near) {
            if !lying.contains(&SameKey(f.face.clone())) {
                continue;
            }
            for ((si, gi), d) in near {
                if d <= least[&(si, gi)] + SLACK {
                    f.names.extend(&sources[si].faces[gi].names);
                }
            }
            f.names.sort_unstable();
            f.names.dedup();
        }
        self
    }

    /// Names the faces still without one: by kind of surface and the way
    /// the face looks, ties broken by where it is.
    fn name_the_rest(&mut self, model: &Model, fresh: TopoName) {
        self.name_ranked(model, fresh, &[], Rank::Where);
    }

    /// [`Self::name_the_rest`], the faces at `alike` ranking among them
    /// as if they had no name either, keeping the names they have, faces
    /// alike ranked by `rank_by`.
    fn name_ranked(&mut self, model: &Model, fresh: TopoName, alike: &[usize], rank_by: Rank) {
        let mut keyed: Vec<(TopoName, [f64; 3], usize)> = Vec::new();
        for (index, f) in self.faces.iter().enumerate() {
            if !f.names.is_empty() && !alike.contains(&index) {
                continue;
            }
            let (kind, facing, at) = match f.drawing(model).sample {
                Some((p, n)) => (
                    surface_kind(model, &f.face),
                    array(n).map(|c| (c * 100.0).round() as i64),
                    array(p),
                ),
                None => (0, [0; 3], [0.0; 3]),
            };
            let mut bytes = vec![b'f', kind];
            for c in facing {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
            keyed.push((naming::child(fresh, &bytes), at, index));
        }
        let levels = match rank_by {
            Rank::Where => levels(&keyed.iter().map(|k| k.1).collect::<Vec<_>>()),
            Rank::Built => vec![[0; 3]; keyed.len()],
        };
        let mut keyed: Vec<(TopoName, [usize; 3], usize)> = keyed
            .into_iter()
            .zip(levels)
            .map(|((key, _, index), level)| (key, level, index))
            .collect();
        keyed.sort();
        let mut alike_count: HashMap<TopoName, usize> = HashMap::new();
        for (key, _, _) in &keyed {
            *alike_count.entry(*key).or_default() += 1;
        }
        let mut previous: Option<TopoName> = None;
        let mut rank = 0u32;
        for (key, _, index) in keyed {
            rank = if previous == Some(key) { rank + 1 } else { 0 };
            previous = Some(key);
            if !self.faces[index].names.is_empty() {
                continue;
            }
            // Faces alike ranked as built take names of their own, so no
            // name a ranking by where they lie gave finds another of them.
            let name = if matches!(rank_by, Rank::Built) && alike_count[&key] > 1 {
                naming::child(key, &[&b"built"[..], &rank.to_le_bytes()].concat())
            } else if rank == 0 {
                key
            } else {
                naming::child(key, &rank.to_le_bytes())
            };
            self.faces[index].names.push(name);
        }
    }

    /// The faces of the solid, with their names.
    pub fn faces(&self) -> impl Iterator<Item = (&Shape, &[TopoName])> {
        self.faces.iter().map(|f| (&f.face, f.names.as_slice()))
    }
}

/// How faces whose kind of surface and facing are alike are put in order
/// to be told apart.
/// How [`NameMap::carry`] named the faces it was asked to name.
#[derive(Default)]
struct Counts {
    asked: usize,
    history: usize,
    print: usize,
    lying: usize,
    unplaced: usize,
}

#[derive(Clone, Copy)]
enum Rank {
    /// By where they lie.
    Where,
    /// In the order the kernel built them, the order of the solid's
    /// faces: the same on every platform, where faces built alike (the
    /// walls of a helix, turn after turn) lie wherever rounding puts
    /// their samples.
    Built,
}

/// Where each of `points` stands along each axis among the others, as
/// a level: points within [`LEVEL`] of one another along an axis share
/// a level on it, so a face and its copy moved along one axis are put in
/// order by that axis, never by rounding in another.
fn levels(points: &[[f64; 3]]) -> Vec<[usize; 3]> {
    let mut out = vec![[0; 3]; points.len()];
    for axis in 0..3 {
        let mut order: Vec<usize> = (0..points.len()).collect();
        order.sort_by(|&a, &b| points[a][axis].total_cmp(&points[b][axis]));
        let mut level = 0;
        for pair in order.windows(2) {
            if points[pair[1]][axis] - points[pair[0]][axis] > LEVEL {
                level += 1;
            }
            out[pair[1]][axis] = level;
        }
    }
    out
}

/// A number for the kind of surface a face lies on, as far as naming
/// needs to tell faces apart.
pub(crate) fn surface_kind(model: &Model, face: &Shape) -> u8 {
    let Some(NodeData::Face(data)) = model.node(face).map(|n| n.data()) else {
        return 0;
    };
    let Some(surface) = model.geometry().surface(data.surface) else {
        return 0;
    };
    // The surface's variant, by its name, is kind enough.
    let text = format!("{surface:?}");
    let word: String = text.chars().take_while(|c| c.is_alphanumeric()).collect();
    naming::name_of(word.as_bytes()).to_le_bytes()[0]
}

/// How a tool's walls follow the profile it sweeps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Walls {
    /// Each segment sweeps one wall; a segment the record traces to
    /// several faces names none of them by the record.
    One,
    /// Each segment sweeps a piece of wall leg after leg of a path: the
    /// first piece the kernel built takes the segment's name, the `k`th
    /// after it that name's child `k`. The ends are the faces the kernel
    /// marks as the sweep's start and end.
    Along,
    /// [`Walls::Along`], for a loft's runs between its sections: the
    /// pieces counted from the first section, each run sharing an edge
    /// with the one before (see `pieces_in_order`), whatever order the
    /// kernel built them in.
    Runs,
    /// A sheet's faces, swept from curves: each piece the record traces
    /// to a curve's segment named as [`Walls::Along`] names it, the rest
    /// afresh. A sheet has no ends.
    Sheet,
}

/// What a feature's tool sweeps, as its faces are named after it: a
/// point of its plane, the plane's normal, and the name of every segment
/// wire by wire with a point on it (none for a spline).
pub(crate) struct Swept {
    origin: Point,
    normal: Vector,
    segments: Vec<Vec<(TopoName, Option<Point>)>>,
}

impl Swept {
    /// A sketch's profile: its segments by the names the sketch gives them.
    pub fn of(profile: &Profile) -> Self {
        Self {
            origin: point(profile.plane.origin),
            normal: vector(profile.plane.normal),
            segments: profile_segments(profile),
        }
    }
}

/// The names of a feature's tool, which sweeps `swept`: each wall after
/// the segment it was swept from, as the kernel's record of the
/// tool's build says (`built`), the ends (flat faces square to the
/// profile's normal) after where they stand along it, the rest afresh
/// (faces alike told apart by the order the kernel built them in).
/// A face the record does not trace to a segment is named by where it
/// lies: after every segment whose middle lies on it. `walls` says how
/// the walls follow the profile.
pub(crate) fn tool_names(
    model: &Model,
    tool: &Shape,
    feature: TopoName,
    swept: &Swept,
    built: &ToolRecord,
    walls: Walls,
) -> NameMap {
    let (origin, normal) = (swept.origin, swept.normal);
    let segments = &swept.segments;
    let by_edge: HashMap<SameKey, (usize, usize)> = built
        .edges
        .iter()
        .map(|(edge, w, s)| (SameKey(edge.clone()), (*w, *s)))
        .collect();
    let histories: Vec<Sources> = built.histories.iter().map(sources_of).collect();
    let wall = |name: TopoName| naming::child(feature, &name.to_le_bytes());
    let end = |along: f64, chord: f64| {
        let end: &[u8] = if along.abs() <= 2.0 * chord + SLACK {
            b"start"
        } else if along > 0.0 {
            b"end"
        } else {
            b"back"
        };
        naming::child(feature, end)
    };
    let swept_of = |face: &Shape| -> Vec<(usize, usize)> {
        let mut swept: Vec<(usize, usize)> = if histories.is_empty() {
            Vec::new()
        } else {
            ancestors(face, &histories)
                .iter()
                .filter_map(|shape| by_edge.get(&SameKey(shape.clone())).copied())
                .collect()
        };
        swept.sort_unstable();
        swept.dedup();
        swept
    };
    let faces = explore_unique(model, tool, ShapeType::Face).unwrap_or_default();
    let traced: Vec<Vec<(usize, usize)>> = faces.iter().map(swept_of).collect();
    // A sheet whose record traces no face to its curves is named afresh,
    // by where its faces lie, as a tool without a record is.
    if walls == Walls::Sheet && traced.iter().all(Vec::is_empty) {
        return NameMap::assign(model, tool, feature, |_| Vec::new());
    }
    // A segment the record traces to several faces (a helix's wall, turn
    // after turn) names none of them by the record: the one holding the
    // segment's middle takes its name below, the rest are named afresh.
    let mut faces_of_segment: HashMap<(usize, usize), usize> = HashMap::new();
    for segment in traced.iter().flatten() {
        *faces_of_segment.entry(*segment).or_default() += 1;
    }
    // Along a path, which piece of its segment's wall each face is: in
    // the order the kernel built them, or for a loft's runs from its
    // first section.
    let mut faces_by_segment: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (f, swept) in traced.iter().enumerate() {
        for segment in swept {
            faces_by_segment.entry(*segment).or_default().push(f);
        }
    }
    let mut place: HashMap<((usize, usize), usize), u32> = HashMap::new();
    for (segment, mut held) in faces_by_segment {
        if walls == Walls::Runs && held.len() > 1 {
            let start = segments.get(segment.0).and_then(|w| w.get(segment.1)?.1);
            held = pieces_in_order(model, &faces, held, start);
        }
        for (k, f) in held.into_iter().enumerate() {
            place.insert((segment, f), k as u32);
        }
    }
    let piece: Vec<Vec<u32>> = traced
        .iter()
        .enumerate()
        .map(|(f, swept)| swept.iter().map(|segment| place[&(*segment, f)]).collect())
        .collect();
    let sweep_end = |face: &Shape| -> Option<&'static [u8]> {
        use ogeom::algo::sweep::roles::{SWEEP_BOTTOM, SWEEP_TOP};
        ancestors(face, &histories)
            .iter()
            .find_map(|shape| match model.provenance_of(shape)? {
                ogeom::core::Provenance::Derived { role, .. } if *role == SWEEP_BOTTOM => {
                    Some(&b"start"[..])
                }
                ogeom::core::Provenance::Derived { role, .. } if *role == SWEEP_TOP => {
                    Some(&b"end"[..])
                }
                _ => None,
            })
    };
    let name_face = |f: &mut NamedFace, swept: &[(usize, usize)], piece: &[u32]| {
        if matches!(walls, Walls::Along | Walls::Runs | Walls::Sheet) {
            if walls != Walls::Sheet
                && let Some(end) = sweep_end(&f.face)
            {
                return vec![naming::child(feature, end)];
            }
            let named: Vec<TopoName> = swept
                .iter()
                .zip(piece)
                .filter_map(|(&(w, s), &k)| Some((segments.get(w)?.get(s)?.0, k)))
                .map(|(name, k)| match k {
                    0 => wall(name),
                    k => naming::child(wall(name), &k.to_le_bytes()),
                })
                .collect();
            if !named.is_empty() || walls == Walls::Sheet {
                return named;
            }
        }
        if let Some((at, n)) = crate::ops::sweep::face_plane(model, &f.face)
            && n.vector().cross(normal).magnitude() < 1e-3
        {
            return vec![end((at - origin).dot(normal), chord_of(model, &f.face))];
        }
        let walls: Vec<TopoName> = swept
            .iter()
            .filter(|segment| faces_of_segment.get(segment).copied() == Some(1))
            .filter_map(|&(w, s)| segments.get(w)?.get(s))
            .filter(|(_, at)| at.is_some())
            .map(|(name, _)| wall(*name))
            .collect();
        if !walls.is_empty() {
            return walls;
        }
        // Where the record is silent: an end lies square to the sweep (a
        // segment's middle is on its rim, not on it), a wall holds the
        // middle of its segment.
        let drawn = f.drawing(model);
        match drawn.sample {
            Some((p, n)) if n.cross(normal).magnitude() < 1e-3 => {
                vec![end((p - origin).dot(normal), drawn.chord)]
            }
            _ => segments
                .iter()
                .flatten()
                .filter_map(|(name, at)| at.filter(|p| drawn.holds(*p, 0.0)).map(|_| *name))
                .map(wall)
                .collect(),
        }
    };
    let mut map = NameMap {
        faces: Vec::with_capacity(faces.len()),
        index: HashMap::with_capacity(faces.len()),
    };
    for ((face, swept), piece) in faces.into_iter().zip(&traced).zip(&piece) {
        let mut named = NamedFace::new(face.clone());
        named.names = name_face(&mut named, swept, piece);
        named.names.retain(|n| *n != 0);
        map.index.entry(SameKey(face)).or_insert(map.faces.len());
        map.faces.push(named);
    }
    // A face named afresh ranks among every face of its kind, named or not.
    let left: HashSet<u8> = map
        .faces
        .iter()
        .filter(|f| f.names.is_empty())
        .map(|f| surface_kind(model, &f.face))
        .collect();
    let alike: Vec<usize> = if left.is_empty() {
        Vec::new()
    } else {
        (0..map.faces.len())
            .filter(|&i| {
                !map.faces[i].names.is_empty()
                    && left.contains(&surface_kind(model, &map.faces[i].face))
            })
            .collect()
    };
    map.name_ranked(model, feature, &alike, Rank::Built);
    map.give_makers(&[], feature);
    map
}

/// `held`, indices into `faces` of the runs one segment sweeps between a
/// loft's sections, in the order the loft reaches them: first the piece nearest
/// `start`, a point of the segment where the sweep starts, then each time
/// the piece sharing an edge with the one before. Pieces the walk does not
/// reach (or all, without `start`) follow in the order given.
fn pieces_in_order(
    model: &Model,
    faces: &[Shape],
    held: Vec<usize>,
    start: Option<Point>,
) -> Vec<usize> {
    let Some(start) = start else {
        return held;
    };
    let tol = ogeom::core::Tolerances::millimetres();
    let reach = |f: usize| {
        ogeom::algo::PointDistance::of(model, &faces[f], tol)
            .and_then(|d| d.nearest(start, tol))
            .map_or(f64::INFINITY, |(distance, _)| distance)
    };
    let edges = |f: usize| -> HashSet<_> {
        explore_unique(model, &faces[f], ShapeType::Edge)
            .unwrap_or_default()
            .iter()
            .map(Shape::node)
            .collect()
    };
    let Some(first) = held
        .iter()
        .copied()
        .map(|f| (reach(f), f))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, f)| f)
    else {
        return held;
    };
    let bounds: HashMap<usize, HashSet<_>> = held.iter().map(|&f| (f, edges(f))).collect();
    let mut order = vec![first];
    while let Some(&last) = order.last() {
        let next = held
            .iter()
            .copied()
            .find(|f| !order.contains(f) && !bounds[f].is_disjoint(&bounds[&last]));
        match next {
            Some(f) => order.push(f),
            None => break,
        }
    }
    let rest: Vec<usize> = held.into_iter().filter(|f| !order.contains(f)).collect();
    order.extend(rest);
    order
}

/// The name of every segment of `profile`, wire by wire, and a point
/// inside it in the profile's plane in the world (none for a spline);
/// segments without a name are named by where they stand in the profile.
fn profile_segments(profile: &Profile) -> Vec<Vec<(TopoName, Option<Point>)>> {
    let plane = &profile.plane;
    let at = |[u, v]: [f64; 2]| {
        Point::new(
            plane.origin[0] + plane.x_axis[0] * u + plane.y_axis[0] * v,
            plane.origin[1] + plane.x_axis[1] * u + plane.y_axis[1] * v,
            plane.origin[2] + plane.x_axis[2] * u + plane.y_axis[2] * v,
        )
    };
    profile
        .wires
        .iter()
        .enumerate()
        .map(|(w, wire)| {
            wire.segments
                .iter()
                .enumerate()
                .map(|(s, segment)| {
                    let name = wire.name_of(s).unwrap_or_else(|| {
                        let mut bytes = (w as u32).to_le_bytes().to_vec();
                        bytes.extend_from_slice(&(s as u32).to_le_bytes());
                        naming::name_of(&bytes)
                    });
                    (name, segment_point(segment).map(at))
                })
                .collect()
        })
        .collect()
}

/// A point on `segment`, well away from its ends.
fn segment_point(segment: &ProfileSegment) -> Option<[f64; 2]> {
    Some(match segment {
        ProfileSegment::Line { start, end } => {
            [(start[0] + end[0]) / 2.0, (start[1] + end[1]) / 2.0]
        }
        ProfileSegment::Arc { mid, .. } => *mid,
        ProfileSegment::Circle { center, radius } => [center[0] + radius, center[1]],
        ProfileSegment::Ellipse { center, major, .. } => {
            [center[0] + major[0], center[1] + major[1]]
        }
        ProfileSegment::EllipseArc {
            center,
            major,
            ratio,
            start_param,
            end_param,
        } => {
            let t = (start_param + end_param) / 2.0;
            let minor = [-major[1] * ratio, major[0] * ratio];
            [
                center[0] + major[0] * t.cos() + minor[0] * t.sin(),
                center[1] + major[1] * t.cos() + minor[1] * t.sin(),
            ]
        }
        ProfileSegment::BSpline { .. } | ProfileSegment::Nurbs { .. } => return None,
    })
}

/// The distance from `p` to triangle `t`.
fn point_triangle_distance(p: Point, t: &[Point; 3]) -> f64 {
    let [x, y, z] = nearest::nearest_on_triangle(array(p), array(t[0]), array(t[1]), array(t[2]));
    (p - Point::new(x, y, z)).magnitude()
}

/// What the kernel's operations building a feature's tool did, oldest
/// first, and the edges of the profile it sweeps: each with the wire and
/// segment of the profile it was built from. A tool sweeping a face of
/// the solid holds what it sweeps too ([`record_face`]).
#[derive(Default)]
pub(crate) struct ToolRecord {
    histories: Vec<History>,
    edges: Vec<(Shape, usize, usize)>,
    face: Option<Swept>,
}

impl ToolRecord {
    /// The face of the solid the tool sweeps, its edges named after the
    /// faces across them, when [`record_face`] kept one.
    pub fn face(&self) -> Option<&Swept> {
        self.face.as_ref()
    }
}

/// While this lives, what the kernel's operations on this thread do is
/// kept for the tool they build ([`record_tool`], [`record_profile`]),
/// given back by [`ToolBuild::take`].
#[must_use]
pub(crate) struct ToolBuild;

impl ToolBuild {
    pub fn start() -> Self {
        TOOL.with(|t| *t.borrow_mut() = Some(ToolRecord::default()));
        ToolBuild
    }

    /// What was kept.
    pub fn take(self) -> ToolRecord {
        TOOL.with(|t| t.borrow_mut().take()).unwrap_or_default()
    }
}

impl Drop for ToolBuild {
    fn drop(&mut self) {
        TOOL.with(|t| t.borrow_mut().take());
    }
}

/// Keep what a kernel operation building a feature's tool did, while a
/// [`ToolBuild`] lives.
pub(crate) fn record_tool(history: &History) {
    TOOL.with(|t| {
        if let Some(record) = t.borrow_mut().as_mut() {
            record.histories.push(history.clone());
        }
    });
}

/// Keep the edges of `built`, the profile a feature's tool sweeps, while
/// a [`ToolBuild`] lives.
pub(crate) fn record_profile(built: &BuiltProfile) {
    TOOL.with(|t| {
        let mut t = t.borrow_mut();
        let Some(record) = t.as_mut() else {
            return;
        };
        for group in &built.groups {
            let wires = std::iter::once(&group.outer).chain(&group.holes);
            for (wire, &w) in wires.zip(&group.wire_indices) {
                for (s, edge) in wire.edges.iter().enumerate() {
                    record.edges.push((edge.clone(), w, s));
                }
            }
        }
    });
}

/// Keep the edges of `swept`, a flat face of the solid the op works on
/// or a copy of it (`face`), that a feature's tool sweeps along `normal`,
/// while a [`ToolBuild`] lives: the segments the tool's walls are named
/// after ([`ToolRecord::face`]). Each edge is named after the face of the
/// solid across its edge of `face` (that face's least name), so a wall
/// keeps its name while the faces round the swept one keep theirs; edges
/// between the same two faces are numbered in turn by where they lie.
/// Nothing is kept for a face whose neighbours have no names (a face of
/// another body's shape).
pub(crate) fn record_face(
    model: &Model,
    face: &Shape,
    swept: &Shape,
    origin: Point,
    normal: Vector,
) {
    if TOOL.with(|t| t.borrow().as_ref().is_none_or(|r| !r.edges.is_empty())) {
        return;
    }
    let edges = explore_unique(model, face, ShapeType::Edge).unwrap_or_default();
    // A copy holds its edges in the order the face does.
    let copied = explore_unique(model, swept, ShapeType::Edge).unwrap_or_default();
    if copied.len() != edges.len() {
        return;
    }
    let own: HashSet<SameKey> = edges.iter().cloned().map(SameKey).collect();
    let across: HashMap<SameKey, TopoName> = CURRENT.with(|c| {
        let mut across = HashMap::new();
        let current = c.borrow();
        let Some(map) = current.as_ref() else {
            return across;
        };
        let this = SameKey(face.clone());
        for g in map.faces.iter().filter(|g| SameKey(g.face.clone()) != this) {
            let Some(least) = g.names.iter().copied().min() else {
                continue;
            };
            for e in explore_unique(model, &g.face, ShapeType::Edge).unwrap_or_default() {
                let key = SameKey(e);
                if own.contains(&key) {
                    let name = across.entry(key).or_insert(least);
                    *name = (*name).min(least);
                }
            }
        }
        across
    });
    if across.is_empty() {
        return;
    }
    let mut named: Vec<(TopoName, Option<Point>)> = edges
        .iter()
        .map(|edge| {
            let name = across.get(&SameKey(edge.clone())).copied().unwrap_or(0);
            (name, edge_middle(model, edge))
        })
        .collect();
    // Edges sharing a name take it in turn, by where their middles lie.
    let mut by_name: HashMap<TopoName, Vec<usize>> = HashMap::new();
    for (i, (name, _)) in named.iter().enumerate() {
        by_name.entry(*name).or_default().push(i);
    }
    let at = |i: usize| {
        named[i]
            .1
            .map_or([0; 3], |p| array(p).map(|c| (c * 1e3).round() as i64))
    };
    let mut renamed: Vec<(usize, TopoName)> = Vec::new();
    for (name, mut held) in by_name {
        if held.len() < 2 && name != 0 {
            continue;
        }
        held.sort_by_key(|&i| at(i));
        let base = if name == 0 {
            naming::name_of(b"rim")
        } else {
            name
        };
        for (k, i) in held.into_iter().enumerate() {
            renamed.push((
                i,
                if k == 0 {
                    base
                } else {
                    naming::child(base, &(k as u32).to_le_bytes())
                },
            ));
        }
    }
    for (i, name) in renamed {
        named[i].0 = name;
    }
    TOOL.with(|t| {
        let mut t = t.borrow_mut();
        // The first section kept is the one the walls are named after.
        let Some(record) = t.as_mut().filter(|r| r.edges.is_empty()) else {
            return;
        };
        for (s, edge) in copied.into_iter().enumerate() {
            record.edges.push((edge, 0, s));
        }
        record.face = Some(Swept {
            origin,
            normal,
            segments: vec![named],
        });
    });
}

/// Keep `edges`, one curve a sheet is swept from, each named as `names`
/// says (one per edge, in order), while a [`ToolBuild`] lives: the
/// segments of the sheet's [`ToolRecord::face`], curve after curve.
pub(crate) fn record_curve(edges: &[Shape], names: Vec<(TopoName, Option<Point>)>) {
    if edges.len() != names.len() {
        return;
    }
    TOOL.with(|t| {
        let mut t = t.borrow_mut();
        let Some(record) = t.as_mut() else {
            return;
        };
        let swept = record.face.get_or_insert_with(|| Swept {
            origin: Point::new(0.0, 0.0, 0.0),
            normal: Vector::new(0.0, 0.0, 0.0),
            segments: Vec::new(),
        });
        let w = swept.segments.len();
        swept.segments.push(names);
        for (s, edge) in edges.iter().enumerate() {
            record.edges.push((edge.clone(), w, s));
        }
    });
}

/// The names of one sketch wire's segments, as a profile's are named
/// ([`Swept::of`]).
pub(crate) fn wire_names(
    plane: &kernel_api::ProfilePlane,
    wire: &kernel_api::ProfileWire,
) -> Vec<(TopoName, Option<Point>)> {
    profile_segments(&Profile {
        plane: *plane,
        wires: vec![wire.clone()],
    })
    .pop()
    .unwrap_or_default()
}

/// The name each of `edges`, edges of the solid the op on this thread
/// works on, takes as a curve a sheet is swept from: after the two faces
/// it runs between (their least names), or the one face it bounds.
pub(crate) fn edge_names(model: &Model, edges: &[Shape]) -> Vec<(TopoName, Option<Point>)> {
    let mut by_edge: HashMap<SameKey, Vec<TopoName>> = HashMap::new();
    CURRENT.with(|c| {
        let current = c.borrow();
        let Some(map) = current.as_ref() else {
            return;
        };
        let wanted: HashSet<SameKey> = edges.iter().cloned().map(SameKey).collect();
        for f in &map.faces {
            let Some(least) = f.names.iter().copied().min() else {
                continue;
            };
            for e in explore_unique(model, &f.face, ShapeType::Edge).unwrap_or_default() {
                let key = SameKey(e);
                if wanted.contains(&key) {
                    by_edge.entry(key).or_default().push(least);
                }
            }
        }
    });
    edges
        .iter()
        .map(|edge| {
            let mut faces = by_edge
                .get(&SameKey(edge.clone()))
                .cloned()
                .unwrap_or_default();
            faces.sort_unstable();
            faces.dedup();
            let name = match faces.as_slice() {
                [] => 0,
                [one] => *one,
                [a, b, ..] => {
                    let mut bytes = a.to_le_bytes().to_vec();
                    bytes.extend_from_slice(&b.to_le_bytes());
                    naming::name_of(&bytes)
                }
            };
            (name, edge_middle(model, edge))
        })
        .collect()
}

/// A point halfway along `edge`'s drawn line.
fn edge_middle(model: &Model, edge: &Shape) -> Option<Point> {
    let deflection = Deflection::with_chord(FINEST * 4.0).ok()?;
    let line = ogeom::mesh::polyline_of_edge(model, edge, deflection, tess::tolerances()).ok()?;
    line.get(line.len() / 2).copied()
}

thread_local! {
    /// What the tool being built on this thread was built by.
    static TOOL: RefCell<Option<ToolRecord>> = const { RefCell::new(None) };
    /// The names of the solid the op running on this thread works on.
    static CURRENT: RefCell<Option<NameMap>> = const { RefCell::new(None) };
    /// What the kernel said the op running on this thread did, one record
    /// per kernel operation, in order.
    static HISTORIES: RefCell<Vec<History>> = const { RefCell::new(Vec::new()) };
}

/// Keep what a kernel operation of the op running on this thread did:
/// the result's faces are named from it (see [`NameMap::carry`]), and,
/// while a [`ToolBuild`] lives, the tool's (see [`tool_names`]).
pub(crate) fn record(history: &History) {
    HISTORIES.with(|h| h.borrow_mut().push(history.clone()));
    record_tool(history);
}

/// The names of the solid the ops on this thread work on, while this
/// lives: set by [`set_current`], given back by [`Current::take`], and
/// cleared when dropped (an op that failed).
#[must_use]
pub(crate) struct Current;

impl Current {
    /// The names, given back.
    pub fn take(self) -> NameMap {
        CURRENT.with(|c| c.borrow_mut().take()).unwrap_or_default()
    }

    /// The names, given back, and what the kernel's operations did while
    /// they were set, in order.
    pub fn take_with_histories(self) -> (NameMap, Vec<History>) {
        let histories = HISTORIES.with(|h| std::mem::take(&mut *h.borrow_mut()));
        (self.take(), histories)
    }
}

impl Drop for Current {
    fn drop(&mut self) {
        CURRENT.with(|c| c.borrow_mut().take());
        HISTORIES.with(|h| h.borrow_mut().clear());
    }
}

/// Whether the names of the solid the op on this thread works on are set:
/// a reference whose names [`find_face`] or [`find_edge`] miss then lost
/// them, rather than being asked where no names are kept.
pub(crate) fn names_known() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}

/// Make `names` the names of the solid the ops on this thread work on, and
/// start keeping what the kernel's operations do.
pub(crate) fn set_current(names: NameMap) -> Current {
    CURRENT.with(|c| *c.borrow_mut() = Some(names));
    HISTORIES.with(|h| h.borrow_mut().clear());
    Current
}

/// The faces of `result` an op made or changed: all of them but those it
/// carried over from `base` untouched, the same face or an exact copy of
/// it through every one of the op's kernel operations (`histories`, in
/// order). What the refine after a feature looks around.
pub(crate) fn touched_faces(
    model: &Model,
    base: &Shape,
    result: &Shape,
    histories: &[History],
) -> Vec<Shape> {
    let mut kept: std::collections::HashSet<SameKey> = explore_unique(model, base, ShapeType::Face)
        .unwrap_or_default()
        .into_iter()
        .map(SameKey)
        .collect();
    for history in histories {
        kept = kept
            .into_iter()
            .filter_map(|SameKey(face)| {
                if history.is_affected(&face) {
                    history.copy_of(&face).cloned().map(SameKey)
                } else {
                    Some(SameKey(face))
                }
            })
            .collect();
    }
    explore_unique(model, result, ShapeType::Face)
        .unwrap_or_default()
        .into_iter()
        .filter(|face| !kept.contains(&SameKey(face.clone())))
        .collect()
}

/// A kernel operation's record turned about: each shape it made, with the
/// shapes it made it from.
type Sources = std::collections::HashMap<SameKey, Vec<Shape>>;

fn sources_of(history: &History) -> Sources {
    let mut out: Sources = std::collections::HashMap::new();
    for input in history.inputs() {
        for made in history
            .modified(&input)
            .iter()
            .chain(history.generated(&input))
        {
            out.entry(SameKey(made.clone()))
                .or_default()
                .push(input.clone());
        }
    }
    out
}

/// Every shape `face` came from through `histories` (the kernel's records
/// of the operations that made it, oldest first, each turned about by
/// [`sources_of`]), `face` included: what each operation modified into it
/// or generated it from, followed back operation by operation.
fn ancestors(face: &Shape, histories: &[Sources]) -> Vec<Shape> {
    ancestors_through(face, histories.iter())
}

/// [`ancestors`], through `histories` given as an iterator, oldest first.
fn ancestors_through<'a>(
    face: &Shape,
    histories: impl DoubleEndedIterator<Item = &'a Sources>,
) -> Vec<Shape> {
    let mut all: Vec<Shape> = vec![face.clone()];
    let mut frontier: Vec<Shape> = vec![face.clone()];
    for sources in histories.rev() {
        let mut next: Vec<Shape> = Vec::new();
        for shape in &frontier {
            match sources.get(&SameKey(shape.clone())) {
                Some(inputs) => {
                    for input in inputs {
                        if !all
                            .iter()
                            .any(|a| SameKey(a.clone()) == SameKey(input.clone()))
                        {
                            all.push(input.clone());
                        }
                        next.push(input.clone());
                    }
                }
                // A shape this operation did not make was there before it.
                None => next.push(shape.clone()),
            }
        }
        frontier = next;
    }
    all
}

/// A region of a sketch projected onto a face, thickened into a slab:
/// the slab, the piece of the face it was thickened from, and the
/// kernel's records of the piece's copy and its thickening, in order.
pub(crate) struct Slab {
    pub solid: Shape,
    pub piece: Shape,
    pub histories: Vec<History>,
}

/// The names of the faces of `tool`, the slabs a feature tagged `feature`
/// raises or sinks where `profile` lands on the solid, from the kernel's
/// records: `splits`, the faces' splits along the sketch's curves, oldest
/// first, and each slab's own. `segment_of` gives each edge the split
/// went along the profile's wire and segment it was laid from.
///
/// A wall the thickening made from an edge the split laid along a
/// segment is named after that segment, as a swept wall is; where a
/// segment's walls are several, the first in the slabs' order takes the
/// name and the `k`th after it that name's child `k`. A slab's top or
/// floor, made from its piece, takes the child `cap` of the least name of
/// its walls. Faces the records trace to neither are named afresh.
pub(crate) fn slab_names(
    model: &Model,
    tool: &Shape,
    feature: TopoName,
    profile: &Profile,
    segment_of: &HashMap<SameKey, (usize, usize)>,
    splits: &[History],
    slabs: &[Slab],
) -> NameMap {
    let started = std::time::Instant::now();
    let segments = profile_segments(profile);
    let splits: Vec<Sources> = splits.iter().map(sources_of).collect();
    let wall = |name: TopoName| naming::child(feature, &name.to_le_bytes());
    let mut seen: HashMap<(usize, usize), u32> = HashMap::new();
    let mut names: HashMap<SameKey, Vec<TopoName>> = HashMap::new();
    for slab in slabs {
        let own: Vec<Sources> = slab.histories.iter().map(sources_of).collect();
        let piece = SameKey(slab.piece.clone());
        let mut walls: Vec<TopoName> = Vec::new();
        let mut caps: Vec<Shape> = Vec::new();
        for face in explore_unique(model, &slab.solid, ShapeType::Face).unwrap_or_default() {
            let came_from = ancestors_through(&face, splits.iter().chain(&own));
            let mut swept: Vec<(usize, usize)> = came_from
                .iter()
                .filter_map(|shape| segment_of.get(&SameKey(shape.clone())).copied())
                .collect();
            swept.sort_unstable();
            swept.dedup();
            if swept.is_empty() {
                if came_from
                    .iter()
                    .any(|shape| SameKey(shape.clone()) == piece)
                {
                    caps.push(face);
                }
                continue;
            }
            let named: Vec<TopoName> = swept
                .iter()
                .filter_map(|&(w, s)| Some(((w, s), segments.get(w)?.get(s)?.0)))
                .map(|(segment, name)| {
                    let k = seen.entry(segment).or_default();
                    let name = match *k {
                        0 => wall(name),
                        k => naming::child(wall(name), &k.to_le_bytes()),
                    };
                    *k += 1;
                    name
                })
                .collect();
            walls.extend(&named);
            names.insert(SameKey(face), named);
        }
        if let Some(least) = walls.iter().copied().min() {
            for cap in caps {
                names.insert(SameKey(cap), vec![naming::child(least, b"cap")]);
            }
        }
    }
    let mut left = 0usize;
    let map = NameMap::assign(model, tool, feature, |f| {
        let named = names.get(&SameKey(f.face.clone())).cloned();
        left += usize::from(named.is_none());
        named.unwrap_or_default()
    });
    tracing::debug!(
        target: "printcad.chain",
        "slab faces named from the record {}, afresh {left}: {:.1} ms",
        names.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    map
}

/// The face of `root` named `name`: the one bearing the name, or, among
/// several (a face a later feature split), the one nearest `near`. `None`
/// when no face of `root` bears it, or no names are set.
pub(crate) fn find_face(model: &Model, root: &Shape, name: TopoName, near: Point) -> Option<Shape> {
    if name == 0 {
        return None;
    }
    let own = own_faces(model, root)?;
    let candidates: Vec<NamedFace> = CURRENT.with(|c| {
        let current = c.borrow();
        let map = current.as_ref()?;
        Some(
            map.faces
                .iter()
                .filter(|f| f.names.contains(&name))
                .filter(|f| own.contains(&SameKey(f.face.clone())))
                .cloned()
                .collect(),
        )
    })?;
    nearest(model, &candidates, near)
}

/// The edge of `root` between faces named `faces`: among several, the one
/// whose drawn line passes nearest `near`. `None` when no such edge,
/// or no names are set.
pub(crate) fn find_edge(
    model: &Model,
    root: &Shape,
    faces: [TopoName; 2],
    near: Point,
) -> Option<Shape> {
    if faces.contains(&0) {
        return None;
    }
    let own = own_faces(model, root)?;
    let (a, b): (Vec<Shape>, Vec<Shape>) = CURRENT.with(|c| {
        let current = c.borrow();
        let map = current.as_ref()?;
        let named = |name: TopoName| -> Vec<Shape> {
            map.faces
                .iter()
                .filter(|f| f.names.contains(&name))
                .filter(|f| own.contains(&SameKey(f.face.clone())))
                .map(|f| f.face.clone())
                .collect()
        };
        Some((named(faces[0]), named(faces[1])))
    })?;
    let edges_of = |faces: &[Shape]| -> Vec<Shape> {
        faces
            .iter()
            .flat_map(|f| explore_unique(model, f, ShapeType::Edge).unwrap_or_default())
            .collect()
    };
    let (ea, eb) = (edges_of(&a), edges_of(&b));
    let shared: Vec<Shape> = ea
        .into_iter()
        .filter(|e| eb.iter().any(|o| SameKey(o.clone()) == SameKey(e.clone())))
        .collect();
    match shared.len() {
        0 => None,
        1 => shared.into_iter().next(),
        _ => shared
            .into_iter()
            .map(|e| (edge_distance(model, &e, near), e))
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, e)| e),
    }
}

/// The faces of `root`.
fn own_faces(model: &Model, root: &Shape) -> Option<HashSet<SameKey>> {
    let faces = explore_unique(model, root, ShapeType::Face).ok()?;
    Some(faces.into_iter().map(SameKey).collect())
}

/// Of `candidates`, the face nearest `near`; the one there is, undrawn.
fn nearest(model: &Model, candidates: &[NamedFace], near: Point) -> Option<Shape> {
    if let [one] = candidates {
        return Some(one.face.clone());
    }
    candidates
        .iter()
        .map(|f| {
            let d = f
                .drawing(model)
                .triangles
                .iter()
                .map(|t| point_triangle_distance(near, t))
                .fold(f64::MAX, f64::min);
            (d, f.face.clone())
        })
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, face)| face)
}

/// How far `near` is from `edge`'s drawn polyline.
fn edge_distance(model: &Model, edge: &Shape, near: Point) -> f64 {
    let tol = tess::tolerances();
    let Ok(deflection) = Deflection::with_chord(FINEST * 4.0) else {
        return f64::MAX;
    };
    let Ok(line) = ogeom::mesh::polyline_of_edge(model, edge, deflection, tol) else {
        return f64::MAX;
    };
    line.windows(2)
        .map(|pair| {
            let [x, y, z] =
                nearest::nearest_on_segment(array(near), array(pair[0]), array(pair[1]));
            (near - Point::new(x, y, z)).magnitude()
        })
        .fold(f64::MAX, f64::min)
}

/// The names of the two faces each of `edges` runs between, in their
/// order: what a pick keeps of an edge.
pub(crate) fn edge_faces(model: &Model, names: &NameMap, edges: &[Shape]) -> Vec<[TopoName; 2]> {
    let mut by_edge: HashMap<SameKey, Vec<TopoName>> = HashMap::new();
    for (face, _) in names.faces() {
        let primary = names.primary(face);
        for edge in explore_unique(model, face, ShapeType::Edge).unwrap_or_default() {
            by_edge.entry(SameKey(edge)).or_default().push(primary);
        }
    }
    edges
        .iter()
        .map(|edge| {
            let list = by_edge
                .get(&SameKey(edge.clone()))
                .map_or(&[][..], Vec::as_slice);
            match list {
                [a, b, ..] => {
                    let (a, b) = if a <= b { (*a, *b) } else { (*b, *a) };
                    [a, b]
                }
                _ => [0, 0],
            }
        })
        .collect()
}

/// [`edge_faces`] by the names of the solid the op running on this thread
/// works on; none named without them.
pub(crate) fn current_edge_faces(model: &Model, edges: &[Shape]) -> Vec<[TopoName; 2]> {
    CURRENT.with(|c| match c.borrow().as_ref() {
        Some(names) => edge_faces(model, names, edges),
        None => vec![[0, 0]; edges.len()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_api::{
        BooleanOp, ProfilePlane, ProfileWire, SolidOp, SweepKind, TessellationSettings,
    };

    /// The names of a helix's faces, in the order the kernel built them,
    /// each face sampled by `pick`.
    fn helix_names(pick: Pick) -> Vec<TopoName> {
        let corners = [[10.0, 0.0], [12.0, 0.0], [12.0, 2.0], [10.0, 2.0]];
        let profile = Profile {
            plane: ProfilePlane {
                origin: [0.0; 3],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
            },
            wires: vec![ProfileWire {
                segments: (0..4)
                    .map(|i| ProfileSegment::Line {
                        start: corners[i],
                        end: corners[(i + 1) % 4],
                    })
                    .collect(),
                names: (1..=4u8).map(|i| naming::name_of(&[i])).collect(),
            }],
        };
        let ops = [SolidOp::Sweep {
            profile,
            kind: SweepKind::Helix {
                axis_origin: [0.0, 0.0],
                axis_dir: [0.0, 1.0],
                pitch: 5.0,
                height: 10.0,
                left_handed: false,
                cone_angle_deg: 0.0,
                reversed: false,
                turns: None,
                growth: None,
                through_all: false,
            },
            op: BooleanOp::NewSolid,
        }];
        TEST_PICK.set(pick);
        let built = crate::OgeomKernel::new().execute_solid_chain(
            crate::ChainRequest::new(&ops, &TessellationSettings::default()).tags(&[1007]),
        );
        TEST_PICK.set(PICK);
        built.unwrap().mesh.face_names
    }

    /// A helix's walls are named apart by the order the kernel built them
    /// in, not by the triangle each is sampled on: triangles alike in
    /// size along a helix are told apart by rounding alone, which another
    /// platform's maths does otherwise, and any of them names the faces
    /// alike.
    #[test]
    fn a_helix_names_its_faces_alike_whichever_like_triangle_it_samples() {
        let want = helix_names(PICK);
        assert!(want.iter().all(|n| *n != 0), "every face is named");
        let picks = (1..8)
            .map(|nth| Pick { tie: AREA_TIE, nth })
            .chain([Pick { tie: 0.0, nth: 0 }]);
        for pick in picks {
            assert_eq!(
                helix_names(pick),
                want,
                "the faces sampled on the triangle {} from the last within {:e} of the largest",
                pick.nth,
                pick.tie
            );
        }
    }
}
