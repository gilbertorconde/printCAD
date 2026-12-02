//! A thread cut into a cylindrical face of the solid by the kernel's
//! `make_thread`: the face's end it starts from, its length and its form
//! read from the feature.

use kernel_api::{FaceProbe, FaceThread};
use ogeom::geom::SurfaceGeometry;
use ogeom::math::Axis;
use ogeom::offset::{ThreadForm, make_thread};
use ogeom::topo::{Model, NodeData, Shape};

use super::tol;
use crate::convert::point;

/// `base` with the thread a [`kernel_api::SolidOp::Thread`] cuts: the
/// groove (the tooth space) between flanks `form.flank_deg` apart, its
/// floor an eighth of a pitch wide and `form.depth` from the face, run
/// from the face's end nearer where it was picked (the other with
/// `from_far_end`) for `form.length` (the face's whole length when none,
/// or when longer), shallowing out over `run_out`, with a 45° chamfer at
/// the starting end when asked.
pub fn threaded(
    model: &mut Model,
    base: &Shape,
    probe: &FaceProbe,
    form: &FaceThread,
) -> Result<Shape, String> {
    let FaceThread {
        pitch,
        depth,
        flank_deg,
        length,
        from_far_end,
        left_handed,
        chamfer,
        run_out,
    } = *form;
    if !(pitch > 0.0 && pitch.is_finite()) {
        return Err("the thread's pitch must be more than zero".into());
    }
    if !(depth > 0.0 && depth.is_finite()) {
        return Err("the thread's depth must be more than zero".into());
    }
    if !(flank_deg > 0.0 && flank_deg < 180.0) {
        return Err("the angle between the thread's flanks must lie between 0° and 180°".into());
    }
    if length.is_some_and(|l| l.is_nan() || l <= 0.0) {
        return Err("the thread's length must be more than zero".into());
    }
    if run_out.is_nan() || run_out < 0.0 {
        return Err("the thread's run-out must not be negative".into());
    }
    let root = pitch / 8.0;
    let flank_angle = (flank_deg * 0.5).to_radians();
    let crest = pitch - root - 2.0 * depth * flank_angle.tan();
    if crest <= 1e-6 * pitch {
        return Err(format!(
            "the thread's flanks, {depth:.3} mm deep and {flank_deg:.1}° apart, leave no land \
             between turns {pitch:.3} mm apart"
        ));
    }

    let face = crate::probe::face_for(model, base, probe, crate::probe::Reach::Pick)?;
    let (on_face, _) = crate::probe::outward_at(model, &face, point(probe.point))?;
    let axis = cylinder_axis(model, &face)?;
    let (low, high) = ogeom::algo::extent_along(model, &face, axis, tol())
        .map_err(|e| format!("measuring the face's length failed: {e}"))?;
    let span = high - low;
    if span <= tol().confusion() {
        return Err("the face has no length along its axis".into());
    }
    let picked = (on_face - axis.location).dot(axis.direction.vector());
    let near_low = (picked - low).abs() <= (high - picked).abs();
    let run = length.filter(|l| *l < span);
    let kernel_form = ThreadForm {
        pitch,
        depth,
        flank_angle,
        crest,
        root,
        left_handed,
        starts: 1,
        length: run,
        // The kernel's far end is the one the face's axis points to.
        from_far_end: near_low == from_far_end,
        run_out: run_out.min(run.unwrap_or(span)),
        chamfer,
    };
    let built = make_thread(model, base, &face, &kernel_form, tol())
        .map_err(|e| format!("cutting the thread failed: {e}"))?;
    crate::naming::record(&built.history);
    Ok(built.shape)
}

/// The axis of a cylindrical face, placed.
fn cylinder_axis(model: &Model, face: &Shape) -> Result<Axis, String> {
    let Some(NodeData::Face(data)) = model.node(face).map(|n| n.data()) else {
        return Err("the face holds no face data".into());
    };
    let mut surface = model.geometry().surface(data.surface);
    let cylinder = loop {
        match surface {
            Some(SurfaceGeometry::Cylinder(c)) => break c.cylinder(),
            Some(SurfaceGeometry::Trimmed(t)) => surface = Some(t.basis()),
            _ => {
                return Err(
                    "a thread goes on a cylindrical face: pick a shaft's or a bore's round face"
                        .into(),
                );
            }
        }
    };
    let placement = face.transform(model.datums()).map_err(|e| e.to_string())?;
    let frame = cylinder.frame();
    Ok(Axis {
        location: placement.apply(frame.origin()),
        direction: placement
            .apply_direction(frame.z(), tol())
            .map_err(|e| e.to_string())?,
    })
}
