//! `execute_solid_chain`: threads one in-memory `(Model, Shape)` through a
//! body's `SolidOp` list. Native-format blobs appear only at the boundaries:
//! the final result out, and `SolidOp::Boolean`'s external tool in. Tool
//! snapshots for patterns are in-model `Shape`s, with no per-op serialization.

mod history;
use history::{History, Step};
use kernel_api::{
    BoolKind, BooleanOp, ChainError, ChainProbe, ChainProjection, FeaturePreview, OpWarning,
    ProbeAnswer, ProjectedEdge, SolidBuildResult, SolidOp, TessellationSettings,
};
use kernel_api::{TopoName, naming as names};
use ogeom::math::Point;
use ogeom::topo::{Model, Shape, ShapeType, explore_unique};
use std::sync::Arc;

use crate::convert::{array, point};
use crate::limit_reading::{LimitKeys, LimitReading, SharedMemo};
use crate::naming::{self, NameMap};
use crate::ops::{self, pattern};
use crate::{progress, tess};

#[derive(Clone)]
struct ToolSnapshot {
    op: SolidOp,
    subtractive: bool,
    /// The tool itself, for an op a pattern cannot re-run elsewhere:
    /// one that reads a face of its base or carries a handed twist.
    solid: Option<Shape>,
}

impl ToolSnapshot {
    /// The tool a pattern can repeat: one that adds or cuts. A tool that
    /// keeps only what it shares with the body has none, since each copy
    /// would keep less of what the one before left.
    fn of(op: &SolidOp, boolean: BooleanOp, solid: Option<Shape>) -> Option<Self> {
        (boolean != BooleanOp::Common).then(|| ToolSnapshot {
            op: op.clone(),
            subtractive: boolean == BooleanOp::Cut,
            solid,
        })
    }
}

/// How many states a [`ChainCache`] keeps.
const KEPT_STATES: usize = 4;

/// The chain as it stood at the start of one of its ops: what a later
/// build whose history agrees up to there resumes from.
struct Saved {
    /// How many ops came before, and their key (see [`prefix_keys`]).
    at: usize,
    key: u64,
    history: Arc<History>,
    current: Option<Shape>,
    names: NameMap,
    tools: Vec<Option<ToolSnapshot>>,
    /// The faces the op before `at` made or changed, which a refine at
    /// `at` looks around.
    touched: Option<Vec<Shape>>,
    /// The probes asked of the solid before `at`, with their answers.
    answered: Vec<(ChainProbe, Answered<ProbeAnswer>)>,
    /// The projections asked of the solid before `at`, with what they came
    /// to.
    projected: Vec<(ChainProjection, Projected)>,
    /// The warnings of the ops before `at`.
    warned: Vec<OpWarning>,
    /// The achieved bounds of certified pipe ops before `at`.
    pipe_errors: Vec<(usize, f64)>,
    /// The solid before the first op of the feature `at` belongs to, and
    /// what that feature's ops so far would say if it changed nothing.
    feature: FeatureStart,
}

/// The solid a feature's ops began with, and what the first of them that
/// adds or removes material says if the feature changes nothing
/// ([`crate::unchanged::said_of`]).
#[derive(Clone, Default)]
struct FeatureStart {
    solid: Option<Shape>,
    said: Option<&'static str>,
}

/// What a projection came to: its curves, or why there are none.
type Projected = Answered<Vec<ProjectedEdge>>;

/// What a probe or projection came to, and what finding it was warned of.
type Answered<T> = (Result<T, String>, Option<String>);

/// What one body's builds keep between them, so the next build replays
/// only the history after what changed: the chain's state at the start of
/// the op the last edit changed, and at the end of the chain. A build
/// whose ops agree with a kept state's up to its point resumes there.
#[derive(Default)]
pub struct ChainCache {
    /// Newest last.
    saved: Vec<Saved>,
    /// Each op's key in the last build.
    last: Vec<u64>,
    /// How many ops the last build took from a kept state.
    resumed: usize,
    /// The last build's edited op, what came of it and what followed.
    after_edit: Option<AfterEdit>,
    /// The last build's edited op made the solid the build before's did,
    /// and the rest of its result was that build's.
    reused: bool,
    /// The meshes, boxes and outlines of the faces the builds before drew.
    faces: crate::reuse::FaceMeshes,
    /// Keep every edited op's solid for the next build to compare, whatever
    /// the build's timings say it is worth.
    every_edit: bool,
    /// The size limits of previewed fillets and chamfers, read in their
    /// builds or after them.
    limits: SharedMemo,
    /// The last build's previewed limit, left to be read after it
    /// ([`crate::ChainRequest::defer_limit`]).
    reading: Option<LimitReading>,
}

/// What a build made of its edited op (the first that differs from the
/// build before) and of everything after it: when the next build's same op
/// makes the same solid and nothing after it differs, the rest is the same
/// too, and its result is this one's.
struct AfterEdit {
    at: usize,
    /// The ops after `at`, the meshing settings, the probes and the
    /// projections.
    tail: u64,
    /// The snapshot of the solid the op made, hashed; `None` when the ops
    /// after it took less than twice as long as writing a snapshot, too
    /// little to be worth the comparison (unless the cache keeps every
    /// edit).
    solid: Option<u64>,
    result: SolidBuildResult,
}

impl ChainCache {
    /// Where a build of `prefix` (see [`prefix_keys`]) can resume: the
    /// kept state furthest along that agrees with it, no later than the
    /// previewed feature's start and with every probe and projection asked
    /// before it answered.
    fn resume_point(
        &self,
        prefix: &[u64],
        preview: Option<&std::ops::Range<usize>>,
        probes: &[ChainProbe],
        projections: &[ChainProjection],
    ) -> Option<&Saved> {
        self.saved
            .iter()
            .filter(|s| s.at > 0 && prefix.get(s.at) == Some(&s.key))
            .filter(|s| preview.is_none_or(|r| s.at <= r.start))
            .filter(|s| {
                probes
                    .iter()
                    .filter(|p| p.after_op < s.at)
                    .all(|p| s.answered.iter().any(|(q, _)| q == p))
            })
            .filter(|s| {
                projections
                    .iter()
                    .filter(|p| p.after_op < s.at)
                    .all(|p| s.projected.iter().any(|(q, _)| q == p))
            })
            .max_by_key(|s| s.at)
    }

    /// Keep `state`, in place of one with the same key; the oldest goes
    /// when there are too many.
    fn keep(&mut self, state: Saved) {
        self.saved.retain(|s| s.key != state.key);
        self.saved.push(state);
        if self.saved.len() > KEPT_STATES {
            self.saved.remove(0);
        }
    }

    /// How many ops the last build took from a kept state rather than
    /// building them: zero for a build from the first op.
    pub fn resumed(&self) -> usize {
        self.resumed
    }

    /// A cache that keeps every edited op's solid for comparison, rather than
    /// only those whose following ops took long enough to be worth it:
    /// what it reuses then depends on the history alone, not on how fast
    /// the machine built it.
    pub fn keeping_every_edit() -> Self {
        Self {
            every_edit: true,
            ..Self::default()
        }
    }

    /// Whether the last build stopped at its edited op, which made the
    /// solid the build before's did, and took the rest from that build.
    pub fn reused(&self) -> bool {
        self.reused
    }

    /// The size limit the last build left to be read after it, taken out:
    /// `None` when it previewed none, read it inline or found it known.
    pub fn take_limit_reading(&mut self) -> Option<LimitReading> {
        self.reading.take()
    }

    /// How many states it keeps.
    pub fn len(&self) -> usize {
        self.saved.len()
    }

    /// Whether it keeps none.
    pub fn is_empty(&self) -> bool {
        self.saved.is_empty()
    }
}

/// Hash a value by its JSON. One that did not serialize hashes as a
/// number never used before, so its key matches nothing cached.
fn hash_json(json: serde_json::Result<Vec<u8>>, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    static UNMATCHED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    match json {
        Ok(bytes) => bytes.hash(hasher),
        Err(_) => UNMATCHED
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .hash(hasher),
    }
}

/// Each op's key: the op and its tag.
fn op_keys(
    ops_list: &[SolidOp],
    tags: &[TopoName],
    withheld: &[bool],
    patterned: &[bool],
) -> Vec<u64> {
    use std::hash::{Hash, Hasher};
    ops_list
        .iter()
        .zip(tags)
        .enumerate()
        .map(|(index, (op, tag))| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            hash_json(serde_json::to_vec(op), &mut hasher);
            // Nonfinite requests must not share JSON null's cache key
            // with an ordinary pipe.
            match op.inner() {
                SolidOp::Pipe { certification, .. }
                | SolidOp::PipeThrough { certification, .. } => {
                    certification.map(f64::to_bits).hash(&mut hasher);
                }
                _ => {}
            }
            tag.hash(&mut hasher);
            // An op a later pattern leaves out builds another solid.
            withheld[index].hash(&mut hasher);
            // A pattern needs the removed groove in the cached tool list.
            if matches!(
                op.inner(),
                SolidOp::Thread { .. } | SolidOp::BoreThread { .. }
            ) {
                patterned[index].hash(&mut hasher);
            }
            hasher.finish()
        })
        .collect()
}

/// The fill a pattern's steps make, when they make one.
fn fills(steps: &[kernel_api::PatternStep]) -> Option<&kernel_api::FillLayout> {
    steps.iter().find_map(|step| match step {
        kernel_api::PatternStep::Fill(layout) => Some(layout),
        _ => None,
    })
}

/// The tool each of `originals` (chain indices) built, to copy.
fn pattern_tools(
    tools: &[Option<ToolSnapshot>],
    originals: &[usize],
) -> Result<Vec<pattern::ToolInstance>, String> {
    originals
        .iter()
        .map(|&orig| {
            tools
                .get(orig)
                .and_then(|t| t.as_ref())
                .map(|t| pattern::ToolInstance {
                    tool: match &t.solid {
                        Some(solid) => pattern::PatternTool::Solid(solid.clone()),
                        None => pattern::PatternTool::Op(Box::new(t.op.clone())),
                    },
                    subtractive: t.subtractive,
                })
                .ok_or_else(|| "pattern references an op with no reusable tool solid".to_string())
        })
        .collect()
}

/// Per op, whether a later [`SolidOp::TransformCopies`], or a
/// [`SolidOp::Pattern`] leaving its original out, names it among its
/// originals: its tool is built for the copies but leaves the solid as it
/// was.
fn withheld_originals(ops_list: &[SolidOp]) -> Vec<bool> {
    let mut withheld = vec![false; ops_list.len()];
    for op in ops_list {
        let originals = match op.inner() {
            SolidOp::TransformCopies { originals, .. } => originals,
            SolidOp::Pattern {
                originals, skipped, ..
            } if skipped.contains(&0) => originals,
            _ => continue,
        };
        for &index in originals {
            if let Some(slot) = withheld.get_mut(index) {
                *slot = true;
            }
        }
    }
    withheld
}

/// Per op, whether a later [`SolidOp::Transform`],
/// [`SolidOp::TransformCopies`] or [`SolidOp::Pattern`] names it among its
/// originals: its copies need its tool.
fn patterned_originals(ops_list: &[SolidOp]) -> Vec<bool> {
    let mut patterned = vec![false; ops_list.len()];
    for op in ops_list {
        let originals = match op.inner() {
            SolidOp::Transform { originals, .. }
            | SolidOp::TransformCopies { originals, .. }
            | SolidOp::Pattern { originals, .. } => originals,
            _ => continue,
        };
        for &index in originals {
            if let Some(slot) = patterned.get_mut(index) {
                *slot = true;
            }
        }
    }
    patterned
}

/// The key of every prefix of a chain: `[k]` stands for its first `k`
/// ops, one more entry than ops.
fn prefix_keys(op_keys: &[u64]) -> Vec<u64> {
    use std::hash::{Hash, Hasher};
    let mut keys = Vec::with_capacity(op_keys.len() + 1);
    keys.push(0);
    for op in op_keys {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        keys.last().hash(&mut hasher);
        op.hash(&mut hasher);
        keys.push(hasher.finish());
    }
    keys
}

/// The name each op's faces are named under: `tags[index]` (the feature
/// the op builds, [`kernel_api::naming::name_of_id`] of its id), the second
/// and later ops of one feature told apart by their count; an op without
/// a tag is named by where it stands in the chain.
fn op_tags(ops_list: &[SolidOp], tags: &[TopoName]) -> Vec<TopoName> {
    let mut seen: Vec<(TopoName, u32)> = Vec::new();
    (0..ops_list.len())
        .map(|index| {
            let tag = tags
                .get(index)
                .copied()
                .filter(|t| *t != 0)
                .unwrap_or_else(|| names::name_of(format!("op {index}").as_bytes()));
            let count = match seen.iter_mut().find(|(t, _)| *t == tag) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    seen.push((tag, 0));
                    0
                }
            };
            if count == 0 {
                tag
            } else {
                names::child(tag, &count.to_le_bytes())
            }
        })
        .collect()
}

/// A tool's faces named afresh, by their surfaces and where they face.
fn tool_names_fresh(model: &Model, tool: &Shape, tag: TopoName) -> NameMap {
    NameMap::assign(model, tool, tag, |_| Vec::new())
}

/// A tool sweeping a face of the solid named from its build's record: its
/// walls after the faces round the face ([`naming::record_face`]), afresh
/// where nothing was kept (a face of another body's shape).
fn face_tool_names(
    model: &Model,
    tool: &Shape,
    tag: TopoName,
    built: &naming::ToolRecord,
) -> NameMap {
    match built.face() {
        Some(swept) => naming::tool_names(model, tool, tag, swept, built, naming::Walls::One),
        None => tool_names_fresh(model, tool, tag),
    }
}

/// A loft through profiles, faces and points named from its build's
/// record: its walls run after run after the segments of the first
/// section that is not a point, a sketch's by its names, a face's by the
/// faces round it, and its ends by the kernel's roles.
fn section_tool_names(
    model: &Model,
    tool: &Shape,
    tag: TopoName,
    sections: &[kernel_api::LoftSection],
    built: &naming::ToolRecord,
) -> NameMap {
    let first = ops::loft_pipe::naming_section(sections).and_then(|i| sections.get(i));
    let swept = match first {
        Some(kernel_api::LoftSection::Profile(profile)) => Some(naming::Swept::of(profile)),
        _ => None,
    };
    match swept.as_ref().or(built.face()) {
        Some(swept) => naming::tool_names(model, tool, tag, swept, built, naming::Walls::Runs),
        None => tool_names_fresh(model, tool, tag),
    }
}

/// A kernel message as a refusal shows it: without the kernel's pointers
/// into its own documentation, its numbers tidied.
fn tidy(message: &str) -> String {
    tidy_numbers(&without_doc_pointers(message))
}

/// `message` without the kernel's "see docs/CAPABILITIES.md, <section>"
/// pointers, which name a file of the kernel's repository: each taken
/// with the "; " before it, or with the parentheses round it.
fn without_doc_pointers(message: &str) -> String {
    const POINTER: &str = "see docs/CAPABILITIES.md";
    let mut out = message.to_string();
    while let Some(at) = out.find(POINTER) {
        let mut end = at + POINTER.len();
        if let Some(rest) = out[end..].strip_prefix(", ") {
            let section = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
                .unwrap_or(rest.len());
            // A section's name ends without a dot: one after it ends the
            // sentence.
            let section = rest[..section].trim_end_matches('.').len();
            end += 2 + section;
        }
        let before = out[..at].trim_end();
        let mut start = before.len();
        if before.ends_with('(') && out[end..].starts_with(')') {
            start = before[..before.len() - 1].trim_end().len();
            end += 1;
        } else if before.ends_with(';') || before.ends_with(',') {
            start = before.len() - 1;
        }
        out.replace_range(start..end, "");
    }
    out
}

/// `message` with every number written to more than four decimals (the
/// kernel's `1.9999999999999998`) rounded to three, trailing zeros
/// dropped, so a refusal reads as the sizes the user typed.
fn tidy_numbers(message: &str) -> String {
    let bytes = message.as_bytes();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < bytes.len() {
        let starts_number = bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.'));
        if !starts_number {
            let ch = message[i..].chars().next().unwrap_or_default();
            out.push(ch);
            i += ch.len_utf8().max(1);
            continue;
        }
        let mut end = i;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        let mut decimals = 0;
        if end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
            let mut after = end + 1;
            while after < bytes.len() && bytes[after].is_ascii_digit() {
                after += 1;
            }
            decimals = after - end - 1;
            end = after;
        }
        let token = &message[i..end];
        match token.parse::<f64>() {
            Ok(value) if decimals > 4 => {
                let rounded = format!("{value:.3}");
                let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
                out.push_str(trimmed);
            }
            _ => out.push_str(token),
        }
        i = end;
    }
    out
}

/// Build the request's chain: the first op must start a shape (a
/// `NewSolid`); each later op fuses or cuts a tool against the solid so far
/// or changes it directly. A refusal names the failing op's index.
///
/// The faces are named under the request's `tags` (see [`op_tags`]), so the
/// mesh carries each face's name and each edge's faces' names. With
/// `preview` (the ops of the feature being edited) the result's
/// [`SolidBuildResult::preview`] holds that feature's tool and the body
/// without it; a feature with no tool of its own (a dress-up, a pattern)
/// has none. `probes` and `projections` are each asked of the solid as it
/// stands after their `after_op` ops, one asked before any op or past the
/// end answered with an error. A `cache` is resumed from where the history
/// agrees with the last builds' and keeps the states the next build may
/// resume from: at the start of the first op that differs from the last
/// build's (where the user is editing) and at the end.
///
/// A previewed fillet's or chamfer's size limit the cache does not know is
/// read before the op, unless `defer_limit` with a cache: then the build
/// goes on without it, names it in `size_limit_to_come` and leaves its
/// reading in the cache ([`ChainCache::take_limit_reading`]).
pub fn execute(request: crate::ChainRequest<'_>) -> Result<SolidBuildResult, ChainError> {
    progress::chain_op(None);
    let crate::ChainRequest {
        ops: ops_list,
        tags,
        detail,
        preview,
        probes,
        projections,
        mut cache,
        defer_limit,
    } = request;
    if let Some(cache) = cache.as_deref_mut() {
        cache.reading = None;
    }
    let defer_limit = defer_limit && cache.is_some();
    let chain_err = |op_index: usize, message: String| ChainError {
        op_index,
        message,
        edges: Default::default(),
    };

    if ops_list.is_empty() {
        return Err(chain_err(0, "solid-op chain is empty".into()));
    }
    if !ops_list[0].starts_shape() {
        let message = match ops_list[0].boolean_op() {
            Some(_) => "first solid op in a chain must be NewSolid",
            None => "first solid op in a chain must produce a shape",
        };
        return Err(chain_err(0, message.into()));
    }
    for (index, op) in ops_list.iter().enumerate().skip(1) {
        if op.boolean_op() == Some(BooleanOp::NewSolid) {
            return Err(chain_err(
                index,
                "only the first op in a chain may be NewSolid".into(),
            ));
        }
    }

    let mut model = Model::with_tolerances(tess::tolerances());
    let mut current: Option<Shape> = None;
    let mut steps = Vec::<Step>::new();
    let mut resumed_history = None;
    let op_tags = op_tags(ops_list, tags);
    let mut names = NameMap::default();
    let mut tools: Vec<Option<ToolSnapshot>> = Vec::with_capacity(ops_list.len());
    let withheld = withheld_originals(ops_list);
    let patterned = patterned_originals(ops_list);
    // The previewed feature: the body before it, after it, and its tools.
    let previewing = |index: usize| preview.as_ref().is_some_and(|r| r.contains(&index));
    let mut before: Option<Shape> = None;
    let mut after: Option<Shape> = None;
    let mut preview_tools: Vec<Shape> = Vec::new();
    let mut preview_cuts = false;
    // A previewed round or bevel has no tool of its own: what it takes off
    // or adds is drawn as one (`dress_up_tool`).
    let mut preview_dresses_up = false;
    let unanswered = |after_op: usize| {
        if after_op == 0 {
            "there is no solid before it".to_string()
        } else {
            "it stands past the end of the history".to_string()
        }
    };
    let mut answers: Vec<Answered<ProbeAnswer>> = probes
        .iter()
        .map(|p| (Err(unanswered(p.after_op)), None))
        .collect();
    let mut projected: Vec<Projected> = projections
        .iter()
        .map(|p| (Err(unanswered(p.after_op)), None))
        .collect();
    let mut warnings: Vec<OpWarning> = Vec::new();
    let mut pipe_errors: Vec<(usize, f64)> = Vec::new();
    let mut feature = FeatureStart::default();
    // Two ops of one feature carry the same tag, and stand together.
    let one_feature = |a: usize, b: usize| match (tags.get(a), tags.get(b)) {
        (Some(x), Some(y)) => *x != 0 && x == y,
        _ => false,
    };
    let mut size_limit: Option<kernel_api::SizeLimit> = None;
    // The previewed limit left to be read after the build: its keys, the
    // solid before the op, the op, its names and its tolerance.
    let mut deferred: Option<(LimitKeys, Shape, SolidOp, NameMap, Option<f64>)> = None;

    // Where the last builds left a state this one agrees with, it starts
    // there. The op that differs from the last build's is where the next
    // edit most likely is, so the state there is kept; with no build
    // before, the last feature is the likeliest.
    let mut start = 0;
    let mut keep_at = None;
    // The faces the op before made or changed, as its kernel operations
    // said; unknown after an import or an op that said nothing.
    let mut touched: Option<Vec<Shape>> = None;
    let mut edit: Option<(usize, u64)> = None;
    let keys = cache
        .as_ref()
        .map(|_| op_keys(ops_list, &op_tags, &withheld, &patterned));
    let prefix = keys.as_deref().map(prefix_keys);
    if let (Some(cache), Some(prefix), Some(keys)) = (cache.as_deref_mut(), prefix.as_ref(), keys) {
        if let Some(saved) = cache.resume_point(prefix, preview.as_ref(), probes, projections) {
            start = saved.at;
            model = saved.history.model.clone();
            if start == ops_list.len() {
                resumed_history = Some(saved.history.clone());
            } else {
                steps.clone_from(&saved.history.steps);
            }
            current = saved.current.clone();
            names = saved.names.clone();
            tools = saved.tools.clone();
            touched = saved.touched.clone();
            warnings = saved.warned.clone();
            pipe_errors = saved.pipe_errors.clone();
            feature = saved.feature.clone();
            for (probe, answer) in probes.iter().zip(answers.iter_mut()) {
                if let Some((_, known)) = saved.answered.iter().find(|(q, _)| q == probe) {
                    *answer = known.clone();
                }
            }
            for (asked, answer) in projections.iter().zip(projected.iter_mut()) {
                if let Some((_, known)) = saved.projected.iter().find(|(q, _)| q == asked) {
                    *answer = known.clone();
                }
            }
            tracing::debug!(
                target: "printcad.chain",
                "resumed after {start} of {} ops",
                ops_list.len()
            );
        }
        cache.resumed = start;
        cache.reused = false;
        let edited = if cache.last.is_empty() {
            last_feature_start(tags, ops_list.len())
        } else {
            keys.iter()
                .zip(&cache.last)
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| keys.len().min(cache.last.len()))
        };
        keep_at = Some(edited).filter(|&at| at > start && at < ops_list.len());
        if edited < ops_list.len() && preview.is_none() {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            keys[edited + 1..].hash(&mut hasher);
            hash_json(
                serde_json::to_vec(&(detail, probes, projections)),
                &mut hasher,
            );
            edit = Some((edited, hasher.finish()));
        }
        cache.last = keys;
    }
    // The edited op's solid, and when the ops after it began.
    let mut edit_solid: Option<Shape> = None;
    let mut tail_started: Option<std::time::Instant> = None;

    for (index, solid_op) in ops_list.iter().enumerate().skip(start) {
        progress::chain_op(Some(index));
        if keep_at == Some(index)
            && let (Some(cache), Some(prefix)) = (cache.as_deref_mut(), prefix.as_ref())
        {
            // The model keeps every intermediate result; what the chain
            // still reaches is all it needs, and a clone costs what is kept.
            let mut roots: Vec<Shape> = [&current, &before, &after, &edit_solid]
                .into_iter()
                .flatten()
                .cloned()
                .collect();
            roots.extend(preview_tools.iter().cloned());
            roots.extend(feature.solid.iter().cloned());
            roots.extend(tools.iter().flatten().filter_map(|t| t.solid.clone()));
            roots.extend(steps.iter().map(|s| s.result.clone()));
            compact(&mut model, &roots);
            cache.keep(Saved {
                at: index,
                key: prefix[index],
                history: Arc::new(History {
                    model: model.clone(),
                    steps: steps.clone(),
                }),
                current: current.clone(),
                names: names.clone(),
                tools: tools.clone(),
                touched: touched.clone(),
                answered: answered_before(probes, &answers, index),
                projected: answered_before(projections, &projected, index),
                warned: warnings.clone(),
                pipe_errors: pipe_errors.clone(),
                feature: feature.clone(),
            });
        }
        let tag = op_tags[index];
        if index == 0 || !one_feature(index - 1, index) {
            feature = FeatureStart {
                solid: current.clone(),
                said: None,
            };
        }
        // A stated tolerance holds for the op's booleans, the op itself
        // read out of the wrapper that states it.
        let _tolerance = ops::ToleranceScope::state(solid_op.boolean_tolerance());
        let tolerance = solid_op.boolean_tolerance();
        let solid_op = solid_op.inner();
        // A limit read after the build looks its edges up in these names.
        let limit_names = (defer_limit
            && preview.as_ref().is_some_and(|r| r.start == index)
            && solid_op.size_limit_key().is_some())
        .then(|| names.clone());
        // What the op and the probes asked before it look up by name is
        // found in the solid as it stands.
        let named = naming::set_current(std::mem::take(&mut names));
        if index > 0
            && let Some(shape) = current.as_ref()
        {
            ask(&mut model, shape, index, probes, &mut answers);
            project(&mut model, shape, index, projections, &mut projected);
        }
        // What the op finds by position, its names lost, it is warned of.
        crate::probe::take_found_by_position();
        let mut tool_names: Option<NameMap> = None;
        progress::context(format_args!(
            "{} {}/{}",
            progress::op_label(solid_op),
            index + 1,
            ops_list.len()
        ));
        let err = |message: String| ChainError {
            op_index: index,
            message: tidy(&message),
            edges: Default::default(),
        };
        let refused = |mut refusal: ops::dressup::Refusal| {
            for failing in &mut refusal.edges.failing {
                failing.reason = tidy(&failing.reason);
            }
            ChainError {
                op_index: index,
                message: tidy(&refusal.message),
                edges: refusal.edges,
            }
        };
        progress::checkpoint().map_err(&err)?;
        // A pattern's places are worked out from the solid as it stands
        // here, and it builds as the transforms they make.
        let resolved;
        let solid_op = match solid_op {
            // A fill builds its copies itself, its tools built once.
            SolidOp::Pattern { steps, .. } if fills(steps).is_some() => solid_op,
            SolidOp::Pattern {
                steps,
                originals,
                skipped,
            } => {
                resolved = ops::pattern_steps::resolve(
                    &mut model,
                    current.as_ref(),
                    steps,
                    originals,
                    skipped,
                )
                .map_err(&err)?;
                &resolved
            }
            op => op,
        };
        let op_started = std::time::Instant::now();
        let base = current.clone();
        if preview.as_ref().is_some_and(|r| r.start == index) {
            before = base.clone();
            if let (Some(key), Some(shape)) = (solid_op.size_limit_key(), base.as_ref()) {
                let held = |key: u64| {
                    prefix.as_ref().map(|p| {
                        use std::hash::{Hash, Hasher};
                        let mut hasher = std::collections::hash_map::DefaultHasher::new();
                        (p[index], key).hash(&mut hasher);
                        hasher.finish()
                    })
                };
                // Each radius of a law by its own key, which holds while
                // that radius alone is dragged.
                let keys = LimitKeys {
                    op_index: index,
                    key,
                    held: held(key),
                    law: (0..solid_op.law_radii())
                        .filter_map(|at| {
                            let key = solid_op.law_limit_key(at)?;
                            Some((at, key, held(key)))
                        })
                        .collect(),
                };
                let memo = cache.as_deref().map(|cache| &cache.limits);
                size_limit = memo.and_then(|memo| keys.known(memo));
                if size_limit.is_none() {
                    match limit_names {
                        Some(names) => {
                            deferred =
                                Some((keys, shape.clone(), solid_op.clone(), names, tolerance));
                        }
                        None => {
                            let limit = keys.read(&model, shape, solid_op);
                            if let Some(memo) = memo {
                                keys.remember(memo, &limit);
                            }
                            size_limit = Some(limit);
                        }
                    }
                }
            }
        }
        let mut tool_snapshot: Option<ToolSnapshot> = None;
        let mut pipe_error = None;
        preview_dresses_up |= previewing(index)
            && matches!(
                solid_op,
                SolidOp::Fillet { .. } | SolidOp::Chamfer { .. } | SolidOp::BlendFaces { .. }
            );
        // Keep a feature's tool when it is the one previewed.
        let mut keep = |tool: &Shape, op: BooleanOp| {
            if previewing(index) {
                preview_tools.push(tool.clone());
                preview_cuts |= matches!(op, BooleanOp::Cut | BooleanOp::Common);
            }
        };

        let next = match solid_op {
            SolidOp::Shape { brep } => absorb_shape(&mut model, brep).map_err(&err)?,
            SolidOp::Sweep { profile, kind, op } => {
                let building = naming::ToolBuild::start();
                let tool = ops::sweep::build_tool(&mut model, base.as_ref(), profile, kind)
                    .map_err(&err)?;
                let built = building.take();
                tool_names = Some(naming::tool_names(
                    &model,
                    &tool,
                    tag,
                    &naming::Swept::of(profile),
                    &built,
                    naming::Walls::One,
                ));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, None);
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::SweepTwoRails {
                profile,
                first_rail,
                second_rail,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let tool =
                    ops::loft_pipe::two_rail_tool(&mut model, profile, first_rail, second_rail)
                        .map_err(&err)?;
                tool_names = Some(naming::tool_names(
                    &model,
                    &tool,
                    tag,
                    &naming::Swept::of(profile),
                    &building.take(),
                    naming::Walls::Along,
                ));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, None);
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::SweepFace { face, kind, op } => {
                let building = naming::ToolBuild::start();
                let tool = ops::sweep::build_face_tool(&mut model, base.as_ref(), face, kind)
                    .map_err(&err)?;
                tool_names = Some(face_tool_names(&model, &tool, tag, &building.take()));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::SweepFaceAbout {
                face,
                plane,
                kind,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let tool =
                    ops::sweep::build_face_about_tool(&mut model, base.as_ref(), face, plane, kind)
                        .map_err(&err)?;
                tool_names = Some(face_tool_names(&model, &tool, tag, &building.take()));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::SweepFaceOf {
                shape,
                transform,
                point,
                kind,
                op,
            } => {
                let tool = ops::sweep::build_face_of_tool(
                    &mut model,
                    base.as_ref(),
                    shape,
                    transform.as_deref(),
                    *point,
                    kind,
                )
                .map_err(&err)?;
                tool_names = Some(tool_names_fresh(&model, &tool, tag));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::RevolveToFaceOf {
                profile,
                kind,
                shape,
                transform,
                point,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let tool = ops::sweep::build_revolve_to_face_of_tool(
                    &mut model,
                    profile,
                    kind,
                    shape,
                    transform.as_deref(),
                    *point,
                )
                .map_err(&err)?;
                let built = building.take();
                tool_names = Some(naming::tool_names(
                    &model,
                    &tool,
                    tag,
                    &naming::Swept::of(profile),
                    &built,
                    naming::Walls::One,
                ));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::Primitive {
                kind,
                placement,
                op,
            } => {
                let tool = ops::primitive::build_tool(&mut model, kind, placement).map_err(&err)?;
                tool_names = Some(tool_names_fresh(&model, &tool, tag));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, None);
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::LoftThrough {
                sections,
                ruled,
                closed,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let tool = ops::loft_pipe::loft_through_tool(
                    &mut model,
                    base.as_ref(),
                    sections,
                    *ruled,
                    *closed,
                )
                .map_err(&err)?;
                tool_names = Some(section_tool_names(
                    &model,
                    &tool,
                    tag,
                    sections,
                    &building.take(),
                ));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::LoftWithEnds {
                sections,
                start,
                end,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let tool = ops::loft_pipe::loft_with_ends_tool(
                    &mut model,
                    base.as_ref(),
                    sections,
                    *start,
                    *end,
                )
                .map_err(&err)?;
                tool_names = Some(section_tool_names(
                    &model,
                    &tool,
                    tag,
                    sections,
                    &building.take(),
                ));
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::Loft {
                sections,
                ruled,
                closed,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let tool = ops::loft_pipe::loft_tool(&mut model, sections, *ruled, *closed)
                    .map_err(&err)?;
                let built = building.take();
                // Its walls are named after the first section's segments
                // they were lofted from, a ruled loft's run after run, and
                // its ends after the kernel's roles, as its record says.
                tool_names = Some(match sections.first() {
                    Some(first) => naming::tool_names(
                        &model,
                        &tool,
                        tag,
                        &naming::Swept::of(first),
                        &built,
                        naming::Walls::Runs,
                    ),
                    None => tool_names_fresh(&model, &tool, tag),
                });
                tool_snapshot = ToolSnapshot::of(solid_op, *op, None);
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::Pipe {
                profile,
                spine,
                frame,
                corner,
                sections,
                twist,
                certification,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let (tool, error) = ops::loft_pipe::pipe_tool(
                    &mut model,
                    base.as_ref(),
                    profile,
                    spine,
                    frame,
                    *corner,
                    sections,
                    twist,
                    *certification,
                )
                .map_err(&err)?;
                pipe_error = error;
                let built = building.take();
                // Its walls are named after the profile's segments they
                // were swept from, as the kernel's record says.
                tool_names = Some(naming::tool_names(
                    &model,
                    &tool,
                    tag,
                    &naming::Swept::of(profile),
                    &built,
                    naming::Walls::Along,
                ));
                // Moving the built tool preserves its signed twist under
                // reflections without rebuilding the selected frame.
                let solid = (!twist.is_zero()
                    || matches!(
                        frame,
                        kernel_api::PipeFrame::SurfaceNormal { .. }
                            | kernel_api::PipeFrame::FaceNormal { .. }
                    ))
                .then(|| tool.clone());
                tool_snapshot = ToolSnapshot::of(solid_op, *op, solid);
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            SolidOp::PipeThrough {
                profile,
                path,
                placed_edge_start,
                frame,
                corner,
                sections,
                twist,
                certification,
                op,
            } => {
                let building = naming::ToolBuild::start();
                let (tool, error) = ops::loft_pipe::pipe_through_tool(
                    &mut model,
                    base.as_ref(),
                    profile,
                    path,
                    *placed_edge_start,
                    frame,
                    *corner,
                    sections,
                    twist,
                    *certification,
                )
                .map_err(&err)?;
                pipe_error = error;
                let built = building.take();
                // A sketch's walls are named after its segments, as a
                // pipe's are; a face's after the faces round it.
                let swept = match profile {
                    kernel_api::LoftSection::Profile(profile) => Some(naming::Swept::of(profile)),
                    _ => None,
                };
                tool_names = Some(match swept.as_ref().or(built.face()) {
                    Some(swept) => {
                        naming::tool_names(&model, &tool, tag, swept, &built, naming::Walls::Along)
                    }
                    None => tool_names_fresh(&model, &tool, tag),
                });
                tool_snapshot = ToolSnapshot::of(solid_op, *op, Some(tool.clone()));
                keep(&tool, *op);

                combine(&mut model, base.as_ref(), tool, *op, withheld[index]).map_err(&err)?
            }
            // A variable round takes its radius from its law alone.
            SolidOp::Fillet {
                radius,
                edges,
                follow_tangent,
                variable: Some(variable),
                overflow,
                ..
            } => {
                let solid = base.ok_or_else(|| err("fillet needs an existing solid".into()))?;
                ops::dressup::variable_fillet(
                    &mut model,
                    &solid,
                    *radius,
                    variable,
                    edges,
                    *follow_tangent,
                    *overflow,
                )
                .map_err(&err)?
            }
            SolidOp::Fillet {
                radius,
                edges,
                follow_tangent,
                corner,
                distances,
                auto,
                variable: None,
                overflow,
            } => {
                let solid = base.ok_or_else(|| err("fillet needs an existing solid".into()))?;
                ops::dressup::fillet(
                    &mut model,
                    &solid,
                    *radius,
                    edges,
                    *follow_tangent,
                    *corner,
                    *distances,
                    *auto,
                    *overflow,
                )
                .map_err(refused)?
            }
            SolidOp::BlendFaces { radius, faces } => {
                let solid = base.ok_or_else(|| err("fillet needs an existing solid".into()))?;
                ops::dressup::blend(&mut model, &solid, *radius, faces).map_err(&err)?
            }
            SolidOp::Chamfer {
                spec,
                flip,
                edges,
                follow_tangent,
                corner,
                overflow,
            } => {
                let solid = base.ok_or_else(|| err("chamfer needs an existing solid".into()))?;
                ops::dressup::chamfer(
                    &mut model,
                    &solid,
                    spec,
                    *flip,
                    edges,
                    *follow_tangent,
                    *corner,
                    *overflow,
                )
                .map_err(refused)?
            }
            SolidOp::Draft {
                angle_deg,
                neutral_point,
                neutral_normal,
                pull_dir,
                faces,
                face_names,
                both_ways,
            } => {
                let solid = base.ok_or_else(|| err("draft needs an existing solid".into()))?;
                ops::dressup::draft(
                    &mut model,
                    &solid,
                    *both_ways,
                    *angle_deg,
                    *neutral_point,
                    *neutral_normal,
                    *pull_dir,
                    &faces
                        .iter()
                        .enumerate()
                        .map(|(i, p)| (*p, face_names.get(i).copied().unwrap_or(0)))
                        .collect::<Vec<_>>(),
                )
                .map_err(&err)?
            }
            SolidOp::Refine => {
                let solid = base.ok_or_else(|| err("refine needs an existing solid".into()))?;
                // After a feature, only the faces it made or changed are
                // merged with their neighbours: the rest of the part was
                // refined when it was made.
                match touched.as_deref() {
                    Some(around) => ogeom::heal::unify_same_domain_around(
                        &mut model,
                        &solid,
                        around,
                        ops::tol(),
                    ),
                    None => ogeom::heal::unify_same_domain(&mut model, &solid, ops::tol()),
                }
                .and_then(|(built, _)| {
                    naming::record(&built.history);
                    // Faces merged across a seam leave the edges that ran
                    // along it split where the seam met them: one straight
                    // side in pieces, which a later round would follow as
                    // pieces. The kernel joins only edges that continue one
                    // curve, so the rest of the part is left as it is.
                    let (joined, _) =
                        ogeom::heal::merge_edges(&mut model, &built.shape, ops::tol())?;
                    naming::record(&joined.history);
                    Ok(joined.shape)
                })
                .map_err(|e| err(format!("refine failed: {e}")))?
            }
            SolidOp::OffsetFaces {
                faces,
                face_names,
                distance,
            } => {
                let solid =
                    base.ok_or_else(|| err("offsetting faces needs an existing solid".into()))?;
                ops::dressup::offset_faces_of(&mut model, &solid, faces, face_names, *distance)
                    .map_err(&err)?
            }
            SolidOp::MoveFaces {
                faces,
                face_names,
                transform,
            } => {
                let solid =
                    base.ok_or_else(|| err("moving faces needs an existing solid".into()))?;
                ops::dressup::move_faces_of(&mut model, &solid, faces, face_names, transform)
                    .map_err(&err)?
            }
            SolidOp::Project {
                profile,
                faces,
                mode,
                height,
            } => {
                let solid =
                    base.ok_or_else(|| err("projecting a sketch needs an existing solid".into()))?;
                let made = ops::project::apply(
                    &mut model,
                    &solid,
                    profile,
                    faces,
                    *mode,
                    *height,
                    ops::project::Mapping::Straight,
                    tag,
                )
                .map_err(&err)?;
                tool_names = made.slabs;
                made.shape
            }
            SolidOp::Wrap {
                profile,
                faces,
                mode,
                height,
                tight_wrap_bounds,
            } => {
                let solid =
                    base.ok_or_else(|| err("wrapping a sketch needs an existing solid".into()))?;
                let made = ops::project::apply(
                    &mut model,
                    &solid,
                    profile,
                    faces,
                    *mode,
                    *height,
                    ops::project::Mapping::Wrap {
                        tight_wrap_bounds: *tight_wrap_bounds,
                    },
                    tag,
                )
                .map_err(&err)?;
                tool_names = made.slabs;
                made.shape
            }
            SolidOp::HalfSpace { origin, normal } => {
                let solid =
                    base.ok_or_else(|| err("cutting by a plane needs an existing solid".into()))?;
                ops::sweep::keep_side(&mut model, &solid, *origin, *normal).map_err(&err)?
            }
            SolidOp::OffsetSolid { distance } => {
                let solid =
                    base.ok_or_else(|| err("offsetting the solid needs an existing solid".into()))?;
                ops::dressup::offset_solid(&mut model, &solid, *distance).map_err(&err)?
            }
            SolidOp::Scale { factors, centre } => {
                let solid = base.ok_or_else(|| err("scaling needs an existing solid".into()))?;
                ops::pattern::scaled(&mut model, &solid, *factors, *centre).map_err(&err)?
            }
            SolidOp::KeepPiece { near } => {
                let shape =
                    base.ok_or_else(|| err("keeping a piece needs an existing solid".into()))?;
                let near = point(near);
                ops::dressup::nearest_of(&mut model, &shape, ogeom::topo::ShapeType::Solid, near)
                    .map_err(|_| err("the shape holds no solid to keep a piece of".into()))?
            }
            SolidOp::Thread { .. } | SolidOp::BoreThread { .. } => {
                let solid = base.ok_or_else(|| err("a thread needs an existing solid".into()))?;
                // A skipped original leaves no wall. Drill on a separate shape
                // to capture the groove without cutting the original position.
                let mut drilled = solid.clone();
                let threaded = match solid_op {
                    SolidOp::Thread { face, form } => {
                        ops::thread::threaded(&mut model, &solid, face, form)
                    }
                    SolidOp::BoreThread {
                        mouths,
                        into,
                        radius,
                        slope,
                        drill_ops,
                        form,
                    } => {
                        if withheld[index] {
                            let first = index.checked_sub(*drill_ops).ok_or_else(|| {
                                err("the thread is missing its drill cuts".into())
                            })?;
                            for drill in &ops_list[first..index] {
                                let tool = pattern::build_tool_op(
                                    &mut model,
                                    Some(&drilled),
                                    drill.inner(),
                                )
                                .map_err(&err)?;
                                drilled =
                                    ops::combine_solids(&mut model, &drilled, &tool, BoolKind::Cut)
                                        .map_err(&err)?;
                            }
                        }
                        ops::thread::bores(
                            &mut model, &drilled, mouths, *into, *radius, *slope, form,
                        )
                    }
                    _ => unreachable!(),
                }
                .map_err(&err)?;
                // The kernel cuts the thread whole; a pattern repeats the
                // material it took away.
                if patterned[index] || previewing(index) {
                    let groove = ogeom::boolean::cut(&mut model, &drilled, &threaded, ops::tol())
                        .map_err(|e| err(format!("taking the thread's groove failed: {e}")))?
                        .shape;
                    tool_snapshot =
                        ToolSnapshot::of(solid_op, BooleanOp::Cut, Some(groove.clone()));
                    keep(&groove, BooleanOp::Cut);
                }
                if withheld[index] { solid } else { threaded }
            }
            SolidOp::Rib { profile, form } => {
                let solid = base.ok_or_else(|| err("a rib needs an existing solid".into()))?;
                let building = naming::ToolBuild::start();
                let tool = ops::rib::tool(&mut model, &solid, profile, form).map_err(&err)?;
                tool_names = Some(naming::tool_names(
                    &model,
                    &tool,
                    tag,
                    &naming::Swept::of(profile),
                    &building.take(),
                    naming::Walls::One,
                ));
                tool_snapshot = ToolSnapshot::of(solid_op, BooleanOp::Fuse, Some(tool.clone()));
                keep(&tool, BooleanOp::Fuse);
                combine(
                    &mut model,
                    Some(&solid),
                    tool,
                    BooleanOp::Fuse,
                    withheld[index],
                )
                .map_err(&err)?
            }
            SolidOp::RemoveFaces { faces, face_names } => {
                let solid =
                    base.ok_or_else(|| err("removing faces needs an existing solid".into()))?;
                ops::dressup::remove_faces(&mut model, &solid, faces, face_names).map_err(&err)?
            }
            SolidOp::Defeature {
                max_round_radius,
                max_chamfer_width,
                max_hole_diameter,
                max_slot_width,
            } => {
                let solid =
                    base.ok_or_else(|| err("defeaturing needs an existing solid".into()))?;
                ops::dressup::defeature(
                    &mut model,
                    &solid,
                    ops::dressup::SmallFeatures {
                        round_radius: *max_round_radius,
                        chamfer_width: *max_chamfer_width,
                        hole_diameter: *max_hole_diameter,
                        slot_width: *max_slot_width,
                    },
                )
                .map_err(&err)?
            }
            SolidOp::Thickness {
                value,
                open_faces,
                open_face_names,
                inward,
                join,
                both_sides,
            } => {
                let solid = base.ok_or_else(|| err("thickness needs an existing solid".into()))?;
                ops::dressup::thickness(
                    &mut model,
                    &solid,
                    *value,
                    open_faces,
                    open_face_names,
                    if *both_sides { None } else { Some(*inward) },
                    *join,
                )
                .map_err(&err)?
            }
            SolidOp::Pattern {
                steps,
                originals,
                skipped,
            } => {
                let layout = fills(steps).ok_or_else(|| err("a pattern left unresolved".into()))?;
                let solid = base.ok_or_else(|| err("a fill needs an existing solid".into()))?;
                if originals.is_empty() {
                    return Err(err(
                        "a fill pattern repeats features: give it at least one original".into(),
                    ));
                }
                let instances = pattern_tools(&tools, originals).map_err(&err)?;
                ops::fill::apply(
                    &mut model,
                    solid,
                    &instances,
                    layout,
                    skipped,
                    |tool, cuts| {
                        keep(
                            tool,
                            if cuts {
                                BooleanOp::Cut
                            } else {
                                BooleanOp::Fuse
                            },
                        )
                    },
                )
                .map_err(&err)?
            }
            SolidOp::TransformCopies {
                transforms,
                originals,
            } if originals.is_empty() => {
                let solid = base.ok_or_else(|| err("pattern needs an existing solid".into()))?;
                pattern::copies_of(&mut model, &solid, transforms).map_err(&err)?
            }
            SolidOp::Transform {
                transforms,
                originals,
            }
            | SolidOp::TransformCopies {
                transforms,
                originals,
            } => {
                let solid = base.ok_or_else(|| err("pattern needs an existing solid".into()))?;
                let instances: Vec<pattern::ToolInstance> = if originals.is_empty() {
                    vec![pattern::ToolInstance {
                        tool: pattern::PatternTool::Solid(solid.clone()),
                        subtractive: false,
                    }]
                } else {
                    pattern_tools(&tools, originals).map_err(&err)?
                };
                pattern::apply(&mut model, solid, &instances, transforms).map_err(&err)?
            }
            SolidOp::Boolean {
                tool_brep,
                kind,
                tool_transform,
            } => {
                let solid = base.ok_or_else(|| err("boolean needs an existing solid".into()))?;
                let tool =
                    external_tool(&mut model, tool_brep, tool_transform.as_ref()).map_err(&err)?;
                let cuts = *kind == BoolKind::Cut;
                keep(
                    &tool,
                    if cuts {
                        BooleanOp::Cut
                    } else {
                        BooleanOp::Fuse
                    },
                );
                ops::combine_solids(&mut model, &solid, &tool, *kind).map_err(&err)?
            }
            SolidOp::Surface(op) => {
                let building = naming::ToolBuild::start();
                let made = ops::surface::apply(&mut model, base.as_ref(), op).map_err(&err)?;
                let built = building.take();
                // A sheet's faces are named after the curves they were
                // swept from, as the kernel's record says.
                if let Some(sheet) = &made.sheet {
                    tool_names = Some(match built.face() {
                        Some(swept) => naming::tool_names(
                            &model,
                            sheet,
                            tag,
                            swept,
                            &built,
                            naming::Walls::Sheet,
                        ),
                        None => tool_names_fresh(&model, sheet, tag),
                    });
                }
                made.shape
            }
            SolidOp::WithTolerance { .. } => unreachable!("read out of its wrapper above"),
        };
        if let Some(error) = pipe_error {
            pipe_errors.push((index, error));
        }

        warnings.extend(
            crate::probe::take_found_by_position()
                .into_iter()
                .map(|message| OpWarning {
                    op_index: index,
                    message,
                    unchanged: false,
                }),
        );
        if withheld[index] {
            tool_names = None;
        }
        // The result's faces take the names of the faces they came from.
        let (before_names, histories) = named.take_with_histories();
        touched = match current.as_ref() {
            Some(before) if !histories.is_empty() => {
                Some(naming::touched_faces(&model, before, &next, &histories))
            }
            _ => None,
        };
        let naming_started = std::time::Instant::now();
        names = match solid_op {
            SolidOp::Shape { .. } => tool_names_fresh(&model, &next, tag),
            _ => {
                let mut sources: Vec<&NameMap> = vec![&before_names];
                if let Some(tool) = &tool_names {
                    sources.push(tool);
                }
                NameMap::carry(&model, &next, &sources, tag, &histories)
            }
        };
        current = Some(next);
        feature.said = feature.said.or_else(|| {
            crate::unchanged::said_of(solid_op, withheld[index], |o| {
                tools.get(o)?.as_ref().map(|t| t.subtractive)
            })
        });
        // A feature that adds or removes material and leaves the solid as
        // it was builds, warned of on its last op.
        let feature_ends = index + 1 == ops_list.len() || !one_feature(index, index + 1);
        if feature_ends
            && cache.is_some()
            && let Some(&tag) = tags.get(index)
            && let Some(result) = &current
        {
            steps.push(Step {
                tag,
                result: result.clone(),
            });
        }
        if feature_ends
            && let (Some(said), Some(before), Some(after)) =
                (feature.said, feature.solid.as_ref(), current.as_ref())
            && crate::unchanged::left_alone(&model, before, after)
        {
            warnings.push(OpWarning {
                op_index: index,
                message: said.to_string(),
                unchanged: true,
            });
        }
        tracing::debug!(
            target: "printcad.chain",
            "op {index} {}: {:.1} ms, naming {:.1} ms",
            progress::op_label(solid_op),
            op_started.elapsed().as_secs_f64() * 1000.0,
            naming_started.elapsed().as_secs_f64() * 1000.0
        );
        if let Some((at, tail)) = edit
            && at == index
        {
            // The edited op made the solid the last build's did, and what
            // follows is the same: so is the result.
            let earlier = cache.as_deref().and_then(|c| c.after_edit.as_ref());
            if let Some(earlier) = earlier.filter(|e| e.at == at && e.tail == tail)
                && let Some(solid) = earlier.solid
                && current.as_ref().and_then(|s| fingerprint(&model, s)) == Some(solid)
            {
                tracing::debug!(
                    target: "printcad.chain",
                    "op {index} made the same solid as before: the rest is as built"
                );
                let mut result = earlier.result.clone();
                // Its own warnings are this build's; the rest are as built.
                result.warnings.retain(|w| w.op_index != index);
                result
                    .warnings
                    .extend(warnings.iter().filter(|w| w.op_index == index).cloned());
                result.warnings.sort_by_key(|w| w.op_index);
                // Bounds through the edited op belong to this build,
                // even when its geometry matches an earlier request.
                result.pipe_errors.retain(|&(op, _)| op > index);
                result.pipe_errors.extend_from_slice(&pipe_errors);
                result.pipe_errors.sort_by_key(|&(op, _)| op);
                if let Some(cache) = cache.as_deref_mut() {
                    cache.reused = true;
                }
                return Ok(result);
            }
            edit_solid = current.clone();
            tail_started = Some(std::time::Instant::now());
        }
        if preview.as_ref().is_some_and(|r| r.end == index + 1) {
            after = current.clone();
        }
        tools.push(tool_snapshot);
    }

    let final_shape = current.expect("chain validated non-empty");
    let kept_names = cache.is_some().then(|| names.clone());
    let named = naming::set_current(names);
    ask(
        &mut model,
        &final_shape,
        ops_list.len(),
        probes,
        &mut answers,
    );
    project(
        &mut model,
        &final_shape,
        ops_list.len(),
        projections,
        &mut projected,
    );
    let names = named.take();
    let meshing = std::time::Instant::now();
    let reuse = cache.as_deref_mut().map(|c| &mut c.faces);
    let mesh = tess::mesh_named(&model, &final_shape, detail, &names, reuse).map_err(|e| {
        chain_err(
            ops_list.len() - 1,
            format!("meshing the result failed: {e}"),
        )
    })?;
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return Err(chain_err(
            ops_list.len() - 1,
            "solid-op chain produced an empty render mesh".into(),
        ));
    }
    tracing::debug!(
        target: "printcad.chain",
        "meshing: {:.1} ms",
        meshing.elapsed().as_secs_f64() * 1000.0
    );
    let tail_took = tail_started.map(|t| t.elapsed());
    let writing = std::time::Instant::now();
    let brep_blob = tess::write_blob(&model, &final_shape).map_err(|e| {
        chain_err(
            ops_list.len() - 1,
            format!("serializing the result failed: {e}"),
        )
    })?;

    let snapshot_took = writing.elapsed();
    tracing::debug!(
        target: "printcad.chain",
        "snapshot: {:.1} ms",
        snapshot_took.as_secs_f64() * 1000.0
    );
    // The box the faces kept and measured make, else the solid measured.
    let bounds_mm = cache
        .as_deref_mut()
        .and_then(|c| c.faces.take_bounds())
        .map(|(lo, hi)| {
            (
                [lo.x as f32, lo.y as f32, lo.z as f32],
                [hi.x as f32, hi.y as f32, hi.z as f32],
            )
        })
        .or_else(|| tess::solid_bounds(&model, &final_shape, &mesh));
    if preview_tools.is_empty()
        && preview_dresses_up
        && let Some((tool, cuts)) = dress_up_tool(&mut model, before.as_ref(), after.as_ref())
    {
        preview_tools.push(tool);
        preview_cuts = cuts;
    }
    // A preview that cannot be made leaves the build as it is.
    let preview = (!preview_tools.is_empty())
        .then(|| {
            let shown = if preview_cuts { after } else { before };
            feature_preview(&mut model, preview_tools, shown, preview_cuts, detail)
        })
        .flatten()
        .map(Box::new);
    // The limit left to read gets a model of its own, holding only the
    // solid it reads.
    let mut size_limit_to_come = None;
    if let (Some(cache), Some((keys, solid, op, names, tolerance))) =
        (cache.as_deref_mut(), deferred)
    {
        let mut own = model.clone();
        compact(&mut own, std::slice::from_ref(&solid));
        size_limit_to_come = Some(kernel_api::LimitToCome {
            op_index: keys.op_index,
            reading: keys.held.unwrap_or_default(),
        });
        cache.reading = Some(LimitReading {
            keys,
            model: own,
            solid,
            op,
            names,
            tolerance,
            memo: cache.limits.clone(),
        });
    }
    let mut result = SolidBuildResult {
        history: resumed_history.map(|h| h as Arc<dyn kernel_api::StepHistory>),
        brep_blob,
        mesh,
        bounds_mm,
        preview,
        probes: answers.iter().map(|(a, _)| a.clone()).collect(),
        projections: projected.iter().map(|(a, _)| a.clone()).collect(),
        warnings,
        probe_warnings: noted(&answers),
        projection_warnings: noted(&projected),
        pipe_errors,
        size_limit,
        size_limit_to_come,
    };
    if let (Some(cache), Some((at, tail))) = (cache.as_deref_mut(), edit) {
        let worth = cache.every_edit || tail_took.is_some_and(|t| t > snapshot_took * 2);
        cache.after_edit = Some(AfterEdit {
            at,
            tail,
            solid: edit_solid
                .filter(|_| worth)
                .and_then(|s| fingerprint(&model, &s)),
            result: result.clone(),
        });
    }
    // The state at the end, for a build that changes nothing but the
    // meshing, or adds a feature after it.
    if let (Some(cache), Some(prefix), Some(names)) = (cache, prefix.as_ref(), kept_names)
        && start < ops_list.len()
    {
        let answered = answered_before(probes, &answers, ops_list.len());
        let projected = answered_before(projections, &projected, ops_list.len());
        let mut model = model;
        let mut roots = vec![final_shape.clone()];
        roots.extend(tools.iter().flatten().filter_map(|t| t.solid.clone()));
        roots.extend(feature.solid.iter().cloned());
        roots.extend(steps.iter().map(|s| s.result.clone()));
        compact(&mut model, &roots);
        let history = Arc::new(History { model, steps });
        if !history.steps.is_empty() {
            result.history = Some(history.clone());
        }
        if edit.is_some()
            && let Some(edited) = &mut cache.after_edit
        {
            edited.result.history = result.history.clone();
        }
        cache.keep(Saved {
            at: ops_list.len(),
            key: prefix[ops_list.len()],
            history,
            current: Some(final_shape),
            names,
            tools,
            touched,
            answered,
            projected,
            warned: result.warnings.clone(),
            pipe_errors: result.pipe_errors.clone(),
            feature,
        });
    }
    Ok(result)
}

/// Drop from `model` what `roots` do not reach, the handles into what they
/// do kept as they are. A model the kernel will not compact (one whose
/// tolerances were widened) is left whole: it is only larger.
fn compact(model: &mut Model, roots: &[Shape]) {
    if let Err(e) = model.retain_reachable(roots) {
        tracing::debug!(target: "printcad.chain", "the model was left whole: {e}");
    }
}

/// A solid's geometry, hashed: every vertex, three points along every
/// edge and every face's kept box, each to a micrometre, with the way
/// each face faces and the kind of its surface. Equal for the same solid however its curves and surfaces
/// record their parameter ranges, which a snapshot would tell apart.
fn fingerprint(model: &Model, shape: &Shape) -> Option<u64> {
    use ogeom::topo::NodeData;
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let micrometres = |p: Point| array(p).map(|c| (c * 1e3).round() as i64);
    for vertex in explore_unique(model, shape, ShapeType::Vertex).ok()? {
        let Some(NodeData::Vertex(data)) = model.node(&vertex).map(|n| n.data()) else {
            return None;
        };
        let placement = vertex.transform(model.datums()).ok()?;
        micrometres(placement.apply(data.point)).hash(&mut hasher);
    }
    for edge in explore_unique(model, shape, ShapeType::Edge).ok()? {
        // A degenerate edge (a cone's apex) has no curve to sample.
        if let Ok(points) = crate::queries::edge_samples(model, &edge, &[0.25, 0.5, 0.75]) {
            for p in points {
                micrometres(p).hash(&mut hasher);
            }
        }
    }
    for face in explore_unique(model, shape, ShapeType::Face).ok()? {
        let bounds = ogeom::algo::face_bounds(model, &face).ok()?;
        let (lo, hi) = (bounds.low()?, bounds.high()?);
        micrometres(lo).hash(&mut hasher);
        micrometres(hi).hash(&mut hasher);
        format!("{:?}", face.orientation()).hash(&mut hasher);
        crate::naming::surface_kind(model, &face).hash(&mut hasher);
    }
    Some(hasher.finish())
}

/// Where the last feature's ops start: the trailing run of one tag.
fn last_feature_start(tags: &[TopoName], ops: usize) -> usize {
    match tags.get(..ops).and_then(<[_]>::last) {
        Some(last) => ops - tags[..ops].iter().rev().take_while(|t| *t == last).count(),
        None => ops,
    }
}

/// The probes (or projections) asked of the solid before op `at`, with
/// their answers.
fn answered_before<Q: AskedAfter + Copy, A: Clone>(
    probes: &[Q],
    answers: &[A],
    at: usize,
) -> Vec<(Q, A)> {
    probes
        .iter()
        .zip(answers)
        .filter(|(p, _)| p.after_op() < at)
        .map(|(p, a)| (*p, a.clone()))
        .collect()
}

/// A question asked of the solid part way through the chain.
trait AskedAfter {
    /// How many ops make the solid it is asked of.
    fn after_op(&self) -> usize;
}

impl AskedAfter for ChainProbe {
    fn after_op(&self) -> usize {
        self.after_op
    }
}

impl AskedAfter for ChainProjection {
    fn after_op(&self) -> usize {
        self.after_op
    }
}

/// Project what the projections asked of the solid after `after_op` ops
/// name.
fn project(
    model: &mut Model,
    shape: &Shape,
    after_op: usize,
    projections: &[ChainProjection],
    projected: &mut [Projected],
) {
    for (asked, answer) in projections.iter().zip(projected.iter_mut()) {
        if asked.after_op == after_op {
            *answer = noting(|| crate::queries::project_on(model, shape, &asked.probe));
        }
    }
}

/// `find`'s answer, with what it found by position after a name was lost.
fn noting<T>(find: impl FnOnce() -> Result<T, String>) -> Answered<T> {
    crate::probe::take_found_by_position();
    let answer = find();
    let notes = crate::probe::take_found_by_position();
    let note = (answer.is_ok() && !notes.is_empty()).then(|| notes.join("; "));
    (answer, note)
}

/// The warnings of what was answered, each by its place in the list.
fn noted<T>(answered: &[Answered<T>]) -> Vec<OpWarning> {
    answered
        .iter()
        .enumerate()
        .filter_map(|(op_index, (_, note))| {
            note.clone().map(|message| OpWarning {
                op_index,
                message,
                unchanged: false,
            })
        })
        .collect()
}

/// Answer the probes asked of the solid after `after_op` ops.
fn ask(
    model: &mut Model,
    shape: &Shape,
    after_op: usize,
    probes: &[ChainProbe],
    answers: &mut [Answered<ProbeAnswer>],
) {
    for (probe, answer) in probes.iter().zip(answers.iter_mut()) {
        if probe.after_op == after_op {
            *answer = noting(|| crate::probe::answer(model, shape, &probe.probe));
        }
    }
}

/// The tool a round or bevel would have had: what it takes off the body
/// (a cut, shown over the body after it, as a pocket's), else what it
/// adds (shown over the body before it, as a pad's). `None` when it
/// changes nothing or the difference does not build.
fn dress_up_tool(
    model: &mut Model,
    before: Option<&Shape>,
    after: Option<&Shape>,
) -> Option<(Shape, bool)> {
    let (before, after) = (before?, after?);
    let some_faces = |model: &Model, shape: &Shape| {
        explore_unique(model, shape, ShapeType::Face).is_ok_and(|faces| !faces.is_empty())
    };
    for (from, take, cuts) in [(before, after, true), (after, before, false)] {
        if let Ok(built) = ogeom::boolean::cut(model, from, take, ops::tol())
            && some_faces(model, &built.shape)
        {
            return Some((built.shape, cuts));
        }
    }
    None
}

/// The preview of a feature: its tools meshed as one, and the body to show
/// beside them.
fn feature_preview(
    model: &mut Model,
    tools: Vec<Shape>,
    shown: Option<Shape>,
    cuts: bool,
    detail: &TessellationSettings,
) -> Option<FeaturePreview> {
    let tool = match tools.as_slice() {
        [one] => one.clone(),
        many => model.add_compound(many).ok()?,
    };
    let tool = tess::mesh_shape(model, &tool, &[], detail).ok()?;
    let shown = match shown {
        Some(shape) => {
            let mesh = tess::mesh_shape(model, &shape, &[], detail).ok()?;
            let brep_blob = tess::write_blob(model, &shape).ok()?;
            let bounds_mm = tess::solid_bounds(model, &shape, &mesh);
            Some(Box::new(SolidBuildResult {
                brep_blob,
                mesh,
                bounds_mm,
                preview: None,
                ..SolidBuildResult::default()
            }))
        }
        None => None,
    };
    Some(FeaturePreview { shown, tool, cuts })
}

/// Combine a freshly built tool with the running solid.
/// The tool added to, cut from or kept in common with `base`; the base
/// as it is when a later pattern `withheld` the op.
fn combine(
    model: &mut Model,
    base: Option<&Shape>,
    tool: Shape,
    op: BooleanOp,
    withheld: bool,
) -> Result<Shape, String> {
    if withheld {
        return base.cloned().ok_or_else(|| {
            "the body's first solid cannot be left out of a pattern: skip another occurrence"
                .to_string()
        });
    }
    match op {
        BooleanOp::NewSolid => Ok(tool),
        BooleanOp::Fuse => {
            let base =
                base.ok_or_else(|| "fuse requires existing material in the body".to_string())?;
            ops::combine_solids(model, base, &tool, BoolKind::Fuse)
        }
        BooleanOp::Cut => {
            let base =
                base.ok_or_else(|| "cut requires existing material in the body".to_string())?;
            ops::combine_solids(model, base, &tool, BoolKind::Cut)
        }
        BooleanOp::Common => {
            let base = base.ok_or_else(|| {
                "keeping the intersection requires existing material in the body".to_string()
            })?;
            ops::combine_solids(model, base, &tool, BoolKind::Common)
        }
    }
}

/// A native-format snapshot read into the model: the shape it holds.
pub(crate) fn absorb_shape(model: &mut Model, brep: &[u8]) -> Result<Shape, String> {
    let text =
        std::str::from_utf8(brep).map_err(|_| "solid snapshot is not valid UTF-8".to_string())?;
    let absorbed = ogeom::io::native::read_into(model, text)
        .map_err(|e| format!("importing the solid snapshot failed: {e}"))?;
    absorbed
        .shapes
        .first()
        .cloned()
        .ok_or_else(|| "solid snapshot holds no shape".to_string())
}

/// Another body's solid as a boolean's tool, where it sits relative to
/// this one.
fn external_tool(
    model: &mut Model,
    tool_brep: &[u8],
    tool_transform: Option<&[[f64; 4]; 4]>,
) -> Result<Shape, String> {
    let mut tool = absorb_shape(model, tool_brep)?;
    if let Some(matrix) = tool_transform {
        tool = pattern::moved(model, &tool, matrix)?;
    }
    Ok(tool)
}

#[cfg(test)]
mod tidy_tests {
    use super::{tidy_numbers, without_doc_pointers};

    #[test]
    fn the_kernels_doc_pointers_are_left_out() {
        assert_eq!(
            without_doc_pointers(
                "chamfer failed: the blend engine builds no chamfer of this kind here: \
                 the request lies outside what it chamfers; see docs/CAPABILITIES.md"
            ),
            "chamfer failed: the blend engine builds no chamfer of this kind here: \
             the request lies outside what it chamfers"
        );
        assert_eq!(
            without_doc_pointers(
                "a rim; see docs/CAPABILITIES.md, fillet.asymmetric-rounds. Edge 2 of 3"
            ),
            "a rim. Edge 2 of 3"
        );
        assert_eq!(
            without_doc_pointers(
                "the oblique neutral needs the general machinery \
                 (see docs/CAPABILITIES.md, offset.draft); edge 1"
            ),
            "the oblique neutral needs the general machinery; edge 1"
        );
    }

    #[test]
    fn long_decimals_round_and_short_ones_stay() {
        assert_eq!(
            tidy_numbers(
                "sets back 1.9999999999999998 at Point { x: 15.0, y: 0.98999999 } in ogeom 0.17.1"
            ),
            "sets back 2 at Point { x: 15.0, y: 0.99 } in ogeom 0.17.1"
        );
        assert_eq!(
            tidy_numbers("-0.12345678 mm, edge2 of 3"),
            "-0.123 mm, edge2 of 3"
        );
    }
}
