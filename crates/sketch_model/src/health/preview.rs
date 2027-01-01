//! One proposed repair on a copy, accepted only when its references and solve hold.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::Fix;
use crate::operations::{self, SolveOutcome};
use crate::sketch::{self, ConstraintKind, GeometryElement, Sketch};

/// Apply exactly one repair to an isolated copy and solve it. The source is
/// untouched on both success and refusal; no proximity or bulk repair runs.
pub fn preview(sketch: &Sketch, fix: Fix) -> Result<Sketch, String> {
    let protected = protected_ids(sketch);
    let seeds = match fix {
        Fix::Join { keep, remove } => [keep, remove],
        Fix::Remove { curve } => [curve, curve],
        Fix::CloseRing { arc } => [arc, arc],
    };
    let related = connected_ids(sketch, &seeds);
    let mut proposed = sketch.clone();
    match fix {
        Fix::Join { keep, remove } => {
            if keep == remove {
                return Err("Choose two distinct stored endpoints to join".into());
            }
            for id in [keep, remove] {
                if !matches!(sketch.get_geometry(id), Some(GeometryElement::Point(_))) {
                    return Err("The endpoint is missing or is reference geometry".into());
                }
                editable(id, &protected)?;
            }
            let moved = sketch.point_position(keep) != sketch.point_position(remove);
            let incident: HashSet<Uuid> = sketch
                .geometry
                .iter()
                .filter(|g| Sketch::curve_point_ids(g).contains(&remove))
                .map(GeometryElement::id)
                .chain([remove])
                .collect();
            for id in &incident {
                editable(*id, &protected)?;
            }
            if moved
                && sketch.constraints.iter().any(|c| {
                    c.is_solved()
                        && matches!(c.kind, ConstraintKind::Block { element } if incident.contains(&element))
                })
            {
                return Err("Joining these endpoints would change blocked geometry".into());
            }
            if sketch.constraints.iter().any(|c| {
                matches!(&c.kind, ConstraintKind::Group { .. }) && {
                    let refs = sketch::constraint_refs(&c.kind);
                    refs.contains(&keep) && refs.contains(&remove)
                }
            }) {
                return Err(
                    "Joining these endpoints would collapse a rigid group's stored shape".into(),
                );
            }
            let identities: HashSet<Uuid> = sketch
                .constraints
                .iter()
                .filter_map(|c| match c.kind {
                    ConstraintKind::Coincident { point1, point2 }
                    | ConstraintKind::HorizontalPoints { point1, point2 }
                    | ConstraintKind::VerticalPoints { point1, point2 }
                        if (point1 == keep && point2 == remove)
                            || (point1 == remove && point2 == keep) =>
                    {
                        Some(c.id)
                    }
                    _ => None,
                })
                .collect();
            operations::join_points(&mut proposed, &HashMap::from([(remove, keep)]))
                .map_err(|e| e.to_string())?;
            // Only relations made identities by this pair lose their work.
            proposed.constraints.retain(|c| !identities.contains(&c.id));
        }
        Fix::Remove { curve } => {
            editable(curve, &protected)?;
            remove_curve(sketch, &mut proposed, curve, &protected)?;
        }
        Fix::CloseRing { arc } => {
            editable(arc, &protected)?;
            let Some(GeometryElement::Arc(ring)) = sketch.get_geometry(arc) else {
                return Err("The selected element is not a circular arc".into());
            };
            let center = sketch.point_position(ring.center);
            let start = sketch.point_position(ring.start);
            let end = sketch.point_position(ring.end);
            let (Some(center), Some(start), Some(end)) = (center, start, end) else {
                return Err("The arc has a missing point".into());
            };
            let (_, sweep) =
                crate::geom2d::arc_angles((start - center).to_glam(), (end - center).to_glam());
            if !ring.radius.is_finite()
                || ring.radius <= 0.0
                || !sweep.is_finite()
                || sweep <= std::f64::consts::PI
            {
                return Err("Only a near-full circular arc can close into a ring".into());
            }
            if sketch.constraints.iter().any(|c| {
                matches!(c.kind, ConstraintKind::ArcLength { arc: id, .. }
                    | ConstraintKind::ArcAngle { arc: id, .. } if id == arc)
                    || matches!(&c.kind, ConstraintKind::Group { .. })
                        && sketch::constraint_refs(&c.kind).contains(&arc)
            }) {
                return Err(
                    "The arc has a sweep or group constraint that a circle cannot retain".into(),
                );
            }
            crate::repair::close_rings(&mut proposed, &HashSet::from([arc]));
        }
    }
    validate_references(&proposed)?;
    preserve_geometry(sketch, &proposed, &related, &protected)?;
    reject_collapsed_curves(sketch, &proposed)?;
    let expected: HashSet<Uuid> = proposed.geometry.iter().map(GeometryElement::id).collect();
    let constraints = proposed.constraints.clone();
    match operations::solve(&mut proposed).map_err(|e| format!("Repair cannot solve: {e}"))? {
        SolveOutcome::NotConverged { .. } => {
            return Err("Repair cannot satisfy the sketch's constraints".into());
        }
        SolveOutcome::Converged { .. } | SolveOutcome::NothingToSolve => {}
    }
    if proposed.unsolved || !crate::solver::holds(&proposed) {
        return Err("The repaired geometry does not satisfy its constraints".into());
    }
    if proposed.geometry.len() != expected.len()
        || proposed
            .geometry
            .iter()
            .any(|g| !expected.contains(&g.id()))
        || proposed.constraints != constraints
        || proposed.texts != sketch.texts
    {
        return Err("Solving this repair would change other sketch structure".into());
    }
    validate_references(&proposed)?;
    preserve_geometry(sketch, &proposed, &related, &protected)?;
    reject_collapsed_curves(sketch, &proposed)?;
    Ok(proposed)
}

fn editable(id: Uuid, protected: &HashSet<Uuid>) -> Result<(), String> {
    if protected.contains(&id) || sketch::Reference::of(id).is_some() {
        Err("External, generated, derived and reference geometry cannot be repaired".into())
    } else {
        Ok(())
    }
}

fn protected_ids(sketch: &Sketch) -> HashSet<Uuid> {
    let mut ids = sketch.external_ids();
    ids.extend(&sketch.derived);
    for text in &sketch.texts {
        ids.insert(text.anchor);
        ids.extend(&text.elements);
        ids.extend(text.supports());
    }
    for c in &sketch.constraints {
        if let ConstraintKind::InternalAlignment { element, .. } = c.kind {
            ids.insert(element);
        }
    }
    ids.extend(crate::spline::derived_points(
        sketch,
        &crate::spline::solved_fits(sketch),
    ));
    let points: Vec<Uuid> = sketch
        .geometry
        .iter()
        .filter(|g| ids.contains(&g.id()))
        .flat_map(Sketch::curve_point_ids)
        .collect();
    ids.extend(points);
    ids
}

fn remove_curve(
    original: &Sketch,
    sketch: &mut Sketch,
    curve: Uuid,
    protected: &HashSet<Uuid>,
) -> Result<(), String> {
    let Some(element) = sketch.get_geometry(curve) else {
        return Err("The selected curve is missing".into());
    };
    if matches!(element, GeometryElement::Point(_)) {
        return Err("Remove selects one curve, not a point".into());
    }
    let points = Sketch::curve_point_ids(element);
    let constraints = &original.constraints;
    let mut named = HashSet::new();
    for constraint in constraints {
        let refs = sketch::constraint_refs(&constraint.kind);
        if !refs.contains(&curve) {
            named.extend(refs);
        } else if let ConstraintKind::Group { elements, .. } = &constraint.kind {
            named.extend(elements.iter().copied().filter(|id| *id != curve));
        }
    }
    // A point still constrained in its own right stays a point. The normal
    // deletion owns the constraint-list trimming, but also takes orphan ends.
    let retained: Vec<&GeometryElement> = points
        .iter()
        .filter(|id| named.contains(id) || protected.contains(id))
        .filter_map(|id| original.get_geometry(*id))
        .collect();
    let removed = sketch.remove_geometry_cascade(&[curve]);
    if removed
        .iter()
        .any(|id| *id != curve && !points.contains(id))
    {
        return Err("Removing this curve would also remove other geometry".into());
    }
    for point in retained {
        let id = point.id();
        if sketch.get_geometry(id).is_none() {
            sketch.geometry.push(point.clone());
            if original.construction.contains(&id) {
                sketch.construction.insert(id);
            }
            if let Some(source) = original.external.get(&id) {
                sketch.external.insert(id, *source);
            }
            if original.derived.contains(&id) {
                sketch.derived.insert(id);
            }
        }
    }
    // Splits of point-list constraints are unnecessary when their points
    // were retained. Each original constraint not naming the curve stays.
    let mut cleaned: HashMap<Uuid, _> = std::mem::take(&mut sketch.constraints)
        .into_iter()
        .map(|c| (c.id, c))
        .collect();
    for original in constraints {
        if !sketch::constraint_refs(&original.kind).contains(&curve) {
            let kept = cleaned
                .remove(&original.id)
                .filter(|c| c == original)
                .unwrap_or_else(|| original.clone());
            sketch.constraints.push(kept);
        } else if let ConstraintKind::Group {
            elements,
            reference,
        } = &original.kind
        {
            let elements: Vec<Uuid> = elements.iter().copied().filter(|id| *id != curve).collect();
            let meaningful = !elements.is_empty()
                && !matches!(&elements[..], [one] if matches!(sketch.get_geometry(*one), Some(GeometryElement::Point(_))));
            if meaningful {
                let held: HashSet<Uuid> = elements
                    .iter()
                    .copied()
                    .chain(
                        elements
                            .iter()
                            .filter_map(|id| sketch.get_geometry(*id))
                            .flat_map(Sketch::curve_point_ids),
                    )
                    .collect();
                let mut constraint = original.clone();
                constraint.kind = ConstraintKind::Group {
                    elements,
                    reference: reference
                        .iter()
                        .copied()
                        .filter(|r| held.contains(&r.id()))
                        .collect(),
                };
                sketch.constraints.push(constraint);
            }
        } else if let Some(kept) = cleaned.remove(&original.id) {
            sketch.constraints.push(kept);
        }
    }
    sketch.soft.retain(|data| data.element != curve);
    Ok(())
}

fn validate_references(sketch: &Sketch) -> Result<(), String> {
    let ids: HashSet<Uuid> = sketch.geometry.iter().map(GeometryElement::id).collect();
    let exists = |id: &Uuid| ids.contains(id) || sketch::Reference::of(*id).is_some();
    if ids.len() != sketch.geometry.len()
        || sketch.geometry.iter().any(|g| {
            Sketch::curve_point_ids(g)
                .iter()
                .any(|id| sketch.point_position(*id).is_none())
        })
        || sketch.constraints.iter().any(|c| {
            sketch::constraint_refs(&c.kind)
                .iter()
                .any(|id| !exists(id))
        })
        || sketch.construction.iter().any(|id| !exists(id))
        || sketch.external.keys().any(|id| !ids.contains(id))
        || sketch.derived.iter().any(|id| !ids.contains(id))
        || sketch.soft.iter().any(|data| !ids.contains(&data.element))
    {
        return Err("The repair would leave invalid or missing sketch references".into());
    }
    Ok(())
}

fn connected_ids(sketch: &Sketch, seeds: &[Uuid]) -> HashSet<Uuid> {
    let mut edges: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    let mut connect = |ids: Vec<Uuid>| {
        let mut ids = ids
            .into_iter()
            .filter(|id| sketch::Reference::of(*id).is_none());
        if let Some(first) = ids.next() {
            for id in ids {
                edges.entry(first).or_default().push(id);
                edges.entry(id).or_default().push(first);
            }
        }
    };
    for g in &sketch.geometry {
        let mut ids = Sketch::curve_point_ids(g);
        ids.push(g.id());
        connect(ids);
    }
    for c in &sketch.constraints {
        connect(sketch::constraint_refs(&c.kind));
    }
    let mut found: HashSet<Uuid> = seeds.iter().copied().collect();
    let mut pending = seeds.to_vec();
    while let Some(id) = pending.pop() {
        for next in edges.get(&id).into_iter().flatten() {
            if found.insert(*next) {
                pending.push(*next);
            }
        }
    }
    found
}

fn preserve_geometry(
    original: &Sketch,
    proposed: &Sketch,
    related: &HashSet<Uuid>,
    protected: &HashSet<Uuid>,
) -> Result<(), String> {
    for g in &original.geometry {
        if (protected.contains(&g.id()) || !related.contains(&g.id()))
            && proposed.get_geometry(g.id()) != Some(g)
        {
            return Err("The repair would change unrelated or protected geometry".into());
        }
    }
    if proposed.texts != original.texts
        || proposed.external != original.external
        || proposed.derived != original.derived
    {
        return Err("The repair would change generated or external geometry".into());
    }
    Ok(())
}

fn reject_collapsed_curves(original: &Sketch, proposed: &Sketch) -> Result<(), String> {
    let collapsed = |sketch: &Sketch, g: &GeometryElement| {
        let ends_collapsed = Sketch::curve_ends(g)
            .is_some_and(|[a, b]| a == b || sketch.point_position(a) == sketch.point_position(b));
        ends_collapsed
            || match g {
                GeometryElement::Circle(c) => c.radius <= 0.0 || !c.radius.is_finite(),
                GeometryElement::Arc(a) => a.radius <= 0.0 || !a.radius.is_finite(),
                GeometryElement::Ellipse(e) => {
                    e.major.to_glam().length_squared() == 0.0 || e.ratio <= 0.0
                }
                _ => false,
            }
    };
    for g in &proposed.geometry {
        if collapsed(proposed, g)
            && original
                .get_geometry(g.id())
                .is_some_and(|old| !collapsed(original, old))
        {
            return Err("The repair would collapse another curve".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{Arc, Constraint, Line, Point, Vec2D};

    fn point(sketch: &mut Sketch, x: f64, y: f64) -> Uuid {
        sketch.add_geometry(GeometryElement::Point(Point::new(Vec2D::new(x, y))))
    }

    fn line(sketch: &mut Sketch, a: Uuid, b: Uuid) -> Uuid {
        sketch.add_geometry(GeometryElement::Line(Line::new(a, b)))
    }

    #[test]
    fn joining_one_pair_leaves_other_gaps_and_degenerate_curves_alone() {
        let mut sketch = Sketch::new("gaps");
        let a = point(&mut sketch, 0.0, 0.0);
        let keep = point(&mut sketch, 10.0, 0.0);
        let remove = point(&mut sketch, 10.001, 0.0);
        let other = point(&mut sketch, 20.0, 0.0);
        let gap = point(&mut sketch, 20.001, 0.0);
        line(&mut sketch, a, keep);
        let joined = line(&mut sketch, remove, other);
        line(&mut sketch, gap, a);
        let degenerate = line(&mut sketch, gap, gap);
        let before = sketch.clone();
        let proposed = preview(&sketch, Fix::Join { keep, remove }).unwrap();
        assert_eq!(sketch, before, "preview does not mutate its source");
        assert!(proposed.get_geometry(remove).is_none());
        assert!(
            matches!(proposed.get_geometry(joined), Some(GeometryElement::Line(l)) if l.start == keep)
        );
        assert_eq!(proposed.get_geometry(gap), before.get_geometry(gap));
        assert_eq!(
            proposed.get_geometry(degenerate),
            before.get_geometry(degenerate)
        );
        assert_eq!(proposed.geometry.len(), sketch.geometry.len() - 1);
    }

    #[test]
    fn join_keeps_driving_constraints_and_only_removes_its_own_identity() {
        let mut sketch = Sketch::new("constrained ends");
        let keep = point(&mut sketch, 0.0, 0.0);
        let remove = point(&mut sketch, 0.001, 0.0);
        let a = point(&mut sketch, -10.0, 0.0);
        let b = point(&mut sketch, 10.001, 0.0);
        line(&mut sketch, a, keep);
        let right = line(&mut sketch, remove, b);
        let fixed = sketch.add_constraint(ConstraintKind::FixedPoint {
            point: remove,
            position: Vec2D::new(0.0, 0.0),
        });
        sketch.add_constraint(ConstraintKind::Length {
            line: right,
            length: 10.0,
        });
        let identity = sketch.add_constraint(ConstraintKind::Coincident {
            point1: keep,
            point2: remove,
        });
        let other_identity = sketch.add_constraint(ConstraintKind::Coincident {
            point1: a,
            point2: a,
        });
        let proposed = preview(&sketch, Fix::Join { keep, remove }).unwrap();
        assert!(crate::solver::holds(&proposed));
        assert!(proposed.constraints.iter().any(|c| c.id == fixed
            && matches!(c.kind, ConstraintKind::FixedPoint { point, .. } if point == keep)));
        assert!(!proposed.constraints.iter().any(|c| c.id == identity));
        assert!(proposed.constraints.iter().any(|c| c.id == other_identity));
        let length = (proposed.point_position(b).unwrap() - proposed.point_position(keep).unwrap())
            .to_glam()
            .length();
        assert!((length - 10.0).abs() < 1e-6);
    }

    #[test]
    fn incompatible_or_collapsing_joins_are_refused_without_mutation() {
        for blocked in [false, true] {
            let mut sketch = Sketch::new("incompatible ends");
            let keep = point(&mut sketch, 0.0, 0.0);
            let remove = point(&mut sketch, 0.001, 0.0);
            for id in [keep, remove] {
                let kind = if blocked {
                    ConstraintKind::Block { element: id }
                } else {
                    ConstraintKind::FixedPoint {
                        point: id,
                        position: sketch.point_position(id).unwrap(),
                    }
                };
                sketch.add_constraint(kind);
            }
            let before = sketch.clone();
            assert!(preview(&sketch, Fix::Join { keep, remove }).is_err());
            assert_eq!(sketch, before);
        }
        let mut sketch = Sketch::new("one short line");
        let keep = point(&mut sketch, 0.0, 0.0);
        let remove = point(&mut sketch, 0.001, 0.0);
        line(&mut sketch, keep, remove);
        assert!(preview(&sketch, Fix::Join { keep, remove }).is_err());
    }

    #[test]
    fn deletion_keeps_constrained_points_and_unrelated_constraints() {
        let mut sketch = Sketch::new("one deletion");
        let a = point(&mut sketch, 0.0, 0.0);
        let b = point(&mut sketch, 0.0, 0.0);
        let curve = line(&mut sketch, a, b);
        let other = point(&mut sketch, 20.0, 0.0);
        let untouched = line(&mut sketch, other, other);
        let fixed = sketch.add_constraint(ConstraintKind::FixedPoint {
            point: a,
            position: Vec2D::new(0.0, 0.0),
        });
        let removed = sketch.add_constraint(ConstraintKind::Length {
            line: curve,
            length: 0.0,
        });
        sketch.soft.push(sketch::SoftData {
            element: curve,
            points: vec![[0.0, 0.0]],
        });
        let before = sketch.clone();
        let proposed = preview(&sketch, Fix::Remove { curve }).unwrap();
        assert_eq!(sketch, before);
        assert!(proposed.get_geometry(curve).is_none());
        assert!(proposed.get_geometry(b).is_none(), "unheld orphan ends go");
        assert_eq!(proposed.get_geometry(a), before.get_geometry(a));
        assert_eq!(
            proposed.get_geometry(untouched),
            before.get_geometry(untouched)
        );
        assert_eq!(
            proposed.constraints,
            vec![
                before
                    .constraints
                    .iter()
                    .find(|c| c.id == fixed)
                    .unwrap()
                    .clone()
            ]
        );
        assert!(!proposed.constraints.iter().any(|c| c.id == removed));
        assert!(proposed.soft.is_empty());
        assert!(crate::solver::holds(&proposed));
    }

    #[test]
    fn deleting_a_duplicate_preserves_shared_topology_and_constraints() {
        let mut sketch = Sketch::new("duplicates");
        let a = point(&mut sketch, 0.0, 0.0);
        let b = point(&mut sketch, 10.0, 0.0);
        let kept = line(&mut sketch, a, b);
        let curve = line(&mut sketch, b, a);
        let length = sketch.add_constraint(ConstraintKind::Length {
            line: kept,
            length: 10.0,
        });
        sketch.add_constraint(ConstraintKind::Horizontal { element: curve });
        let proposed = preview(&sketch, Fix::Remove { curve }).unwrap();
        assert_eq!(proposed.get_geometry(kept), sketch.get_geometry(kept));
        assert_eq!(proposed.point_position(a), sketch.point_position(a));
        assert_eq!(proposed.point_position(b), sketch.point_position(b));
        assert_eq!(proposed.constraints.len(), 1);
        assert_eq!(proposed.constraints[0].id, length);
    }

    #[test]
    fn bad_solve_and_changes_to_unrelated_geometry_are_refused() {
        for incompatible in [false, true] {
            let mut sketch = Sketch::new("unrelated solve");
            let a = point(&mut sketch, 0.0, 0.0);
            let curve = line(&mut sketch, a, a);
            let other = point(&mut sketch, 20.0, 0.0);
            sketch.add_constraint(ConstraintKind::FixedPoint {
                point: other,
                position: Vec2D::new(21.0, 0.0),
            });
            if incompatible {
                sketch.add_constraint(ConstraintKind::FixedPoint {
                    point: other,
                    position: Vec2D::new(22.0, 0.0),
                });
            }
            let before = sketch.clone();
            assert!(preview(&sketch, Fix::Remove { curve }).is_err());
            assert_eq!(sketch, before);
        }
    }

    #[test]
    fn owned_geometry_and_deletion_cascades_are_not_repairable() {
        let mut sketch = Sketch::new("owned geometry");
        let center = point(&mut sketch, 0.0, 0.0);
        let curve = sketch.add_geometry(GeometryElement::Ellipse(sketch::Ellipse::new(
            center,
            Vec2D::new(10.0, 0.0),
            0.5,
        )));
        let internal = point(&mut sketch, 75.0_f64.sqrt(), 0.0);
        sketch
            .constraints
            .push(Constraint::new(ConstraintKind::InternalAlignment {
                element: internal,
                curve,
                role: sketch::InternalRole::Focus1,
            }));
        assert!(
            crate::solver::holds(&sketch),
            "the source is otherwise valid"
        );
        assert!(preview(&sketch, Fix::Remove { curve }).is_err());
        sketch.constraints.clear();
        for external in [false, true] {
            let mut owned = sketch.clone();
            if external {
                owned.external.insert(
                    curve,
                    sketch::ExternalSource::of_reference(sketch::ExternalReference::Datum {
                        datum: Uuid::new_v4(),
                    }),
                );
            } else {
                owned.derived.insert(curve);
            }
            assert!(preview(&owned, Fix::Remove { curve }).is_err());
            assert!(
                preview(
                    &owned,
                    Fix::Join {
                        keep: internal,
                        remove: center
                    }
                )
                .is_err()
            );
        }
    }

    #[test]
    fn deletion_retains_point_lists_and_the_rest_of_a_rigid_group() {
        let mut sketch = Sketch::new("grouped deletion");
        let a = point(&mut sketch, 0.0, 0.0);
        let b = point(&mut sketch, 0.0, 0.0);
        let curve = line(&mut sketch, a, b);
        let c = point(&mut sketch, 10.0, 0.0);
        let d = point(&mut sketch, 20.0, 0.0);
        let kept = line(&mut sketch, c, d);
        let pitch = sketch.add_constraint(ConstraintKind::Pitch {
            points: vec![a, c, d],
            columns: 3,
            distance: 10.0,
            across: false,
            direction: Some(Vec2D::new(1.0, 0.0)),
        });
        let group = sketch.add_constraint(sketch::group_of(&sketch, &[curve, kept, a]).unwrap());
        let proposed = preview(&sketch, Fix::Remove { curve }).unwrap();
        assert_eq!(proposed.point_position(a), sketch.point_position(a));
        assert!(proposed.get_geometry(b).is_none());
        assert!(proposed.constraints.iter().any(|constraint| constraint.id == pitch
            && matches!(&constraint.kind, ConstraintKind::Pitch { points, .. } if points.as_slice() == [a, c, d])));
        assert!(proposed.constraints.iter().any(|constraint| constraint.id == group
            && matches!(&constraint.kind, ConstraintKind::Group { elements, .. } if elements.as_slice() == [kept, a])));
        assert!(crate::solver::holds(&proposed));
    }

    #[test]
    fn one_ring_closes_without_merging_its_constrained_ends() {
        let mut sketch = Sketch::new("rings");
        let center = point(&mut sketch, 0.0, 0.0);
        let start = point(
            &mut sketch,
            10.0 * 0.00005_f64.cos(),
            10.0 * 0.00005_f64.sin(),
        );
        let end = point(
            &mut sketch,
            10.0 * 0.00005_f64.cos(),
            -10.0 * 0.00005_f64.sin(),
        );
        let arc = sketch.add_geometry(GeometryElement::Arc(Arc::new(center, start, end, 10.0)));
        let other_center = point(&mut sketch, 30.0, 0.0);
        let other_start = point(
            &mut sketch,
            30.0 + 10.0 * 0.00005_f64.cos(),
            10.0 * 0.00005_f64.sin(),
        );
        let other_end = point(
            &mut sketch,
            30.0 + 10.0 * 0.00005_f64.cos(),
            -10.0 * 0.00005_f64.sin(),
        );
        let other = sketch.add_geometry(GeometryElement::Arc(Arc::new(
            other_center,
            other_start,
            other_end,
            10.0,
        )));
        let fixed = sketch.add_constraint(ConstraintKind::FixedPoint {
            point: start,
            position: sketch.point_position(start).unwrap(),
        });
        let proposed = preview(&sketch, Fix::CloseRing { arc }).unwrap();
        assert!(
            matches!(proposed.get_geometry(arc), Some(GeometryElement::Circle(c)) if c.radius == 10.0)
        );
        assert!(proposed.get_geometry(end).is_none());
        assert_eq!(proposed.get_geometry(other), sketch.get_geometry(other));
        assert_eq!(proposed.point_position(start), sketch.point_position(start));
        assert!(proposed.constraints.iter().any(|c| c.id == fixed));
        assert!(proposed.constraints.iter().any(|c| matches!(c.kind, ConstraintKind::PointOnCircle { point, circle } if point == start && circle == arc)));
        let mut angle = Constraint::new(ConstraintKind::ArcAngle {
            arc,
            angle_rad: 6.0,
        });
        angle.active = false;
        sketch.constraints.push(angle);
        assert!(preview(&sketch, Fix::CloseRing { arc }).is_err());
    }
}
