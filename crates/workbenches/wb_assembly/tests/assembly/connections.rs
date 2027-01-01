//! Connected-body queries follow the assembly's active solver relationships.

use core_document::{BodyId, Document, DocumentService, FeatureId};
use wb_assembly::{
    Anchor, AssemblyWorkbench, Coupling, Drive, Gearing, JointFeature, JointKind, RigidGroup, WORLD,
};

fn service() -> DocumentService {
    let mut service = DocumentService::default();
    service
        .register_workbench(Box::new(AssemblyWorkbench::default()))
        .unwrap();
    service
}

fn joint(doc: &mut Document, body: BodyId, other_body: BodyId, kind: JointKind) -> FeatureId {
    let anchor = Anchor::Axis {
        point: [0.0; 3],
        direction: [0.0, 0.0, 1.0],
    };
    doc.add_feature_in_body(
        JointFeature {
            second: None,
            shape: Vec::new(),
            ends: [0.0; 2],
            names: [0; 2],
            kind,
            moving: anchor,
            other_body,
            fixed: anchor,
        },
        "Joint".into(),
        Some(body),
    )
    .unwrap()
}

fn hinge(doc: &mut Document, body: BodyId, other: BodyId) -> FeatureId {
    joint(
        doc,
        body,
        other,
        JointKind::Hinge {
            offset: 0.0,
            zero: [0.0, 0.0, 0.0, 1.0],
            drive: Drive::default(),
        },
    )
}

fn group(doc: &mut Document, bodies: &[BodyId]) -> FeatureId {
    doc.add_feature_in_body(RigidGroup::of(doc, bodies), "Group".into(), Some(bodies[0]))
        .unwrap()
}

#[test]
fn connected_bodies_cross_joints_groups_and_nested_rigid_units_in_both_directions() {
    let service = service();
    let mut doc = Document::new("Connected assembly");
    let [a, b, c, d, e, f, isolated] = std::array::from_fn(|_| doc.create_body(None));
    let outer = doc.create_component("Outer".into(), None).unwrap();
    let middle = doc.create_component("Middle".into(), Some(outer)).unwrap();
    let inner = doc.create_component("Inner".into(), Some(middle)).unwrap();
    let mut flexible = doc.component(middle).unwrap().clone();
    flexible.flexible = true;
    doc.update_component(flexible).unwrap();
    for (body, component) in [(a, outer), (b, middle), (c, inner), (d, inner)] {
        doc.set_body_component(body, Some(component)).unwrap();
    }
    hinge(&mut doc, d, e);
    group(&mut doc, &[e, f]);

    assert_eq!(service.connected_bodies(&doc, &[a]), [a, b, c, d, e, f]);
    assert_eq!(service.connected_bodies(&doc, &[f]), [a, b, c, d, e, f]);
    assert_eq!(
        service.connected_bodies(&doc, &[f, isolated, f, WORLD, BodyId::new()]),
        [a, b, c, d, e, f, isolated]
    );
    assert!(service.connected_bodies(&doc, &[]).is_empty());

    let mut flexible = doc.component(outer).unwrap().clone();
    flexible.flexible = true;
    doc.update_component(flexible).unwrap();
    assert_eq!(service.connected_bodies(&doc, &[a]), [a]);
    assert_eq!(service.connected_bodies(&doc, &[b]), [b]);
    assert_eq!(service.connected_bodies(&doc, &[f]), [c, d, e, f]);
}

#[test]
fn connected_bodies_ignore_suppressed_invalid_and_world_links() {
    let service = service();
    let mut doc = Document::new("Inactive links");
    let [a, b, c, unrelated] = std::array::from_fn(|_| doc.create_body(None));
    let ab = hinge(&mut doc, a, b);
    let bc = group(&mut doc, &[b, c]);
    hinge(&mut doc, c, WORLD);
    hinge(&mut doc, unrelated, WORLD);
    joint(&mut doc, b, unrelated, JointKind::Ground);

    let missing = BodyId::new();
    hinge(&mut doc, a, missing);
    hinge(&mut doc, unrelated, missing);
    let invalid_group = RigidGroup::of(&doc, &[missing, a, unrelated]);
    doc.add_feature_in_body(invalid_group, "Missing base".into(), Some(a))
        .unwrap();
    let malformed_joint = hinge(&mut doc, a, unrelated);
    let malformed_group = group(&mut doc, &[a, unrelated]);
    for feature in [malformed_joint, malformed_group] {
        doc.update_feature_data(feature, serde_json::json!({"invalid": true}))
            .unwrap();
    }

    assert_eq!(service.connected_bodies(&doc, &[a]), [a, b, c]);
    assert_eq!(service.connected_bodies(&doc, &[unrelated]), [unrelated]);
    assert!(service.connected_bodies(&doc, &[WORLD, missing]).is_empty());

    doc.set_feature_suppressed(ab, true);
    assert_eq!(service.connected_bodies(&doc, &[a]), [a]);
    assert_eq!(service.connected_bodies(&doc, &[c]), [b, c]);
    doc.set_feature_suppressed(ab, false);
    doc.set_feature_suppressed(bc, true);
    assert_eq!(service.connected_bodies(&doc, &[a]), [a, b]);
    assert_eq!(service.connected_bodies(&doc, &[c]), [c]);
    doc.set_feature_suppressed(bc, false);
    assert_eq!(service.connected_bodies(&doc, &[c]), [a, b, c]);
}

fn couple(
    doc: &mut Document,
    body: BodyId,
    driver: FeatureId,
    driven: FeatureId,
    gearing: Gearing,
) -> FeatureId {
    doc.add_feature_in_body(
        Coupling {
            gearing,
            driver,
            driven,
            ratio: 1.0,
            reverse: false,
            driver_at: 0.0,
            driven_at: 0.0,
            turns: 0,
        },
        "Coupling".into(),
        Some(body),
    )
    .unwrap()
}

#[test]
fn connected_bodies_follow_only_couplings_the_solver_can_use() {
    let service = service();
    let mut doc = Document::new("Coupled assemblies");
    let [a, b, c, unrelated] = std::array::from_fn(|_| doc.create_body(None));
    let first = hinge(&mut doc, a, WORLD);
    let second = hinge(&mut doc, b, WORLD);
    let third = hinge(&mut doc, c, WORLD);
    let fourth = hinge(&mut doc, unrelated, WORLD);
    let ab = couple(&mut doc, b, first, second, Gearing::Gears);
    couple(&mut doc, c, second, third, Gearing::Belt);
    couple(&mut doc, unrelated, first, fourth, Gearing::Screw);
    couple(
        &mut doc,
        unrelated,
        FeatureId::new(),
        fourth,
        Gearing::Gears,
    );

    assert_eq!(service.connected_bodies(&doc, &[a]), [a, b, c]);
    assert_eq!(service.connected_bodies(&doc, &[c]), [a, b, c]);
    assert_eq!(service.connected_bodies(&doc, &[unrelated]), [unrelated]);
    doc.set_feature_suppressed(ab, true);
    assert_eq!(service.connected_bodies(&doc, &[a]), [a]);
    assert_eq!(service.connected_bodies(&doc, &[b]), [b, c]);
    doc.set_feature_suppressed(ab, false);
    doc.set_feature_suppressed(second, true);
    assert_eq!(service.connected_bodies(&doc, &[a]), [a]);
    assert_eq!(service.connected_bodies(&doc, &[b]), [b]);
    assert_eq!(service.connected_bodies(&doc, &[c]), [c]);
}
