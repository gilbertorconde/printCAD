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
/// groove (the tooth space) between flanks `form.flank_deg` apart (the far
/// one leaning `form.far_flank_deg` of it, when given), its floor an
/// eighth of a pitch wide (half the flat the flanks leave, where they
/// leave no more than an eighth; as wide as `form.root_radius`'s arcs
/// reach, where they reach further), rounded into the flanks by those
/// arcs, and `form.depth` from the face, run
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
    let taper = form.taper;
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
    cut(model, base, &face, form, span, !near_low)
}

pub(crate) fn bores(
    model: &mut Model,
    base: &Shape,
    mouths: &[[f64; 3]],
    into: [f64; 3],
    radius: f64,
    slope: f64,
    form: &FaceThread,
) -> Result<Shape, String> {
    let mut solid = base.clone();
    for &mouth in mouths {
        let (face, entry, span, far) =
            crate::probe::drilled_wall(model, &solid, mouth, into, radius, slope, form.length)?;
        let mut local = *form;
        local.length = form.length.map(|end| end - entry);
        solid = cut(model, &solid, &face, &local, span, far)?;
    }
    Ok(solid)
}

fn cut(
    model: &mut Model,
    base: &Shape,
    face: &Shape,
    form: &FaceThread,
    span: f64,
    far: bool,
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
        taper: _,
        far_flank_deg,
        root_radius,
        crest_radius,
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
    if !(root_radius >= 0.0 && root_radius.is_finite()) {
        return Err("the thread's root radius must not be negative".into());
    }
    if !(crest_radius >= 0.0 && crest_radius.is_finite()) {
        return Err("the thread's crest radius must not be negative".into());
    }
    let (near_lean, far_lean) = match far_flank_deg {
        None => (flank_deg * 0.5, flank_deg * 0.5),
        Some(far) => {
            let near = flank_deg - far;
            if !((0.0..90.0).contains(&far) && (0.0..90.0).contains(&near)) {
                return Err(format!(
                    "a far flank leaning {far:.1}° leaves the other leaning {near:.1}° of the \
                     {flank_deg:.1}° between them: each leans from 0° up to a right angle"
                ));
            }
            (near, far)
        }
    };
    let (flank_angle, far_flank_angle) = (near_lean.to_radians(), far_lean.to_radians());
    let flats = pitch - depth * (flank_angle.tan() + far_flank_angle.tan());
    // An eighth of a pitch, or half the flat the flanks leave where that
    // takes all of it.
    let narrow = if flats - pitch / 8.0 > 1e-6 * pitch {
        pitch / 8.0
    } else {
        flats * 0.5
    };
    // Each root arc reaches `r cos(a) / (1 + sin(a))` along the floor from
    // the corner of a flank leaning `a`; the floor holds both.
    let reach = |lean: f64| root_radius * lean.cos() / (1.0 + lean.sin());
    let root = narrow.max(reach(flank_angle) + reach(far_flank_angle));
    let crest = flats - root;
    if crest <= 1e-6 * pitch {
        return Err(if root > narrow {
            format!(
                "a root radius of {root_radius:.3} mm takes the whole of the flat the thread's \
                 flanks leave between turns {pitch:.3} mm apart"
            )
        } else {
            format!(
                "the thread's flanks, {depth:.3} mm deep and {flank_deg:.1}° apart, leave no land \
                 between turns {pitch:.3} mm apart"
            )
        });
    }
    // Each arc meets its flank `reach cos(a)` above the floor, below the
    // face.
    let arc_top = (reach(flank_angle) * flank_angle.cos())
        .max(reach(far_flank_angle) * far_flank_angle.cos());
    if arc_top >= depth {
        return Err(format!(
            "a root radius of {root_radius:.3} mm rises past the face of a groove {depth:.3} mm deep"
        ));
    }

    let run = length.filter(|l| *l < span);
    let kernel_form = ThreadForm {
        pitch,
        depth,
        flank_angle,
        far_flank_angle: far_flank_deg.map(|_| far_flank_angle),
        crest,
        root,
        root_radius,
        crest_radius,
        left_handed,
        starts: 1,
        length: run,
        // The kernel's far end is the one the face's axis points to.
        from_far_end: far ^ from_far_end,
        run_out: run_out.min(run.unwrap_or(span)),
        chamfer,
    };
    let built = make_thread(model, base, face, &kernel_form, tol())
        .map_err(|e| format!("cutting the thread failed: {e}"))?;
    crate::naming::record(&built.history);
    Ok(built.shape)
}
