//! Threads cut into a cylindrical or conical face, measured against the
//! volume their groove's section takes turned round the face's axis.

#[cfg(feature = "heavy-tests")]
use std::f64::consts::TAU;

use kernel_api::{FaceProbe, FaceThread, PrimitiveKind, SolidOp, ThreadTaper};

use super::common::{primitive, primitive_feature, try_chain};

#[cfg(feature = "heavy-tests")]
use std::f64::consts::PI;

#[cfg(feature = "heavy-tests")]
use kernel_api::{BooleanOp, Placement};

#[cfg(feature = "heavy-tests")]
use super::common::{chain, is_sound, volume};

/// A shaft `radius` across and `height` tall on the XY plane, its axis Z.
#[cfg(feature = "heavy-tests")]
fn shaft(radius: f64, height: f64) -> SolidOp {
    primitive(PrimitiveKind::Cylinder {
        radius,
        height,
        angle_deg: 360.0,
    })
}

/// A point of the side of a shaft or bore of `radius` about Z at height
/// `z`, facing out of the material.
#[cfg(feature = "heavy-tests")]
fn side_at(radius: f64, z: f64, external: bool) -> FaceProbe {
    FaceProbe {
        point: [radius, 0.0, z],
        normal: if external {
            [1.0, 0.0, 0.0]
        } else {
            [-1.0, 0.0, 0.0]
        },
        name: 0,
    }
}

/// A frustum about Z on the XY plane, `r1` round at its foot and `r2` at
/// its top, `height` tall, made as `op`.
fn frustum(r1: f64, r2: f64, height: f64, op: kernel_api::BooleanOp) -> SolidOp {
    SolidOp::Primitive {
        kind: PrimitiveKind::Cone {
            radius1: r1,
            radius2: r2,
            height,
            angle_deg: 360.0,
        },
        placement: kernel_api::Placement::default(),
        op,
    }
}

/// A point of the wall of a frustum from `r1` at its foot to `r2` at
/// `height`, at height `z`, facing out of the material: away from the
/// axis on a taper shaft, toward it in a taper bore.
fn cone_side_at(r1: f64, r2: f64, height: f64, z: f64, external: bool) -> FaceProbe {
    let slope = (r2 - r1) / height;
    let side = if external { 1.0 } else { -1.0 };
    let len = slope.hypot(1.0);
    FaceProbe {
        point: [r1 + slope * z, 0.0, z],
        normal: [side / len, 0.0, -side * slope / len],
        name: 0,
    }
}

/// An ISO metric thread of `pitch`: the groove 5/8 of the fundamental
/// triangle deep, 60° between its flanks.
fn metric(pitch: f64) -> FaceThread {
    FaceThread {
        pitch,
        depth: 1.082_532 * pitch * 0.5,
        flank_deg: 60.0,
        ..Default::default()
    }
}

/// What a thread's groove takes out of the material over `length` of its
/// face: each axial section of it, an annulus between the face (`radius`)
/// and the groove's root, takes the groove's share of that annulus turned
/// once a pitch, so the volume is the groove's section in the material
/// turned round the axis, once per pitch of length.
///
/// The section: flanks leaning half of `flank_deg` each (the far one
/// `far_flank_deg` of it, when given) and a floor a pitch's eighth wide,
/// or half the flat the flanks leave where they leave less than a quarter
/// pitch for the two flats, widened to hold the root arcs. Each arc of
/// `root_radius` is tangent to the floor and to a flank leaning `a`, so it
/// touches the floor `r tan(45° - a/2)` from the corner and fills the
/// corner below the circle there.
#[cfg(feature = "heavy-tests")]
fn groove_volume(radius: f64, form: &FaceThread, external: bool, length: f64) -> f64 {
    let (p, h, r) = (form.pitch, form.depth, form.root_radius);
    let far = form.far_flank_deg.unwrap_or(form.flank_deg * 0.5);
    let (near, far) = ((form.flank_deg - far).to_radians(), far.to_radians());
    let (tan_near, tan_far) = (near.tan(), far.tan());
    let flats = p - h * (tan_near + tan_far);
    let touch = |a: f64| r * (PI / 4.0 - a / 2.0).tan();
    let (touch_near, touch_far) = (touch(near), touch(far));
    let floor = (p / 8.0).min(flats / 2.0).max(touch_near + touch_far);
    // The groove's width `y` above its floor: between the flanks, less
    // what each corner's arc fills. An arc's centre stands `r` above the
    // floor, so it meets a flank leaning `a` `r (1 - sin a)` up, and below
    // that the arc bounds the groove.
    let width = |y: f64| {
        let chord = (r * r - (r - y) * (r - y)).max(0.0).sqrt();
        let left = if y < r * (1.0 - near.sin()) {
            touch_near - chord
        } else {
            -y * tan_near
        };
        let right = if y < r * (1.0 - far.sin()) {
            floor - touch_far + chord
        } else {
            floor + y * tan_far
        };
        right - left
    };
    // ∫ 2πρ · width dρ between the root and the face.
    let steps = 4000;
    let dy = h / steps as f64;
    let turned: f64 = (0..steps)
        .map(|i| {
            let y = (i as f64 + 0.5) * dy;
            let rho = if external {
                radius - h + y
            } else {
                radius + h - y
            };
            TAU * rho * width(y) * dy
        })
        .sum();
    turned * length / p
}

fn thread(face: FaceProbe, form: FaceThread) -> SolidOp {
    SolidOp::Thread { face, form }
}

/// A thread wants a cylindrical face: on a box's face it fails, saying
/// so.
#[test]
fn a_thread_on_a_flat_face_fails_on_its_op() {
    let block = primitive(PrimitiveKind::Box {
        length: 10.0,
        width: 10.0,
        height: 10.0,
    });
    let face = FaceProbe {
        point: [10.0, 5.0, 5.0],
        normal: [1.0, 0.0, 0.0],
        name: 0,
    };
    let err = try_chain(&[block, thread(face, metric(1.0))]).unwrap_err();
    assert_eq!(err.op_index, 1);
    assert!(err.message.contains("cylindrical"), "{}", err.message);
}

/// A form made for one kind of round face refuses the other, naming the
/// face it goes on: a tapered standard's a cone, a straight one's a
/// cylinder.
#[test]
fn a_thread_form_refuses_the_other_kind_of_round_face() {
    use kernel_api::BooleanOp;
    let cylinder = primitive(PrimitiveKind::Cylinder {
        radius: 5.0,
        height: 4.0,
        angle_deg: 360.0,
    });
    let on_cylinder = FaceProbe {
        point: [5.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
        name: 0,
    };
    let tapered = FaceThread {
        taper: ThreadTaper::Tapered,
        ..metric(1.0)
    };
    let err = try_chain(&[cylinder, thread(on_cylinder, tapered)]).unwrap_err();
    assert_eq!(err.op_index, 1);
    assert!(
        err.message.contains("goes on a conical face"),
        "{}",
        err.message
    );

    let (r1, r2, h) = (5.0, 5.0 - 4.0 / 32.0, 4.0);
    let straight = FaceThread {
        taper: ThreadTaper::Straight,
        ..metric(1.0)
    };
    let err = try_chain(&[
        frustum(r1, r2, h, BooleanOp::NewSolid),
        thread(cone_side_at(r1, r2, h, 1.0, true), straight),
    ])
    .unwrap_err();
    assert_eq!(err.op_index, 1);
    assert!(
        err.message.contains("goes on a cylindrical face"),
        "{}",
        err.message
    );
}

/// A Thread feature on the side of a shaft of `radius` about Z, picked at
/// height 1, cut to `size` of ISO metric coarse.
fn thread_feature(radius: f32, size: &str, cosmetic: bool) -> wb_design::DesignFeature {
    wb_design::DesignFeature::Thread {
        face: wb_design::FacePick {
            point: [radius, 0.0, 1.0],
            normal: [1.0, 0.0, 0.0],
            name: 0,
        },
        thread: Some(wb_design::ThreadSpec::new(
            wb_design::ThreadStandard::IsoMetricCoarse,
            size,
        )),
        pitch: 1.0,
        depth: 0.5,
        length: 10.0,
        full_length: true,
        from_far_end: false,
        left_handed: false,
        chamfer: false,
        run_out: false,
        cosmetic,
        refine: false,
        boolean_tolerance: None,
    }
}

/// A cosmetic thread repeated with its shaft by a pattern is called out
/// on each copy, as a cosmetic hole's copies are; a copy the pattern
/// skips is not.
#[test]
fn a_patterned_cosmetic_thread_is_called_out_on_every_copy() {
    use super::common::{Features, registry, settle_as_host};
    use core_document::Document;
    let (r, h) = (3.0, 4.0);
    let registry = registry();
    let mut doc = Document::new("t");
    let body = doc.create_body(Some("Bolts".into()));
    let shaft = doc.add_in(
        body,
        "Shaft",
        primitive_feature(
            PrimitiveKind::Cylinder {
                radius: r,
                height: h,
                angle_deg: 360.0,
            },
            [0.0; 3],
        ),
    );
    let thread = doc.add_in(body, "Thread", thread_feature(r as f32, "M6", true));
    let pattern = |skipped: Vec<u32>| wb_design::DesignFeature::LinearPattern {
        originals: vec![shaft, thread],
        axis: wb_design::PatternAxis::X,
        length: 20.0,
        occurrences: 3,
        spacing_mode: false,
        reversed: false,
        refine: false,
        boolean_tolerance: None,
        spacings: Vec::new(),
        skipped,
    };
    let copies = doc.add_in(body, "Pattern", pattern(Vec::new()));
    settle_as_host(&registry, &mut doc);
    let mut mouths: Vec<f64> = doc
        .derived()
        .cosmetic_threads()
        .iter()
        .map(|c| {
            assert_eq!(c.designation, "M6");
            assert!((c.radius - r).abs() < 1e-3, "{}", c.radius);
            c.mouth[0]
        })
        .collect();
    mouths.sort_by(f64::total_cmp);
    assert_eq!(mouths.len(), 3, "{mouths:?}");
    assert!((mouths[1] - 10.0).abs() < 1e-3 && (mouths[2] - 20.0).abs() < 1e-3);

    doc.set_feature(copies, pattern(vec![2]));
    doc.mark_feature_dirty(copies);
    settle_as_host(&registry, &mut doc);
    assert_eq!(
        doc.derived().cosmetic_threads().len(),
        2,
        "the skipped copy has none"
    );
}

/// A cosmetic thread the whole length of a shaft whose top a round bar
/// lying across it cuts away runs exactly to the highest point the cut
/// leaves on the shaft's side, 7 mm up, which lies between the display
/// mesh's points, so the mesh falls short of it.
#[test]
fn a_cosmetic_thread_runs_its_round_face_s_exact_length() {
    use super::common::{Features, registry, settle_as_host};
    use core_document::Document;
    let registry = registry();
    let mut doc = Document::new("t");
    let body = doc.create_body(Some("Shaft".into()));
    doc.add_in(
        body,
        "Shaft",
        primitive_feature(
            PrimitiveKind::Cylinder {
                radius: 3.0,
                height: 10.0,
                angle_deg: 360.0,
            },
            [0.0; 3],
        ),
    );
    // A bar 5 mm round along a level line 11 mm up, turned 1 rad off X:
    // the shaft's side keeps 11 - sqrt(25 - w^2) of height where it lies
    // w across the bar, highest at w = 3, 1 rad round from the seam's
    // quarter turns.
    let along = [1.0f64.cos(), 1.0f64.sin(), 0.0];
    let mut bar = primitive_feature(
        PrimitiveKind::Cylinder {
            radius: 5.0,
            height: 40.0,
            angle_deg: 360.0,
        },
        [-20.0 * along[0], -20.0 * along[1], 11.0],
    );
    if let wb_design::DesignFeature::Primitive {
        placement,
        subtractive,
        ..
    } = &mut bar
    {
        placement.x_axis = [0.0, 0.0, 1.0];
        placement.z_axis = along;
        *subtractive = true;
    }
    doc.add_in(body, "Bar", bar);
    let thread = doc.add_in(body, "Thread", thread_feature(3.0, "M6", true));
    wb_design::mark_all_design_features_dirty(&mut doc);
    settle_as_host(&registry, &mut doc);
    let lines = registry
        .feature_geometry(&doc, thread)
        .expect("the thread draws");
    let top = lines
        .mesh
        .positions
        .iter()
        .map(|p| f64::from(p[2]))
        .fold(f64::NEG_INFINITY, f64::max);
    assert!((top - 7.0).abs() < 1e-4, "the thread ends at {top}, not 7");
    let (mesh, _) = doc
        .derived()
        .local_geometry(body)
        .expect("the shaft is built");
    let drawn = mesh
        .positions
        .iter()
        .filter(|p| (f64::from(p[0]).hypot(f64::from(p[1])) - 3.0).abs() < 1e-3)
        .map(|p| f64::from(p[2]))
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(drawn < 7.0 - 1e-4, "the mesh's side reaches {drawn}");
}

/// A root radius whose arcs take the whole flat the flanks leave between
/// turns fails on the thread's op, naming the radius; one that fits
/// builds.
#[test]
fn a_root_radius_wider_than_the_flat_fails_naming_it() {
    let shaft = primitive(PrimitiveKind::Cylinder {
        radius: 3.0,
        height: 2.0,
        angle_deg: 360.0,
    });
    let side = FaceProbe {
        point: [3.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
        name: 0,
    };
    // The 60° flanks of a metric thread 1 mm apart leave 0.375 mm of
    // flats; arcs of 0.6 mm reach 2 · 0.6 · tan 30° ≈ 0.69 mm.
    let wide = FaceThread {
        root_radius: 0.6,
        ..metric(1.0)
    };
    let err = try_chain(&[shaft, thread(side, wide)]).unwrap_err();
    assert_eq!(err.op_index, 1);
    assert!(
        err.message
            .contains("a root radius of 0.600 mm takes the whole of the flat"),
        "{}",
        err.message
    );
}

/// A cosmetic NPT thread on a taper shaft draws a helix whose radius
/// follows the cone just off it, the cone's whole length, and the
/// document calls it out by its size at the end it was picked nearer.
#[test]
fn a_cosmetic_thread_on_a_cone_follows_it_and_is_called_out() {
    use super::common::{Features, registry, settle_as_host};
    use core_document::Document;
    // A 1:16 taper on the diameter, narrowing upward.
    let (r1, h) = (6.8, 10.0);
    let r2 = r1 - h / 32.0;
    let registry = registry();
    let mut doc = Document::new("t");
    let body = doc.create_body(Some("Plug".into()));
    doc.add_in(
        body,
        "Taper",
        primitive_feature(
            PrimitiveKind::Cone {
                radius1: r1,
                radius2: r2,
                height: h,
                angle_deg: 360.0,
            },
            [0.0; 3],
        ),
    );
    let side = cone_side_at(r1, r2, h, 1.0, true);
    let mut feature = thread_feature(r1 as f32, "M6", true);
    if let wb_design::DesignFeature::Thread { face, thread, .. } = &mut feature {
        face.point = side.point.map(|c| c as f32);
        face.normal = side.normal.map(|c| c as f32);
        *thread = Some(wb_design::ThreadSpec::new(
            wb_design::ThreadStandard::Npt,
            "1/4",
        ));
    }
    let thread = doc.add_in(body, "Thread", feature);
    settle_as_host(&registry, &mut doc);

    let cone = |z: f64| r1 + (r2 - r1) * z / h;
    let lines = registry
        .feature_geometry(&doc, thread)
        .expect("the thread draws");
    assert!(
        lines.mesh.positions.len() > 100,
        "{} points",
        lines.mesh.positions.len()
    );
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in &lines.mesh.positions {
        let p = p.map(f64::from);
        let off = p[0].hypot(p[1]) - cone(p[2]);
        // Drawn 1 % and 0.02 mm out, so the face does not hide it; the
        // f32 points add a few micrometres.
        let want = cone(p[2]) * 0.01 + 0.02;
        assert!(
            (off - want).abs() < 1e-4,
            "at z = {}: {off} off the cone, not {want}",
            p[2]
        );
        (low, high) = (low.min(p[2]), high.max(p[2]));
    }
    assert!(
        low.abs() < 1e-4 && (high - h).abs() < 1e-4,
        "runs {low} to {high}"
    );

    let callouts = doc.derived().cosmetic_threads();
    assert_eq!(callouts.len(), 1, "{callouts:?}");
    let callout = &callouts[0];
    assert_eq!(callout.designation, "1/4 NPT");
    assert!((callout.radius - r1).abs() < 1e-3, "{}", callout.radius);
    assert!(
        callout.mouth.iter().all(|c| c.abs() < 1e-3) && (callout.axis[2] - 1.0).abs() < 1e-6,
        "at the wide end, into the taper: {callout:?}"
    );
}

/// Threads cut along their whole length (many turns, long builds): run
/// with the package's `heavy-tests` feature (`node scripts/test-budget.mjs --heavy`).
#[cfg(feature = "heavy-tests")]
mod heavy {
    use super::*;

    /// An M6 thread down the whole of a 3 mm shaft takes the groove's share
    /// of the ring between the major and minor diameters, its length's worth.
    #[test]
    fn an_external_thread_takes_its_groove_out_of_the_shaft() {
        let (r, h) = (3.0, 4.0);
        let form = metric(1.0);
        let built = chain(&[shaft(r, h), thread(side_at(r, 1.0, true), form)]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = PI * r * r * h - volume(&built.brep_blob);
        let want = groove_volume(r, &form, true, h);
        assert!(
            (removed - want).abs() < want * 0.01,
            "removed {removed}, the groove's {want}"
        );
        let ring = PI * (r * r - (r - form.depth).powi(2)) * h;
        assert!(
            removed < ring * 0.7 && removed > ring * 0.3,
            "{removed} of {ring}"
        );
    }

    /// A bore through a block threaded its whole length takes the internal
    /// groove's share of the ring out past the bore.
    #[test]
    fn an_internal_thread_cuts_out_into_a_bore() {
        let (r, h) = (2.5, 4.0);
        let block = SolidOp::Primitive {
            kind: PrimitiveKind::Box {
                length: 12.0,
                width: 12.0,
                height: h,
            },
            placement: Placement {
                origin: [-6.0, -6.0, 0.0],
                ..Placement::default()
            },
            op: BooleanOp::NewSolid,
        };
        let bore = SolidOp::Primitive {
            kind: PrimitiveKind::Cylinder {
                radius: r,
                height: h,
                angle_deg: 360.0,
            },
            placement: Placement::default(),
            op: BooleanOp::Cut,
        };
        let form = metric(1.0);
        let drilled = volume(&chain(&[block.clone(), bore.clone()]).brep_blob);
        let built = chain(&[block, bore, thread(side_at(r, 1.0, false), form)]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = drilled - volume(&built.brep_blob);
        let want = groove_volume(r, &form, false, h);
        assert!(
            (removed - want).abs() < want * 0.01,
            "removed {removed}, the groove's {want}"
        );
    }

    /// A BSP taper thread (55°, 0.640 P deep, 14 per inch) down the whole
    /// of a taper shaft narrowing 1 in 16 on the diameter takes its groove
    /// turned round the cone. The section is the form's square to the
    /// axis all along, and the groove's volume grows linearly with the
    /// radius, so the groove at the frustum's mean radius is its whole
    /// volume; the 2 % leaves room for the taper's ends, which a
    /// cylinder's tests hold to 1 %, and is far below the whole groove an
    /// uncut cone would miss.
    #[test]
    fn an_external_thread_tapers_with_a_cone() {
        let (r1, h) = (10.5, 4.0);
        let r2 = r1 - h / 32.0;
        let pitch = 25.4 / 14.0;
        let form = FaceThread {
            pitch,
            depth: 0.640_327 * pitch,
            flank_deg: 55.0,
            taper: ThreadTaper::Tapered,
            ..Default::default()
        };
        let uncut = PI * h / 3.0 * (r1 * r1 + r1 * r2 + r2 * r2);
        let built = chain(&[
            frustum(r1, r2, h, BooleanOp::NewSolid),
            thread(cone_side_at(r1, r2, h, 1.0, true), form),
        ]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = uncut - volume(&built.brep_blob);
        let want = groove_volume((r1 + r2) * 0.5, &form, true, h);
        assert!(
            (removed - want).abs() < want * 0.02,
            "removed {removed}, the groove's {want}"
        );
    }

    /// An NPT thread (60°, 0.8 P deep, 18 per inch) down a taper bore
    /// widening 1 in 16 on the diameter takes the internal groove turned
    /// round the cone, by the same mean-radius measure as the shaft's. Its
    /// flanks leave less than a quarter pitch of flats, so the floor and
    /// the land are as wide as each other.
    #[test]
    fn an_internal_thread_tapers_with_a_conical_bore() {
        let (r1, h) = (8.0, 4.0);
        let r2 = r1 + h / 32.0;
        let pitch = 25.4 / 18.0;
        let form = FaceThread {
            pitch,
            depth: 0.8 * pitch,
            flank_deg: 60.0,
            taper: ThreadTaper::Tapered,
            ..Default::default()
        };
        let block = SolidOp::Primitive {
            kind: PrimitiveKind::Box {
                length: 30.0,
                width: 30.0,
                height: h,
            },
            placement: Placement {
                origin: [-15.0, -15.0, 0.0],
                ..Placement::default()
            },
            op: BooleanOp::NewSolid,
        };
        let bore = frustum(r1, r2, h, BooleanOp::Cut);
        let drilled = volume(&chain(&[block.clone(), bore.clone()]).brep_blob);
        let built = chain(&[
            block,
            bore,
            thread(cone_side_at(r1, r2, h, 1.0, false), form),
        ]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = drilled - volume(&built.brep_blob);
        let want = groove_volume((r1 + r2) * 0.5, &form, false, h);
        assert!(
            (removed - want).abs() < want * 0.02,
            "removed {removed}, the groove's {want}"
        );
    }

    /// A Whitworth form (55°, 0.640327 P deep) rounds its root with one
    /// arc of 0.137329 P tangent to both flanks, which widens the floor to
    /// a sixth of a pitch: what the groove takes is the rounded section's
    /// turned volume, well apart from the sharp floor's.
    #[test]
    fn a_rounded_root_takes_the_rounded_section() {
        let (r, h) = (6.35, 4.0);
        let pitch = 25.4 / 20.0;
        let sharp = FaceThread {
            pitch,
            depth: 0.640_327 * pitch,
            flank_deg: 55.0,
            ..Default::default()
        };
        let form = FaceThread {
            root_radius: 0.137_329 * pitch,
            ..sharp
        };
        let built = chain(&[shaft(r, h), thread(side_at(r, 1.0, true), form)]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = PI * r * r * h - volume(&built.brep_blob);
        let want = groove_volume(r, &form, true, h);
        let flat = groove_volume(r, &sharp, true, h);
        assert!(
            (want - flat).abs() > want * 0.04,
            "the two sections differ: {want} and {flat}"
        );
        assert!(
            (removed - want).abs() < want * 0.01,
            "removed {removed}, the rounded groove's {want}"
        );
    }

    /// A 20 TPI groove of the Whitworth section 2 mm long with its root
    /// rounded, and its land rounded into the flanks by arcs `crest` pitches across:
    /// what the rounded crest takes beyond the sharp land's.
    fn crest_takes(crest: f64) -> f64 {
        let (r, h) = (6.35, 2.0);
        let pitch = 25.4 / 20.0;
        let root = FaceThread {
            pitch,
            depth: 0.640_327 * pitch,
            flank_deg: 55.0,
            root_radius: 0.137_329 * pitch,
            ..Default::default()
        };
        let removed = |form: FaceThread| {
            let built = chain(&[shaft(r, h), thread(side_at(r, 1.0, true), form)]);
            assert!(is_sound(&built.brep_blob), "a closed solid");
            PI * r * r * h - volume(&built.brep_blob)
        };
        let rounded = FaceThread {
            crest_radius: crest * pitch,
            ..root
        };
        removed(rounded) - removed(root)
    }

    /// Arcs rounding the land into the flanks take its corners off.
    #[test]
    fn a_rounded_crest_takes_the_lands_corners() {
        let taken = crest_takes(0.12);
        assert!(taken > 0.05, "{taken} mm³");
    }

    /// The full Whitworth section, its land rounded by the form's
    /// 0.137329 P as its root is: the crest's arcs meet in one arc across
    /// the land, tangent to the face.
    #[test]
    #[ignore = "kernel: make_thread fails when crest arcs take the whole land (ogeom-rs#1812)"]
    fn a_whitworth_crest_rounds_its_whole_land() {
        let taken = crest_takes(0.137_329);
        assert!(taken > 0.05, "{taken} mm³");
    }

    /// A BSP taper thread with its rounded root down a taper shaft: the
    /// arcs follow the cone, and the groove's volume is the rounded
    /// section's at the frustum's mean radius, within the taper's 2 %.
    #[test]
    fn a_rounded_root_tapers_with_a_cone() {
        let (r1, h) = (10.5, 4.0);
        let r2 = r1 - h / 32.0;
        let pitch = 25.4 / 14.0;
        let form = FaceThread {
            pitch,
            depth: 0.640_327 * pitch,
            flank_deg: 55.0,
            taper: ThreadTaper::Tapered,
            root_radius: 0.137_329 * pitch,
            ..Default::default()
        };
        let uncut = PI * h / 3.0 * (r1 * r1 + r1 * r2 + r2 * r2);
        let built = chain(&[
            frustum(r1, r2, h, BooleanOp::NewSolid),
            thread(cone_side_at(r1, r2, h, 1.0, true), form),
        ]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = uncut - volume(&built.brep_blob);
        let want = groove_volume((r1 + r2) * 0.5, &form, true, h);
        assert!(
            (removed - want).abs() < want * 0.02,
            "removed {removed}, the groove's {want}"
        );
    }

    /// A buttress form, its flanks leaning 7° and 45° (52° between them),
    /// 0.6 P deep: the groove takes its lopsided section's turned volume,
    /// apart from a symmetric 52° groove's of the same depth.
    #[test]
    fn a_buttress_form_leans_its_far_flank() {
        let (r, h, pitch) = (5.0, 4.0, 1.5);
        let symmetric = FaceThread {
            pitch,
            depth: 0.6 * pitch,
            flank_deg: 52.0,
            ..Default::default()
        };
        let form = FaceThread {
            far_flank_deg: Some(45.0),
            ..symmetric
        };
        let built = chain(&[shaft(r, h), thread(side_at(r, 1.0, true), form)]);
        assert!(is_sound(&built.brep_blob), "a closed solid");
        let removed = PI * r * r * h - volume(&built.brep_blob);
        let want = groove_volume(r, &form, true, h);
        let even = groove_volume(r, &symmetric, true, h);
        assert!(
            (want - even).abs() > want * 0.04,
            "the two sections differ: {want} and {even}"
        );
        assert!(
            (removed - want).abs() < want * 0.01,
            "removed {removed}, the buttress groove's {want}"
        );
    }

    /// A thread given a length stops there, from the end of the face nearer
    /// where it was picked, or from the other end when told.
    #[test]
    fn a_thread_runs_its_length_from_the_end_it_starts_at() {
        let (r, h) = (3.0, 6.0);
        let form = FaceThread {
            length: Some(2.0),
            ..metric(1.0)
        };
        let want = groove_volume(r, &form, true, 2.0);
        for (z, far, bottom) in [(1.0, false, true), (1.0, true, false), (5.0, false, false)] {
            let built = chain(&[
                shaft(r, h),
                thread(
                    side_at(r, z, true),
                    FaceThread {
                        from_far_end: far,
                        ..form
                    },
                ),
            ]);
            let removed = PI * r * r * h - volume(&built.brep_blob);
            assert!(
                (removed - want).abs() < want * 0.01,
                "picked at {z}, far {far}: removed {removed}, want {want}"
            );
            // The groove's root shows in the mesh within a millimetre of the
            // end the thread starts at, and not near the other.
            let root = (r - form.depth) as f32;
            let grooved_near = |z0: f32| {
                built.mesh.positions.iter().any(|p| {
                    let rho = p[0].hypot(p[1]);
                    (p[2] - z0).abs() < 1.0 && rho > root - 0.01 && rho < root + 0.2
                })
            };
            let (low_end, high_end) = (grooved_near(0.0), grooved_near(h as f32));
            assert!(
                low_end == bottom && high_end == !bottom,
                "picked at {z}, far {far}: the thread starts at the {} end",
                if bottom { "lower" } else { "upper" }
            );
        }
    }

    /// A right-hand thread climbs anticlockwise about its axis seen from the
    /// end it climbs toward, whichever end it starts from, and a left-hand
    /// one clockwise: the groove's root, at height z and angle θ, keeps
    /// 2πz/P − θ for a right hand (2πz/P + θ for a left) the same all along.
    #[test]
    fn a_thread_turns_the_hand_it_is_given() {
        let (r, h, p) = (3.0, 3.0, 1.0);
        for (far, left) in [(false, false), (true, false), (false, true)] {
            let form = FaceThread {
                from_far_end: far,
                left_handed: left,
                ..metric(p)
            };
            let built = chain(&[shaft(r, h), thread(side_at(r, 1.0, true), form)]);
            let root = r - form.depth;
            // How closely the root's points keep one phase, for each hand: one
            // when they all keep it, near none when they spread round.
            let kept = |sign: f64| {
                let (mut c, mut s, mut n) = (0.0, 0.0, 0.0);
                for q in &built.mesh.positions {
                    let q = q.map(f64::from);
                    if (q[0].hypot(q[1]) - root).abs() > 0.01 || q[2] < 0.2 || q[2] > h - 0.2 {
                        continue;
                    }
                    let phase = TAU * q[2] / p - sign * q[1].atan2(q[0]);
                    (c, s, n) = (c + phase.cos(), s + phase.sin(), n + 1.0);
                }
                assert!(n > 10.0, "the root shows");
                c.hypot(s) / n
            };
            let (right, left_kept) = (kept(1.0), kept(-1.0));
            let (wanted, other) = if left {
                (left_kept, right)
            } else {
                (right, left_kept)
            };
            assert!(
                wanted > 0.9 && other < 0.5,
                "far {far}, left {left}: right-hand phase kept {right}, left-hand {left_kept}"
            );
        }
    }

    /// A chamfer takes the starting end's corner off down to the root, and a
    /// run-out leaves the groove's last two pitches shallower: each takes
    /// some material and not the whole ring.
    #[test]
    fn a_chamfer_and_a_run_out_change_the_ends() {
        let (r, h) = (3.0, 4.0);
        let plain = metric(1.0);
        let cut = |form: FaceThread| {
            let built = chain(&[shaft(r, h), thread(side_at(r, 1.0, true), form)]);
            PI * r * r * h - volume(&built.brep_blob)
        };
        let base = cut(plain);
        let chamfered = cut(FaceThread {
            chamfer: true,
            ..plain
        });
        // The 45° cone takes what the groove left of the end's corner.
        let corner = PI * plain.depth * plain.depth * (r - plain.depth / 3.0);
        assert!(
            chamfered > base && chamfered < base + corner,
            "chamfered {chamfered}, plain {base}, the corner {corner}"
        );
        let run_out = cut(FaceThread {
            run_out: 2.0,
            ..plain
        });
        assert!(
            run_out < base && run_out > base * 0.6,
            "run out {run_out}, plain {base}"
        );
    }

    /// Through the Design bench as the app rebuilds it: an M6 Thread on a
    /// 6 mm shaft cuts the M6 groove; made cosmetic, it cuts nothing and the
    /// document calls out an M6 thread at the shaft's end.
    #[test]
    fn a_thread_feature_cuts_its_size_or_is_called_out() {
        use super::super::common::{Features, body_volume, registry, settle_as_host};
        use core_document::{Document, WorkbenchFeature};
        let (r, h) = (3.0, 4.0);
        let registry = registry();
        let mut doc = Document::new("t");
        let body = doc.create_body(Some("Bolt".into()));
        doc.add_in(
            body,
            "Shaft",
            primitive_feature(
                PrimitiveKind::Cylinder {
                    radius: r,
                    height: h,
                    angle_deg: 360.0,
                },
                [0.0; 3],
            ),
        );
        let thread = doc.add_in(body, "Thread", thread_feature(r as f32, "M6", false));
        settle_as_host(&registry, &mut doc);
        let error = doc.derived().error(thread);
        assert!(error.is_none(), "it builds: {error:?}");
        let removed = PI * r * r * h - body_volume(&doc, body);
        let want = groove_volume(r, &metric(1.0), true, h);
        assert!(
            (removed - want).abs() < want * 0.01,
            "removed {removed}, want {want}"
        );
        assert!(doc.derived().cosmetic_threads().is_empty());

        doc.update_feature_data(thread, thread_feature(r as f32, "M6", true).to_json())
            .unwrap();
        doc.mark_feature_dirty(thread);
        settle_as_host(&registry, &mut doc);
        assert!((body_volume(&doc, body) - PI * r * r * h).abs() < 1e-6);
        let callouts = doc.derived().cosmetic_threads();
        assert_eq!(callouts.len(), 1, "{callouts:?}");
        let callout = &callouts[0];
        assert_eq!(callout.designation, "M6");
        assert!((callout.radius - r).abs() < 1e-3, "{}", callout.radius);
        assert!(
            callout.mouth.iter().all(|c| c.abs() < 1e-3) && (callout.axis[2] - 1.0).abs() < 1e-6,
            "at the end it was picked nearer, into the shaft: {callout:?}"
        );
    }

    /// A cut thread repeated with its shaft by a pattern cuts the same
    /// groove into the copy: the two threaded shafts take twice what one
    /// does.
    #[test]
    fn a_patterned_thread_cuts_its_groove_into_every_copy() {
        use super::super::common::{Features, body_volume, registry, settle_as_host};
        use core_document::Document;
        let (r, h) = (3.0, 2.0);
        let registry = registry();
        let threaded = |copies: u32| {
            let mut doc = Document::new("t");
            let body = doc.create_body(Some("Bolts".into()));
            let shaft = doc.add_in(
                body,
                "Shaft",
                primitive_feature(
                    PrimitiveKind::Cylinder {
                        radius: r,
                        height: h,
                        angle_deg: 360.0,
                    },
                    [0.0; 3],
                ),
            );
            let thread = doc.add_in(body, "Thread", thread_feature(r as f32, "M6", false));
            if copies > 1 {
                doc.add_in(
                    body,
                    "Pattern",
                    wb_design::DesignFeature::LinearPattern {
                        originals: vec![shaft, thread],
                        axis: wb_design::PatternAxis::X,
                        length: 10.0,
                        occurrences: copies,
                        spacing_mode: false,
                        reversed: false,
                        refine: false,
                        boolean_tolerance: None,
                        spacings: Vec::new(),
                        skipped: Vec::new(),
                    },
                );
            }
            settle_as_host(&registry, &mut doc);
            body_volume(&doc, body)
        };
        let one = threaded(1);
        assert!(one < PI * r * r * h - 1.0, "the groove is cut: {one}");
        let two = threaded(2);
        assert!((two - 2.0 * one).abs() < 1e-6 * one, "{two} for {one} each");
    }
}
