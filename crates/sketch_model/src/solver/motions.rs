//! Solved examples of motions the constraints permit, not a decomposition of
//! the freedom count. Candidates come from the constraint Jacobian's null
//! space; each moves all coupled variables before a nonlinear solve checks it.
//!
//! Analysis is deliberately bounded and incomplete. Large sketches, unsupported
//! curve/layout types, invalid input and geometry not already satisfying its
//! constraints return no examples. An empty result does not mean zero freedom.
//! Returned sketches are isolated display copies, never edits to the input.

use super::{Answer, adapter, write_back};
use crate::sketch::{ConstraintKind as C, GeometryElement as G, Sketch, Vec2D};
use sketch_solver::compile::{System, compile_system};
use sketch_solver::solve::{SolveOutcome, eval_residuals, inf_norm, iterate, jacobian, var_scale};
use uuid::Uuid;

const MAX_GEOMETRY: usize = 96;
const MAX_CONSTRAINTS: usize = 64;
const MAX_VARIABLES: usize = 64;
const MAX_EQUATIONS: usize = 128;
const MAX_DIRECTIONS: usize = 16;
const MAX_PREVIEWS: usize = 8;

#[derive(Clone, Copy, Debug)]
pub enum Motion {
    Translate {
        from: Vec2D,
        to: Vec2D,
    },
    Rotate {
        center: Vec2D,
        from: Vec2D,
        to: Vec2D,
    },
    Radius {
        center: Vec2D,
        from: f64,
        to: f64,
    },
}

#[derive(Clone, Debug)]
pub struct Preview {
    pub motion: Motion,
    pub sketch: Sketch,
}

/// A few distinct, legal examples at the sketch's current configuration.
/// Arrows and arcs describe actual solved positions, including the geometry
/// coupled to them. They do not assert that examples are independent freedoms.
/// Only points, lines, circles and circular arcs without measured-point or text
/// layout are supported. Work and retained display copies have fixed limits.
pub fn previews(sketch: &Sketch) -> Vec<Preview> {
    if !supported(sketch) {
        return Vec::new();
    }
    let mut problem = adapter::prepare(sketch, &[]);
    // Display examples must not turn a loose application tolerance into motion
    // of constrained geometry. Iteration limits remain at most the user's.
    problem.settings.tolerance = problem.settings.tolerance.min(1e-9);
    problem.settings.max_iterations = problem.settings.max_iterations.min(40);
    problem.settings.max_inner_retries = 8;
    if sketch_solver::input::validate(&problem).is_err() {
        return Vec::new();
    }
    let mut system = compile_system(&problem, None, true);
    if system.free.len() > MAX_VARIABLES
        || system.residual_len > MAX_EQUATIONS
        || !satisfied(&system, &system.vars)
    {
        return Vec::new();
    }
    let Some(directions) = directions(&system) else {
        return Vec::new();
    };
    let original = system.vars.clone();
    let size = size(sketch);
    let minimum = (size * 1e-6).max(32.0 * system.settings.tolerance * var_scale(&original));
    let mut accepted: Vec<Vec<f64>> = Vec::new();
    let mut out = Vec::new();
    for direction in directions {
        for sign in [1.0, -1.0] {
            system.vars.clone_from(&original);
            for (&variable, &delta) in system.free.iter().zip(&direction) {
                system.vars[variable] += sign * 0.15 * size * delta;
            }
            let solved = iterate(&system, system.settings);
            if matches!(solved.outcome, SolveOutcome::NotConverged { .. })
                || !satisfied(&system, &solved.values)
                || !positive_radii(&system, &solved.values)
            {
                continue;
            }
            let displacement: Vec<f64> = system
                .free
                .iter()
                .map(|&i| solved.values[i] - original[i])
                .collect();
            if inf_norm(&displacement) <= minimum
                || accepted
                    .iter()
                    .any(|other| same_direction(other, &displacement))
            {
                continue;
            }
            let mut copy = sketch.clone();
            write_back(&mut copy, Answer::Whole(&system, &solved.values));
            let Some(motion) = describe(sketch, &copy, minimum) else {
                continue;
            };
            // Validate the stored copy too: the display must show the same
            // constraints that the solver checked, including implicit arcs.
            let stored = compile_system(&adapter::prepare(&copy, &[]), None, true);
            if !satisfied(&stored, &stored.vars) {
                continue;
            }
            copy.unsolved = false;
            out.push(Preview {
                motion,
                sketch: copy,
            });
            accepted.push(displacement);
            break;
        }
        if out.len() == MAX_PREVIEWS {
            break;
        }
    }
    out
}

fn supported(sketch: &Sketch) -> bool {
    if sketch.geometry.len() > MAX_GEOMETRY
        || sketch.constraints.len() > MAX_CONSTRAINTS
        || sketch.name.len() > 4096
        || sketch.construction.len() > MAX_GEOMETRY
        || sketch.external.len() > MAX_GEOMETRY
        || !sketch.derived.is_empty()
        || !sketch.texts.is_empty()
        || !sketch.soft.is_empty()
        || !sketch.images.is_empty()
        || sketch.solver.max_iterations == 0
        || !sketch.solver.tolerance.is_finite()
        || sketch.solver.tolerance <= 0.0
    {
        return false;
    }
    let coordinate = |x: f64| x.is_finite() && x.abs() <= 1e6;
    if !sketch.geometry.iter().all(|g| match g {
        G::Point(p) => coordinate(p.position.x) && coordinate(p.position.y),
        G::Line(_) => true,
        G::Circle(c) => coordinate(c.radius) && c.radius > 1e-9,
        G::Arc(a) => coordinate(a.radius) && a.radius > 1e-9,
        _ => false,
    }) {
        return false;
    }
    let mut members = 0_usize;
    sketch.constraints.iter().all(|c| {
        if c.name.as_ref().is_some_and(|name| name.len() > 1024) {
            return false;
        }
        members = members.saturating_add(match &c.kind {
            C::Offset { pairs, .. } => pairs.len().saturating_mul(2),
            C::Pitch { points, .. } | C::PolarPitch { points, .. } => points.len(),
            C::Group {
                elements,
                reference,
            } => elements.len().saturating_add(reference.len()),
            _ => 0,
        });
        members <= 128
    })
}

fn size(sketch: &Sketch) -> f64 {
    let mut lower = glam::DVec2::splat(f64::INFINITY);
    let mut upper = glam::DVec2::splat(f64::NEG_INFINITY);
    let mut radius = 0.0_f64;
    for g in &sketch.geometry {
        match g {
            G::Point(p) => {
                lower = lower.min(p.position.to_glam());
                upper = upper.max(p.position.to_glam());
            }
            G::Circle(c) => radius = radius.max(c.radius),
            G::Arc(a) => radius = radius.max(a.radius),
            _ => {}
        }
    }
    let extent = if lower.is_finite() && upper.is_finite() {
        (upper - lower).length()
    } else {
        0.0
    };
    extent.max(radius).max(1.0)
}

fn satisfied(system: &System, values: &[f64]) -> bool {
    if values.iter().any(|x| !x.is_finite() || x.abs() > 1e6) {
        return false;
    }
    let residuals = eval_residuals(system, values);
    residuals.iter().all(|r| r.is_finite())
        && inf_norm(&residuals) <= system.settings.tolerance.min(1e-9) * var_scale(values)
}

fn positive_radii(system: &System, values: &[f64]) -> bool {
    system.radius_vars.values().all(|&i| values[i] > 1e-9)
}

/// Reduced rows describe coupled directions, including oblique sliders. A
/// non-pivot variable supplies one direction; a point's x/y are not presumed
/// independent merely because the sketch has some freedom left.
fn directions(system: &System) -> Option<Vec<Vec<f64>>> {
    let mut rows = jacobian(system, &system.vars);
    if rows.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let columns = system.free.len();
    // Normalize equations before rank decisions: length and angular residuals
    // need not have comparable magnitudes at this configuration.
    for row in &mut rows {
        let scale = inf_norm(row);
        if scale > 0.0 {
            for x in row {
                *x /= scale;
            }
        }
    }
    let tolerance = system.settings.rank_tolerance;
    let mut pivots = Vec::new();
    let mut at = 0;
    for col in 0..columns {
        let Some(pivot) =
            (at..rows.len()).max_by(|&a, &b| rows[a][col].abs().total_cmp(&rows[b][col].abs()))
        else {
            break;
        };
        if rows[pivot][col].abs() <= tolerance {
            continue;
        }
        rows.swap(at, pivot);
        let scale = rows[at][col];
        for x in &mut rows[at] {
            *x /= scale;
        }
        // The pivot row stays in place while every other row is reduced.
        let (above, rest) = rows.split_at_mut(at);
        let (pivot_row, below) = rest.split_first_mut()?;
        for row in above.iter_mut().chain(below.iter_mut()) {
            let factor = row[col];
            for (x, p) in row.iter_mut().zip(pivot_row.iter()) {
                *x -= factor * p;
            }
        }
        pivots.push(col);
        at += 1;
    }
    let mut out = Vec::new();
    for col in (0..columns)
        .filter(|c| !pivots.contains(c))
        .take(MAX_DIRECTIONS)
    {
        let mut direction = vec![0.0; columns];
        direction[col] = 1.0;
        for (row, &pivot) in rows.iter().zip(&pivots) {
            direction[pivot] = -row[col];
        }
        let scale = inf_norm(&direction);
        for x in &mut direction {
            *x /= scale;
        }
        out.push(direction);
    }
    Some(out)
}

fn same_direction(a: &[f64], b: &[f64]) -> bool {
    let dot: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    let aa: f64 = a.iter().map(|a| a * a).sum();
    let bb: f64 = b.iter().map(|b| b * b).sum();
    dot * dot > 0.995_f64.powi(2) * aa * bb
}

fn distance(a: Vec2D, b: Vec2D) -> f64 {
    (a.to_glam() - b.to_glam()).length()
}

fn describe(before: &Sketch, after: &Sketch, minimum: f64) -> Option<Motion> {
    // A radius arrow has one stationary centre. Coupled radii and arc ends
    // remain in the full solved sketch rather than being drawn as isolated edits.
    for (old, new) in before.geometry.iter().zip(&after.geometry) {
        let (center, from, to) = match (old, new) {
            (G::Circle(a), G::Circle(b)) => (a.center, a.radius, b.radius),
            (G::Arc(a), G::Arc(b)) => (a.center, a.radius, b.radius),
            _ => continue,
        };
        let center_before = before.point_position(center)?;
        let center_after = after.point_position(center)?;
        if (from - to).abs() > minimum && distance(center_before, center_after) <= minimum {
            return Some(Motion::Radius {
                center: center_before,
                from,
                to,
            });
        }
    }
    // A preserved radial relation supplies an actual pivot, not a centre
    // guessed by fitting the displacement of unrelated points.
    for c in before.constraints.iter().filter(|c| c.is_solved()) {
        let pair = match &c.kind {
            C::Distance { point1, point2, .. } => Some((*point1, *point2)),
            C::Length { line, .. } => match before.get_geometry(*line) {
                Some(G::Line(l)) => Some((l.start, l.end)),
                _ => None,
            },
            C::PointOnCircle { point, circle } => match before.get_geometry(*circle) {
                Some(G::Circle(c)) => Some((c.center, *point)),
                Some(G::Arc(a)) => Some((a.center, *point)),
                _ => None,
            },
            _ => None,
        };
        if let Some((a, b)) = pair
            && let Some(motion) = rotation(before, after, a, b, minimum)
                .or_else(|| rotation(before, after, b, a, minimum))
        {
            return Some(motion);
        }
    }
    before
        .geometry
        .iter()
        .zip(&after.geometry)
        .filter_map(|(a, b)| match (a, b) {
            (G::Point(a), G::Point(b)) if distance(a.position, b.position) > minimum => {
                Some((distance(a.position, b.position), a.position, b.position))
            }
            _ => None,
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, from, to)| Motion::Translate { from, to })
}

fn rotation(
    before: &Sketch,
    after: &Sketch,
    pivot: Uuid,
    point: Uuid,
    minimum: f64,
) -> Option<Motion> {
    let center = before.point_position(pivot)?;
    let center_after = after.point_position(pivot)?;
    let from = before.point_position(point)?;
    let to = after.point_position(point)?;
    let radius = distance(center, from);
    if distance(center, center_after) > minimum
        || distance(from, to) <= minimum
        || radius <= minimum
        || (radius - distance(center, to)).abs() > minimum
    {
        return None;
    }
    Some(Motion::Rotate { center, from, to })
}

#[cfg(test)]
#[path = "motions_tests.rs"]
mod tests;
