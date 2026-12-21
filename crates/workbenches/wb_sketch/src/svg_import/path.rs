//! Resolve path coordinates and smooth handles in SVG user space, before
//! the affine map turns circular arcs into ellipses or reverses a sweep.

use glam::{DMat2, DVec2};
use svgtypes::{PathParser, PathSegment::*};

use super::{Pen, Shape, SvgDrawing, xml};

impl Pen {
    pub(super) fn path(self, drawing: &mut SvgDrawing, d: &str, id: &str) {
        let mut here = DVec2::ZERO;
        let mut start = here;
        let mut cubic = None;
        let mut quadratic = None;
        for segment in PathParser::from(d) {
            let segment = match segment {
                Ok(segment) => segment,
                Err(error) => {
                    drawing.warnings.push(format!(
                        "SVG path '{id}': stopped at invalid path data: {error}"
                    ));
                    break;
                }
            };
            let base = if segment.is_abs() { DVec2::ZERO } else { here };
            let at = |x, y| base + DVec2::new(x, y);
            let c = cubic.take().unwrap_or(here);
            let q = quadratic.take().unwrap_or(here);
            let line = |drawing: &mut SvgDrawing, end| {
                if here != end {
                    self.line(drawing, here, end);
                }
                end
            };
            here = match segment {
                MoveTo { x, y, .. } => {
                    start = at(x, y);
                    start
                }
                LineTo { x, y, .. } => line(drawing, at(x, y)),
                HorizontalLineTo { x, .. } => line(drawing, DVec2::new(base.x + x, here.y)),
                VerticalLineTo { y, .. } => line(drawing, DVec2::new(here.x, base.y + y)),
                ClosePath { .. } => line(drawing, start),
                CurveTo { x2, y2, x, y, .. } | SmoothCurveTo { x2, y2, x, y, .. } => {
                    let first = match segment {
                        CurveTo { x1, y1, .. } => at(x1, y1),
                        _ => c,
                    };
                    let last = at(x2, y2);
                    let end = at(x, y);
                    cubic = Some(2.0 * end - last);
                    self.push(
                        drawing,
                        Shape::Cubic([here, first, last, end].map(|p| self.point(p))),
                    );
                    end
                }
                Quadratic { x, y, .. } | SmoothQuadratic { x, y, .. } => {
                    let handle = match segment {
                        Quadratic { x1, y1, .. } => at(x1, y1),
                        _ => q,
                    };
                    let end = at(x, y);
                    quadratic = Some(2.0 * end - handle);
                    self.push(
                        drawing,
                        Shape::Quadratic([here, handle, end].map(|p| self.point(p))),
                    );
                    end
                }
                EllipticalArc {
                    rx,
                    ry,
                    x_axis_rotation,
                    large_arc,
                    sweep,
                    x,
                    y,
                    ..
                } => {
                    let end = at(x, y);
                    if here != end {
                        if rx == 0.0 || ry == 0.0 {
                            self.line(drawing, here, end);
                        } else {
                            let angle = x_axis_rotation.to_radians();
                            let (centre, radii) = arc_centre(
                                here,
                                end,
                                DVec2::new(rx, ry).abs(),
                                angle,
                                large_arc == sweep,
                            );
                            self.ellipse(drawing, centre, radii, angle, Some((here, end, sweep)));
                        }
                    }
                    end
                }
            };
            if drawing.curves.len() > xml::MAX_CURVES {
                break;
            }
        }
    }
}

/// In the unit circle's frame the centre is on the perpendicular
/// bisector. A half chord longer than one sets the corrected radii and
/// puts the centre exactly at the midpoint (SVG implementation notes F.6).
fn arc_centre(a: DVec2, b: DVec2, radii: DVec2, angle: f64, left: bool) -> (DVec2, DVec2) {
    let rotation = DMat2::from_angle(angle);
    let mid = (a + b) * 0.5;
    let half = (rotation.transpose() * ((a - b) * 0.5)) / radii;
    let length = half.x.hypot(half.y);
    if length >= 1.0 {
        return (mid, radii * length);
    }
    let height = (1.0 - length * length).sqrt();
    let offset = half.perp() / length * if left { height } else { -height };
    (mid + rotation * (radii * offset), radii)
}
