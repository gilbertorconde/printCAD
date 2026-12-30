//! Where a [`SolidOp::Pattern`]'s occurrences stand: its steps composed
//! one after another, a path's stations read off its wire, or off an edge
//! of the solid as it stands where the pattern does.

use kernel_api::{PathLayout, PatternPath, PatternStep, SolidOp};
use ogeom::topo::{Model, Shape};

use super::tol;
use crate::convert::array;

/// A row-major affine transform.
pub type Mat4 = [[f64; 4]; 4];

/// The most occurrences one path step makes.
const MAX_ALONG: u32 = 10_000;

/// A turn, as a row-major 3 × 3 matrix.
type Turn = [[f64; 3]; 3];

const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// `SolidOp::Pattern { steps, originals, skipped }` as the
/// [`SolidOp::Transform`] (or [`SolidOp::TransformCopies`], the original
/// skipped) it stands for where `solid` is the running solid.
pub fn resolve(
    model: &mut Model,
    solid: Option<&Shape>,
    steps: &[PatternStep],
    originals: &[usize],
    skipped: &[u32],
) -> Result<SolidOp, String> {
    let transforms: Vec<Mat4> = transforms(model, solid, steps)?
        .into_iter()
        .zip(0u32..)
        .skip(1)
        .filter(|(_, index)| !skipped.contains(index))
        .map(|(transform, _)| transform)
        .collect();
    let originals = originals.to_vec();
    Ok(if skipped.contains(&0) {
        SolidOp::TransformCopies {
            transforms,
            originals,
        }
    } else {
        SolidOp::Transform {
            transforms,
            originals,
        }
    })
}

/// Every occurrence's transform, the original's (the identity) first:
/// each step applied to every occurrence of the steps before it.
pub fn transforms(
    model: &mut Model,
    solid: Option<&Shape>,
    steps: &[PatternStep],
) -> Result<Vec<Mat4>, String> {
    if steps.is_empty() {
        return Err("a pattern needs at least one step".into());
    }
    let mut occurrences = vec![IDENTITY];
    for step in steps {
        let own = match step {
            PatternStep::Transforms(list) => list.clone(),
            PatternStep::Path(layout) => along(model, solid, layout)?,
            PatternStep::Fill(layout) => {
                if steps.len() > 1 {
                    return Err("a fill pattern stands alone, no step of another".into());
                }
                super::fill::transforms(model, solid, layout)?
            }
        };
        let mut next = Vec::with_capacity(occurrences.len() * (own.len() + 1));
        for base in &occurrences {
            next.push(*base);
            for t in &own {
                next.push(mul(t, base));
            }
        }
        occurrences = next;
    }
    Ok(occurrences)
}

/// Where `count` occurrences stand along a path `length` long, as
/// fractions of it from its start, the first at 0: `spacing` millimetres
/// apart, or spread over the whole of it (round it evenly when `closed`).
pub fn stations(
    length: f64,
    closed: bool,
    count: u32,
    spacing: Option<f64>,
) -> Result<Vec<f64>, String> {
    if !(1..=MAX_ALONG).contains(&count) {
        return Err(format!(
            "a path pattern takes 1 to {MAX_ALONG} occurrences, not {count}"
        ));
    }
    if !(length.is_finite() && length > 0.0) {
        return Err("the path has no length".into());
    }
    let n = f64::from(count);
    let step = match spacing {
        Some(s) if s.is_finite() && s > 0.0 => s / length,
        Some(s) => {
            return Err(format!(
                "the spacing along the path, {s} mm, is not positive"
            ));
        }
        None if closed => 1.0 / n,
        None if count == 1 => 0.0,
        None => 1.0 / (n - 1.0),
    };
    // A closed path's last place is short of its start, which the
    // original holds.
    if step > 0.0 {
        let fits = (1.0 / step + 1e-9).floor() as u32 + u32::from(!closed);
        if count > fits {
            return Err(format!(
                "the path, {length:.3} mm long, holds {fits} occurrences at that spacing, \
                 not {count}"
            ));
        }
    }
    Ok((0..count).map(|k| (step * f64::from(k)).min(1.0)).collect())
}

/// The copies a path step makes, the original's place left out.
fn along(
    model: &mut Model,
    solid: Option<&Shape>,
    layout: &PathLayout,
) -> Result<Vec<Mat4>, String> {
    let (curves, shape) = match &layout.path {
        PatternPath::Wire { plane, wire } => {
            let shape = crate::profile::build_wire_edges(model, plane, wire, false)
                .map_err(|e| format!("the pattern's path: {e}"))?
                .wire;
            (crate::profile::wire_curves(plane, wire)?, shape)
        }
        PatternPath::Edge(probe) => {
            let solid = solid.ok_or("a pattern along an edge needs a solid to find it on")?;
            let edge = crate::probe::edge_near(
                model,
                solid,
                crate::convert::point(probe.point),
                probe.direction,
                probe.faces,
                // A path edge is found again at every rebuild, however far an edit moves it.
                crate::probe::Reach::Any,
            )
            .map_err(|e| format!("the pattern's path: {e}"))?;
            let curve = crate::queries::edge_curve(model, &edge).map_err(|e| e.to_string())?;
            // Walked as its curve runs, as the stations are.
            let edge = if edge.orientation() == ogeom::topo::Orientation::Reversed {
                edge.reversed()
            } else {
                edge
            };
            (vec![curve], edge)
        }
    };
    let whole = crate::queries::frames_along(&curves, &[]).map_err(|e| e.to_string())?;
    let mut on_path = stations(whole.length, whole.closed, layout.count, layout.spacing)?;
    if layout.reversed {
        for share in &mut on_path {
            *share = 1.0 - *share;
        }
    }
    if !layout.align {
        let found = crate::queries::frames_along(&curves, &on_path).map_err(|e| e.to_string())?;
        let start = found.frames[0].point;
        return Ok(found.frames[1..]
            .iter()
            .map(|f| {
                let mut m = IDENTITY;
                for i in 0..3 {
                    m[i][3] = f.point[i] - start[i];
                }
                m
            })
            .collect());
    }

    // At a corner the frame belongs to the outgoing leg. Use its point
    // too: the two legs may meet only within their common vertex tolerance.
    let found = ogeom::algo::rotation_minimizing_frames(model, &shape, &on_path, None, tol())
        .map_err(|e| format!("the frames along the pattern's path: {e}"))?;
    let axes = |f: &ogeom::algo::CurveFrame| -> Turn {
        let t = f.tangent.vector();
        let n = f.normal.vector();
        let b = f.binormal();
        [[t.x, n.x, b.x], [t.y, n.y, b.y], [t.z, n.z, b.z]]
    };
    let first = axes(&found.frames[0]);
    let start = array(found.frames[0].at);
    Ok(found.frames[1..]
        .iter()
        .map(|f| {
            let own = axes(f);
            let at = array(f.at);
            let mut m = IDENTITY;
            for i in 0..3 {
                for (j, row) in first.iter().enumerate() {
                    m[i][j] = (0..3).map(|k| own[i][k] * row[k]).sum();
                }
                m[i][3] = at[i] - (0..3).map(|j| m[i][j] * start[j]).sum::<f64>();
            }
            m
        })
        .collect())
}

fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|k| a[i][k] * b[k][j]).sum()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_api::{ProfilePlane, ProfileSegment, ProfileWire};

    fn moved(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| (0..3).map(|j| m[i][j] * p[j]).sum::<f64>() + m[i][3])
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-6)
    }

    fn circle(radius: f64) -> PatternPath {
        PatternPath::Wire {
            plane: ProfilePlane::default(),
            wire: ProfileWire::new(vec![ProfileSegment::Circle {
                center: [0.0, 0.0],
                radius,
            }]),
        }
    }

    fn layout(path: PatternPath, count: u32, align: bool) -> PathLayout {
        PathLayout {
            path,
            count,
            spacing: None,
            reversed: false,
            align,
        }
    }

    /// Spread over a closed path, the places go evenly round it, the last
    /// short of the start; spaced, as many as the length holds.
    #[test]
    fn stations_spread_over_the_path_or_spaced_along_it() {
        assert_eq!(
            stations(40.0, true, 4, None).unwrap(),
            vec![0.0, 0.25, 0.5, 0.75]
        );
        assert_eq!(stations(40.0, false, 3, None).unwrap(), vec![0.0, 0.5, 1.0]);
        assert_eq!(
            stations(40.0, false, 3, Some(10.0)).unwrap(),
            vec![0.0, 0.25, 0.5]
        );
        assert!(stations(40.0, false, 6, Some(10.0)).is_err(), "five fit");
        assert!(
            stations(40.0, true, 5, Some(10.0)).is_err(),
            "four fit round"
        );
        assert!(stations(40.0, false, 0, None).is_err());
    }

    /// Round a circle, aligned: each copy moved to its station and turned
    /// with the circle, so a point at the circle's start goes round it and
    /// the centre stays put.
    #[test]
    fn copies_round_a_circle_turn_with_it_when_aligned() {
        let mut model = Model::new();
        let ts = along(&mut model, None, &layout(circle(10.0), 4, true)).unwrap();
        assert_eq!(ts.len(), 3);
        let start = [10.0, 0.0, 0.0];
        let places: Vec<[f64; 3]> = ts.iter().map(|t| moved(t, start)).collect();
        assert!(close(places[1], [-10.0, 0.0, 0.0]), "{places:?}");
        for t in &ts {
            assert!(close(moved(t, [0.0; 3]), [0.0; 3]), "the centre stays");
        }
        // Unaligned, the copies only move.
        let ts = along(&mut model, None, &layout(circle(10.0), 4, false)).unwrap();
        assert!(close(moved(&ts[1], [0.0; 3]), [-20.0, 0.0, 0.0]));
    }

    /// Along a flat path of a line, a quarter arc and a line, an aligned
    /// copy turns about the plane's normal only, by the angle the tangent
    /// has turned: the normal stays put and the start tangent lands on the
    /// tangent at the copy's station, halfway round the arc and at the end.
    #[test]
    fn aligned_copies_along_a_flat_path_turn_only_in_its_plane() {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let path = PatternPath::Wire {
            plane: ProfilePlane::default(),
            wire: ProfileWire::new(vec![
                ProfileSegment::Line {
                    start: [0.0, 0.0],
                    end: [10.0, 0.0],
                },
                ProfileSegment::Arc {
                    start: [10.0, 0.0],
                    mid: [10.0 + 10.0 * h, 10.0 - 10.0 * h],
                    end: [20.0, 10.0],
                },
                ProfileSegment::Line {
                    start: [20.0, 10.0],
                    end: [20.0, 30.0],
                },
            ]),
        };
        let to_arc_middle = 10.0 + 2.5 * std::f64::consts::PI;
        let mut l = layout(path, 2, true);
        l.spacing = Some(to_arc_middle);
        let mut model = Model::new();
        let halfway = along(&mut model, None, &l).unwrap()[0];
        l.spacing = None;
        let end = along(&mut model, None, &l).unwrap()[0];
        let turned = |m: &Mat4, v: [f64; 3]| -> [f64; 3] {
            std::array::from_fn(|i| (0..3).map(|j| m[i][j] * v[j]).sum::<f64>())
        };
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9);
        for (m, tangent, at) in [
            (
                halfway,
                [h, h, 0.0],
                [10.0 + 10.0 * h, 10.0 - 10.0 * h, 0.0],
            ),
            (end, [0.0, 1.0, 0.0], [20.0, 30.0, 0.0]),
        ] {
            assert!(near(turned(&m, [0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]), "{m:?}");
            assert!(near(turned(&m, [1.0, 0.0, 0.0]), tangent), "{m:?}");
            assert!(close(moved(&m, [0.0; 3]), at), "{m:?}");
        }
    }

    /// Reversed, the path is walked from its end: along a line from 0 to
    /// 30 on X, three copies over it stand at 30, 15 and 0 from the end.
    #[test]
    fn a_reversed_path_is_walked_from_its_end() {
        let line = PatternPath::Wire {
            plane: ProfilePlane::default(),
            wire: ProfileWire::new(vec![ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [30.0, 0.0],
            }]),
        };
        let mut model = Model::new();
        let mut l = layout(line, 3, true);
        l.reversed = true;
        let ts = along(&mut model, None, &l).unwrap();
        assert!(close(moved(&ts[0], [30.0, 0.0, 0.0]), [15.0, 0.0, 0.0]));
        assert!(close(moved(&ts[1], [30.0, 0.0, 0.0]), [0.0, 0.0, 0.0]));
    }

    #[test]
    fn an_aligned_corner_uses_the_outgoing_legs_point_and_turn() {
        let path = PatternPath::Wire {
            plane: ProfilePlane::default(),
            wire: ProfileWire::new(vec![
                ProfileSegment::Line {
                    start: [0., 0.],
                    end: [10., 0.],
                },
                ProfileSegment::Line {
                    start: [10.0005, 0.],
                    end: [10.0005, 10.],
                },
            ]),
        };
        let mut model = Model::new();
        let mut l = layout(path, 3, true);
        l.spacing = Some(10.);
        let ts = along(&mut model, None, &l).unwrap();
        assert!(close(moved(&ts[0], [1., 0., 0.]), [10.0005, 1., 0.]));
        assert!(close(moved(&ts[1], [0.; 3]), [10.0005, 10., 0.]));
        l.align = false;
        let ts = along(&mut model, None, &l).unwrap();
        assert!(close(moved(&ts[0], [1., 0., 0.]), [11., 0., 0.]));
    }

    #[test]
    fn a_reversed_imported_ring_keeps_its_placed_seam_and_tangents() {
        use kernel_api::{EdgeProbe, KernelQueries};
        use ogeom::geom::{BSplineCurve, Curve, Curve3d as _};
        use ogeom::math::{Point, Transform, Vector};
        use ogeom::topo::Location;

        // The skew ring has half-turn symmetry about Z, so half its length
        // takes both the starting point and tangent through that turn.
        let poles = [
            Point::new(12., 0., 3.),
            Point::new(0., 12., -3.),
            Point::new(-12., 0., 3.),
            Point::new(0., -12., -3.),
        ];
        let mut model = Model::with_tolerances(tol());
        let spline = BSplineCurve::periodic(&poles, 3, tol()).unwrap();
        let range = spline.knots().domain();
        let offset = Vector::new(40., -10., 6.);
        let start = spline.point_at(range.0, tol()).unwrap() + offset;
        let tangent = spline.d1_at(range.0, tol()).unwrap();
        let edge = ogeom::algo::make_edge(&mut model, Curve::BSpline(spline), range, tol())
            .unwrap()
            .shape;
        let placed = edge.reversed().located(Location::of(
            model.add_datum(Transform::translation(offset)),
        ));
        let blob = crate::tess::write_blob(&model, &placed).unwrap();
        let path = PatternPath::Edge(EdgeProbe {
            point: array(start),
            direction: [0.; 3],
            faces: [0; 2],
        });
        let mut l = layout(path, 4, true);
        let dots = |l| {
            crate::QUERIES
                .pattern_transforms(Some(&blob), &[PatternStep::Path(l)])
                .unwrap()
        };
        let forward = dots(l.clone());
        l.reversed = true;
        let backward = dots(l);
        let opposite = |p: Point| [2. * offset.x - p.x, 2. * offset.y - p.y, p.z];
        for copies in [&forward, &backward] {
            assert_eq!(copies.len(), 4);
            for p in [start, start + tangent] {
                assert!(close(moved(&copies[2], array(p)), opposite(p)));
            }
            assert!(
                copies[1..]
                    .iter()
                    .all(|m| !close(moved(m, array(start)), array(start)))
            );
        }
        let next = moved(&forward[1], array(start));
        assert!(close(next, moved(&backward[3], array(start))));
        assert!((crate::convert::point(next) - start).dot(tangent) > 0.);
    }

    /// Steps compose as a multi-transform's do: the path's copies of every
    /// occurrence before.
    #[test]
    fn steps_compose_each_on_every_occurrence_before() {
        let mut model = Model::new();
        let shift: Mat4 = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 5.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let ts = transforms(
            &mut model,
            None,
            &[
                PatternStep::Transforms(vec![shift]),
                PatternStep::Path(layout(circle(10.0), 2, false)),
            ],
        )
        .unwrap();
        assert_eq!(ts.len(), 4);
        assert!(close(moved(&ts[3], [10.0, 0.0, 0.0]), [-10.0, 0.0, 5.0]));
    }
}
