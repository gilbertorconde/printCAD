//! Projection caching and reference following for sketch geometry.

use crate::sketch::SketchPlane;
use crate::{
    SketchFeature, external, external_ref, feature, params, placed_plane, sketch, sketch_placement,
    stored_sketch,
};
use core_document::{BodyId, FeatureId, WorkbenchRuntimeContext};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use uuid::Uuid;

/// What `source` comes to on the sketch plane `plane` (as the scene has
/// it), in the sketch's own coordinates: its edge projected onto the plane,
/// or the curves where its face crosses it.
pub(crate) fn project_source(
    ctx: &WorkbenchRuntimeContext,
    plane: &SketchPlane,
    source: &sketch::ExternalSource,
) -> Result<Vec<kernel_api::ProjectedEdge>, String> {
    project_source_in(ctx.document, ctx.kernel, plane, source)
}

/// [`project_source`] with the document and kernel given.
pub(super) fn project_source_in(
    document: &core_document::Document,
    kernel: Option<&dyn kernel_api::KernelQueries>,
    plane: &SketchPlane,
    source: &sketch::ExternalSource,
) -> Result<Vec<kernel_api::ProjectedEdge>, String> {
    if let Some(reference) = source.reference {
        return external_ref::project(document, plane, reference);
    }
    let kernel = kernel.ok_or("no kernel to project with")?;
    let body = BodyId(source.body);
    let brep = document
        .derived()
        .imported_brep_blob(body)
        .ok_or("that body has no solid shape")?;
    let plane = body_plane(document, body, plane);
    if source.section {
        let curves = kernel
            .section_face(brep, source.point, &plane)
            .map_err(|e| e.to_string())?;
        if curves.is_empty() {
            return Err("the face does not cross the sketch plane".to_string());
        }
        return Ok(curves);
    }
    kernel
        .project_edge(brep, edge_pick(document, source), &plane)
        .map(|edge| vec![edge])
        .map_err(|e| e.to_string())
}

fn body_plane(
    document: &core_document::Document,
    body: BodyId,
    plane: &SketchPlane,
) -> kernel_api::ProfilePlane {
    let local = placed_plane(plane, &document.body_placement(body).inverse());
    kernel_api::ProfilePlane {
        origin: local.origin,
        x_axis: local.x_axis,
        y_axis: local.y_axis,
        normal: local.normal,
    }
}

fn edge_pick(document: &core_document::Document, source: &sketch::ExternalSource) -> [f64; 3] {
    // A named edge is found by its faces' names wherever it went, the
    // point it was picked at after.
    (source.faces != [0; 2])
        .then(|| {
            let [a, b] = source.faces;
            outline_point_near(document, BodyId(source.body), source.point, |names| {
                names == [a, b] || names == [b, a]
            })
        })
        .flatten()
        .map_or(source.point, |(point, _)| point)
}

/// `source` with the names of the faces its edge runs between, read from
/// its body's mesh where the edge nearest its point is, when it is an
/// edge of a solid and has none yet.
pub(crate) fn with_edge_names(
    document: &core_document::Document,
    mut source: sketch::ExternalSource,
) -> sketch::ExternalSource {
    if source.reference.is_none() && !source.section && source.faces == [0; 2] {
        source.faces = outline_point_near(document, BodyId(source.body), source.point, |_| true)
            .map(|(_, names)| names)
            .unwrap_or_default();
    }
    source
}

/// The point of `body`'s outline, in its own mesh and frame, nearest
/// `point` on an edge whose faces' names `takes` accepts, and those names.
/// `None` when its mesh has no edges it accepts.
fn outline_point_near(
    document: &core_document::Document,
    body: BodyId,
    point: [f64; 3],
    takes: impl Fn([kernel_api::TopoName; 2]) -> bool,
) -> Option<([f64; 3], [kernel_api::TopoName; 2])> {
    let (mesh, _) = document.derived().local_geometry(body)?;
    let at = glam::DVec3::from_array(point);
    let position = |i: u32| glam::Vec3::from_array(mesh.positions[i as usize]).as_dvec3();
    let mut best: Option<(f64, glam::DVec3, [kernel_api::TopoName; 2])> = None;
    for (pair, edge) in mesh.edges.as_chunks::<2>().0.iter().zip(&mesh.edge_ids) {
        let names = mesh
            .edge_faces
            .get(*edge as usize)
            .copied()
            .unwrap_or_default();
        if !takes(names) {
            continue;
        }
        let (a, b) = (position(pair[0]), position(pair[1]));
        let on = core_document::mesh_query::nearest_on_segment(at, a, b);
        let distance = on.distance(at);
        if best.is_none_or(|(d, _, _)| distance < d) {
            best = Some((distance, on, names));
        }
    }
    best.map(|(_, on, names)| (on.to_array(), names))
}

/// A solid's edge or face projected onto a sketch plane: the curves it
/// comes to, or why it could not be projected.
pub(super) type Projection = Result<Vec<kernel_api::ProjectedEdge>, String>;

pub(super) struct CachedProjection {
    // The shape snapshot can change independently of the display mesh.
    snapshot: Option<Weak<Vec<u8>>>,
    answer: Projection,
}

pub(super) type Projections = HashMap<u64, CachedProjection>;

/// Resolve each body's picks together, but apply the answers in the order
/// picked: that order decides which source owns coincident projections.
pub(super) fn project_edges(
    ctx: &WorkbenchRuntimeContext,
    plane: &SketchPlane,
    sources: &[sketch::ExternalSource],
) -> Vec<(sketch::ExternalSource, Projection)> {
    let mut bodies = HashMap::<BodyId, Vec<usize>>::new();
    let mut seen = HashMap::with_capacity(sources.len());
    let mut results = Vec::with_capacity(sources.len());
    let mut repeats = Vec::new();
    for (i, &source) in sources.iter().enumerate() {
        let key = (source.body, source.point.map(f64::to_bits), source.faces);
        let first = *seen.entry(key).or_insert(i);
        if first == i {
            bodies.entry(BodyId(source.body)).or_default().push(i);
            results.push((with_edge_names(ctx.document, source), Ok(Vec::new())));
        } else {
            repeats.push((i, first));
            results.push((source, Ok(Vec::new())));
        }
    }
    for (body, indices) in bodies {
        let project = || {
            let kernel = ctx.kernel.ok_or("no kernel to project with")?;
            let brep = ctx
                .document
                .derived()
                .imported_brep_blob(body)
                .ok_or("that body has no solid shape")?;
            let plane = body_plane(ctx.document, body, plane);
            let picks: Vec<_> = indices
                .iter()
                .map(|&i| edge_pick(ctx.document, &results[i].0))
                .collect();
            kernel
                .project_edges(brep, &picks, &plane)
                .map_err(|e| e.to_string())
        };
        match project() {
            Ok(answers) => {
                assert_eq!(answers.len(), indices.len());
                for (i, answer) in indices.into_iter().zip(answers) {
                    results[i].1 = answer.map(|edge| vec![edge]).map_err(|e| e.to_string());
                }
            }
            Err(why) => {
                for i in indices {
                    results[i].1 = Err(why.clone());
                }
            }
        }
    }
    // A failed repeat still determines the last error reported to the caller.
    // A successful repeat contributes no curves, but counts as a duplicate.
    for (i, first) in repeats {
        if let Err(why) = &results[first].1 {
            results[i].1 = Err(why.clone());
        }
    }
    results
}

/// Seed only accepted edges. Rejected picks must not grow the per-tab cache.
pub(super) fn remember_edge(
    cache: &mut Projections,
    document: &core_document::Document,
    plane: &SketchPlane,
    source: &sketch::ExternalSource,
    curves: Vec<kernel_api::ProjectedEdge>,
) {
    let key = projection_key(document, plane, source);
    let blob = document
        .derived()
        .imported_brep_blob_arc(BodyId(source.body));
    cache.insert(
        key,
        CachedProjection {
            snapshot: blob.as_ref().map(Arc::downgrade),
            answer: Ok(curves),
        },
    );
}

/// Evaluation and warnings share the same projections. Carry forward only
/// sources used by this pass, including failures on unchanged inputs.
pub(super) fn cached_projection<'a>(
    previous: &mut Projections,
    current: &'a mut Projections,
    document: &core_document::Document,
    kernel: &dyn kernel_api::KernelQueries,
    plane: &SketchPlane,
    source: &sketch::ExternalSource,
) -> &'a Projection {
    let key = projection_key(document, plane, source);
    let entry = current.entry(key).or_insert_with(|| {
        let blob = document
            .derived()
            .imported_brep_blob_arc(BodyId(source.body));
        let snapshot = blob.as_ref().map(Arc::downgrade);
        if let Some(known) = previous.remove(&key)
            && match (&known.snapshot, &snapshot) {
                (None, None) => true,
                (Some(a), Some(b)) => Weak::ptr_eq(a, b),
                _ => false,
            }
        {
            return known;
        }
        CachedProjection {
            snapshot,
            answer: project_source_in(document, Some(kernel), plane, source),
        }
    });
    &entry.answer
}

fn projection_key(
    document: &core_document::Document,
    plane: &SketchPlane,
    source: &sketch::ExternalSource,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.body.hash(&mut hasher);
    source.faces.hash(&mut hasher);
    source.section.hash(&mut hasher);
    for v in [
        source.point,
        plane.origin,
        plane.normal,
        plane.x_axis,
        plane.y_axis,
    ] {
        v.map(f64::to_bits).hash(&mut hasher);
    }
    let body = BodyId(source.body);
    document
        .derived()
        .imported_geometry(body)
        .map(|g| g.revision)
        .hash(&mut hasher);
    let placement = document.body_placement(body);
    placement.translation.map(f32::to_bits).hash(&mut hasher);
    placement.rotation.map(f32::to_bits).hash(&mut hasher);
    hasher.finish()
}

/// Whether `body`'s solid as it stands is built, in part, from `sketch`:
/// a feature taking from it, directly or through others, in the body's
/// history up to its tip. Following that solid's edges would chase the
/// sketch's own change.
pub(super) fn solid_built_from(
    document: &core_document::Document,
    sketch: FeatureId,
    body: BodyId,
) -> bool {
    let tree = document.feature_tree();
    let tip = document
        .body(body)
        .and_then(|b| b.tip)
        .and_then(|tip| tree.get_node(tip))
        .map(|n| n.seq);
    let mut seen = HashSet::new();
    let mut next = tree.dependents(sketch);
    while let Some(id) = next.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(node) = tree.get_node(id)
            && node.body == Some(body)
            && tip.is_none_or(|tip| node.seq <= tip)
        {
            return true;
        }
        next.extend(tree.dependents(id));
    }
    false
}

/// Edits and derived answers advance the document sequence. Include the
/// evaluated inputs too: formulas may change them within one evaluation.
pub(super) fn external_stamp(
    document: &core_document::Document,
    id: FeatureId,
    has_kernel: bool,
) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let values = document.feature_values(id)?;
    let external = values.get("sketch")?.get("external")?;
    if external.as_object()?.is_empty() {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    document.mutation_seq().hash(&mut hasher);
    has_kernel.hash(&mut hasher);
    core_document::data_revision(external).hash(&mut hasher);
    values
        .get("plane")
        .map(core_document::data_revision)
        .hash(&mut hasher);
    let placement = sketch_placement(document, id);
    placement.translation.map(f32::to_bits).hash(&mut hasher);
    placement.rotation.map(f32::to_bits).hash(&mut hasher);
    Some(hasher.finish())
}

/// The external elements of sketch `id` whose source cannot be projected
/// again: an edge or face gone from its solid, a sketch element or datum
/// deleted. Solids' edges are passed over without a kernel.
pub(super) fn lost_external_elements(
    document: &core_document::Document,
    kernel: Option<&dyn kernel_api::KernelQueries>,
    id: FeatureId,
    projections: &mut Projections,
) -> Vec<Uuid> {
    let Some(feature) = stored_sketch(document, id) else {
        return Vec::new();
    };
    let plane = placed_plane(&feature.plane, &sketch_placement(document, id));
    let own_body = document.get_feature_meta(id).and_then(|n| n.body);
    let built = document.derived().projected_references(id);
    let mut previous = if kernel.is_some() {
        std::mem::replace(projections, Projections::with_capacity(projections.len()))
    } else {
        Projections::new()
    };
    crate::sketch::external_groups(&feature.sketch)
        .into_iter()
        .filter(|(source, _)| {
            // From its own body: what the build projected where the sketch
            // stands, once it has.
            if source.reference.is_none() && own_body == Some(BodyId(source.body)) {
                let probe = feature::projection_probe(&feature.plane, source);
                if let Some(answer) = built.and_then(|b| b.answer(&probe)) {
                    return answer.is_err();
                }
                if solid_built_from(document, id, BodyId(source.body)) {
                    return false;
                }
            }
            if source.reference.is_some() {
                return project_source_in(document, kernel, &plane, source).is_err();
            }
            kernel.is_some_and(|kernel| {
                cached_projection(&mut previous, projections, document, kernel, &plane, source)
                    .is_err()
            })
        })
        .flat_map(|(_, group)| group)
        .collect()
}

/// Move the sketch's geometry from other sketches' elements and datums to
/// where they stand in `values_of` (the working data of this evaluation),
/// in place: an element that is now another kind of curve, or one gone,
/// waits for the sketch to be edited. Answers whether anything moved.
pub(super) fn follow_references(
    feature: &mut SketchFeature,
    id: FeatureId,
    values_of: &dyn Fn(FeatureId) -> Option<serde_json::Value>,
    document: &core_document::Document,
) -> bool {
    let groups: Vec<_> = crate::sketch::external_groups(&feature.sketch)
        .into_iter()
        .filter(|(source, _)| source.reference.is_some())
        .collect();
    if groups.is_empty() {
        return false;
    }
    // Another sketch as it builds: solved for what formulas gave it, once
    // however many of its elements come here.
    let solved: std::cell::RefCell<HashMap<FeatureId, Option<serde_json::Value>>> =
        Default::default();
    let settled = |other: FeatureId| -> Option<serde_json::Value> {
        if let Some(known) = solved.borrow().get(&other) {
            return known.clone();
        }
        let mut data = values_of(other);
        let is_sketch = document
            .get_feature_meta(other)
            .is_some_and(|n| n.workbench_id.as_str() == crate::KIND);
        if is_sketch && let Some(data) = data.as_mut() {
            params::settle(data);
        }
        solved.borrow_mut().insert(other, data.clone());
        data
    };
    let placed = placed_plane(&feature.plane, &sketch_placement(document, id));
    let before = serde_json::to_value(&feature.sketch.geometry).ok();
    for (source, group) in groups {
        let Some(reference) = source.reference else {
            continue;
        };
        let Ok(projected) = external_ref::project_with(document, &settled, &placed, reference)
        else {
            continue;
        };
        let kept = feature.sketch.geometry.clone();
        if !external::refresh_in_place(&mut feature.sketch, &group, &projected) {
            feature.sketch.geometry = kept;
        }
    }
    serde_json::to_value(&feature.sketch.geometry).ok() != before
}
