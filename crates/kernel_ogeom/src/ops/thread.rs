//! A thread cut into a cylindrical or conical face of the solid by the
//! kernel's `make_thread`: the face's end it starts from, its length and its
//! form read from the feature. On a cone the thread is tapered, its floor
//! running parallel to the cone.

use kernel_api::{FaceProbe, FaceThread, ThreadTaper};
use ogeom::offset::{ThreadForm, make_thread};
use ogeom::topo::{Model, Shape};

use super::tol;
use crate::convert::point;

/// `base` with the thread a [`kernel_api::SolidOp::Thread`] cuts: the
/// groove (the tooth space) between flanks `form.flank_deg` apart, its
/// floor an eighth of a pitch wide (half the flat the flanks leave, where
/// they leave no more than an eighth) and
/// `form.depth` from the face, run
/// from the face's end nearer where it was picked (the other with
/// `from_far_end`) for `form.length` (the face's whole length when none,
/// or when longer), shallowing out over `run_out`, with a 45° chamfer at
/// the starting end when asked. On a cone the thread tapers with it; a
/// form made for one kind of face (`form.taper`) refuses the other.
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
        taper,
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
    let flank_angle = (flank_deg * 0.5).to_radians();
    let flats = pitch - 2.0 * depth * flank_angle.tan();
    // An eighth of a pitch, or half the flat the flanks leave where that
    // takes all of it.
    let root = if flats - pitch / 8.0 > 1e-6 * pitch {
        pitch / 8.0
    } else {
        flats * 0.5
    };
    let crest = flats - root;
    if crest <= 1e-6 * pitch {
        return Err(format!(
            "the thread's flanks, {depth:.3} mm deep and {flank_deg:.1}° apart, leave no land \
             between turns {pitch:.3} mm apart"
        ));
    }

    let face = crate::probe::face_for(model, base, probe, crate::probe::Reach::Pick)?;
    let (on_face, _) = crate::probe::outward_at(model, &face, point(probe.point))?;
    let (axis, cone) = match crate::probe::round_of(model, &face) {
        Some(crate::probe::Round::Cylinder { axis, .. }) => (axis, false),
        Some(crate::probe::Round::Cone { axis, .. }) => (axis, true),
        None => {
            return Err(
                "a thread goes on a cylindrical or conical face: pick a shaft's, a \
                        bore's or a taper's round face"
                    .into(),
            );
        }
    };
    match (taper, cone) {
        (ThreadTaper::Tapered, false) => {
            return Err("a tapered thread goes on a conical face, not a cylindrical one".into());
        }
        (ThreadTaper::Straight, true) => {
            return Err(
                "a straight thread goes on a cylindrical face, not a conical one: a taper \
                 takes a tapered standard"
                    .into(),
            );
        }
        _ => {}
    }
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
        far_flank_angle: None,
        crest,
        root,
        root_radius: 0.0,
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
