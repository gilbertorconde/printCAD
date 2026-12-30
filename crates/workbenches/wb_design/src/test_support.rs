//! What the crate's tests build their documents from.

use core_document::{FeatureId, ImportedGeometry};
use sketch_model::SketchFeature;
use sketch_model::sketch::{GeometryElement, Line, Point, Sketch, Vec2D};

use crate::feature::{DesignFeature, DrillPoint, HoleCut, ThreadLength, ThreadSpec};

/// A `width` × `height` rectangle on the XY plane, its corner at the origin.
pub(crate) fn rect_sketch(width: f64, height: f64) -> SketchFeature {
    let mut sketch = Sketch::new("s");
    let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)]
        .map(|(x, y)| sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, y)))));
    for i in 0..4 {
        sketch.add_geometry(GeometryElement::Line(Line::new(
            corners[i],
            corners[(i + 1) % 4],
        )));
    }
    let plane = sketch.plane;
    SketchFeature::new(sketch, plane)
}

/// An open line drawn in the vertical plane through `x`, from its first end.
pub(crate) fn rail_sketch(x: f64, start: f64, end: f64) -> SketchFeature {
    let mut sketch = Sketch::new("rail");
    sketch.plane = sketch_model::sketch::SketchPlane::from_face([x, 0.0, 0.0], [1.0, 0.0, 0.0]);
    // Plane coordinates are chosen through its axes so the ends lie at
    // the stated heights in the body's frame.
    let at_height = |height: f64| {
        Vec2D::new(
            sketch.plane.x_axis[2] * height,
            sketch.plane.y_axis[2] * height,
        )
    };
    let a = Point::new(at_height(start));
    let b = Point::new(at_height(end));
    let line = Line::new(a.id, b.id);
    sketch.add_geometry(GeometryElement::Point(a));
    sketch.add_geometry(GeometryElement::Point(b));
    sketch.add_geometry(GeometryElement::Line(line));
    let plane = sketch.plane;
    SketchFeature::new(sketch, plane)
}

pub(crate) fn two_rail_inputs() -> (
    core_document::Document,
    core_document::BodyId,
    [FeatureId; 3],
) {
    let mut document = core_document::Document::new("two rails");
    let body = document.create_body(None);
    let inputs = [
        (rect_sketch(10.0, 5.0), "profile"),
        (rail_sketch(0.0, 0.0, 20.0), "first_rail"),
        (rail_sketch(10.0, 0.0, 20.0), "second_rail"),
    ]
    .map(|(sketch, name)| {
        document
            .add_feature_in_body(sketch, name.into(), Some(body))
            .unwrap()
    });
    (document, body, inputs)
}

/// A pad `length` long from `sketch`, every other field at its default.
pub(crate) fn pad(sketch: FeatureId, length: f32) -> DesignFeature {
    DesignFeature::Pad {
        regions: Vec::new(),
        profile_borrowed: None,
        extras: Default::default(),
        refine: false,
        boolean_tolerance: None,
        sketch: Some(sketch),
        length,
        reversed: false,
        symmetric: false,
        mode: Default::default(),
        length2: 0.0,
        taper_deg: 0.0,
        up_to_face: None,
        up_to_offset: 0.0,
        profile_face: None,
        direction: Default::default(),
        up_to_shape: Vec::new(),
        mode2: None,
        up_to_face2: None,
        up_to_offset2: 0.0,
        up_to_shape2: Vec::new(),
    }
}

/// A plain blind hole 3 mm across and 6 deep at `sketch`'s centres, as
/// `edit` changes it.
pub(crate) fn hole(sketch: FeatureId, edit: impl FnOnce(&mut HoleFields)) -> DesignFeature {
    let mut hole = DesignFeature::Hole {
        cosmetic_thread: false,
        start: Default::default(),
        clearance: None,
        thread_length: Default::default(),
        refine: false,
        boolean_tolerance: None,
        sketch,
        diameter: 3.0,
        depth: 6.0,
        through_all: false,
        cut: HoleCut::None,
        thread: None,
        threaded: false,
        modeled_thread: false,
        wall_thread: true,
        thread_depth: 0.0,
        fit: Default::default(),
        drill_point: DrillPoint::Flat,
        point_in_depth: false,
        taper_deg: 0.0,
        nut_trap: None,
        shape: Default::default(),
        bridge: None,
        reversed: false,
    };
    set_hole(&mut hole, edit);
    hole
}

/// The fields of a hole the tests set.
pub(crate) struct HoleFields<'a> {
    pub diameter: &'a mut f32,
    pub depth: &'a mut f32,
    pub through_all: &'a mut bool,
    pub cut: &'a mut HoleCut,
    pub thread: &'a mut Option<ThreadSpec>,
    pub threaded: &'a mut bool,
    pub modeled_thread: &'a mut bool,
    pub thread_depth: &'a mut f32,
    pub thread_length: &'a mut ThreadLength,
    pub cosmetic_thread: &'a mut bool,
    pub clearance: &'a mut Option<f32>,
    pub drill_point: &'a mut DrillPoint,
    pub point_in_depth: &'a mut bool,
    pub taper_deg: &'a mut f32,
    pub shape: &'a mut crate::feature::HoleShape,
    pub bridge: &'a mut Option<f32>,
}

/// Change a hole's fields through `edit`.
pub(crate) fn set_hole(feature: &mut DesignFeature, edit: impl FnOnce(&mut HoleFields)) {
    let DesignFeature::Hole {
        diameter,
        depth,
        through_all,
        cut,
        thread,
        threaded,
        modeled_thread,
        thread_depth,
        thread_length,
        cosmetic_thread,
        clearance,
        drill_point,
        point_in_depth,
        taper_deg,
        shape,
        bridge,
        ..
    } = feature
    else {
        panic!("not a hole: {feature:?}");
    };
    edit(&mut HoleFields {
        diameter,
        depth,
        through_all,
        cut,
        thread,
        threaded,
        modeled_thread,
        thread_depth,
        thread_length,
        cosmetic_thread,
        clearance,
        drill_point,
        point_in_depth,
        taper_deg,
        shape,
        bridge,
    });
}

/// A body's geometry with nothing drawn: an import's when `source_asset`
/// names the file it came from, a build's otherwise.
pub(crate) fn bare_geometry(source_asset: Option<uuid::Uuid>) -> ImportedGeometry {
    ImportedGeometry {
        mesh: std::sync::Arc::new(kernel_api::TriMesh::default()),
        source_asset,
        revision: 0,
        bounds_mm: None,
        brep_blob_path: None,
        mesh_path: None,
        face_colors_path: None,
        health: None,
    }
}

/// The feature a command answered with.
pub(crate) fn made_id(value: &serde_json::Value) -> FeatureId {
    FeatureId(uuid::Uuid::parse_str(value.as_str().expect("a feature id")).unwrap())
}
