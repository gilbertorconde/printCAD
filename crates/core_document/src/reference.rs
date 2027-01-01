//! A reference dimension stores its picks, never its answer. A formula reads
//! the result as `Reference.value`; a measured parameter is a snapshot instead.

use std::collections::HashSet;

use glam::Vec3;
use kernel_api::FaceSurface;
use serde::{Deserialize, Serialize};

use crate::expr::{Dim, Quantity};
use crate::{
    BodyId, Document, DocumentService, EdgeCircle, EdgeKey, FaceKey, FeatureId, FeatureNode,
    TriMesh, Variable, VariableSet, WorkbenchFeature, WorkbenchId,
};

pub const REFERENCE_KIND: &str = "core.reference";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Length,
    Diameter,
    Radius,
    PlaneSeparation,
    AxisDistance,
    CenterDistance,
    Angle,
    HalfAngle,
    ConeAngle,
    MajorRadius,
    MinorRadius,
    TubeDiameter,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Anchor {
    Face(FaceKey),
    Edge(EdgeKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Source {
    body: BodyId,
    anchor: Anchor,
    /// The pick in the body's frame distinguishes pieces sharing a name.
    at: [f32; 3],
}

impl Source {
    pub fn face(doc: &Document, body: BodyId, face: u32, point: [f32; 3]) -> Option<Self> {
        let mesh = &doc.derived().imported_geometry(body)?.mesh;
        mesh.faces.contains(&face).then_some(())?;
        Self::new(doc, body, point, Anchor::Face(FaceKey::of(mesh, face)))
    }

    pub fn edge(doc: &Document, body: BodyId, edge: u32, point: [f32; 3]) -> Option<Self> {
        let mesh = &doc.derived().imported_geometry(body)?.mesh;
        mesh.edge_ids.contains(&edge).then_some(())?;
        let faces = mesh
            .edge_faces
            .get(edge as usize)
            .copied()
            .unwrap_or_default();
        Self::new(
            doc,
            body,
            point,
            Anchor::Edge(EdgeKey { faces, index: edge }),
        )
    }

    fn new(doc: &Document, body: BodyId, point: [f32; 3], anchor: Anchor) -> Option<Self> {
        let at = doc.body(body)?.placement.inverse().point(point);
        at.iter()
            .all(|v| v.is_finite())
            .then_some(Self { body, anchor, at })
    }

    fn resolve(&self, doc: &Document, kind: Kind) -> Result<Geometry, String> {
        let body = doc.body(self.body).ok_or("Reference lost: body removed")?;
        let (mesh, _) = doc
            .derived()
            .local_geometry(self.body)
            .filter(|_| !doc.link_missing(self.body))
            .ok_or_else(|| format!("Reference lost: {} has no geometry", body.name))?;
        let at = Vec3::from(self.at);
        let place = body.placement;
        match self.anchor {
            Anchor::Face(key) => {
                let face = find_face(&mesh, key, at)
                    .ok_or_else(|| format!("Reference lost: face of {}", body.name))?;
                let surface = mesh
                    .face_surfaces
                    .get(face as usize)
                    .ok_or_else(|| format!("{} has no surface for this face", body.name))?;
                Ok(Geometry::Face(
                    surface.moved(|p| place.point(p), |d| place.direction(d)),
                ))
            }
            Anchor::Edge(key) => {
                // A named edge cannot fall back to a reused index when names disappear.
                let found = if !key.faces.contains(&0) && mesh.edge_faces.is_empty() {
                    None
                } else {
                    crate::notes::find_edge(&mesh, key, at)
                };
                let (edge, _) =
                    found.ok_or_else(|| format!("Reference lost: edge of {}", body.name))?;
                let mesh = mesh.as_ref();
                let segments = || {
                    mesh.edge_ids
                        .iter()
                        .zip(mesh.edges.as_chunks::<2>().0)
                        .filter(move |(id, _)| **id == edge)
                        .filter_map(move |(_, [a, b])| {
                            Some((
                                *mesh.positions.get(*a as usize)?,
                                *mesh.positions.get(*b as usize)?,
                            ))
                        })
                };
                let (length, circle) = if let Some(curve) = mesh.edge_curve(edge) {
                    (curve.length, EdgeCircle::of_curve(&curve))
                } else if kind == Kind::Length {
                    (
                        segments()
                            .map(|(a, b)| Vec3::from(a).distance(Vec3::from(b)))
                            .sum(),
                        None,
                    )
                } else {
                    let mut points = Vec::new();
                    let mut length = 0.0;
                    for (a, b) in segments() {
                        length += Vec3::from(a).distance(Vec3::from(b));
                        points.extend([a, b]);
                    }
                    (length, EdgeCircle::fit(&points))
                };
                let circle = circle.map(|c| EdgeCircle {
                    center: place.point(c.center),
                    normal: place.direction(c.normal),
                    radius: c.radius,
                });
                let direction = if kind != Kind::Angle {
                    None
                } else if let Some(c) = circle {
                    Some(Vec3::from(c.normal))
                } else {
                    let (a, b) = segments()
                        .nth(segments().count() / 2)
                        .ok_or("Reference lost: missing outline")?;
                    Some(place.quat() * (Vec3::from(b) - Vec3::from(a)))
                };
                Ok(Geometry::Edge {
                    length,
                    circle,
                    direction,
                })
            }
        }
    }
}

/// Resolve a named face, choosing the nearest fragment when a feature splits it.
pub fn find_face(mesh: &TriMesh, key: FaceKey, at: Vec3) -> Option<u32> {
    if key.name == 0 {
        return mesh.faces.contains(&key.index).then_some(key.index);
    }
    let mut matches = mesh.face_names.iter().enumerate().filter_map(|(i, &name)| {
        (name == key.name
            || mesh
                .face_other_names
                .get(i)
                .is_some_and(|v| v.contains(&key.name)))
        .then_some(i as u32)
    });
    let first = matches.next()?;
    if matches.clone().next().is_none() {
        return mesh.faces.contains(&first).then_some(first);
    }
    std::iter::once(first)
        .chain(matches)
        .filter_map(|i| Some((i, crate::notes::closest_on_mesh(mesh, at, Some(i))?.0)))
        .min_by(|(_, a), (_, b)| a.distance_squared(at).total_cmp(&b.distance_squared(at)))
        .map(|(i, _)| i)
}

#[derive(Clone, Copy)]
enum Geometry {
    Face(FaceSurface),
    Edge {
        length: f32,
        circle: Option<EdgeCircle>,
        direction: Option<Vec3>,
    },
}

impl Geometry {
    fn plane(self) -> Option<(Vec3, Vec3)> {
        let Self::Face(FaceSurface::Plane { origin, normal }) = self else {
            return None;
        };
        Some((origin.into(), Vec3::from(normal).try_normalize()?))
    }

    fn axis(self) -> Option<(Vec3, Vec3)> {
        let (origin, axis) = match self {
            Self::Face(s) => s.axis()?,
            Self::Edge {
                circle: Some(c), ..
            } => (c.center, c.normal),
            _ => return None,
        };
        Some((origin.into(), Vec3::from(axis).try_normalize()?))
    }

    fn direction(self) -> Option<Vec3> {
        match self {
            Self::Edge { direction, .. } => direction?.try_normalize(),
            Self::Face(_) => Some(self.plane().or_else(|| self.axis())?.1),
        }
    }

    fn center(self) -> Option<Vec3> {
        match self {
            Self::Edge {
                circle: Some(c), ..
            } => Some(c.center.into()),
            Self::Face(FaceSurface::Sphere { center, .. } | FaceSurface::Torus { center, .. }) => {
                Some(center.into())
            }
            _ => None,
        }
    }
}

fn measure(doc: &Document, sources: &[Source], kind: Kind) -> Result<Quantity, String> {
    use Kind::*;
    let length = |v: f32| Quantity::length(f64::from(v));
    let angle = |radians: f32| Quantity::angle(f64::from(radians).to_degrees());
    let wrong = "Reference lost: the geometry does not support this measurement";
    let q = match (kind, sources) {
        (Length, [_, ..]) => {
            let mut sum = 0.0;
            for source in sources {
                let Geometry::Edge { length, .. } = source.resolve(doc, kind)? else {
                    return Err(wrong.into());
                };
                sum += f64::from(length);
            }
            Quantity::length(sum)
        }
        (Diameter | Radius, [source]) => {
            let radius = match source.resolve(doc, kind)? {
                Geometry::Face(
                    FaceSurface::Cylinder { radius, .. } | FaceSurface::Sphere { radius, .. },
                ) => radius,
                Geometry::Edge {
                    circle: Some(c), ..
                } => c.radius,
                _ => return Err(wrong.into()),
            };
            length(if kind == Diameter {
                radius * 2.0
            } else {
                radius
            })
        }
        (HalfAngle | ConeAngle, [source]) => {
            let Geometry::Face(FaceSurface::Cone { half_angle, .. }) = source.resolve(doc, kind)?
            else {
                return Err(wrong.into());
            };
            if half_angle <= 0.0 {
                return Err(wrong.into());
            }
            angle(if kind == ConeAngle {
                half_angle * 2.0
            } else {
                half_angle
            })
        }
        (MajorRadius | MinorRadius | TubeDiameter, [source]) => {
            let Geometry::Face(FaceSurface::Torus {
                major_radius,
                minor_radius,
                ..
            }) = source.resolve(doc, kind)?
            else {
                return Err(wrong.into());
            };
            if major_radius <= 0.0 || minor_radius <= 0.0 {
                return Err(wrong.into());
            }
            length(match kind {
                MajorRadius => major_radius,
                MinorRadius => minor_radius,
                _ => 2.0 * minor_radius,
            })
        }
        (PlaneSeparation, [a, b]) => {
            let (p, n) = a.resolve(doc, kind)?.plane().ok_or(wrong)?;
            let (q, m) = b.resolve(doc, kind)?.plane().ok_or(wrong)?;
            if n.cross(m).length() >= 1e-4 {
                return Err("Reference lost: planes are not parallel".into());
            }
            length((q - p).dot(n).abs())
        }
        (CenterDistance, [a, b]) => {
            let p = a.resolve(doc, kind)?.center().ok_or(wrong)?;
            let q = b.resolve(doc, kind)?.center().ok_or(wrong)?;
            length(p.distance(q))
        }
        (AxisDistance, [a, b]) => {
            let (p, d) = a.resolve(doc, kind)?.axis().ok_or(wrong)?;
            let (q, e) = b.resolve(doc, kind)?.axis().ok_or(wrong)?;
            let cross = d.cross(e);
            length(if cross.length() < 1e-6 {
                (q - p).reject_from_normalized(d).length()
            } else {
                (q - p).dot(cross.normalize()).abs()
            })
        }
        (Angle, [a, b]) => {
            let (a, b) = (a.resolve(doc, kind)?, b.resolve(doc, kind)?);
            let dot = a
                .direction()
                .ok_or(wrong)?
                .dot(b.direction().ok_or(wrong)?)
                .clamp(-1.0, 1.0);
            angle(if a.plane().is_some() != b.plane().is_some() {
                dot.abs().asin()
            } else {
                dot.acos()
            })
        }
        _ => return Err("Wrong number of picks for the reference dimension".into()),
    };
    q.value
        .is_finite()
        .then_some(q)
        .ok_or_else(|| "Invalid reference geometry".into())
}

#[derive(Clone, Serialize, Deserialize)]
struct Dimension {
    sources: std::sync::Arc<[Source]>,
    kind: Kind,
}

impl WorkbenchFeature for Dimension {
    fn workbench_id() -> WorkbenchId {
        WorkbenchId::from(REFERENCE_KIND)
    }

    fn dependencies(&self) -> Vec<FeatureId> {
        // A source is a body's current history, not the feature at its tip today.
        Vec::new()
    }

    fn name(&self) -> &str {
        "Reference"
    }
}

/// Store one body-less feature. Its read-only slot is evaluated from the
/// current geometry, including after replay, undo and loading an archive.
pub fn create(doc: &mut Document, sources: &[Source], kind: Kind) -> Result<String, String> {
    measure(doc, sources, kind)?;
    let dimension = Dimension {
        sources: sources.into(),
        kind,
    };
    let name = doc.unused_object_name(dimension.name());
    let reference = format!("{name}.value");
    doc.add_feature(dimension, name)
        .map_err(|e| e.to_string())?;
    Ok(reference)
}

/// Make an ordinary editable variable. Explicit units keep its value
/// independent of the display unit, without rounding to display precision.
pub fn parameter(doc: &mut Document, value: Quantity) -> Result<String, String> {
    if !value.value.is_finite() {
        return Err("A measurement must be finite".into());
    }
    let suffix = match value.dim {
        Dim::NUMBER => "",
        Dim::LENGTH => " mm",
        Dim::AREA => " mm * 1 mm",
        Dim::VOLUME => " mm * 1 mm * 1 mm",
        Dim::ANGLE => " deg",
        _ => return Err("Unsupported measurement unit".into()),
    };
    let formula = format!("{}{suffix}", value.value);
    let set = doc.object_named("Measures").filter(|id| {
        doc.get_feature_meta(*id)
            .is_some_and(|n| n.workbench_id.as_str() == crate::VARIABLES_KIND)
    });
    let name = doc.unused_variable_name(set, "value");
    if let Some(id) = set {
        doc.set_variable(id, &name, &formula, None)?;
        return Ok(format!("Measures.{name}"));
    }
    let set_name = doc.unused_object_name("Measures");
    let reference = format!("{set_name}.{name}");
    let set = VariableSet {
        variables: vec![Variable {
            name,
            formula,
            comment: String::new(),
        }],
    };
    doc.add_feature(set, set_name).map_err(|e| e.to_string())?;
    Ok(reference)
}
pub(crate) fn targets(doc: &Document, node: &FeatureNode) -> Vec<crate::repair::Target> {
    let Some(dimension) = node.read::<Dimension>() else {
        return Vec::new();
    };
    dimension
        .sources
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let kind = match source.anchor {
                Anchor::Face(_) => "face",
                Anchor::Edge(_) => "edge",
            };
            let lost = if source.resolve(doc, dimension.kind).is_err() {
                " · lost"
            } else {
                ""
            };
            crate::repair::Target {
                key: i.to_string(),
                label: format!("Pick {} · {kind}{lost}", i + 1),
                previous: doc.body(source.body).map(|b| b.placement.point(source.at)),
            }
        })
        .collect()
}

pub(crate) fn reconnect(
    doc: &mut Document,
    id: FeatureId,
    key: &str,
    pick: crate::repair::Pick,
) -> Result<crate::repair::Candidate, String> {
    use crate::repair::Pick;
    let mut dimension = doc
        .get_feature_meta(id)
        .and_then(|n| n.read::<Dimension>())
        .ok_or("The measurement was removed")?;
    let source = std::sync::Arc::make_mut(&mut dimension.sources)
        .get_mut(
            key.parse::<usize>()
                .map_err(|_| "Invalid measurement pick")?,
        )
        .ok_or("Missing measurement pick")?;
    let (replacement, point) = match (source.anchor, pick) {
        (Anchor::Face(_), Pick::Face { body, index, face }) => {
            (Source::face(doc, body, index, face.point), face.point)
        }
        (Anchor::Edge(_), Pick::Edge { body, index, edge }) => {
            (Source::edge(doc, body, index, edge.point), edge.point)
        }
        (Anchor::Face(_), _) => return Err("Pick a face for this measurement".into()),
        (Anchor::Edge(_), _) => return Err("Pick an edge for this measurement".into()),
    };
    *source = replacement.ok_or("That pick is unavailable")?;
    let q = measure(doc, &dimension.sources, dimension.kind)?;
    doc.update_feature_data(id, dimension.to_json())
        .map_err(|e| e.to_string())?;
    Ok(crate::repair::Candidate {
        reason: format!(
            "Compatible with {:?} · {:.4} {}",
            dimension.kind,
            q.value,
            q.dim.unit_text("mm")
        ),
        point: Some(point),
    })
}

pub(crate) struct Reading {
    pub result: Result<Quantity, String>,
    pub inputs: HashSet<FeatureId>,
}

/// Include the formula slots of the features that make the measured solid
/// in the ordinary evaluator's loop detection. The history and the bodies
/// it follows can both change without an edit to the dimension.
pub(crate) fn reading(
    doc: &Document,
    node: &FeatureNode,
    registry: Option<&DocumentService>,
) -> Reading {
    let mut inputs = HashSet::new();
    let result = node
        .read::<Dimension>()
        .map(|dimension| {
            let mut seen = HashSet::new();
            let mut bodies: Vec<_> = dimension.sources.iter().map(|s| s.body).collect();
            let mut features = Vec::new();
            while let Some(body) = bodies.pop() {
                if !seen.insert(body) {
                    continue;
                }
                bodies.extend(doc.copy_source(body));
                if let Some(registry) = registry {
                    registry.reference_inputs(doc, body, &mut bodies, &mut features);
                }
                features.extend(
                    doc.feature_tree()
                        .all_nodes()
                        .filter_map(|(id, n)| (n.body == Some(body)).then_some(*id)),
                );
                while let Some(id) = features.pop() {
                    if !inputs.insert(id) {
                        continue;
                    }
                    if let Some(owner) = doc.get_feature_meta(id).and_then(|n| n.body)
                        && !seen.contains(&owner)
                    {
                        bodies.push(owner);
                    }
                    features.extend(doc.feature_tree().dependencies(id));
                }
            }
            if node.suppressed {
                return Err("Reference dimension is suppressed".into());
            }
            measure(doc, &dimension.sources, dimension.kind)
        })
        .unwrap_or_else(|| Err("Invalid reference dimension".into()));
    Reading { result, inputs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BodyPlacement, Compression, FeatureOrigin, ImportedGeometry, Parameter};
    use glam::Quat;
    use serde_json::json;

    fn land(doc: &mut Document, body: BodyId, mesh: TriMesh) {
        doc.derived_mut().set_imported_geometry(
            body,
            ImportedGeometry {
                mesh: mesh.into(),
                mesh_path: None,
                source_asset: None,
                revision: 0,
                bounds_mm: None,
                brep_blob_path: None,
                face_colors_path: None,
                health: None,
            },
        );
    }

    fn plane() -> TriMesh {
        TriMesh {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            indices: vec![0, 1, 2],
            faces: vec![0],
            face_names: vec![7],
            face_surfaces: vec![FaceSurface::Plane {
                origin: [0.; 3],
                normal: [0., 0., 1.],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn repair_preview_keeps_a_lost_dimension_unchanged_until_apply_and_undo_restores_it() {
        use crate::repair::{Pick, Plan};
        let mut doc = Document::new("Planes");
        let a = doc.create_body(None);
        let b = doc.create_body(None);
        land(&mut doc, a, plane());
        land(&mut doc, b, plane());
        doc.set_body_placement(b, BodyPlacement::new(Quat::IDENTITY, Vec3::Z * 4.));
        let picks = [
            Source::face(&doc, a, 0, [0.; 3]).unwrap(),
            Source::face(&doc, b, 0, [0., 0., 4.]).unwrap(),
        ];
        let live = create(&mut doc, &picks, Kind::PlaneSeparation).unwrap();
        let id = doc.object_named(live.split_once('.').unwrap().0).unwrap();
        let mut replacement = plane();
        replacement.face_names[0] = 19;
        land(&mut doc, a, replacement);
        let service = DocumentService::default();
        let mut journal = crate::history::OpJournal::new(10);
        journal.note(&mut doc);
        let read =
            |d: &Document| reading(d, d.get_feature_meta(id).unwrap(), Some(&service)).result;
        assert!(read(&doc).is_err());
        let mut trial = doc.clone();
        let mut ctx =
            crate::WorkbenchRuntimeContext::new(&mut trial, [0.; 3], [0.; 3], (0, 0, 1, 1));
        let face = crate::FaceRef {
            point: [0.; 3],
            normal: [0., 0., 1.],
            surface: None,
            name: 19,
        };
        let (plan, _) = Plan::prepare(
            &service,
            &mut ctx,
            id,
            "0",
            Pick::Face {
                body: a,
                index: 0,
                face,
            },
        )
        .unwrap();
        assert_eq!(read(&trial), Ok(Quantity::length(4.)));
        assert!(read(&doc).is_err());
        plan.apply(&mut doc).unwrap();
        journal.note(&mut doc);
        assert_eq!(read(&doc), Ok(Quantity::length(4.)));
        journal.undo(&mut doc).unwrap();
        assert!(read(&doc).is_err());
    }

    #[test]
    fn a_live_separation_moves_after_reload_but_its_snapshot_does_not() {
        let mut doc = Document::new("Planes");
        let a = doc.create_body(None);
        let b = doc.create_body(None);
        land(&mut doc, a, plane());
        land(&mut doc, b, plane());
        doc.set_body_placement(b, BodyPlacement::new(Quat::IDENTITY, Vec3::Z * 4.));
        let picks = [
            Source::face(&doc, a, 0, [0.; 3]).unwrap(),
            Source::face(&doc, b, 0, [0., 0., 4.]).unwrap(),
        ];
        let live = create(&mut doc, &picks, Kind::PlaneSeparation).unwrap();
        let service = DocumentService::default();
        service.evaluate(&mut doc);
        let value = doc.evaluate_formula(&live, None).unwrap();
        let snapshot = parameter(&mut doc, value).unwrap();
        let mut doc =
            Document::load_from_bytes(doc.save_to_bytes(Compression::None).unwrap()).unwrap();
        doc.set_body_placement(
            b,
            BodyPlacement::new(Quat::IDENTITY, Vec3::new(20., 0., -9.)),
        );
        service.evaluate(&mut doc);
        assert_eq!(doc.evaluate_formula(&live, None), Ok(Quantity::length(9.)));
        assert_eq!(
            doc.evaluate_formula(&snapshot, None),
            Ok(Quantity::length(4.))
        );
        doc.set_body_placement(b, BodyPlacement::new(Quat::from_rotation_x(1.), Vec3::ZERO));
        service.evaluate(&mut doc);
        assert!(
            doc.evaluate_formula(&live, None)
                .unwrap_err()
                .contains("parallel")
        );
    }

    #[test]
    fn a_named_edge_follows_its_local_pick_not_its_old_index_or_a_replacement() {
        let mut doc = Document::new("Edges");
        let body = doc.create_body(None);
        let edges = |ids: [u32; 2], span: f32, faces| TriMesh {
            positions: vec![[0.; 3], [0., 1., 0.], [10., 0., 0.], [10., span, 0.]],
            edges: vec![0, 1, 2, 3],
            edge_ids: ids.to_vec(),
            edge_faces: vec![faces; 2],
            ..Default::default()
        };
        land(&mut doc, body, edges([0, 1], 2., [7, 8]));
        doc.set_body_placement(body, BodyPlacement::new(Quat::IDENTITY, -Vec3::X * 10.));
        let source = Source::edge(&doc, body, 1, [0.; 3]).unwrap();
        let name = create(&mut doc, &[source], Kind::Length).unwrap();
        let id = doc.object_named(name.split_once('.').unwrap().0).unwrap();
        let service = DocumentService::default();
        service.evaluate(&mut doc);
        land(&mut doc, body, edges([1, 0], 7., [8, 7]));
        service.evaluate(&mut doc);
        assert_eq!(doc.evaluate_formula(&name, None), Ok(Quantity::length(7.)));
        land(&mut doc, body, edges([1, 0], 7., [9, 7]));
        service.evaluate(&mut doc);
        assert!(
            doc.evaluate_formula(&name, None)
                .unwrap_err()
                .contains("lost")
        );
        assert!(doc.derived().error(id).unwrap().contains("lost"));
    }

    #[test]
    fn a_variable_cannot_feed_a_dimension_back_into_an_upstream_body() {
        let mut doc = Document::new("Feedback");
        let source = doc.create_body(None);
        let upstream = doc.create_body(None);
        let add = |doc: &mut Document, body, deps| {
            doc.add_feature_of_kind(
                WorkbenchId::from("test.size"),
                doc.unused_object_name("Size"),
                Some(body),
                deps,
                json!({"size": 1.0}),
                FeatureOrigin::default(),
            )
        };
        let driver = add(&mut doc, upstream, vec![]);
        let middle = add(&mut doc, upstream, vec![driver]);
        add(&mut doc, source, vec![middle]);
        let mut mesh = plane();
        mesh.face_surfaces[0] = FaceSurface::Sphere {
            center: [0.; 3],
            radius: 4.,
        };
        land(&mut doc, source, mesh);
        let pick = Source::face(&doc, source, 0, [0.; 3]).unwrap();
        let reference = create(&mut doc, &[pick], Kind::Diameter).unwrap();
        let set = doc.add_variable_set("Settings").unwrap();
        doc.set_variable(set, "span", &reference, None).unwrap();
        let params = |_: &FeatureNode| vec![Parameter::new("size", "Size", Dim::LENGTH, "/size")];
        let other = doc.create_body(None);
        let consumer = add(&mut doc, other, vec![]);
        doc.set_feature_formula(consumer, "/size", Some("Settings.span".into()))
            .unwrap();
        let ok = crate::evaluate::evaluate_document(&doc, &params);
        assert_eq!(ok.data[&consumer]["size"], json!(8.0));
        doc.set_feature_formula(driver, "/size", Some("Settings.span".into()))
            .unwrap();
        let bad = crate::evaluate::evaluate_document(&doc, &params);
        doc.apply_evaluation(bad);
        assert!(doc.build_formula_error(driver).unwrap().contains("loop"));
        assert!(
            doc.evaluate_formula(&reference, None)
                .unwrap_err()
                .contains("loop")
        );
    }
}
