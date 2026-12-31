//! Reconnect one stored support or one projection group. All fallible
//! geometry work is on an owned sketch, before recording any document op.

use std::collections::HashSet;

use core_document::repair::{Candidate, Pick, Target};
use core_document::{
    BodyId, DatumAttachment, DatumShape, Document, EdgeAnchor, FaceAnchor, FeatureId, LineAnchor,
    PlaneAnchor, PointAnchor, WorkbenchFeature, WorkbenchRuntimeContext, attach,
};
use uuid::Uuid;

use crate::boundary::{narrow3, place_point, widen3};
use crate::feature::{DatumSupport, FaceSupport, PlaneShift};
use crate::sketch::{ExternalReference, ExternalSource, external_groups};
use crate::{
    GeometryElement, Sketch, SketchFeature, SketchPlane, SolveOutcome, commands, external,
    placed_plane, placement, project_source, sketch_placement, solver, stored_sketch, style,
};

pub(crate) fn targets(document: &Document, id: FeatureId) -> Vec<Target> {
    let Some(node) = document.get_feature_meta(id) else {
        return Vec::new();
    };
    let placement = sketch_placement(document, id);
    node.read_with(|feature: &SketchFeature| {
        let mut targets = Vec::new();
        if let Some(face) = feature.face {
            targets.push(Target {
                key: "face".into(),
                label: "Sketch support face".into(),
                previous: Some(narrow3(place_point(&placement, face.point))),
            });
        }
        if feature.support.is_some() {
            targets.push(Target {
                key: "datum".into(),
                label: "Sketch support plane".into(),
                previous: Some(narrow3(place_point(&placement, feature.plane.origin))),
            });
        }
        if let Some(mut attached) = feature.attached {
            for (i, anchor) in anchors(&mut attached.attachment).into_iter().enumerate() {
                let (kind, point) = anchor.description();
                targets.push(Target {
                    key: format!("attachment:{i}"),
                    label: format!("Attachment {} · {kind}", i + 1),
                    previous: Some(placement.point(point)),
                });
            }
        }
        if !feature.sketch.external.is_empty() {
            let names = style::ElementNames::new(&feature.sketch);
            let plane = placed_plane(&feature.plane, &placement);
            for (source, group) in external_groups(&feature.sketch) {
                let first = group[0];
                let (kind, previous) = if source.reference.is_some() {
                    ("Projection", element_point(&feature.sketch, &plane, first))
                } else {
                    let body = BodyId(source.body);
                    let point = document.body(body).map(|_| {
                        narrow3(place_point(&document.body_placement(body), source.point))
                    });
                    (
                        if source.section {
                            "Face section"
                        } else {
                            "Edge projection"
                        },
                        point,
                    )
                };
                targets.push(Target {
                    key: format!("external:{first}"),
                    label: format!("{kind} · {}", names.name(first)),
                    previous,
                });
            }
        }
        targets
    })
    .unwrap_or_default()
}

pub(crate) fn reconnect(
    ctx: &mut WorkbenchRuntimeContext,
    id: FeatureId,
    key: &str,
    pick: Pick,
) -> Result<Candidate, String> {
    let node = ctx
        .document
        .get_feature_meta(id)
        .ok_or("The sketch is gone")?;
    let body = node.body;
    let mut feature = node.read::<SketchFeature>().ok_or("Not a sketch")?;
    if let Pick::Feature(other) = pick {
        check_source(ctx.document, id, other)?;
    }
    let candidate = if let Some(first) = key.strip_prefix("external:") {
        let first = Uuid::parse_str(first).map_err(|_| "Unknown projection")?;
        replace_projection(ctx, id, &mut feature, first, pick)?
    } else if let Some(index) = key.strip_prefix("attachment:") {
        let index = index.parse::<usize>().map_err(|_| "Unknown attachment")?;
        let attached = feature.attached.as_mut().ok_or("The attachment is gone")?;
        let anchor = anchors(&mut attached.attachment)
            .into_iter()
            .nth(index)
            .ok_or("The attachment input is gone")?;
        let point = anchor.replace(ctx, body, pick)?;
        if let Some(problem) = attached.attachment.problem() {
            return Err(problem.into());
        }
        feature.plane = feature.offset.apply(attached.plane());
        feature.sketch.plane = feature.plane;
        Candidate {
            reason: "The selected input makes a valid frame with the other attachment inputs"
                .into(),
            point: Some(point),
        }
    } else {
        match (key, &feature.support, feature.face) {
            ("datum", Some(_), None) | ("face", None, Some(_)) if feature.attached.is_none() => {}
            _ => return Err("The sketch has no such unambiguous support".into()),
        }
        replace_support(ctx.document, body, &mut feature, pick)?
    };

    if let SolveOutcome::NotConverged { .. } = solver::solve(&mut feature.sketch) {
        return Err("The sketch constraints do not solve with this replacement".into());
    }
    let mut deps = Vec::new();
    for dep in inputs(&feature) {
        if ctx.document.get_feature_meta(dep).is_some() && !deps.contains(&dep) {
            deps.push(dep);
        }
    }
    placement::store_sketch_data(ctx.document, id, feature, None).map_err(|e| e.to_string())?;
    if ctx.document.feature_tree().dependencies(id) != deps {
        ctx.document.set_feature_dependencies(id, deps);
    }
    ctx.document.mark_feature_dirty(id);
    Ok(candidate)
}

// The stored sketch can name external features even when the tree has
// no edge for them. Walk those too when checking for a feedback loop.
fn inputs(feature: &SketchFeature) -> impl Iterator<Item = FeatureId> + '_ {
    let attached = feature
        .attached
        .into_iter()
        .flat_map(|a| a.attachment.datums());
    let projected = feature.sketch.geometry.iter().filter_map(|g| {
        match feature.sketch.external.get(&g.id())?.reference? {
            ExternalReference::SketchElement { sketch, .. } => Some(FeatureId(sketch)),
            ExternalReference::Datum { datum } => Some(FeatureId(datum)),
        }
    });
    feature
        .dependencies()
        .into_iter()
        .chain(attached)
        .chain(projected)
}

fn check_source(document: &Document, id: FeatureId, other: FeatureId) -> Result<(), String> {
    if document
        .get_feature_meta(other)
        .is_none_or(|n| n.suppressed)
    {
        return Err("Choose an available, unsuppressed feature".into());
    }
    let mut seen = HashSet::new();
    let mut pending = vec![other];
    while let Some(next) = pending.pop() {
        if next == id {
            return Err("That replacement would make the sketch depend on itself".into());
        }
        if seen.insert(next) {
            pending.extend(document.feature_tree().dependencies(next));
            if let Some(node) = document.get_feature_meta(next)
                && node.workbench_id.as_str() == crate::KIND
            {
                node.read_with(|f: &SketchFeature| pending.extend(inputs(f)));
            }
        }
    }
    Ok(())
}

fn replace_support(
    document: &Document,
    body: Option<BodyId>,
    feature: &mut SketchFeature,
    pick: Pick,
) -> Result<Candidate, String> {
    let old = feature.support.take();
    let shift = old.as_ref().map_or(feature.offset, |s| PlaneShift {
        offset: s.offset,
        shift: s.shift,
        turn: s.turn,
    });
    let candidate = match pick {
        Pick::Face {
            body: picked, face, ..
        } if Some(picked) == body => {
            let face = face.on_its_plane();
            let local = face.moved(&document.body_placement(picked).inverse());
            let (p, n) = (widen3(local.point), widen3(local.normal));
            let placed = match feature.face {
                Some(previous) => previous.plane_at(p, n),
                None => SketchPlane::from_face(p, n),
            };
            feature.face = Some(FaceSupport::on(&local, placed));
            feature.offset = shift;
            feature.plane = shift.apply(placed);
            Candidate {
                reason: "Face on this body, keeping the sketch offset and turn".into(),
                point: Some(face.point),
            }
        }
        Pick::Feature(datum) => {
            let placed = document.placed_datum(datum).ok_or("Pick a datum plane")?;
            if document.get_feature_meta(datum).and_then(|n| n.body) != body {
                return Err("The datum must be in the sketch's body".into());
            }
            let plane = match placed.feature.shape {
                DatumShape::Plane { .. } => None,
                DatumShape::CoordinateSystem { .. } => Some(
                    old.and_then(|s| s.plane)
                        .ok_or("The coordinate system has three planes; pick a datum plane")?,
                ),
                _ => return Err("The selected datum is not a plane".into()),
            };
            let support = DatumSupport {
                datum,
                plane,
                offset: shift.offset,
                shift: shift.shift,
                turn: shift.turn,
            };
            feature.plane = document
                .feature_values(datum)
                .and_then(|data| support.plane_from(data))
                .ok_or("The selected datum has no matching plane")?;
            feature.support = Some(support);
            feature.face = None;
            feature.offset = PlaneShift::default();
            Candidate {
                reason: format!(
                    "Plane of {}, keeping the sketch offset and turn",
                    placed.name
                ),
                point: Some(narrow3(place_point(
                    &placed.placement,
                    feature.plane.origin,
                ))),
            }
        }
        _ => return Err("Pick a face or a datum plane in the sketch's body".into()),
    };
    feature.sketch.plane = feature.plane;
    Ok(candidate)
}

fn element_point(sketch: &Sketch, plane: &SketchPlane, id: Uuid) -> Option<[f32; 3]> {
    let point = match sketch.get_geometry(id)? {
        GeometryElement::Point(p) => p.position,
        curve => sketch.point_position(*Sketch::curve_point_ids(curve).first()?)?,
    };
    Some(narrow3(std::array::from_fn(|i| {
        plane.origin[i] + plane.x_axis[i] * point.x + plane.y_axis[i] * point.y
    })))
}

fn replace_projection(
    ctx: &WorkbenchRuntimeContext,
    id: FeatureId,
    feature: &mut SketchFeature,
    first: Uuid,
    pick: Pick,
) -> Result<Candidate, String> {
    let document = &*ctx.document;
    let groups = external_groups(&feature.sketch);
    let (old, group) = groups
        .iter()
        .find(|(_, ids)| ids[0] == first)
        .ok_or("The projection group is gone")?;
    let (mut source, point) = match pick {
        Pick::Edge { body, edge, .. } if !old.section && edge.body == body.0 => {
            let local = edge.moved(&document.body_placement(body).inverse());
            (
                ExternalSource {
                    body: body.0,
                    point: widen3(local.point),
                    direction: widen3(local.direction),
                    faces: local.faces,
                    section: false,
                    defining: old.defining,
                    reference: None,
                },
                Some(edge.point),
            )
        }
        Pick::Face { body, face, .. } if old.section => {
            let local = face.moved(&document.body_placement(body).inverse());
            (
                ExternalSource {
                    body: body.0,
                    point: widen3(local.point),
                    direction: widen3(local.normal),
                    faces: [0; 2],
                    section: true,
                    defining: old.defining,
                    reference: None,
                },
                Some(face.point),
            )
        }
        Pick::Feature(other) if !old.section => {
            let sources = commands::reference_sources(document, other)
                .ok_or("Pick an edge, a sketch or a datum")?;
            let [source] = sources.as_slice() else {
                return Err("Pick a datum or a sketch with exactly one projectable element".into());
            };
            (*source, None)
        }
        _ if old.section => return Err("Pick a face crossing the sketch plane".into()),
        _ => return Err("Pick a single edge, sketch element or datum".into()),
    };
    source.defining = old.defining;
    if source.reference.is_none() {
        let body = BodyId(source.body);
        if document.get_feature_meta(id).and_then(|n| n.body) != Some(body)
            && crate::solid_built_from(document, id, body)
        {
            return Err("That solid is built from this sketch".into());
        }
    }
    let placement = sketch_placement(document, id);
    let evaluated = stored_sketch(document, id).ok_or("The sketch is gone")?;
    let plane = placed_plane(&evaluated.plane, &placement);
    let curves = project_source(ctx, &plane, &source)?;
    if groups.iter().any(|(other, ids)| {
        ids[0] != first
            && (other.reference.is_some() && other.reference == source.reference
                || external::already_holds(&feature.sketch, ids, &curves))
    }) {
        return Err("The sketch already contains that projection".into());
    }
    // A failed in-place refresh may have moved part of this private copy.
    // Never fall back to recreating elements: constraints refer to their ids.
    if !external::refresh_in_place(&mut feature.sketch, group, &curves) {
        return Err("The projection changes the number or kind of sketch elements".into());
    }
    for &element in group {
        feature.sketch.external.insert(element, source);
    }
    Ok(Candidate {
        reason: format!(
            "Matching projection; keeps {} element(s) and their constraints",
            group.len()
        ),
        point: point.or_else(|| element_point(&feature.sketch, &plane, first)),
    })
}

// Compound attachments expose each operand separately. A pick must not
// replace the whole attachment or re-probe any of its other operands.
enum Anchor<'a> {
    Face(&'a mut FaceAnchor),
    Edge(&'a mut EdgeAnchor, Option<f32>),
    Plane(&'a mut PlaneAnchor),
    Point(&'a mut PointAnchor),
    Line(&'a mut LineAnchor),
    Frame(&'a mut DatumAttachment),
}

fn anchors(attachment: &mut DatumAttachment) -> Vec<Anchor<'_>> {
    use DatumAttachment::*;
    let mut out = Vec::new();
    match attachment {
        Face { face } | FaceNormal { face } => out.push(Anchor::Face(face)),
        NormalToEdge { edge, along, .. } => out.push(Anchor::Edge(edge, *along)),
        AlongEdge { edge } | TangentToEdge { edge, .. } | CurveCentre { edge } => {
            out.push(Anchor::Edge(edge, None));
        }
        ThreePoints { points } => out.extend(points.iter_mut().map(Anchor::Point)),
        TwoPoints { points } => out.extend(points.iter_mut().map(Anchor::Point)),
        Midplane { planes } | PlaneIntersection { planes } => {
            out.extend(planes.iter_mut().map(Anchor::Plane));
        }
        LineAndPoint { line, point } => out.extend([Anchor::Line(line), Anchor::Point(point)]),
        LineMeetsPlane { line, plane } => out.extend([Anchor::Line(line), Anchor::Plane(plane)]),
        TwoLines { lines } => out.extend(lines.iter_mut().map(Anchor::Line)),
        OnDatum { .. } | FlatFace { .. } | OtherBody { .. } => out.push(Anchor::Frame(attachment)),
        BasePlane(_) | Inertia { .. } => {}
    }
    out.retain(|anchor| {
        !matches!(
            anchor,
            Anchor::Point(PointAnchor::At { .. }) | Anchor::Plane(PlaneAnchor::Base(_))
        )
    });
    out
}

impl Anchor<'_> {
    fn description(&self) -> (&'static str, [f32; 3]) {
        match self {
            Self::Face(face) => ("face", face.point),
            Self::Edge(edge, _) => ("edge", edge.point),
            Self::Plane(plane) => ("plane", plane.plane().0),
            Self::Point(point) => ("point", point.point()),
            Self::Line(line) => ("line", line.line().0),
            Self::Frame(DatumAttachment::FlatFace { point, .. }) => ("face", *point),
            Self::Frame(DatumAttachment::OnDatum { frame, .. }) => ("datum", frame.origin),
            Self::Frame(DatumAttachment::OtherBody { frame, .. }) => ("body plane", frame.origin),
            Self::Frame(_) => unreachable!(),
        }
    }

    fn replace(
        self,
        ctx: &WorkbenchRuntimeContext,
        body: Option<BodyId>,
        pick: Pick,
    ) -> Result<[f32; 3], String> {
        let document = &*ctx.document;
        if let Self::Frame(DatumAttachment::OtherBody {
            body: source,
            plane,
            frame,
        }) = self
        {
            let (Pick::Face { body: other, .. } | Pick::Edge { body: other, .. }) = pick else {
                return Err("Pick a face or edge of the body whose origin plane to use".into());
            };
            let own = body.filter(|&b| b != other).ok_or("Pick another body")?;
            let found = core_document::body_plane_in(document, own, other, *plane)
                .ok_or("The body's plane is unavailable")?;
            *source = other;
            *frame = found.into();
            return Ok(document.body_placement(own).point(found.origin));
        }
        match pick {
            Pick::Face {
                body: picked, face, ..
            } if Some(picked) == body => {
                let local = face.moved(&document.body_placement(picked).inverse());
                let new = attach::face_anchor(&local.on_its_plane(), true);
                match self {
                    Self::Face(anchor) => *anchor = new,
                    Self::Point(point) => *point = PointAnchor::Face { face: new },
                    Self::Plane(plane) => *plane = PlaneAnchor::Face { face: new },
                    Self::Frame(a @ DatumAttachment::FlatFace { .. }) => {
                        *a = DatumAttachment::Face { face: new };
                    }
                    _ => return Err("This attachment input does not take a face".into()),
                }
                Ok(face.point)
            }
            Pick::Edge {
                body: picked, edge, ..
            } if Some(picked) == body && edge.body == picked.0 => {
                let local = edge.moved(&document.body_placement(picked).inverse());
                let along = match &self {
                    Self::Edge(_, along) => *along,
                    _ => None,
                };
                if ctx.kernel.is_none() || document.derived().imported_brep_blob(picked).is_none() {
                    return Err("The edge attachment needs the body's solid".into());
                }
                let input = DatumAttachment::NormalToEdge {
                    edge: attach::edge_anchor(&local, true),
                    spot: Default::default(),
                    along,
                };
                let settled = commands::settle_attached(ctx, body, input, Default::default())?;
                let DatumAttachment::NormalToEdge { edge: new, .. } = settled.attachment else {
                    unreachable!()
                };
                match self {
                    Self::Edge(anchor, _) => *anchor = new,
                    Self::Line(line) => *line = LineAnchor::Edge { edge: new },
                    Self::Point(PointAnchor::Edge { edge, .. }) => *edge = new,
                    _ => return Err("This attachment input does not take an edge".into()),
                }
                Ok(edge.point)
            }
            Pick::Feature(datum) => {
                let placed = document.placed_datum(datum).ok_or("Pick a datum")?;
                if document.get_feature_meta(datum).and_then(|n| n.body) != body {
                    return Err("Choose a datum in the sketch's body".into());
                }
                let frame = placed.feature.frame();
                let origin = frame.origin;
                match self {
                    Self::Point(point) => {
                        *point = PointAnchor::Datum {
                            datum,
                            point: origin,
                        }
                    }
                    Self::Line(line) if matches!(placed.feature.shape, DatumShape::Line { .. }) => {
                        *line = LineAnchor::Datum {
                            datum,
                            origin,
                            direction: frame.x_axis,
                        };
                    }
                    Self::Plane(plane)
                        if matches!(placed.feature.shape, DatumShape::Plane { .. }) =>
                    {
                        *plane = PlaneAnchor::Datum {
                            datum,
                            origin,
                            normal: frame.normal,
                        };
                    }
                    Self::Frame(a @ DatumAttachment::OnDatum { .. }) => {
                        let DatumAttachment::OnDatum { plane, .. } = *a else {
                            unreachable!()
                        };
                        let plane = match placed.feature.shape {
                            DatumShape::Plane { .. } => None,
                            DatumShape::CoordinateSystem { .. } if plane.is_some() => plane,
                            _ => return Err("Pick a datum with a matching plane".into()),
                        };
                        *a = DatumAttachment::OnDatum {
                            datum,
                            plane,
                            frame: frame.into(),
                        };
                        let mut attached = crate::feature::AttachedSupport {
                            attachment: *a,
                            offset: Default::default(),
                        }
                        .datum();
                        attached.follow_datums(&|_| Some(frame));
                        *a = attached.attachment;
                    }
                    _ => return Err("The datum does not match this attachment input".into()),
                }
                Ok(placed.origin())
            }
            _ => Err("Pick an attachment input in the sketch's body".into()),
        }
    }
}

pub(crate) fn validate(document: &Document, id: FeatureId, key: &str) -> Result<(), String> {
    let feature = stored_sketch(document, id).ok_or("The repaired sketch is unavailable")?;
    if let Some(first) = key.strip_prefix("external:") {
        let first = Uuid::parse_str(first).map_err(|_| "Unknown projection")?;
        let (source, group) = external_groups(&feature.sketch)
            .into_iter()
            .find(|(_, ids)| ids.first() == Some(&first))
            .ok_or("The projection group is gone")?;
        if source.reference.is_none()
            && document.get_feature_meta(id).and_then(|n| n.body) == Some(BodyId(source.body))
        {
            let probe = crate::feature::projection_probe(&feature.plane, &source);
            let curves = document
                .derived()
                .projected_references(id)
                .and_then(|built| built.answer(&probe))
                .ok_or("No projection at this point in the history")?
                .as_ref()
                .map_err(|why| format!("Projection failed at the sketch: {why}"))?;
            if !external::already_holds(&feature.sketch, &group, curves) {
                return Err("The projected geometry at this step does not match the sketch".into());
            }
        }
    } else {
        let node = document.get_feature_meta(id).ok_or("The sketch is gone")?;
        let stored = node
            .read::<SketchFeature>()
            .ok_or("Cannot read the sketch support")?;
        let probes = match stored.attached {
            Some(a) => a.probes(),
            None => stored.face.iter().map(|f| f.probe()).collect(),
        };
        for probe in probes {
            document
                .derived()
                .probed_references(id)
                .and_then(|built| built.answer(&probe))
                .ok_or("No support at this point in the history")?
                .as_ref()
                .map_err(|why| format!("Sketch support failed: {why}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{Constraint, ConstraintKind, Point, Vec2D};
    use core_document::{BasePlane, BodyPlacement, DatumFeature, testing::ctx};

    #[test]
    fn a_projection_keeps_the_constrained_point_and_refuses_two_possible_sources() {
        let mut doc = Document::new("projection");
        let body = doc.create_body(None);
        let mut sketch = Sketch::new("receiver");
        let source = ExternalSource::of_reference(ExternalReference::Datum {
            datum: Uuid::new_v4(),
        });
        external::add(
            &mut sketch,
            &kernel_api::ProjectedEdge::Point([1., 2.]),
            source,
        );
        let projected = sketch.geometry[0].id();
        let free = sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(1., 2.))));
        let relation = Constraint::new(ConstraintKind::Coincident {
            point1: projected,
            point2: free,
        });
        let constraint = relation.id;
        sketch.constraints.push(relation);
        let id = crate::add_sketch(&mut doc, sketch, SketchPlane::xy(), "receiver", Some(body));
        let mut other = Sketch::new("source");
        for x in [3., 7.] {
            other.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, 4.))));
        }
        let ambiguous = crate::add_sketch(&mut doc, other, SketchPlane::xy(), "source", Some(body));
        let datum = doc
            .add_feature_in_body(
                DatumFeature {
                    shape: DatumShape::Point,
                    attachment: DatumAttachment::BasePlane(BasePlane::XY),
                    offset: core_document::AttachmentOffset {
                        translation: [8., 4., 0.],
                        ..Default::default()
                    },
                },
                "point".into(),
                Some(body),
            )
            .unwrap();
        let key = &targets(&doc, id)[0].key;
        let mut ctx = ctx(&mut doc);
        let rejected = reconnect(&mut ctx, id, key, Pick::Feature(ambiguous));
        assert!(rejected.is_err());
        assert_eq!(
            stored_sketch(ctx.document, id).unwrap().sketch.external[&projected],
            source
        );
        reconnect(&mut ctx, id, key, Pick::Feature(datum)).unwrap();
        let sketch = stored_sketch(ctx.document, id).unwrap().sketch;
        assert_eq!(sketch.constraints[0].id, constraint);
        assert_eq!(sketch.point_position(projected), Some(Vec2D::new(8., 4.)));
        assert!(
            (sketch.point_position(free).unwrap().to_glam() - glam::DVec2::new(8., 4.)).length()
                < 1e-5,
            "the constrained point follows within solver tolerance"
        );
        assert_eq!(ctx.document.feature_tree().dependencies(id), vec![datum]);
    }

    #[test]
    fn replacing_a_placed_face_keeps_the_offset_out_of_the_probe_and_applies_it_once() {
        let mut doc = Document::new("placed");
        let body = doc.create_body(None);
        doc.set_body_placement(
            body,
            BodyPlacement::new(glam::Quat::IDENTITY, glam::Vec3::Z * 20.),
        );
        let mut feature = SketchFeature::from_sketch(Sketch::new("supported"));
        let face = core_document::FaceRef {
            point: [1., 2., 0.],
            normal: [0., 0., 1.],
            surface: None,
            name: 1,
        };
        feature.face = Some(FaceSupport::on(&face, SketchPlane::xy()));
        feature.offset.offset = 2.;
        feature.plane = feature.offset.apply(feature.plane);
        feature.sketch.plane = feature.plane;
        let id = doc
            .add_feature_in_body(feature, "supported".into(), Some(body))
            .unwrap();
        let target = &targets(&doc, id)[0];
        assert_eq!(target.previous, Some([1., 2., 20.]));
        let pick = Pick::Face {
            body,
            index: 1,
            face: core_document::FaceRef {
                point: [3., 5., 28.],
                name: 2,
                ..face
            },
        };
        reconnect(&mut ctx(&mut doc), id, &target.key, pick).unwrap();
        let feature = stored_sketch(&doc, id).unwrap();
        let support = feature.face.unwrap();
        assert_eq!(support.point, [3., 5., 8.]);
        assert_eq!(support.name, 2);
        assert_eq!(support.placed.origin, [0., 0., 8.]);
        assert_eq!(feature.plane.origin, [0., 0., 10.]);
        assert_eq!(feature.sketch.plane, feature.plane);
        assert!(validate(&doc, id, &target.key).is_err());
        let mut answers = core_document::ProbedReferences {
            probes: vec![support.probe()],
            answers: vec![Err("missing support".into())],
        };
        doc.derived_mut().set_probed_references(id, answers.clone());
        assert!(validate(&doc, id, &target.key).is_err());
        answers.answers[0] = Ok(kernel_api::ProbeAnswer::Face {
            point: [3., 5., 8.],
            normal: [0., 0., 1.],
            surface: kernel_api::FaceSurface::Plane {
                origin: [0., 0., 8.],
                normal: [0., 0., 1.],
            },
        });
        doc.derived_mut().set_probed_references(id, answers);
        validate(&doc, id, &target.key).unwrap();
    }
}
