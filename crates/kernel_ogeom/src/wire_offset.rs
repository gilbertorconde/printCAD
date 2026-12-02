//! A 2D wire of lines and arcs offset by a distance, each piece of the
//! offset named by the segment or corner it comes from: a closed wire's
//! offset loops, or an open wire's one side.

use kernel_api::{
    JOIN_MM, KernelError, KernelResult, OffsetFrom, OffsetPiece, ProfilePlane, ProfileSegment,
    ProfileWire,
};
use ogeom::core::Tolerances;
use ogeom::geom::{Curve, Curve3d as _};
use ogeom::offset::{Cap, Join, offset_wire, thicken_open_wire};
use ogeom::topo::{Filter, Model, Orientation, Shape, ShapeType, explore};

use crate::tess;

fn failed(e: impl std::fmt::Display) -> KernelError {
    KernelError::InvalidInput(e.to_string())
}

pub(crate) fn offset_wire_2d(
    wire: &ProfileWire,
    distance: f64,
    round: bool,
) -> KernelResult<Vec<Vec<OffsetPiece>>> {
    let mut ends = Vec::with_capacity(wire.segments.len());
    for segment in &wire.segments {
        match *segment {
            ProfileSegment::Line { start, end } | ProfileSegment::Arc { start, end, .. } => {
                ends.push((start, end));
            }
            _ => {
                return Err(KernelError::InvalidInput(
                    "a wire offset takes lines and arcs".into(),
                ));
            }
        }
    }
    let (Some(&(first, _)), Some(&(_, last))) = (ends.first(), ends.last()) else {
        return Err(KernelError::InvalidInput("the wire has no segments".into()));
    };
    let closed = (first[0] - last[0]).hypot(first[1] - last[1]) < JOIN_MM;
    let tol = tess::tolerances();
    let mut model = Model::with_tolerances(tol);
    let built =
        crate::profile::build_wire_edges(&mut model, &ProfilePlane::default(), wire, closed)
            .map_err(KernelError::InvalidInput)?;
    let join = if round { Join::Arc } else { Join::Intersection };
    // The corner after segment `i` is the vertex it ends at.
    let corners: Vec<Shape> = built
        .edges
        .iter()
        .map(|e| {
            ogeom::algo::edge_vertices(&model, e)
                .map_err(failed)?
                .map(|(_, end)| end)
                .ok_or_else(|| failed("a segment has no ends"))
        })
        .collect::<KernelResult<_>>()?;
    if !closed {
        return open_side(
            &mut model,
            &built,
            &corners,
            &wire.segments,
            distance,
            join,
            tol,
        );
    }
    let offset = offset_wire(&mut model, &built.wire, distance, join, tol).map_err(failed)?;
    let history = &offset.history;
    let from_of = |edge: &Shape| -> KernelResult<OffsetFrom> {
        let image = |images: &[Shape]| images.iter().any(|m| m.is_same(edge));
        if let Some(i) = built.edges.iter().position(|e| image(history.modified(e))) {
            return Ok(OffsetFrom::Segment(i));
        }
        corners
            .iter()
            .position(|v| image(history.generated(v)))
            .map(OffsetFrom::Corner)
            .ok_or_else(|| failed("an offset piece comes from nothing in the wire"))
    };
    let mut loops = Vec::new();
    for ring in explore(&model, &offset.shape, Filter::OfType(ShapeType::Wire)).map_err(failed)? {
        let mut pieces = Vec::new();
        for edge in model.children_of(&ring).map_err(failed)? {
            pieces.push(OffsetPiece {
                segment: segment_of(&model, &edge, tol)?,
                from: from_of(&edge)?,
            });
        }
        loops.push(pieces);
    }
    Ok(loops)
}

/// An open wire's copy `distance` to its left (its right when negative),
/// one loop of pieces running the way the wire runs: the side of the
/// band between the wire and that copy that is not the wire itself.
fn open_side(
    model: &mut Model,
    built: &crate::profile::BuiltWire,
    corners: &[Shape],
    segments: &[ProfileSegment],
    distance: f64,
    join: Join,
    tol: Tolerances,
) -> KernelResult<Vec<Vec<OffsetPiece>>> {
    let plane = crate::convert::plane_of(&ProfilePlane::default()).map_err(failed)?;
    let band = thicken_open_wire(
        model,
        &built.wire,
        plane,
        distance,
        0.0,
        Cap::Flat,
        join,
        tol,
    )
    .map_err(failed)?;
    let history = &band.history;
    // How far a point lies off segment `i`'s line or circle.
    let off = |i: usize, p: [f64; 2]| match segments[i] {
        ProfileSegment::Line { start, end } => {
            let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
            ((p[0] - start[0]) * dy - (p[1] - start[1]) * dx).abs() / dx.hypot(dy)
        }
        ProfileSegment::Arc { start, mid, end } => match arc_centre(start, mid, end) {
            Some(c) => {
                let r = (start[0] - c[0]).hypot(start[1] - c[1]);
                ((p[0] - c[0]).hypot(p[1] - c[1]) - r).abs()
            }
            None => f64::INFINITY,
        },
        _ => f64::INFINITY,
    };
    let middle = |segment: &ProfileSegment| match *segment {
        ProfileSegment::Line { start, end } => {
            [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5]
        }
        ProfileSegment::Arc { mid, .. } => mid,
        _ => [f64::NAN; 2],
    };
    // Each piece of the band's outline, in order, and what it came from
    // when it is a piece of the copy: a side away from its segment, or a
    // corner's join.
    let mut ring: Vec<Option<OffsetPiece>> = Vec::new();
    let outline = explore(model, &band.shape, Filter::OfType(ShapeType::Wire))
        .map_err(failed)?
        .into_iter()
        .next()
        .ok_or_else(|| failed("the band has no outline"))?;
    for edge in model.children_of(&outline).map_err(failed)? {
        let image = |images: &[Shape]| images.iter().any(|m| m.is_same(&edge));
        let segment = segment_of(model, &edge, tol)?;
        let from = match built.edges.iter().position(|e| image(history.generated(e))) {
            Some(i) if off(i, middle(&segment)) > distance.abs() * 0.5 => {
                Some(OffsetFrom::Segment(i))
            }
            Some(_) => None,
            None => corners[..corners.len() - 1]
                .iter()
                .position(|v| image(history.generated(v)))
                .map(OffsetFrom::Corner),
        };
        ring.push(from.map(|from| OffsetPiece { segment, from }));
    }
    // The copy is one run of the ring, cut where the caps and the wire's
    // own side break it.
    let n = ring.len();
    let Some(begin) = (0..n).find(|&k| ring[k].is_some() && ring[(k + n - 1) % n].is_none()) else {
        return Err(failed("the band's outline holds no copy of the wire"));
    };
    let mut copy: Vec<OffsetPiece> = (0..n)
        .map(|k| ring[(begin + k) % n].clone())
        .take_while(Option::is_some)
        .flatten()
        .collect();
    let index = |p: &OffsetPiece| match p.from {
        OffsetFrom::Segment(i) => 2 * i,
        OffsetFrom::Corner(i) => 2 * i + 1,
    };
    if copy.len() > 1 && index(&copy[0]) > index(&copy[copy.len() - 1]) {
        copy.reverse();
        for piece in &mut copy {
            piece.segment = match piece.segment {
                ProfileSegment::Line { start, end } => ProfileSegment::Line {
                    start: end,
                    end: start,
                },
                ProfileSegment::Arc { start, mid, end } => ProfileSegment::Arc {
                    start: end,
                    mid,
                    end: start,
                },
                ref other => other.clone(),
            };
        }
    }
    Ok(vec![copy])
}

/// The centre of the circle through three points, `None` when they line
/// up.
fn arc_centre(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> Option<[f64; 2]> {
    let d = 2.0 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let sq = |p: [f64; 2]| p[0] * p[0] + p[1] * p[1];
    Some([
        (sq(a) * (m[1] - b[1]) + sq(m) * (b[1] - a[1]) + sq(b) * (a[1] - m[1])) / d,
        (sq(a) * (b[0] - m[0]) + sq(m) * (a[0] - b[0]) + sq(b) * (m[0] - a[0])) / d,
    ])
}

/// An edge of an offset as a line or arc, running the way its wire runs.
fn segment_of(model: &Model, edge: &Shape, tol: Tolerances) -> KernelResult<ProfileSegment> {
    let Some((curve, range)) = ogeom::algo::placed_edge_curve(model, edge, tol).map_err(failed)?
    else {
        return Err(failed("an offset piece has no curve"));
    };
    let at = |t: f64| curve.point_at(t, tol).map(|p| [p.x, p.y]).map_err(failed);
    let (mut start, mut end) = (at(range.0)?, at(range.1)?);
    if edge.orientation() == Orientation::Reversed {
        std::mem::swap(&mut start, &mut end);
    }
    Ok(match curve {
        Curve::Line(_) => ProfileSegment::Line { start, end },
        Curve::Circle(_) => ProfileSegment::Arc {
            start,
            mid: at(f64::midpoint(range.0, range.1))?,
            end,
        },
        _ => return Err(failed("an offset piece is neither a line nor an arc")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(w: f64, h: f64) -> ProfileWire {
        let c = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
        ProfileWire::new(
            (0..4)
                .map(|k| ProfileSegment::Line {
                    start: c[k],
                    end: c[(k + 1) % 4],
                })
                .collect(),
        )
    }

    fn ends(s: &ProfileSegment) -> ([f64; 2], [f64; 2]) {
        match s {
            ProfileSegment::Line { start, end } | ProfileSegment::Arc { start, end, .. } => {
                (*start, *end)
            }
            _ => unreachable!(),
        }
    }

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9
    }

    /// Each loop runs end to start, and back round to its first piece.
    fn assert_chained(ring: &[OffsetPiece]) {
        for k in 0..ring.len() {
            let (_, end) = ends(&ring[k].segment);
            let (next, _) = ends(&ring[(k + 1) % ring.len()].segment);
            assert!(
                close(end, next),
                "piece {k} ends at {end:?}, next starts {next:?}"
            );
        }
    }

    #[test]
    fn a_rectangle_grows_with_rounded_corners_named_by_their_corner() {
        let loops = offset_wire_2d(&rectangle(10.0, 5.0), 1.0, true).unwrap();
        assert_eq!(loops.len(), 1);
        let ring = &loops[0];
        assert_chained(ring);
        let mut sides: Vec<usize> = ring
            .iter()
            .filter_map(|p| match p.from {
                OffsetFrom::Segment(i) => Some(i),
                OffsetFrom::Corner(_) => None,
            })
            .collect();
        sides.sort_unstable();
        assert_eq!(sides, [0, 1, 2, 3]);
        // The corner after the bottom side (0, ending at (10, 0)) rounds
        // about that corner, radius 1.
        let corner = ring
            .iter()
            .find(|p| p.from == OffsetFrom::Corner(0))
            .expect("the corner after the bottom side");
        let ProfileSegment::Arc { start, end, .. } = corner.segment else {
            panic!("a corner rounds with an arc");
        };
        assert!(
            close(start, [10.0, -1.0]) && close(end, [11.0, 0.0]),
            "{start:?} {end:?}"
        );
    }

    #[test]
    fn a_rectangle_shrinks_with_sharp_corners() {
        let loops = offset_wire_2d(&rectangle(10.0, 5.0), -1.0, false).unwrap();
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].len(), 4);
        assert_chained(&loops[0]);
        let (start, _) = ends(&loops[0][0].segment);
        assert!(close(start, [1.0, 1.0]), "{start:?}");
    }

    /// Two blocks joined by a neck whose walls line up across it, shrunk
    /// past half the neck: the pieces left on the neck's lines overlap,
    /// and two loops stay, sharp or round.
    #[test]
    fn a_neck_whose_walls_line_up_closes_into_two_loops() {
        let c = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [14.0, 4.0],
            [14.0, 0.0],
            [24.0, 0.0],
            [24.0, 10.0],
            [14.0, 10.0],
            [14.0, 6.0],
            [10.0, 6.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let wire = ProfileWire::new(
            (0..c.len())
                .map(|k| ProfileSegment::Line {
                    start: c[k],
                    end: c[(k + 1) % c.len()],
                })
                .collect(),
        );
        for round in [false, true] {
            let loops = offset_wire_2d(&wire, -1.5, round).unwrap();
            assert_eq!(loops.len(), 2, "round {round}: {loops:?}");
            for ring in &loops {
                assert_chained(ring);
                // Sharp, a 7 by 7 square; round, the neck's corners,
                // reflex within the outline, open gaps the arcs close.
                if !round {
                    let area = shoelace(ring);
                    assert!((area.abs() - 49.0).abs() < 1e-6, "{area}");
                }
            }
        }
    }

    /// Twice the area inside a loop of lines, by its pieces' starts.
    fn shoelace(ring: &[OffsetPiece]) -> f64 {
        let at: Vec<[f64; 2]> = ring.iter().map(|p| ends(&p.segment).0).collect();
        (0..at.len())
            .map(|k| {
                let (a, b) = (at[k], at[(k + 1) % at.len()]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            / 2.0
    }

    /// An open L, (0, 0) to (10, 0) to (10, 8), copied 2 to its left: a
    /// line 2 up from the first leg and one 2 in from the second, meeting
    /// sharp at (8, 2), its ends square off the L's.
    #[test]
    fn an_open_chain_copies_to_one_side_with_square_ends() {
        let wire = ProfileWire::new(vec![
            ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            },
            ProfileSegment::Line {
                start: [10.0, 0.0],
                end: [10.0, 8.0],
            },
        ]);
        let loops = offset_wire_2d(&wire, 2.0, false).unwrap();
        assert_eq!(loops.len(), 1);
        let copy = &loops[0];
        assert_eq!(copy.len(), 2, "{copy:?}");
        assert_eq!(
            copy.iter().map(|p| p.from).collect::<Vec<_>>(),
            [OffsetFrom::Segment(0), OffsetFrom::Segment(1)]
        );
        let (a, b) = ends(&copy[0].segment);
        let (c, d) = ends(&copy[1].segment);
        assert!(close(a, [0.0, 2.0]) && close(b, [8.0, 2.0]), "{a:?} {b:?}");
        assert!(close(c, [8.0, 2.0]) && close(d, [8.0, 8.0]), "{c:?} {d:?}");
    }

    /// The same L copied 2 to its right, round: the corner opens a gap
    /// there, closed by a quarter arc about (10, 0) from (10, -2) to
    /// (12, 0).
    #[test]
    fn an_open_chain_rounds_the_corner_it_parts_at() {
        let wire = ProfileWire::new(vec![
            ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            },
            ProfileSegment::Line {
                start: [10.0, 0.0],
                end: [10.0, 8.0],
            },
        ]);
        let copy = &offset_wire_2d(&wire, -2.0, true).unwrap()[0];
        assert_eq!(
            copy.iter().map(|p| p.from).collect::<Vec<_>>(),
            [
                OffsetFrom::Segment(0),
                OffsetFrom::Corner(0),
                OffsetFrom::Segment(1)
            ]
        );
        let ProfileSegment::Arc { start, mid, end } = copy[1].segment else {
            panic!("a corner rounds with an arc: {:?}", copy[1]);
        };
        assert!(close(start, [10.0, -2.0]) && close(end, [12.0, 0.0]));
        let h = std::f64::consts::FRAC_1_SQRT_2 * 2.0;
        assert!(close(mid, [10.0 + h, -h]), "{mid:?}");
        assert!(close(ends(&copy[0].segment).0, [0.0, -2.0]));
        assert!(close(ends(&copy[2].segment).1, [12.0, 8.0]));
    }

    /// A line then a half circle bulging right, copied 1 to the left:
    /// the line's copy, then the arc's, concentric, radius 1 less.
    #[test]
    fn an_open_chain_with_an_arc_copies_it_concentric() {
        let wire = ProfileWire::new(vec![
            ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            },
            ProfileSegment::Arc {
                start: [10.0, 0.0],
                mid: [14.0, 4.0],
                end: [10.0, 8.0],
            },
        ]);
        let copy = &offset_wire_2d(&wire, 1.0, false).unwrap()[0];
        assert_eq!(copy.len(), 2, "{copy:?}");
        let ProfileSegment::Arc { start, mid, end } = copy[1].segment else {
            panic!("the arc's copy is an arc: {:?}", copy[1]);
        };
        assert!(close(start, [10.0, 1.0]) && close(end, [10.0, 7.0]));
        assert!(close(mid, [13.0, 4.0]), "{mid:?}");
        assert!(close(ends(&copy[0].segment).0, [0.0, 1.0]));
    }

    /// A rectangle whose top is an arc meeting its sides at a corner,
    /// grown with sharp corners: the arc and each side run on to where
    /// they meet.
    #[test]
    fn a_sharp_corner_beside_an_arc_runs_both_on_to_their_meeting() {
        // The arc about (5, 0) through (10, 5) and (0, 5), radius √50.
        let r = 50.0f64.sqrt();
        let wire = ProfileWire::new(vec![
            ProfileSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            },
            ProfileSegment::Line {
                start: [10.0, 0.0],
                end: [10.0, 5.0],
            },
            ProfileSegment::Arc {
                start: [10.0, 5.0],
                mid: [5.0, r],
                end: [0.0, 5.0],
            },
            ProfileSegment::Line {
                start: [0.0, 5.0],
                end: [0.0, 0.0],
            },
        ]);
        let loops = offset_wire_2d(&wire, 1.0, false).unwrap();
        assert_eq!(loops.len(), 1);
        let ring = &loops[0];
        assert_chained(ring);
        assert_eq!(ring.len(), 4, "no joins: {ring:?}");
        // The right side, x = 11, meets the circle about (5, 0) of radius
        // √50 + 1 at y = √((√50 + 1)² − 36).
        let y = ((r + 1.0).powi(2) - 36.0).sqrt();
        assert!(
            ring.iter().any(|p| close(ends(&p.segment).0, [11.0, y])),
            "{ring:?}"
        );
    }

    /// Two blocks joined by a narrow neck, shrunk past half the neck: the
    /// neck closes and two loops stay.
    #[test]
    fn a_shrink_that_closes_a_neck_leaves_two_loops() {
        let c = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [14.0, 4.0],
            [14.0, 0.0],
            [24.0, 0.0],
            [24.0, 10.0],
            [13.0, 10.0],
            [13.0, 6.0],
            [11.0, 6.0],
            [11.0, 10.0],
            [0.0, 10.0],
        ];
        let wire = ProfileWire::new(
            (0..c.len())
                .map(|k| ProfileSegment::Line {
                    start: c[k],
                    end: c[(k + 1) % c.len()],
                })
                .collect(),
        );
        let loops = offset_wire_2d(&wire, -1.5, false).unwrap();
        assert_eq!(loops.len(), 2, "{loops:?}");
        for ring in &loops {
            assert_chained(ring);
        }
    }
}
