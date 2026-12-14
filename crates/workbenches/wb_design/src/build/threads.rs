//! Threads cut into a cylindrical or conical face, and where a thread
//! sits on its face as the view draws it.

use core_document::{BodyId, Document, FeatureId};
use kernel_api::{FaceProbe, FaceThread, SolidOp, ThreadTaper};

use crate::feature::{DesignFeature, FacePick};

/// How many pitches a run-out takes to bring the groove up to the face.
const RUN_OUT_PITCHES: f64 = 2.0;

/// A thread's pitch, depth into the material and flank angle: its
/// standard size's (the depth from its major to its minor diameter), or
/// its own.
pub(crate) fn thread_form(feature: &DesignFeature) -> Result<(f64, f64, f64), String> {
    let DesignFeature::Thread {
        thread,
        pitch,
        depth,
        ..
    } = feature
    else {
        return Err("not a thread feature".into());
    };
    match thread {
        Some(spec) => {
            let size = spec.resolve()?;
            Ok((
                size.pitch,
                (size.major - size.minor) * 0.5,
                spec.standard.flank_angle_deg(),
            ))
        }
        None => {
            if *pitch <= 0.0 {
                return Err("the thread's pitch must be more than zero".into());
            }
            if *depth <= 0.0 {
                return Err("the thread's depth must be more than zero".into());
            }
            Ok((f64::from(*pitch), f64::from(*depth), 60.0))
        }
    }
}

/// The face a thread's form is made for: a tapered standard's a cone, a
/// straight one's a cylinder, its own pitch and depth either.
fn thread_taper(feature: &DesignFeature) -> ThreadTaper {
    match feature {
        DesignFeature::Thread {
            thread: Some(spec), ..
        } if spec.standard.is_tapered() => ThreadTaper::Tapered,
        DesignFeature::Thread {
            thread: Some(_), ..
        } => ThreadTaper::Straight,
        _ => ThreadTaper::Either,
    }
}

/// The radius rounding a thread's root into its flanks: its standard's,
/// none for a thread of its own pitch and depth.
fn thread_root_radius(feature: &DesignFeature, pitch: f64) -> f64 {
    match feature {
        DesignFeature::Thread {
            thread: Some(spec), ..
        } => spec.standard.root_radius(pitch),
        _ => 0.0,
    }
}

/// Whether a thread turns left: its own switch, or its standard size's.
pub(crate) fn thread_left_handed(feature: &DesignFeature) -> bool {
    match feature {
        DesignFeature::Thread {
            thread,
            left_handed,
            ..
        } => *left_handed || thread.as_ref().is_some_and(|t| t.left_handed),
        _ => false,
    }
}

/// What a thread's callout reads: its standard size ("M10", "1/4-20
/// UNC LH"), or its own pitch.
pub(crate) fn thread_designation(feature: &DesignFeature) -> Option<String> {
    let DesignFeature::Thread { thread, pitch, .. } = feature else {
        return None;
    };
    let mut name = match thread {
        Some(spec) => {
            let mut spec = spec.clone();
            // An external thread's class is not a bore's: the size alone.
            spec.class = String::new();
            spec.left_handed = false;
            let full = spec.designation();
            match spec.standard.default_class() {
                "" => full,
                class => full
                    .strip_suffix(&format!("-{class}"))
                    .unwrap_or(&full)
                    .to_string(),
            }
        }
        None => format!("P{pitch}"),
    };
    if thread_left_handed(feature) {
        name.push_str(" LH");
    }
    Some(name)
}

/// The size of `standard` nearest `diameter`: by its major diameter on a
/// shaft, by its minor on a bore.
pub(crate) fn nearest_thread_size(
    standard: crate::hole_tables::ThreadStandard,
    diameter: f64,
    external: bool,
) -> String {
    standard
        .sizes()
        .into_iter()
        .min_by(|a, b| {
            let off = |s: &crate::hole_tables::ThreadSize| {
                let d = if external { s.major } else { s.minor };
                (d - diameter).abs()
            };
            off(a).total_cmp(&off(b))
        })
        .map_or_else(String::new, |s| s.name.to_string())
}

/// The op a thread cuts: none for a cosmetic one, which is only drawn.
pub(super) fn thread_ops(feature: &DesignFeature) -> Result<Vec<SolidOp>, String> {
    let DesignFeature::Thread {
        face,
        length,
        full_length,
        from_far_end,
        chamfer,
        run_out,
        cosmetic,
        ..
    } = feature
    else {
        return Err("not a thread feature".into());
    };
    let (pitch, depth, flank_deg) = thread_form(feature)?;
    if *cosmetic {
        return Ok(Vec::new());
    }
    if !*full_length && *length <= 0.0 {
        return Err("the thread's length must be more than zero".into());
    }
    Ok(vec![SolidOp::Thread {
        face: probe_of(face),
        form: FaceThread {
            pitch,
            depth,
            flank_deg,
            length: (!*full_length).then_some(f64::from(*length)),
            from_far_end: *from_far_end,
            left_handed: thread_left_handed(feature),
            chamfer: *chamfer,
            run_out: if *run_out {
                RUN_OUT_PITCHES * pitch
            } else {
                0.0
            },
            taper: thread_taper(feature),
            far_flank_deg: None,
            root_radius: thread_root_radius(feature, pitch),
            // Every standard's crest is cut sharp: the Whitworth form's
            // rounded crest takes its whole land, which the kernel's cut
            // does not close.
            crest_radius: 0.0,
        },
    }])
}

fn probe_of(face: &FacePick) -> FaceProbe {
    FaceProbe {
        point: face.point.map(f64::from),
        normal: face.normal.map(f64::from),
        name: face.name,
    }
}

/// Where a thread sits on its face, in its body's frame, as the body's
/// built solid shows the face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ThreadSeat {
    /// The axis where the thread starts, at the face's starting end.
    pub start: [f64; 3],
    /// Along the axis, into the face.
    pub into: [f64; 3],
    /// Square to the axis, toward where the face was picked.
    pub across: [f64; 3],
    /// The face's radius at `start`.
    pub radius: f64,
    /// How much the radius grows per unit along `into`: zero on a
    /// cylinder, the cone's slope on a cone.
    pub taper: f64,
    /// How far the thread runs along the face.
    pub length: f64,
    /// The face's own length along its axis.
    pub face_length: f64,
    /// A shaft's face, not a bore's.
    pub external: bool,
}

impl ThreadSeat {
    /// The face's radius `down` along `into` from `start`.
    pub fn radius_at(&self, down: f64) -> f64 {
        self.radius + self.taper * down
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// What thread `id` asks of its body's solid: its face's surface and how
/// far the faces on it reach along its axis, the face as the thread was
/// made on it (its stored data, as the face probes that follow it ask).
pub(crate) fn seat_probe(document: &Document, id: FeatureId) -> Option<kernel_api::ShapeProbe> {
    use core_document::WorkbenchFeature as _;
    let node = document.get_feature_meta(id)?;
    let DesignFeature::Thread { face, .. } = DesignFeature::from_json(&node.data).ok()? else {
        return None;
    };
    Some(kernel_api::ShapeProbe::RoundFace {
        point: face.point.map(f64::from),
        normal: face.normal.map(f64::from),
        name: face.name,
    })
}

/// Where thread `feature` (feature `id`) sits: on the cylinder or cone of
/// its face, as far as the solid's faces on it reach, as the last
/// build measured them on the solid before the thread; `None` when the
/// build found no round face there.
pub(crate) fn thread_seat(
    document: &Document,
    id: FeatureId,
    feature: &DesignFeature,
) -> Option<ThreadSeat> {
    let DesignFeature::Thread {
        face,
        length,
        full_length,
        from_far_end,
        ..
    } = feature
    else {
        return None;
    };
    let Ok(kernel_api::ProbeAnswer::RoundFace {
        origin,
        axis,
        radius,
        low: lo,
        high: hi,
        taper,
        ..
    }) = document
        .derived()
        .probed_references(id)?
        .answer(&seat_probe(document, id)?)?
    else {
        return None;
    };
    let (origin, axis, lo, hi, taper) = (*origin, *axis, *lo, *hi, *taper);
    let radius_at = |t: f64| *radius + taper * t;
    if hi <= lo || radius_at(lo) <= 0.0 || radius_at(hi) <= 0.0 {
        return None;
    }
    let picked = face.point.map(f64::from);
    let along = |p: [f64; 3]| dot(std::array::from_fn(|k| p[k] - origin[k]), axis);
    let at = along(picked);
    let radial: [f64; 3] = std::array::from_fn(|k| picked[k] - origin[k] - axis[k] * at);
    let reach = dot(radial, radial).sqrt();
    let across = if reach > 1e-9 {
        radial.map(|c| c / reach)
    } else {
        glam::DVec3::from_array(axis)
            .any_orthonormal_vector()
            .to_array()
    };
    let near_low = (at - lo).abs() <= (hi - at).abs();
    let (from, into, taper) = if near_low != *from_far_end {
        (lo, axis, taper)
    } else {
        (hi, axis.map(|c| -c), -taper)
    };
    let whole = hi - lo;
    Some(ThreadSeat {
        start: std::array::from_fn(|k| origin[k] + axis[k] * from),
        into,
        across,
        radius: radius_at(from),
        taper,
        length: if *full_length {
            whole
        } else {
            f64::from(*length).min(whole)
        },
        face_length: whole,
        external: dot(face.normal.map(f64::from), across) > 0.0,
    })
}

/// A cosmetic thread as lines in its body's frame: a helix of its pitch
/// along its face, its radius following the face's, just off the face so
/// the face does not hide it. Empty
/// for a thread that is cut, or whose face the solid does not show.
pub(crate) fn thread_lines(
    document: &Document,
    id: FeatureId,
    feature: &DesignFeature,
) -> kernel_api::TriMesh {
    match thread_seat(document, id, feature) {
        Some(seat) => seat_lines(feature, &seat),
        None => kernel_api::TriMesh::default(),
    }
}

/// [`thread_lines`] for cosmetic thread `feature` sitting at `seat`.
pub(crate) fn seat_lines(feature: &DesignFeature, seat: &ThreadSeat) -> kernel_api::TriMesh {
    let mut mesh = kernel_api::TriMesh::default();
    let DesignFeature::Thread { cosmetic: true, .. } = feature else {
        return mesh;
    };
    let Ok((pitch, _, _)) = thread_form(feature) else {
        return mesh;
    };
    let drawn = |radius: f64| {
        if seat.external {
            radius * 1.01 + 0.02
        } else {
            radius * 0.98
        }
    };
    let u = seat.across;
    let v = super::cross3(seat.into, u);
    let turn = if thread_left_handed(feature) {
        -1.0
    } else {
        1.0
    };
    let steps = ((seat.length / pitch) * super::holes::THREAD_SEGMENTS_PER_TURN as f64)
        .ceil()
        .max(1.0) as usize;
    for i in 0..=steps {
        let down = seat.length * i as f64 / steps as f64;
        let angle = turn * std::f64::consts::TAU * down / pitch;
        let (sin, cos) = angle.sin_cos();
        let radius = drawn(seat.radius_at(down));
        let point: [f32; 3] = std::array::from_fn(|k| {
            (seat.start[k] + seat.into[k] * down + radius * (cos * u[k] + sin * v[k])) as f32
        });
        mesh.positions.push(point);
        mesh.normals.push(seat.into.map(|c| c as f32));
        if i > 0 {
            mesh.edges.extend([i as u32 - 1, i as u32]);
        }
    }
    mesh
}

/// The cosmetic threads on faces that feature `id` of `body` copies (a
/// mirror's or a pattern's, of the threads among its originals or of
/// their copies), each with the seat its copy stands at: the thread's
/// seat moved as the copy is. A copy whose face the body's solid does not
/// show is left out, as is a pattern whose places only the built solid
/// says.
pub(crate) fn copied_thread_seats(
    document: &Document,
    body: BodyId,
    id: FeatureId,
) -> Vec<(DesignFeature, ThreadSeat)> {
    let features = super::design_features_of_body(document, body);
    let mut seen = Vec::new();
    let seats = seats_of(document, &features, id, &mut seen);
    let Some((mesh, _)) = document.derived().local_geometry(body) else {
        return seats;
    };
    seats
        .into_iter()
        .filter(|(_, seat)| seat_drawn(&mesh, seat))
        .collect()
}

/// The seats of the cosmetic threads feature `id` stands for: its own,
/// for a thread; its copies', for a mirror or a pattern. `seen` is the
/// way down, which guards originals that point the other way.
fn seats_of(
    document: &Document,
    features: &[(FeatureId, DesignFeature)],
    id: FeatureId,
    seen: &mut Vec<FeatureId>,
) -> Vec<(DesignFeature, ThreadSeat)> {
    if seen.contains(&id) {
        return Vec::new();
    }
    let Some(at) = features.iter().position(|(f, _)| *f == id) else {
        return Vec::new();
    };
    let feature = &features[at].1;
    if let DesignFeature::Thread { cosmetic: true, .. } = feature {
        return thread_seat(document, id, feature)
            .map(|seat| vec![(feature.clone(), seat)])
            .unwrap_or_default();
    }
    let Some(originals) = feature.originals() else {
        return Vec::new();
    };
    let Some(copies) = super::occurrence_steps(document, feature)
        .ok()
        .and_then(|steps| super::compose_steps(&steps))
    else {
        return Vec::new();
    };
    let skipped = feature.skipped().unwrap_or(&[]);
    let sources: Vec<FeatureId> = if originals.is_empty() {
        features[..at].iter().map(|(f, _)| *f).collect()
    } else {
        originals.to_vec()
    };
    seen.push(id);
    let own: Vec<(DesignFeature, ThreadSeat)> = sources
        .iter()
        .flat_map(|source| seats_of(document, features, *source, seen))
        .collect();
    seen.pop();
    copies
        .iter()
        .zip(0u32..)
        .skip(1)
        .filter(|(_, index)| !skipped.contains(index))
        .flat_map(|(m, _)| {
            own.iter()
                .filter_map(move |(thread, seat)| Some((thread.clone(), moved_seat(m, seat)?)))
        })
        .collect()
}

/// `seat` where transform `m` puts it: its start moved, its directions
/// turned, and its sizes grown as `m` grows them.
fn moved_seat(m: &super::Mat4, seat: &ThreadSeat) -> Option<ThreadSeat> {
    let turn = |v: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
    };
    let (into, across) = (turn(seat.into), turn(seat.across));
    let grow = dot(across, across).sqrt();
    let into_len = dot(into, into).sqrt();
    if grow < 1e-12 || into_len < 1e-12 {
        return None;
    }
    Some(ThreadSeat {
        start: super::transform_point(m, seat.start),
        into: into.map(|c| c / into_len),
        across: across.map(|c| c / grow),
        radius: seat.radius * grow,
        taper: seat.taper,
        length: seat.length * grow,
        face_length: seat.face_length * grow,
        external: seat.external,
    })
}

/// Whether `mesh` shows a round face where `seat` says: a point of it on
/// the seat's cylinder or cone within the seat's length.
fn seat_drawn(mesh: &kernel_api::TriMesh, seat: &ThreadSeat) -> bool {
    let reach = (seat.radius * 0.05).max(0.02);
    mesh.positions.iter().any(|p| {
        let rel: [f64; 3] = std::array::from_fn(|k| f64::from(p[k]) - seat.start[k]);
        let along = dot(rel, seat.into);
        let off: [f64; 3] = std::array::from_fn(|k| rel[k] - seat.into[k] * along);
        (-reach..=seat.length + reach).contains(&along)
            && (dot(off, off).sqrt() - seat.radius_at(along)).abs() <= reach
    })
}
