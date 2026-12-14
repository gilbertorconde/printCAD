//! A rib: a web grown from an open chain of a sketch's lines and arcs
//! until it meets the solid, built whole by the kernel's rib
//! (`make_rib_with_web`), in the plane or along its normal. The chain's
//! segments and the kernel's record of what each grew are kept for the
//! web's names (`naming::record_curve`, `naming::record_tool`).

use kernel_api::{Profile, ProfileSegment, RibForm, RibSide};
use ogeom::topo::{Model, Shape};

use super::tol;
use crate::convert;

type V2 = [f64; 2];

/// The chain's first and last points, refusing anything but lines and arcs.
fn ends(segments: &[ProfileSegment]) -> Result<(V2, V2), String> {
    let mut points = Vec::with_capacity(segments.len() * 2);
    for segment in segments {
        match *segment {
            ProfileSegment::Line { start, end } | ProfileSegment::Arc { start, end, .. } => {
                points.push(start);
                points.push(end);
            }
            _ => return Err("a rib's sketch may hold only lines and arcs".into()),
        }
    }
    match (points.first(), points.last()) {
        (Some(&first), Some(&last)) => Ok((first, last)),
        _ => Err("the rib's sketch has no curves".into()),
    }
}

/// The tool a [`kernel_api::SolidOp::Rib`] fuses onto `base`: the web on
/// every side of the chain where the solid bounds it.
pub fn tool(
    model: &mut Model,
    base: &Shape,
    profile: &Profile,
    form: &RibForm,
) -> Result<Shape, String> {
    let thickness = form.thickness;
    if !(thickness > 0.0 && thickness.is_finite()) {
        return Err("the rib's thickness must be more than zero".into());
    }
    let [wire_in] = profile.wires.as_slice() else {
        return Err("a rib grows from one chain of lines and arcs".into());
    };
    let (s0, e1) = ends(&wire_in.segments)?;
    if (s0[0] - e1[0]).hypot(s0[1] - e1[1]) < 1e-9 {
        return Err("a rib grows from an open line or chain: its sketch closes on itself".into());
    }
    let plane = profile.plane;
    // Where the thickness lies: its signed offsets from the chain, along
    // the plane's normal in the plane and to the chain's left along it.
    let (near_side, far_side) = match form.side {
        RibSide::Both => (thickness * 0.5, -thickness * 0.5),
        RibSide::Front => (thickness, 0.0),
        RibSide::Back => (0.0, -thickness),
    };
    let sides = if form.along_normal {
        // The kernel's left is about the plane's normal, the sketch's about
        // its own axes, which a mirrored plane turns the other way.
        let (x, y, n) = (plane.x_axis, plane.y_axis, plane.normal);
        let turn = [
            x[1] * y[2] - x[2] * y[1],
            x[2] * y[0] - x[0] * y[2],
            x[0] * y[1] - x[1] * y[0],
        ];
        if turn[0] * n[0] + turn[1] * n[1] + turn[2] * n[2] < 0.0 {
            (-far_side, near_side)
        } else {
            (near_side, -far_side)
        }
    } else {
        (near_side, -far_side)
    };
    let kernel_plane = convert::plane_of(&plane).map_err(|e| format!("the rib's plane: {e}"))?;
    let built = crate::profile::build_wire_edges(model, &plane, wire_in, false)?;
    crate::naming::record_curve(&built.edges, crate::naming::wire_names(&plane, wire_in));
    let rib = ogeom::offset::make_rib_with_web(
        model,
        base,
        &built.wire,
        kernel_plane,
        sides,
        form.along_normal,
        tol(),
    )
    .map_err(|e| format!("growing the rib failed: {e}"))?;
    crate::naming::record_tool(&rib.web_history);
    Ok(rib.web)
}
