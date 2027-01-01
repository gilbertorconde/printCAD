//! Read-only, millimetre-based sketch inspection. Closure comes from the
//! same profile extraction as solid features: a stray curve or guide does
//! not invalidate an otherwise usable profile. Fixes describe one explicit
//! edit; callers must preview it against the current sketch before applying it.

use std::collections::{HashMap, HashSet};

use glam::DVec2;
use uuid::Uuid;

use crate::curves::{self, Curve};
use crate::profile;
use crate::sketch::{ConstraintKind, GeometryElement, Sketch, Vec2D};

mod geometry;
mod preview;
pub use preview::preview;

/// Canonical profile availability, beside independently actionable findings.
#[derive(Debug, Clone)]
pub struct Report {
    pub profile: Result<usize, String>,
    pub findings: Vec<Finding>,
}

/// Geometry ids include the affected curves and, for an endpoint, its point.
/// `guide` means construction or non-defining external geometry is involved;
/// it does not claim that the remaining findings prevent a closed profile.
#[derive(Debug, Clone)]
pub struct Finding {
    pub label: String,
    pub at: Vec2D,
    pub elements: Vec<Uuid>,
    pub guide: bool,
    pub fix: Option<Fix>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    Join { keep: Uuid, remove: Uuid },
    Remove { curve: Uuid },
    CloseRing { arc: Uuid },
}

fn guide(sketch: &Sketch, id: Uuid) -> bool {
    sketch.is_construction(id) || sketch.external.get(&id).is_some_and(|s| !s.defining)
}

fn measured(value: f64) -> String {
    if value != 0.0 && value.abs() < 0.001 {
        format!("{value:.3e}")
    } else {
        format!("{value:.4}")
    }
}

struct CheckedCurve<'a> {
    element: &'a GeometryElement,
    curve: Curve,
    guide: bool,
    lo: DVec2,
    hi: DVec2,
}

impl CheckedCurve<'_> {
    fn id(&self) -> Uuid {
        self.element.id()
    }
}

/// Inspect the current geometry without solving or modifying it. `tolerance`
/// is the maximum suggested endpoint movement in mm, and its square is the
/// tiny-region threshold in mm². Non-finite or negative tolerances permit
/// no nonzero movement; exact defects and measured gaps still report.
/// Curve pairs use a sweep over conservative bounds before intersection work.
/// No report is cached: every id, distance and fix belongs to this input.
pub fn inspect(sketch: &Sketch, tolerance: f64) -> Report {
    let tolerance = if tolerance.is_finite() && tolerance >= 0.0 {
        tolerance
    } else {
        0.0
    };
    let mut report = Report {
        profile: profile::extract_wires(sketch)
            .map(|wires| wires.len())
            .map_err(|error| error.to_string()),
        findings: Vec::new(),
    };
    let mut protected = sketch.external_ids();
    protected.extend(&sketch.derived);
    for text in &sketch.texts {
        protected.insert(text.anchor);
        protected.extend(&text.elements);
    }
    let editable = |element: &GeometryElement| {
        !protected.contains(&element.id())
            && Sketch::curve_point_ids(element)
                .iter()
                .all(|id| !protected.contains(id))
    };
    let mut checked = Vec::new();
    for element in &sketch.geometry {
        if matches!(element, GeometryElement::Point(_)) {
            continue;
        }
        let is_guide = guide(sketch, element.id());
        if let Some(at) = geometry::zero_at(sketch, element) {
            report.findings.push(Finding {
                label: "Zero-length element (0 mm)".into(),
                at: Vec2D::from_glam(at),
                elements: vec![element.id()],
                guide: is_guide,
                fix: editable(element).then_some(Fix::Remove {
                    curve: element.id(),
                }),
            });
            continue;
        }
        let Some(curve) = Curve::of(sketch, element) else {
            report.findings.push(Finding {
                label: "Invalid curve: missing points or degenerate parameters".into(),
                at: geometry::location(sketch, element),
                elements: vec![element.id()],
                guide: is_guide,
                fix: None,
            });
            continue;
        };
        let (lo, hi) = geometry::bounds(element, &curve);
        if !curve.span.0.is_finite()
            || !curve.span.1.is_finite()
            || !curve.at(curve.span.0).is_finite()
            || !curve.at(curve.span.1).is_finite()
            || !geometry::valid_parameters(element)
        {
            report.findings.push(Finding {
                label: "Invalid curve: non-finite or non-positive parameters".into(),
                at: geometry::location(sketch, element),
                elements: vec![element.id()],
                guide: is_guide,
                fix: None,
            });
            continue;
        }
        if let GeometryElement::Arc(arc) = element {
            let start = sketch.point_position(arc.start).map(Vec2D::to_glam);
            let end = sketch.point_position(arc.end).map(Vec2D::to_glam);
            if let (Some(start), Some(end)) = (start, end) {
                let gap = start.distance(end);
                let sweep = curve.span.1 - curve.span.0;
                let consistent_radius = sketch.point_position(arc.center).is_some_and(|center| {
                    let epsilon = 1e-9 * arc.radius.max(1.0);
                    (start.distance(center.to_glam()) - arc.radius).abs() <= epsilon
                        && (end.distance(center.to_glam()) - arc.radius).abs() <= epsilon
                });
                if arc.radius > tolerance && gap <= tolerance && sweep > std::f64::consts::PI {
                    report.findings.push(Finding {
                        label: format!(
                            "Near-full arc: {}° sweep, {} mm end gap",
                            measured(sweep.to_degrees()),
                            measured(gap)
                        ),
                        at: Vec2D::from_glam((start + end) * 0.5),
                        elements: vec![arc.id, arc.start, arc.end],
                        guide: is_guide,
                        fix: (editable(element) && consistent_radius)
                            .then_some(Fix::CloseRing { arc: arc.id }),
                    });
                }
            }
        }
        if matches!(element, GeometryElement::BSpline(_)) {
            for (t, _) in curves::self_crossings(&curve, curve.span) {
                let at = curve.at(t);
                report.findings.push(Finding {
                    label: format!(
                        "Self-intersection at ({}, {}) mm",
                        measured(at.x),
                        measured(at.y)
                    ),
                    at: Vec2D::from_glam(at),
                    elements: vec![element.id()],
                    guide: is_guide,
                    fix: None,
                });
            }
        }
        checked.push(CheckedCurve {
            element,
            curve,
            guide: is_guide,
            lo,
            hi,
        });
    }
    inspect_pairs(sketch, &checked, &editable, &mut report.findings);
    inspect_ends(sketch, tolerance, &protected, &mut report);
    inspect_regions(sketch, tolerance, &mut report.findings);
    report
}

fn inspect_pairs(
    sketch: &Sketch,
    checked: &[CheckedCurve<'_>],
    editable: &impl Fn(&GeometryElement) -> bool,
    findings: &mut Vec<Finding>,
) {
    let mut order: Vec<usize> = (0..checked.len()).collect();
    order.sort_by(|&a, &b| checked[a].lo.x.total_cmp(&checked[b].lo.x));
    for (i, &index) in order.iter().enumerate() {
        let a = &checked[index];
        for &other in &order[i + 1..] {
            let b = &checked[other];
            if b.lo.x > a.hi.x + curves::END_SLACK {
                break;
            }
            if b.lo.y > a.hi.y + curves::END_SLACK || a.lo.y > b.hi.y + curves::END_SLACK {
                continue;
            }
            let is_guide = a.guide || b.guide;
            if geometry::duplicate(sketch, a.element, b.element) {
                // A guide may repeat a profile deliberately. Only an equally
                // classified, editable copy can be removed without promotion.
                let remove = if a.guide == b.guide {
                    if editable(b.element) {
                        Some(b.id())
                    } else if editable(a.element) {
                        Some(a.id())
                    } else {
                        None
                    }
                } else {
                    None
                };
                findings.push(Finding {
                    label: "Exact duplicate curves".into(),
                    at: Vec2D::from_glam(a.curve.at(a.curve.span.0)),
                    elements: vec![a.id(), b.id()],
                    guide: is_guide,
                    fix: remove.map(|curve| Fix::Remove { curve }),
                });
                continue;
            }
            if let Some((at, length)) = geometry::overlap(sketch, a, b) {
                let approximation = if matches!(a.element, GeometryElement::Line(_)) {
                    ""
                } else {
                    "about "
                };
                findings.push(Finding {
                    label: format!(
                        "Partly overlapping curves: {approximation}{} mm shared",
                        measured(length)
                    ),
                    at: Vec2D::from_glam(at),
                    elements: vec![a.id(), b.id()],
                    guide: is_guide,
                    fix: None,
                });
                continue;
            }
            for (ta, tb) in curves::crossings(&a.curve, a.curve.span, &b.curve, b.curve.span) {
                // A normal corner is not a crossing. A T-junction, or a
                // crossing in the interior of either curve, is noteworthy.
                if geometry::at_end(&a.curve, ta) && geometry::at_end(&b.curve, tb) {
                    continue;
                }
                let at = a.curve.at(ta);
                findings.push(Finding {
                    label: format!("Crossing at ({}, {}) mm", measured(at.x), measured(at.y)),
                    at: Vec2D::from_glam(at),
                    elements: vec![a.id(), b.id()],
                    guide: is_guide,
                    fix: None,
                });
            }
        }
    }
}

struct End {
    id: Uuid,
    curve: Uuid,
    at: DVec2,
    guide: bool,
}

fn root(parent: &HashMap<Uuid, Uuid>, mut id: Uuid) -> Uuid {
    while let Some(&next) = parent.get(&id).filter(|&&next| next != id) {
        id = next;
    }
    id
}

fn inspect_ends(sketch: &Sketch, tolerance: f64, protected: &HashSet<Uuid>, report: &mut Report) {
    let mut parent = HashMap::new();
    for constraint in sketch.constraints.iter().filter(|c| c.active) {
        if let ConstraintKind::Coincident { point1, point2 } = constraint.kind {
            let (a, b) = (root(&parent, point1), root(&parent, point2));
            parent.insert(a.max(b), a.min(b));
        }
    }
    let canonical: HashSet<Uuid> = profile::loose_ends(sketch)
        .into_iter()
        .map(|id| root(&parent, id))
        .collect();
    let mut guide_reach = HashMap::<Uuid, usize>::new();
    let mut ends = Vec::new();
    for element in &sketch.geometry {
        let Some(pair) = Sketch::curve_ends(element) else {
            continue;
        };
        let is_guide = guide(sketch, element.id());
        for id in pair {
            let Some(at) = sketch.point_position(id).map(Vec2D::to_glam) else {
                continue;
            };
            if !at.is_finite() {
                continue;
            }
            if is_guide {
                *guide_reach.entry(root(&parent, id)).or_default() += 1;
            }
            ends.push(End {
                id,
                curve: element.id(),
                at,
                guide: is_guide,
            });
        }
    }
    ends.retain(|end| {
        let id = root(&parent, end.id);
        if end.guide {
            guide_reach[&id] == 1
        } else {
            canonical.contains(&id)
        }
    });
    for end in &ends {
        let label = if end.guide {
            "Open guide endpoint (not part of the profile)"
        } else if report.profile.is_ok() {
            "Open endpoint (closed profile remains usable)"
        } else {
            "Open profile endpoint"
        };
        report.findings.push(Finding {
            label: format!(
                "{label} at ({}, {}) mm",
                measured(end.at.x),
                measured(end.at.y)
            ),
            at: Vec2D::from_glam(end.at),
            elements: vec![end.curve, end.id],
            guide: end.guide,
            fix: None,
        });
    }
    // Each end gets its nearest compatible neighbour, even outside the fix
    // tolerance. Counts saturate at two: a cluster has no unique safe join.
    // The x ordering prunes searches as soon as no nearer point can exist.
    let mut order: Vec<usize> = (0..ends.len()).collect();
    order.sort_by(|&a, &b| ends[a].at.x.total_cmp(&ends[b].at.x));
    let mut neighbours = vec![0u8; ends.len()];
    let mut nearest = vec![None::<(usize, f64)>; ends.len()];
    for (position, &index) in order.iter().enumerate() {
        let a = &ends[index];
        let (mut left, mut right) = (position.checked_sub(1), position + 1);
        loop {
            let left_dx = left.map_or(f64::INFINITY, |i| a.at.x - ends[order[i]].at.x);
            let right_dx = order
                .get(right)
                .map_or(f64::INFINITY, |&i| ends[i].at.x - a.at.x);
            let best = nearest[index].map_or(f64::INFINITY, |(_, distance)| distance);
            let reach = if neighbours[index] < 2 {
                tolerance.max(best)
            } else {
                best
            };
            if (left.is_none() && right >= order.len())
                || left_dx.min(right_dx) > reach
                || (best == 0.0 && neighbours[index] == 2)
            {
                break;
            }
            let other = if left_dx <= right_dx {
                let Some(i) = left else { break };
                left = i.checked_sub(1);
                order[i]
            } else {
                let i = order[right];
                right += 1;
                i
            };
            let b = &ends[other];
            if a.guide != b.guide || a.id == b.id || a.curve == b.curve {
                continue;
            }
            let distance = a.at.distance(b.at);
            if distance <= tolerance {
                neighbours[index] = (neighbours[index] + 1).min(2);
            }
            if distance < best {
                nearest[index] = Some((other, distance));
            }
        }
    }
    // A point used as a centre, a spline control, a text anchor, an external
    // reference or a constrained operand is not a safe proximity edit.
    let mut unsafe_points = HashSet::new();
    let mut reach = HashMap::<Uuid, usize>::new();
    for element in &sketch.geometry {
        for id in Sketch::curve_ends(element).into_iter().flatten() {
            *reach.entry(id).or_default() += 1;
        }
    }
    unsafe_points.extend(
        reach
            .into_iter()
            .filter_map(|(id, count)| (count > 1).then_some(id)),
    );
    for element in &sketch.geometry {
        let pair = Sketch::curve_ends(element);
        for id in Sketch::curve_point_ids(element) {
            if pair.is_none_or(|pair| !pair.contains(&id)) {
                unsafe_points.insert(id);
            }
        }
    }
    for constraint in &sketch.constraints {
        // Axis alignment belongs to the line, not the endpoint being replaced.
        // The preview solve checks that the joined line still satisfies it.
        if matches!(
            constraint.kind,
            ConstraintKind::Horizontal { .. } | ConstraintKind::Vertical { .. }
        ) {
            continue;
        }
        unsafe_points.extend(crate::sketch::constraint_refs(&constraint.kind));
    }
    for (i, candidate) in nearest.iter().enumerate() {
        let Some((j, distance)) = *candidate else {
            continue;
        };
        if j < i && nearest[j].is_some_and(|(other, _)| other == i) {
            continue;
        }
        let (a, b) = (&ends[i], &ends[j]);
        let safe = distance <= tolerance
            && neighbours[i] == 1
            && neighbours[j] == 1
            && !protected.contains(&a.id)
            && !protected.contains(&b.id)
            && !protected.contains(&a.curve)
            && !protected.contains(&b.curve)
            && !unsafe_points.contains(&a.id)
            && !unsafe_points.contains(&b.id)
            && !unsafe_points.contains(&a.curve)
            && !unsafe_points.contains(&b.curve)
            && matches!(sketch.get_geometry(a.id), Some(GeometryElement::Point(_)))
            && matches!(sketch.get_geometry(b.id), Some(GeometryElement::Point(_)));
        report.findings.push(Finding {
            label: format!("Endpoint gap: {} mm", measured(distance)),
            at: Vec2D::from_glam((a.at + b.at) * 0.5),
            elements: vec![a.curve, b.curve, a.id, b.id],
            guide: a.guide,
            fix: safe.then_some(Fix::Join {
                keep: a.id,
                remove: b.id,
            }),
        });
    }
}

fn inspect_regions(sketch: &Sketch, tolerance: f64, findings: &mut Vec<Finding>) {
    if tolerance <= 0.0 {
        return;
    }
    let Ok(regions) = profile::region_wires(sketch) else {
        return;
    };
    let names: HashMap<_, _> = sketch
        .geometry
        .iter()
        .map(|element| {
            (
                kernel_api::naming::name_of_id(element.id().as_bytes()),
                element.id(),
            )
        })
        .collect();
    for (region, wires) in regions {
        if region.area <= 0.0 || region.area > tolerance * tolerance {
            continue;
        }
        let mut elements: Vec<Uuid> = wires
            .iter()
            .flat_map(|wire| &wire.names)
            .filter_map(|name| names.get(name).copied())
            .collect();
        elements.sort_unstable();
        elements.dedup();
        findings.push(Finding {
            label: format!("Tiny region: {} mm²", measured(region.area)),
            at: Vec2D::new(region.inside[0], region.inside[1]),
            elements,
            guide: false,
            fix: None,
        });
    }
}

#[cfg(test)]
mod tests;
