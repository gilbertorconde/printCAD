//! The names a feature's tool gives its faces are what a document keeps
//! in its references (a pick keeps a face's name, an edge pick the names
//! of its two faces), so a document saved by an earlier release finds the
//! same faces only while every tool names its faces as that release did.
//! `tests/data/tool_names.txt` holds the names each kind of tool gave,
//! face by face (each face by where its middle is, found again within
//! [`NEAR`]); every build names them alike. `PRINTCAD_WRITE_TOOL_NAMES=1` writes the file afresh.

use kernel_api::{
    BooleanOp, CurveSource, EdgeProbe, ExtrudeTermination, FaceProbe, LoftSection, PipeCorner,
    PipeFrame, PipePath, Profile, ProfilePlane, ProfileSegment, ProfileWire, ProjectMode,
    RevolveTermination, RibForm, RibSide, SolidOp, SurfaceOp, SweepKind, TessellationSettings,
    TopoName, naming,
};
use kernel_ogeom::OgeomKernel;

fn plane(z: f64) -> ProfilePlane {
    ProfilePlane {
        origin: [0.0, 0.0, z],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0],
        normal: [0.0, 0.0, 1.0],
    }
}

/// A closed polygon through `points`, its sides named after their place.
fn polygon(points: &[[f64; 2]]) -> ProfileWire {
    let n = points.len();
    ProfileWire {
        segments: (0..n)
            .map(|i| ProfileSegment::Line {
                start: points[i],
                end: points[(i + 1) % n],
            })
            .collect(),
        names: (1..=n as u8).map(|i| naming::name_of(&[i])).collect(),
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> ProfileWire {
    polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
}

fn circle(c: [f64; 2], r: f64) -> ProfileWire {
    ProfileWire {
        segments: vec![ProfileSegment::Circle {
            center: c,
            radius: r,
        }],
        names: vec![naming::name_of(b"circle")],
    }
}

fn profile(wires: Vec<ProfileWire>) -> Profile {
    Profile {
        plane: plane(0.0),
        wires,
    }
}

fn extrude(termination: ExtrudeTermination) -> SweepKind {
    SweepKind::Extrude {
        termination,
        second_side: None,
        symmetric: false,
        reversed: false,
        taper_deg: 0.0,
        direction: None,
    }
}

fn blind(distance: f64) -> SweepKind {
    extrude(ExtrudeTermination::Blind { distance })
}

fn revolve(angle_deg: f64, midplane: bool) -> SweepKind {
    SweepKind::Revolve {
        axis_origin: [0.0, 0.0],
        axis_dir: [0.0, 1.0],
        angle_deg,
        second_angle_deg: None,
        midplane,
        reversed: false,
        termination: RevolveTermination::Angle,
    }
}

fn sweep(profile: Profile, kind: SweepKind, op: BooleanOp) -> SolidOp {
    SolidOp::Sweep { profile, kind, op }
}

fn new_solid(profile: Profile, kind: SweepKind) -> Vec<SolidOp> {
    vec![sweep(profile, kind, BooleanOp::NewSolid)]
}

/// A 40 by 30 block 10 tall, and `then` on it.
fn on_block(then: SolidOp) -> Vec<SolidOp> {
    vec![
        sweep(
            profile(vec![rect(-20.0, -15.0, 40.0, 30.0)]),
            blind(10.0),
            BooleanOp::NewSolid,
        ),
        then,
    ]
}

/// What a helix is built from: the inner radius of its 2 mm square, its
/// pitch and height, and its turns when they are given instead of the
/// pitch.
#[derive(Clone, Copy)]
struct Helix {
    radius: f64,
    pitch: f64,
    height: f64,
    turns: Option<f64>,
}

/// Two turns of a 2 mm square, 10 mm from the axis, 5 mm apart.
const HELIX: Helix = Helix {
    radius: 10.0,
    pitch: 5.0,
    height: 10.0,
    turns: None,
};

fn helix(h: Helix) -> Vec<SolidOp> {
    new_solid(
        profile(vec![rect(h.radius, 0.0, 2.0, 2.0)]),
        SweepKind::Helix {
            axis_origin: [0.0, 0.0],
            axis_dir: [0.0, 1.0],
            pitch: h.pitch,
            height: h.height,
            left_handed: false,
            cone_angle_deg: 0.0,
            reversed: false,
            turns: h.turns,
            growth: None,
            through_all: false,
        },
    )
}

/// Every case: a name and its ops.
fn cases() -> Vec<(&'static str, Vec<SolidOp>)> {
    let square = || profile(vec![rect(0.0, 0.0, 20.0, 20.0)]);
    let off_axis = || profile(vec![rect(5.0, 0.0, 10.0, 20.0)]);
    let on_axis = || profile(vec![rect(0.0, 0.0, 10.0, 20.0)]);
    let mut kinds: Vec<(&'static str, Vec<SolidOp>)> = vec![
        ("pad", new_solid(square(), blind(10.0))),
        (
            "pad reversed",
            new_solid(
                square(),
                SweepKind::Extrude {
                    termination: ExtrudeTermination::Blind { distance: 10.0 },
                    second_side: None,
                    symmetric: false,
                    reversed: true,
                    taper_deg: 0.0,
                    direction: None,
                },
            ),
        ),
        (
            "pad symmetric",
            new_solid(
                square(),
                SweepKind::Extrude {
                    termination: ExtrudeTermination::Blind { distance: 10.0 },
                    second_side: None,
                    symmetric: true,
                    reversed: false,
                    taper_deg: 0.0,
                    direction: None,
                },
            ),
        ),
        (
            "pad two sides",
            new_solid(
                square(),
                SweepKind::Extrude {
                    termination: ExtrudeTermination::Blind { distance: 10.0 },
                    second_side: Some(ExtrudeTermination::Blind { distance: 4.0 }),
                    symmetric: false,
                    reversed: false,
                    taper_deg: 0.0,
                    direction: None,
                },
            ),
        ),
        (
            "pad tapered",
            new_solid(
                square(),
                SweepKind::Extrude {
                    termination: ExtrudeTermination::Blind { distance: 10.0 },
                    second_side: None,
                    symmetric: false,
                    reversed: false,
                    taper_deg: 5.0,
                    direction: None,
                },
            ),
        ),
        (
            "pad tapered two sides",
            new_solid(
                square(),
                SweepKind::Extrude {
                    termination: ExtrudeTermination::Blind { distance: 10.0 },
                    second_side: Some(ExtrudeTermination::Blind { distance: 4.0 }),
                    symmetric: false,
                    reversed: false,
                    taper_deg: 5.0,
                    direction: None,
                },
            ),
        ),
        (
            "pad slanted",
            new_solid(
                square(),
                SweepKind::Extrude {
                    termination: ExtrudeTermination::Blind { distance: 10.0 },
                    second_side: None,
                    symmetric: false,
                    reversed: false,
                    taper_deg: 0.0,
                    direction: Some([0.3, 0.2, 1.0]),
                },
            ),
        ),
        (
            "pad with a hole",
            new_solid(
                profile(vec![rect(0.0, 0.0, 20.0, 20.0), circle([10.0, 10.0], 4.0)]),
                blind(10.0),
            ),
        ),
        (
            "pad of two regions",
            new_solid(
                profile(vec![
                    rect(0.0, 0.0, 10.0, 10.0),
                    rect(20.0, 0.0, 10.0, 10.0),
                ]),
                blind(10.0),
            ),
        ),
        (
            "pad of a hexagon",
            new_solid(
                profile(vec![polygon(&[
                    [10.0, 0.0],
                    [5.0, 8.66],
                    [-5.0, 8.66],
                    [-10.0, 0.0],
                    [-5.0, -8.66],
                    [5.0, -8.66],
                ])]),
                blind(6.0),
            ),
        ),
        (
            "pad of unnamed sides",
            new_solid(
                profile(vec![ProfileWire {
                    names: Vec::new(),
                    ..rect(0.0, 0.0, 20.0, 10.0)
                }]),
                blind(5.0),
            ),
        ),
        (
            "pad of a spline",
            new_solid(
                profile(vec![ProfileWire {
                    segments: vec![
                        ProfileSegment::Line {
                            start: [0.0, 0.0],
                            end: [20.0, 0.0],
                        },
                        ProfileSegment::BSpline {
                            control_points: vec![
                                [20.0, 0.0],
                                [24.0, 8.0],
                                [10.0, 16.0],
                                [0.0, 10.0],
                            ],
                            periodic: false,
                        },
                        ProfileSegment::Line {
                            start: [0.0, 10.0],
                            end: [0.0, 0.0],
                        },
                    ],
                    names: (1..=3u8).map(|i| naming::name_of(&[i])).collect(),
                }]),
                blind(5.0),
            ),
        ),
        (
            "pad up to a plane",
            new_solid(
                square(),
                extrude(ExtrudeTermination::UpToPlane {
                    point: [0.0, 0.0, 12.0],
                    normal: [0.0, 0.0, 1.0],
                    offset: 0.0,
                }),
            ),
        ),
        (
            "pad up to a slanted plane",
            new_solid(
                square(),
                extrude(ExtrudeTermination::UpToPlane {
                    point: [0.0, 0.0, 12.0],
                    normal: [0.3, 0.0, 1.0],
                    offset: 0.0,
                }),
            ),
        ),
        (
            "pocket through all",
            on_block(sweep(
                Profile {
                    plane: plane(10.0),
                    wires: vec![rect(-5.0, -5.0, 10.0, 10.0)],
                },
                SweepKind::Extrude {
                    termination: ExtrudeTermination::ThroughAll,
                    second_side: None,
                    symmetric: false,
                    reversed: true,
                    taper_deg: 0.0,
                    direction: None,
                },
                BooleanOp::Cut,
            )),
        ),
        (
            "pad to the first face",
            vec![
                sweep(
                    Profile {
                        plane: plane(20.0),
                        wires: vec![rect(-20.0, -15.0, 40.0, 30.0)],
                    },
                    blind(5.0),
                    BooleanOp::NewSolid,
                ),
                sweep(
                    profile(vec![circle([0.0, 0.0], 5.0)]),
                    extrude(ExtrudeTermination::ToFirst),
                    BooleanOp::Fuse,
                ),
            ],
        ),
        (
            "revolve a quarter",
            new_solid(off_axis(), revolve(90.0, false)),
        ),
        (
            "revolve a half",
            new_solid(off_axis(), revolve(180.0, false)),
        ),
        (
            "revolve whole",
            new_solid(off_axis(), revolve(360.0, false)),
        ),
        (
            "revolve on the axis",
            new_solid(on_axis(), revolve(270.0, false)),
        ),
        (
            "revolve whole on the axis",
            new_solid(on_axis(), revolve(360.0, false)),
        ),
        (
            "revolve about the middle",
            new_solid(off_axis(), revolve(120.0, true)),
        ),
        (
            "revolve two ways",
            new_solid(
                off_axis(),
                SweepKind::Revolve {
                    axis_origin: [0.0, 0.0],
                    axis_dir: [0.0, 1.0],
                    angle_deg: 60.0,
                    second_angle_deg: Some(30.0),
                    midplane: false,
                    reversed: false,
                    termination: RevolveTermination::Angle,
                },
            ),
        ),
        (
            "revolve a circle",
            new_solid(
                profile(vec![circle([15.0, 0.0], 4.0)]),
                revolve(360.0, false),
            ),
        ),
        ("helix", helix(HELIX)),
    ];
    let section = |z: f64, w: f64| Profile {
        plane: plane(z),
        wires: vec![rect(-w / 2.0, -w / 2.0, w, w)],
    };
    kinds.push((
        "loft",
        vec![SolidOp::Loft {
            sections: vec![section(0.0, 20.0), section(10.0, 10.0)],
            ruled: true,
            closed: false,
            op: BooleanOp::NewSolid,
        }],
    ));
    for (case, rib) in ribs() {
        let mut ops = channel();
        ops.push(rib);
        kinds.push((case, ops));
    }
    kinds.push((
        "block cut by a slanted plane",
        on_block(SolidOp::HalfSpace {
            origin: [5.0, 0.0, 5.0],
            normal: [-1.0, 0.0, -1.0],
        }),
    ));
    kinds.push((
        "smooth loft of three",
        vec![SolidOp::Loft {
            sections: vec![section(0.0, 20.0), section(10.0, 12.0), section(20.0, 16.0)],
            ruled: false,
            closed: false,
            op: BooleanOp::NewSolid,
        }],
    ));
    kinds.push((
        "loft of three",
        vec![SolidOp::Loft {
            sections: vec![section(0.0, 20.0), section(10.0, 20.0), section(20.0, 20.0)],
            ruled: true,
            closed: false,
            op: BooleanOp::NewSolid,
        }],
    ));
    kinds.push((
        "ruled loft of three",
        ruled_loft(&[(0.0, 20.0), (10.0, 12.0), (20.0, 16.0)]),
    ));
    kinds.push((
        "ruled loft of circles",
        vec![SolidOp::Loft {
            sections: [(0.0, 10.0), (10.0, 6.0), (20.0, 8.0)]
                .map(|(z, r)| Profile {
                    plane: plane(z),
                    wires: vec![circle([0.0, 0.0], r)],
                })
                .to_vec(),
            ruled: true,
            closed: false,
            op: BooleanOp::NewSolid,
        }],
    ));
    kinds.extend(pipes());
    kinds.extend(projections());
    kinds.extend(from_faces_and_points());
    kinds.extend(sheets(10.0));
    kinds
}

/// An open chain of a sketch on the plane `z` high: three lines, named 1
/// to 3.
fn chain_at(z: f64) -> CurveSource {
    let points = [[-10.0, 0.0], [0.0, 5.0], [10.0, 0.0], [15.0, 8.0]];
    CurveSource::Sketch {
        plane: plane(z),
        wire: ProfileWire {
            segments: points
                .windows(2)
                .map(|p| ProfileSegment::Line {
                    start: p[0],
                    end: p[1],
                })
                .collect(),
            names: (1..=3u8).map(|i| naming::name_of(&[i])).collect(),
        },
    }
}

/// The block `height` tall, its top's front edge picked by its two
/// faces' names.
fn front_top_edge(height: f64) -> CurveSource {
    let mut faces = [
        naming::child(1007, b"end"),
        naming::child(1007, &naming::name_of(&[1]).to_le_bytes()),
    ];
    faces.sort_unstable();
    CurveSource::Edge(EdgeProbe {
        point: [0.0, -15.0, height],
        direction: [1.0, 0.0, 0.0],
        faces,
    })
}

/// Sheets swept from curves: a sketch's chain extruded and revolved, and
/// the block's edge extruded beside it, the sheets `length` long.
fn sheets(length: f64) -> Vec<(&'static str, Vec<SolidOp>)> {
    let extruded = |curves, direction| {
        SolidOp::Surface(SurfaceOp::Extrude {
            curves,
            direction,
            length,
            symmetric: false,
        })
    };
    vec![
        (
            "sheet extruded from a sketch's chain",
            vec![extruded(vec![chain_at(0.0)], [0.0, 0.0, 1.0])],
        ),
        (
            "sheet revolved from a sketch's chain",
            vec![SolidOp::Surface(SurfaceOp::Revolve {
                curves: vec![chain_at(0.0)],
                origin: [0.0, 20.0, 0.0],
                axis: [1.0, 0.0, 0.0],
                angle_deg: 9.0 * length,
            })],
        ),
        (
            "sheet extruded from the block's edge",
            on_block(extruded(vec![front_top_edge(10.0)], [0.0, -1.0, 0.0])),
        ),
    ]
}

/// The block's top, picked by where it is.
fn block_top() -> FaceProbe {
    FaceProbe {
        point: [0.0, 0.0, 10.0],
        normal: [0.0, 0.0, 1.0],
        name: 0,
    }
}

/// The block's top's plane and a line on it 5 mm clear of the block's
/// +X side, along Y.
fn top_axis() -> (ProfilePlane, [f64; 2]) {
    (plane(10.0), [25.0, 0.0])
}

/// The block and `face` of it turned a quarter turn about `axis`, a plane
/// and a point of it the line runs through along the plane's Y, fused.
fn turned(face: FaceProbe, (plane, at): (ProfilePlane, [f64; 2])) -> Vec<SolidOp> {
    on_block(SolidOp::SweepFaceAbout {
        face,
        plane,
        kind: SweepKind::Revolve {
            axis_origin: at,
            axis_dir: [0.0, 1.0],
            angle_deg: 90.0,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination: RevolveTermination::Angle,
        },
        op: BooleanOp::Fuse,
    })
}

/// Tools sweeping a face of the block (padded, turned, lofted from,
/// swept down a path), lofts to and from a point, and a loft closed round
/// a ring of sections.
fn from_faces_and_points() -> Vec<(&'static str, Vec<SolidOp>)> {
    let section = |z: f64, w: f64| {
        LoftSection::Profile(Profile {
            plane: plane(z),
            wires: vec![rect(-w / 2.0, -w / 2.0, w, w)],
        })
    };
    let loft = |sections: Vec<LoftSection>, op| SolidOp::LoftThrough {
        sections,
        ruled: false,
        closed: false,
        op,
    };
    // Square sections a quarter turn apart round the Z axis, 20 mm out.
    let ring: Vec<Profile> = (0..4)
        .map(|k| {
            let (s, c) = (f64::from(k) * std::f64::consts::FRAC_PI_2).sin_cos();
            Profile {
                plane: ProfilePlane {
                    origin: [20.0 * c, 20.0 * s, 0.0],
                    x_axis: [c, s, 0.0],
                    y_axis: [0.0, 0.0, 1.0],
                    normal: [-s, c, 0.0],
                },
                wires: vec![rect(-2.0, -2.0, 4.0, 4.0)],
            }
        })
        .collect();
    vec![
        (
            "pad of the block's top",
            on_block(SolidOp::SweepFace {
                face: block_top(),
                kind: blind(5.0),
                op: BooleanOp::Fuse,
            }),
        ),
        (
            "block's top turned about a line beside it",
            turned(block_top(), top_axis()),
        ),
        (
            "loft from the block's top",
            on_block(loft(
                vec![LoftSection::Face(block_top()), section(20.0, 10.0)],
                BooleanOp::Fuse,
            )),
        ),
        (
            "loft to a point",
            vec![loft(
                vec![section(0.0, 20.0), LoftSection::Point([0.0, 0.0, 15.0])],
                BooleanOp::NewSolid,
            )],
        ),
        (
            "loft from a point",
            vec![loft(
                vec![LoftSection::Point([0.0, 0.0, -15.0]), section(0.0, 20.0)],
                BooleanOp::NewSolid,
            )],
        ),
        (
            "closed loft",
            vec![SolidOp::Loft {
                sections: ring,
                ruled: false,
                closed: true,
                op: BooleanOp::NewSolid,
            }],
        ),
        (
            "pipe of the block's top",
            on_block(SolidOp::PipeThrough {
                certification: None,
                twist: Default::default(),
                profile: LoftSection::Face(block_top()),
                placed_edge_start: false,
                path: PipePath::Profile(path(&[[0.0, 10.0], [0.0, 30.0]])),
                frame: PipeFrame::RotationMinimizing,
                corner: PipeCorner::Transformed,
                sections: Vec::new(),
                op: BooleanOp::Fuse,
            }),
        ),
    ]
}

/// A sketch projected onto the block's top or wrapped round a cylinder's
/// side, raised or sunk.
fn projections() -> Vec<(&'static str, Vec<SolidOp>)> {
    let named = |segments: Vec<ProfileSegment>, name: &[u8]| ProfileWire {
        names: (0..segments.len() as u8)
            .map(|i| naming::name_of(&[name, &[i]].concat()))
            .collect(),
        segments,
    };
    let ring = |r: f64, name: &[u8]| {
        named(
            vec![ProfileSegment::Circle {
                center: [8.0, 0.0],
                radius: r,
            }],
            name,
        )
    };
    let label = Profile {
        plane: plane(15.0),
        wires: vec![
            polygon(&[
                [-16.0, -8.0],
                [-6.0, -8.0],
                [-6.0, -4.0],
                [-12.0, -4.0],
                [-12.0, 8.0],
                [-16.0, 8.0],
            ]),
            ring(5.0, b"outer"),
            ring(2.0, b"inner"),
        ],
    };
    let project = |mode| {
        on_block(SolidOp::Project {
            profile: label.clone(),
            faces: vec![FaceProbe {
                point: [0.0, 0.0, 10.0],
                normal: [0.0, 0.0, 1.0],
                name: 0,
            }],
            mode,
            height: 1.0,
        })
    };
    let wrap = |mode| {
        let mut ops = new_solid(profile(vec![circle([0.0, 0.0], 10.0)]), blind(20.0));
        ops.push(SolidOp::Wrap {
            tight_wrap_bounds: false,
            profile: Profile {
                plane: ProfilePlane {
                    origin: [0.0, -15.0, 0.0],
                    x_axis: [1.0, 0.0, 0.0],
                    y_axis: [0.0, 0.0, 1.0],
                    normal: [0.0, -1.0, 0.0],
                },
                wires: vec![rect(-6.0, 8.0, 12.0, 4.0)],
            },
            faces: vec![FaceProbe {
                point: [0.0, -10.0, 10.0],
                normal: [0.0, -1.0, 0.0],
                name: 0,
            }],
            mode,
            height: 1.0,
        });
        ops
    };
    use ProjectMode::{Deboss, Emboss};
    vec![
        ("label raised", project(Emboss)),
        ("label sunk", project(Deboss)),
        ("label wrapped and raised", wrap(Emboss)),
        ("label wrapped and sunk", wrap(Deboss)),
    ]
}

/// A ruled loft through squares centred on the Z axis, each `(z, width)`.
fn ruled_loft(sections: &[(f64, f64)]) -> Vec<SolidOp> {
    vec![SolidOp::Loft {
        sections: sections
            .iter()
            .map(|&(z, w)| Profile {
                plane: plane(z),
                wires: vec![rect(-w / 2.0, -w / 2.0, w, w)],
            })
            .collect(),
        ruled: true,
        closed: false,
        op: BooleanOp::NewSolid,
    }]
}

/// The plane a pipe's path is drawn on: X across, Z up.
fn upright() -> ProfilePlane {
    ProfilePlane {
        origin: [0.0; 3],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [0.0, -1.0, 0.0],
    }
}

/// A path through `points` on [`upright`], from the origin.
fn path(points: &[[f64; 2]]) -> Profile {
    Profile {
        plane: upright(),
        wires: vec![ProfileWire::new(
            points
                .windows(2)
                .map(|p| ProfileSegment::Line {
                    start: p[0],
                    end: p[1],
                })
                .collect(),
        )],
    }
}

/// Up 20 mm and across 20 mm: a path with one sharp corner.
const ELBOW: [[f64; 2]; 3] = [[0.0, 0.0], [0.0, 20.0], [20.0, 20.0]];

/// A 4 mm square swept down `spine`, its corners turned as `corner` says.
fn pipe(spine: Profile, corner: PipeCorner) -> Vec<SolidOp> {
    vec![SolidOp::Pipe {
        certification: None,
        twist: Default::default(),
        profile: profile(vec![rect(-2.0, -2.0, 4.0, 4.0)]),
        spine,
        frame: PipeFrame::RotationMinimizing,
        corner,
        sections: Vec::new(),
        op: BooleanOp::NewSolid,
    }]
}

/// Pipes: straight, round a corner turned each way, down an arc in the
/// Frenet frame, with a hole, through a further section straight, down an
/// arc and round a sharp corner, and along a block's edges.
fn pipes() -> Vec<(&'static str, Vec<SolidOp>)> {
    let straight = || path(&[[0.0, 0.0], [0.0, 20.0]]);
    let with = |f: &dyn Fn(&mut SolidOp), ops: Vec<SolidOp>| {
        let mut ops = ops;
        f(&mut ops[0]);
        ops
    };
    vec![
        ("pipe", pipe(straight(), PipeCorner::Transformed)),
        (
            "pipe round a mitred corner",
            pipe(path(&ELBOW), PipeCorner::Transformed),
        ),
        (
            "pipe round a right corner",
            pipe(path(&ELBOW), PipeCorner::Right),
        ),
        (
            "pipe round a round corner",
            pipe(path(&ELBOW), PipeCorner::Round),
        ),
        (
            "pipe down an arc in the Frenet frame",
            with(
                &|op| {
                    if let SolidOp::Pipe { spine, frame, .. } = op {
                        *frame = PipeFrame::Frenet;
                        spine.wires = vec![ProfileWire::new(vec![ProfileSegment::Arc {
                            start: [0.0, 0.0],
                            mid: [
                                10.0 - 10.0 * std::f64::consts::FRAC_1_SQRT_2,
                                10.0 * std::f64::consts::FRAC_1_SQRT_2,
                            ],
                            end: [10.0, 10.0],
                        }])];
                    }
                },
                pipe(straight(), PipeCorner::Transformed),
            ),
        ),
        (
            "pipe with a hole",
            with(
                &|op| {
                    if let SolidOp::Pipe { profile: p, .. } = op {
                        *p = profile(vec![rect(-4.0, -4.0, 8.0, 8.0), circle([0.0, 0.0], 2.0)]);
                    }
                },
                pipe(path(&ELBOW), PipeCorner::Transformed),
            ),
        ),
        (
            "pipe through a section",
            through(straight(), plane(20.0), vec![rect(-1.0, -1.0, 2.0, 2.0)]),
        ),
        (
            "pipe through a section down an arc",
            through(
                bend(10.0),
                across(10.0, 10.0),
                vec![rect(-1.0, -1.0, 2.0, 2.0)],
            ),
        ),
        (
            "pipe through a section round a sharp corner",
            through(
                path(&ELBOW),
                across(20.0, 20.0),
                vec![rect(-1.0, -1.0, 2.0, 2.0)],
            ),
        ),
        ("pipe along a block's edges", pipe_along_edges()),
    ]
}

/// A 4 mm square swept along two top edges of the 40 by 30 block, round
/// the corner between them, fused to it.
fn pipe_along_edges() -> Vec<SolidOp> {
    let edge = |point, direction| EdgeProbe {
        point,
        direction,
        faces: [0, 0],
    };
    on_block(SolidOp::PipeThrough {
        certification: None,
        twist: Default::default(),
        profile: LoftSection::Profile(profile(vec![rect(-2.0, -2.0, 4.0, 4.0)])),
        placed_edge_start: false,
        path: PipePath::Edges(vec![
            edge([0.0, -15.0, 10.0], [1.0, 0.0, 0.0]),
            edge([20.0, 0.0, 10.0], [0.0, 1.0, 0.0]),
        ]),
        frame: PipeFrame::RotationMinimizing,
        corner: PipeCorner::Transformed,
        sections: Vec::new(),
        op: BooleanOp::Fuse,
    })
}

/// A U channel: a floor 40 by 30, 2 thick, and two walls 4 thick and 20
/// tall at either end of X.
fn channel() -> Vec<SolidOp> {
    vec![
        sweep(
            profile(vec![rect(-20.0, -15.0, 40.0, 30.0)]),
            blind(2.0),
            BooleanOp::NewSolid,
        ),
        sweep(
            profile(vec![rect(-20.0, -15.0, 4.0, 30.0)]),
            blind(20.0),
            BooleanOp::Fuse,
        ),
        sweep(
            profile(vec![rect(16.0, -15.0, 4.0, 30.0)]),
            blind(20.0),
            BooleanOp::Fuse,
        ),
    ]
}

/// Ribs in [`channel`]: across a plane through its middle, and along the
/// normal of a plane above its floor from a line and from a line and an
/// arc.
fn ribs() -> Vec<(&'static str, SolidOp)> {
    let rib = |plane, segments, side, along_normal| SolidOp::Rib {
        profile: Profile {
            plane,
            wires: vec![ProfileWire::new(segments)],
        },
        form: RibForm {
            thickness: 2.0,
            side,
            along_normal,
        },
    };
    let across = ProfilePlane {
        origin: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [0.0, -1.0, 0.0],
    };
    let line = |start, end| ProfileSegment::Line { start, end };
    vec![
        (
            "rib across its plane",
            rib(
                across,
                vec![line([-10.0, 12.0], [10.0, 12.0])],
                RibSide::Both,
                false,
            ),
        ),
        (
            "rib along the normal",
            rib(
                plane(12.0),
                vec![line([-4.0, -10.0], [-4.0, 10.0])],
                RibSide::Front,
                true,
            ),
        ),
        (
            "rib along the normal round an arc",
            rib(
                plane(12.0),
                vec![
                    line([-16.0, -6.0], [0.0, -6.0]),
                    ProfileSegment::Arc {
                        start: [0.0, -6.0],
                        mid: [6.0, 0.0],
                        end: [0.0, 6.0],
                    },
                ],
                RibSide::Both,
                true,
            ),
        ),
    ]
}

/// Each face of the build's solid: where its middle is, in tenths of a
/// millimetre, and its name; in that order.
fn faces(ops: &[SolidOp]) -> Vec<([i64; 3], TopoName)> {
    let mut out: Vec<([i64; 3], TopoName)> = measured(ops)
        .into_iter()
        .map(|(at, _, name)| (at, name))
        .collect();
    out.sort_unstable();
    out
}

/// Each face of the build's solid: where its middle is, in tenths of a
/// millimetre, which way it faces on the whole (its triangles' normals
/// weighted by their area, in hundredths), and its name.
fn measured(ops: &[SolidOp]) -> Vec<([i64; 3], [i64; 3], TopoName)> {
    let tags: Vec<TopoName> = (1..=ops.len() as u64).map(|i| i * 1000 + 7).collect();
    let built = OgeomKernel::new()
        .execute_solid_chain(
            kernel_ogeom::ChainRequest::new(ops, &TessellationSettings::default()).tags(&tags),
        )
        .unwrap();
    let mesh = &built.mesh;
    let mut out = Vec::new();
    for (face, name) in mesh.face_names.iter().enumerate() {
        let (mut sum, mut facing, mut area) = ([0.0f64; 3], [0.0f64; 3], 0.0f64);
        for (t, _) in mesh
            .indices
            .chunks(3)
            .zip(&mesh.faces)
            .filter(|(_, f)| **f as usize == face)
        {
            let p = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize].map(f64::from));
            let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let a = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            for (k, s) in sum.iter_mut().enumerate() {
                *s += a * (p[0][k] + p[1][k] + p[2][k]) / 3.0;
                facing[k] += n[k];
            }
            area += a;
        }
        let at = sum.map(|s| (s / area.max(1e-300) * 10.0).round() as i64);
        let length = facing.iter().map(|f| f * f).sum::<f64>().sqrt().max(1e-300);
        let facing = facing.map(|f| (f / length * 100.0).round() as i64);
        out.push((at, facing, *name));
    }
    out
}

/// A face as the file lists it: its case, where its middle is and its
/// name.
type Listed = (String, [i64; 3], u64);

/// The ops of a model, by the height of its base block.
type Chain<'a> = dyn Fn(f64) -> Vec<SolidOp> + 'a;

fn listed(text: &str) -> Vec<Listed> {
    text.lines()
        .map(|line| {
            let (case, rest) = line.rsplit_once(": ").unwrap();
            let words: Vec<&str> = rest.split(' ').collect();
            let at = [0, 1, 2].map(|i| words[i].parse().unwrap());
            (
                case.to_owned(),
                at,
                u64::from_str_radix(words[3], 16).unwrap(),
            )
        })
        .collect()
}

/// How far, in tenths of a millimetre, a face's middle may move between
/// builds and still be the same face: rounding on another platform moves
/// it a tenth at most, and faces of a case stand millimetres apart.
const NEAR: i64 = 5;

/// The faces of `want` that `got` names otherwise: each listed face is
/// matched to a face of its case near it of the same name.
fn named_otherwise(want: &[Listed], got: &[Listed]) -> Vec<String> {
    let mut unused: Vec<bool> = vec![true; got.len()];
    let mut wrong = Vec::new();
    for (case, at, name) in want {
        let found = got.iter().enumerate().position(|(i, (c, a, n))| {
            unused[i]
                && c == case
                && n == name
                && a.iter().zip(at).all(|(a, b)| (a - b).abs() <= NEAR)
        });
        match found {
            Some(i) => unused[i] = false,
            None => wrong.push(format!("want {case}: {at:?} {name:016x}")),
        }
    }
    for ((case, at, name), unused) in got.iter().zip(unused) {
        if unused {
            wrong.push(format!(" got {case}: {at:?} {name:016x}"));
        }
    }
    wrong
}

fn listing(case: &str, ops: &[SolidOp]) -> String {
    faces(ops)
        .into_iter()
        .map(|(at, name)| format!("{case}: {} {} {} {name:016x}\n", at[0], at[1], at[2]))
        .collect()
}

#[test]
fn every_tool_names_its_faces_as_earlier_releases_did() {
    let text: String = cases()
        .into_iter()
        .map(|(case, ops)| listing(case, &ops))
        .collect();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tool_names.txt");
    if std::env::var_os("PRINTCAD_WRITE_TOOL_NAMES").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap();
    let wrong = named_otherwise(&listed(&want), &listed(&text));
    assert!(
        wrong.is_empty(),
        "faces named otherwise than before:\n{}",
        wrong.join("\n")
    );
}

/// Start and end conditions bend a loft's walls without renaming them: a
/// loft of two squares square to both its sections names each wall after
/// the side it was lofted from and its ends as the free loft does, face
/// for face by which way each faces.
#[test]
fn a_loft_with_end_conditions_names_its_faces_as_the_free_loft_does() {
    let section = |z: f64, w: f64| Profile {
        plane: plane(z),
        wires: vec![rect(-w / 2.0, -w / 2.0, w, w)],
    };
    let sections = vec![section(0.0, 20.0), section(10.0, 10.0)];
    let free = SolidOp::Loft {
        sections: sections.clone(),
        ruled: false,
        closed: false,
        op: BooleanOp::NewSolid,
    };
    let square = SolidOp::LoftWithEnds {
        sections: sections.into_iter().map(LoftSection::Profile).collect(),
        start: kernel_api::LoftEnd::Normal { strength: 1.0 },
        end: kernel_api::LoftEnd::Normal { strength: 1.0 },
        op: BooleanOp::NewSolid,
    };
    // Each face's name and the axis it mostly faces along, signed.
    let facing = |op: SolidOp| {
        let mut out: Vec<(TopoName, usize, bool)> = measured(&[op])
            .into_iter()
            .map(|(_, facing, name)| {
                let axis = (0..3).max_by_key(|&k| facing[k].abs()).unwrap();
                (name, axis, facing[axis] > 0)
            })
            .collect();
        out.sort_unstable();
        out
    };
    let want = facing(free);
    assert_eq!(want.len(), 6, "four walls and two ends: {want:?}");
    assert_eq!(facing(square), want);
}

/// A helix's walls are alike in shape turn after turn, so how they are
/// told apart must not rest on rounding: a helix one rounding step away
/// in any of what it is built from, as another platform's maths may give,
/// names its faces alike.
#[test]
fn a_helix_names_its_faces_alike_a_rounding_step_away() {
    let want = listed(&listing("helix", &helix(HELIX)));
    let by_turns = Helix {
        turns: Some(2.0),
        ..HELIX
    };
    let mut wrong = Vec::new();
    for step in [f64::next_up, f64::next_down] {
        let varied = [
            (
                "pitch",
                Helix {
                    pitch: step(HELIX.pitch),
                    ..HELIX
                },
            ),
            (
                "height",
                Helix {
                    height: step(HELIX.height),
                    ..HELIX
                },
            ),
            (
                "radius",
                Helix {
                    radius: step(HELIX.radius),
                    ..HELIX
                },
            ),
            (
                "turns",
                Helix {
                    turns: Some(step(2.0)),
                    ..by_turns
                },
            ),
        ];
        for (what, h) in varied {
            for line in named_otherwise(&want, &listed(&listing("helix", &helix(h)))) {
                wrong.push(format!("{what} {:e}: {line}", step(1.0) - 1.0));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Which leg of the path through `points` (on [`upright`]) a face whose
/// middle is `at` (in tenths of a millimetre) runs along: the one nearest
/// it, none for a face within 4 mm of a corner, which both legs reach.
fn leg_of(points: &[[f64; 2]], at: [i64; 3]) -> Option<usize> {
    let p = [at[0] as f64 / 10.0, at[2] as f64 / 10.0];
    let distance = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let corners = &points[1..points.len() - 1];
    if corners.iter().any(|c| distance(*c, p) < 4.0) {
        return None;
    }
    let to_leg = |leg: &[[f64; 2]]| {
        let (a, b) = (leg[0], leg[1]);
        let d = [b[0] - a[0], b[1] - a[1]];
        let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]))
            .clamp(0.0, 1.0);
        distance([a[0] + d[0] * t, a[1] + d[1] * t], p)
    };
    points
        .windows(2)
        .enumerate()
        .min_by(|(_, a), (_, b)| to_leg(a).total_cmp(&to_leg(b)))
        .map(|(i, _)| i)
}

/// A pipe's walls are named after the profile segments that swept them,
/// so a path whose corner moves, whose end moves, or that runs on round
/// one more corner names every wall it had alike: the face bearing each
/// name faces about as it did and runs along the same leg (the far end,
/// turned by the last leg, keeps its name only). An extended corner
/// whose angle changes is built of other pieces, so the pieces from it on
/// are numbered otherwise. Every face of a pipe bears a name of its own.
#[test]
fn a_pipes_walls_keep_their_names_when_its_path_changes() {
    let far_end = naming::child(1007, b"end");
    // Facing within 60 degrees: a raised leg tilts its walls.
    let alike =
        |a: &[i64; 3], b: &[i64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<i64>() > 5000;
    let edits: [(&str, &[[f64; 2]]); 5] = [
        ("corner moved", &[[0.0, 0.0], [0.0, 25.0], [20.0, 25.0]]),
        ("end moved", &[[0.0, 0.0], [0.0, 20.0], [30.0, 20.0]]),
        ("end raised", &[[0.0, 0.0], [0.0, 20.0], [20.0, 30.0]]),
        (
            "one more leg up",
            &[[0.0, 0.0], [0.0, 20.0], [20.0, 20.0], [20.0, 40.0]],
        ),
        (
            "one more leg back down",
            &[[0.0, 0.0], [0.0, 20.0], [20.0, 20.0], [20.0, 0.0]],
        ),
    ];
    let mut wrong = Vec::new();
    for corner in [
        PipeCorner::Transformed,
        PipeCorner::Right,
        PipeCorner::Round,
    ] {
        let before = measured(&pipe(path(&ELBOW), corner));
        let mut names: Vec<TopoName> = before.iter().map(|(_, _, n)| *n).collect();
        names.sort_unstable();
        names.dedup();
        if names.len() != before.len() {
            wrong.push(format!("{corner:?}: faces share a name"));
        }
        for (edit, points) in edits {
            // An extended corner turned otherwise is built of other
            // pieces: a raised end turns it.
            if corner == PipeCorner::Right && edit == "end raised" {
                continue;
            }
            let after = measured(&pipe(path(points), corner));
            for (at, facing, name) in &before {
                let leg = leg_of(&ELBOW, *at);
                let kept = after.iter().any(|(a, f, n)| {
                    n == name
                        && (*name == far_end || (alike(f, facing) && leg_of(points, *a) == leg))
                });
                if !kept {
                    wrong.push(format!(
                        "{corner:?}, {edit}: {name:016x} facing {facing:?} on leg {leg:?}"
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "walls named otherwise:\n{}",
        wrong.join("\n")
    );
}

/// A quarter circle of radius `r` on [`upright`], from the origin up and
/// over to `(r, r)`.
fn bend(r: f64) -> Profile {
    let h = std::f64::consts::FRAC_1_SQRT_2;
    Profile {
        plane: upright(),
        wires: vec![ProfileWire::new(vec![ProfileSegment::Arc {
            start: [0.0, 0.0],
            mid: [r - r * h, r * h],
            end: [r, r],
        }])],
    }
}

/// The plane square to a path on [`upright`] that ends at `(x, z)`
/// running along X.
fn across(x: f64, z: f64) -> ProfilePlane {
    ProfilePlane {
        origin: [x, 0.0, z],
        x_axis: [0.0, 1.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
        normal: [1.0, 0.0, 0.0],
    }
}

/// [`pipe`] down `spine` through one further section of `wires` on
/// `plane`.
fn through(spine: Profile, plane: ProfilePlane, wires: Vec<ProfileWire>) -> Vec<SolidOp> {
    let mut ops = pipe(spine, PipeCorner::Transformed);
    if let SolidOp::Pipe { sections, .. } = &mut ops[0] {
        *sections = vec![Profile { plane, wires }];
    }
    ops
}

/// The names of a pipe of feature 1007 whose 4 mm square's walls are one
/// face a side: the sides, then the start and the end.
fn square_pipe_names() -> Vec<TopoName> {
    let feature = 1007;
    let mut want: Vec<TopoName> = (1..=4u8)
        .map(|i| naming::child(feature, &naming::name_of(&[i]).to_le_bytes()))
        .chain([&b"start"[..], b"end"].map(|end| naming::child(feature, end)))
        .collect();
    want.sort_unstable();
    want
}

/// Every face's name, in order.
fn names(ops: &[SolidOp]) -> Vec<TopoName> {
    let mut got: Vec<TopoName> = faces(ops).into_iter().map(|(_, n)| n).collect();
    got.sort_unstable();
    got
}

/// A pipe through a further section names its walls after the profile's
/// sides and its ends as a plain pipe does, straight or down an arc: each
/// name once.
#[test]
fn a_pipe_through_a_section_names_its_walls_and_ends() {
    let small = || vec![rect(-1.0, -1.0, 2.0, 2.0)];
    let cases = [
        (
            "straight",
            through(path(&[[0.0, 0.0], [0.0, 20.0]]), plane(20.0), small()),
        ),
        (
            "down an arc",
            through(bend(10.0), across(10.0, 10.0), small()),
        ),
    ];
    for (what, ops) in cases {
        assert_eq!(names(&ops), square_pipe_names(), "{what}");
    }
}

/// A pipe through a further section keeps its names when the section
/// grows, shrinks or moves, or the path bends wider: the face bearing
/// each name faces about as it did.
#[test]
fn a_pipe_through_a_section_keeps_its_names_when_the_section_or_path_changes() {
    let alike =
        |a: &[i64; 3], b: &[i64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<i64>() > 5000;
    let base = through(
        bend(10.0),
        across(10.0, 10.0),
        vec![rect(-1.0, -1.0, 2.0, 2.0)],
    );
    let edits = [
        (
            "section wider",
            through(
                bend(10.0),
                across(10.0, 10.0),
                vec![rect(-1.5, -1.5, 3.0, 3.0)],
            ),
        ),
        (
            "section narrower",
            through(
                bend(10.0),
                across(10.0, 10.0),
                vec![rect(-0.5, -0.5, 1.0, 1.0)],
            ),
        ),
        (
            "section moved",
            through(
                bend(10.0),
                across(10.0, 10.0),
                vec![rect(-0.5, -1.5, 2.0, 2.0)],
            ),
        ),
        (
            "path wider",
            through(
                bend(16.0),
                across(16.0, 16.0),
                vec![rect(-1.0, -1.0, 2.0, 2.0)],
            ),
        ),
    ];
    let before = measured(&base);
    let mut wrong = Vec::new();
    for (edit, ops) in edits {
        let after = measured(&ops);
        if after.len() != before.len() {
            wrong.push(format!(
                "{edit}: {} faces, {} before",
                after.len(),
                before.len()
            ));
        }
        for (at, facing, name) in &before {
            if !after.iter().any(|(_, f, n)| n == name && alike(f, facing)) {
                wrong.push(format!("{edit}: {name:016x} facing {facing:?} at {at:?}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "faces named otherwise:\n{}",
        wrong.join("\n")
    );
}

/// A pipe through a further section round a sharp corner is a sound
/// solid.
#[test]
fn a_pipe_through_a_section_round_a_sharp_corner_is_sound() {
    let ops = through(
        path(&ELBOW),
        across(20.0, 20.0),
        vec![rect(-1.0, -1.0, 2.0, 2.0)],
    );
    let built = OgeomKernel::new()
        .execute_solid_chain(
            kernel_ogeom::ChainRequest::new(&ops, &TessellationSettings::default()).tags(&[1007]),
        )
        .expect("the pipe builds");
    assert!(crate::common::is_sound(&built.brep_blob), "a sound solid");
}

/// A pipe through a further section round a sharp corner names its walls
/// leg after leg as a mitred pipe does: each side's first piece after the
/// side, the pieces after it that name's numbered children, its ends the
/// start and the end. The face on the mitre plane where the legs'
/// sections differ comes of the whole section, no side, so it is named
/// afresh. Every face bears a name of its own.
#[test]
fn a_pipe_through_a_section_round_a_sharp_corner_names_its_walls_leg_after_leg() {
    let feature = 1007;
    let ops = through(
        path(&ELBOW),
        across(20.0, 20.0),
        vec![rect(-1.0, -1.0, 2.0, 2.0)],
    );
    let faces = measured(&ops);
    let mut distinct: Vec<TopoName> = faces.iter().map(|(_, _, n)| *n).collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), faces.len(), "faces share a name");
    for name in square_pipe_names() {
        assert!(distinct.contains(&name), "no face named {name:016x}");
    }
    let side = |i: u8| naming::child(feature, &naming::name_of(&[i]).to_le_bytes());
    let piece = |i: u8, k: u32| match k {
        0 => side(i),
        k => naming::child(side(i), &k.to_le_bytes()),
    };
    let ends = [&b"start"[..], b"end"].map(|end| naming::child(feature, end));
    // The pieces past the corner: a side's walls on the second leg, and
    // the first leg's run on to the mitre plane.
    let later = faces
        .iter()
        .filter(|(_, _, n)| (1..=4u8).any(|i| (1..4).any(|k| piece(i, k) == *n)))
        .count();
    assert!(later >= 4, "{later} walls past the corner");
    // The corner's halving plane is x + z = 20 mm, in tenths here.
    let afresh: Vec<_> = faces
        .iter()
        .filter(|(_, _, n)| {
            !ends.contains(n) && !(1..=4u8).any(|i| (0..4).any(|k| piece(i, k) == *n))
        })
        .collect();
    assert!(
        afresh.len() == 1 && (afresh[0].0[0] + afresh[0].0[2] - 200).abs() <= 2,
        "faces named after no side off the mitre plane: {afresh:?}"
    );
}

/// A section that narrows down a path running straight into a tangent
/// arc, or out of one, builds a wall a side named after it, as down the
/// arc alone.
#[test]
fn a_pipe_through_a_section_names_its_walls_down_a_line_and_an_arc() {
    use ProfileSegment::{Arc, Line};
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let quarter = |[x, z]: [f64; 2]| Arc {
        start: [x, z],
        mid: [x + 10.0 - 10.0 * h, z + 10.0 * h],
        end: [x + 10.0, z + 10.0],
    };
    let spine = |segments| Profile {
        plane: upright(),
        wires: vec![ProfileWire::new(segments)],
    };
    let up = Line {
        start: [0.0, 0.0],
        end: [0.0, 10.0],
    };
    let over = Line {
        start: [10.0, 10.0],
        end: [20.0, 10.0],
    };
    let small = || vec![rect(-1.0, -1.0, 2.0, 2.0)];
    let cases = [
        (
            "line into arc",
            through(
                spine(vec![up, quarter([0.0, 10.0])]),
                across(10.0, 20.0),
                small(),
            ),
        ),
        (
            "arc into line",
            through(
                spine(vec![quarter([0.0, 0.0]), over]),
                across(20.0, 10.0),
                small(),
            ),
        ),
    ];
    for (what, ops) in cases {
        assert_eq!(names(&ops), square_pipe_names(), "{what}");
    }
}

/// A pipe through a further section with a hole names its bore after the
/// hole and its far end as the end, down an arc too.
#[test]
fn a_pipe_through_a_holed_section_names_its_bore_and_ends() {
    let feature = 1007;
    let mut want: Vec<TopoName> = square_pipe_names()
        .into_iter()
        .chain([naming::child(
            feature,
            &naming::name_of(b"circle").to_le_bytes(),
        )])
        .collect();
    want.sort_unstable();
    let mut ops = through(
        bend(10.0),
        across(10.0, 10.0),
        vec![rect(-3.0, -3.0, 6.0, 6.0), circle([0.0, 0.0], 1.0)],
    );
    if let SolidOp::Pipe { profile: p, .. } = &mut ops[0] {
        *p = profile(vec![rect(-4.0, -4.0, 8.0, 8.0), circle([0.0, 0.0], 2.0)]);
    }
    assert_eq!(names(&ops), want);
}

/// A ruled loft's walls are named after the first section's sides, run
/// after run between its sections (the first run's wall the side's name,
/// the second's that name's child 1), and its ends after the kernel's
/// start and end, so a section that grows, shrinks or moves names every
/// face alike: the face bearing each name faces about as it did and
/// stands on the same run.
#[test]
fn a_ruled_lofts_walls_keep_their_names_when_a_section_changes() {
    let feature = 1007;
    let side = |i: u8| naming::child(feature, &naming::name_of(&[i]).to_le_bytes());
    let mut want: Vec<TopoName> = (1..=4u8)
        .flat_map(|i| [side(i), naming::child(side(i), &1u32.to_le_bytes())])
        .chain([&b"start"[..], b"end"].map(|end| naming::child(feature, end)))
        .collect();
    want.sort_unstable();
    let base = [(0.0, 20.0), (10.0, 12.0), (20.0, 16.0)];
    let edits: [(&str, [(f64, f64); 3]); 4] = [
        ("middle wider", [(0.0, 20.0), (10.0, 18.0), (20.0, 16.0)]),
        ("middle raised", [(0.0, 20.0), (14.0, 12.0), (20.0, 16.0)]),
        ("top narrower", [(0.0, 20.0), (10.0, 12.0), (24.0, 6.0)]),
        ("first narrower", [(0.0, 14.0), (10.0, 12.0), (20.0, 16.0)]),
    ];
    // Which run a face stands on: below the middle section or above it.
    let run = |at: &[i64; 3], sections: &[(f64, f64)]| at[2] as f64 / 10.0 > sections[1].0;
    let alike =
        |a: &[i64; 3], b: &[i64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<i64>() > 5000;
    let before = measured(&ruled_loft(&base));
    let mut got: Vec<TopoName> = before.iter().map(|(_, _, n)| *n).collect();
    got.sort_unstable();
    assert_eq!(got, want, "the loft's names");
    // A section of one closed edge is traced alike.
    let circles = cases()
        .into_iter()
        .find(|(case, _)| *case == "ruled loft of circles")
        .unwrap()
        .1;
    let round = naming::child(feature, &naming::name_of(b"circle").to_le_bytes());
    let mut want: Vec<TopoName> = [round, naming::child(round, &1u32.to_le_bytes())]
        .into_iter()
        .chain([&b"start"[..], b"end"].map(|end| naming::child(feature, end)))
        .collect();
    want.sort_unstable();
    let mut got: Vec<TopoName> = faces(&circles).into_iter().map(|(_, n)| n).collect();
    got.sort_unstable();
    assert_eq!(got, want, "the circles' names");
    let mut wrong = Vec::new();
    for (edit, sections) in edits {
        let after = measured(&ruled_loft(&sections));
        for (at, facing, name) in &before {
            let kept = after.iter().any(|(a, f, n)| {
                n == name && alike(f, facing) && run(a, &sections) == run(at, &base)
            });
            if !kept {
                wrong.push(format!("{edit}: {name:016x} facing {facing:?} at {at:?}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "walls named otherwise:\n{}",
        wrong.join("\n")
    );
}

/// Every name the faces of the build bear: each face's least and the
/// rest, for faces a boolean merged.
fn all_names(ops: &[SolidOp]) -> std::collections::BTreeSet<TopoName> {
    let tags: Vec<TopoName> = (1..=ops.len() as u64).map(|i| i * 1000 + 7).collect();
    let built = OgeomKernel::new()
        .execute_solid_chain(
            kernel_ogeom::ChainRequest::new(ops, &TessellationSettings::default()).tags(&tags),
        )
        .unwrap_or_else(|e| panic!("{}", e.message));
    let mesh = &built.mesh;
    mesh.face_names
        .iter()
        .copied()
        .chain(mesh.face_other_names.iter().flatten().copied())
        .collect()
}

/// The 40 by 30 block `height` tall and `then`, which sweeps its top: the
/// top found by the name the block gives it.
fn on_block_of(height: f64, then: impl Fn(FaceProbe) -> SolidOp) -> Vec<SolidOp> {
    vec![
        sweep(
            profile(vec![rect(-20.0, -15.0, 40.0, 30.0)]),
            blind(height),
            BooleanOp::NewSolid,
        ),
        then(FaceProbe {
            point: [0.0, 0.0, height],
            normal: [0.0, 0.0, 1.0],
            name: naming::child(1007, b"end"),
        }),
    ]
}

/// A tool sweeping a face of the solid names each of its walls after the
/// face across the edge it was swept from, as the kernel's record of the
/// build says: padded aslant, turned, lofted from and swept down a
/// path, the walls swept from the block's top bear its sides' names under
/// the tool's. The names are the same on every build and when the block
/// grows taller.
#[test]
fn a_tool_sweeping_a_face_names_its_walls_after_the_faces_round_it() {
    let slanted = |face| SolidOp::SweepFace {
        face,
        kind: SweepKind::Extrude {
            termination: ExtrudeTermination::Blind { distance: 5.0 },
            second_side: None,
            symmetric: false,
            reversed: false,
            taper_deg: 0.0,
            direction: Some([0.5, 0.5, 1.0]),
        },
        op: BooleanOp::Fuse,
    };
    let turned = |height: f64| {
        move |face| SolidOp::SweepFaceAbout {
            face,
            plane: plane(height),
            kind: SweepKind::Revolve {
                axis_origin: [25.0, 0.0],
                axis_dir: [0.0, 1.0],
                angle_deg: 90.0,
                second_angle_deg: None,
                midplane: false,
                reversed: false,
                termination: RevolveTermination::Angle,
            },
            op: BooleanOp::Fuse,
        }
    };
    let lofted = |height: f64| {
        move |face| SolidOp::LoftThrough {
            sections: vec![
                LoftSection::Face(face),
                LoftSection::Profile(Profile {
                    plane: plane(height + 10.0),
                    wires: vec![rect(-5.0, -5.0, 10.0, 10.0)],
                }),
            ],
            ruled: false,
            closed: false,
            op: BooleanOp::Fuse,
        }
    };
    let piped = |height: f64| {
        move |face| SolidOp::PipeThrough {
            certification: None,
            twist: Default::default(),
            profile: LoftSection::Face(face),
            placed_edge_start: false,
            path: PipePath::Profile(path(&[[0.0, height], [10.0, height + 20.0]])),
            frame: PipeFrame::RotationMinimizing,
            corner: PipeCorner::Transformed,
            sections: Vec::new(),
            op: BooleanOp::Fuse,
        }
    };
    let cases: [(&str, &Chain<'_>); 4] = [
        ("padded", &|h| on_block_of(h, slanted)),
        ("turned", &|h| on_block_of(h, turned(h))),
        ("lofted", &|h| on_block_of(h, lofted(h))),
        ("piped", &|h| on_block_of(h, piped(h))),
    ];
    let walls: Vec<TopoName> = (1..=4u8)
        .map(|i| {
            let side = naming::child(1007, &naming::name_of(&[i]).to_le_bytes());
            naming::child(2007, &side.to_le_bytes())
        })
        .collect();
    for (what, ops) in cases {
        let named = all_names(&ops(10.0));
        for wall in &walls {
            assert!(named.contains(wall), "{what}: no wall named {wall:016x}");
        }
        assert_eq!(all_names(&ops(10.0)), named, "{what}: rebuilt");
        assert_eq!(all_names(&ops(25.0)), named, "{what}: on a taller block");
    }
}

/// A loft to or from a point, or closed round a ring of sections, names
/// its walls after its section's sides, as a loft between sketches does,
/// and an open one its end by the kernel's role.
#[test]
fn lofts_to_a_point_or_closed_name_their_walls_after_their_section() {
    let square = |z: f64, w: f64| Profile {
        plane: plane(z),
        wires: vec![rect(-w / 2.0, -w / 2.0, w, w)],
    };
    let to_point = |point: [f64; 3]| {
        vec![SolidOp::LoftThrough {
            sections: vec![
                LoftSection::Profile(square(0.0, 20.0)),
                LoftSection::Point(point),
            ],
            ruled: false,
            closed: false,
            op: BooleanOp::NewSolid,
        }]
    };
    let from_point = |point: [f64; 3]| {
        vec![SolidOp::LoftThrough {
            sections: vec![
                LoftSection::Point(point),
                LoftSection::Profile(square(0.0, 20.0)),
            ],
            ruled: false,
            closed: false,
            op: BooleanOp::NewSolid,
        }]
    };
    let walls: Vec<TopoName> = (1..=4u8)
        .map(|i| naming::child(1007, &naming::name_of(&[i]).to_le_bytes()))
        .collect();
    for (what, ops, taller) in [
        (
            "to a point",
            to_point([0.0, 0.0, 15.0]),
            to_point([0.0, 0.0, 30.0]),
        ),
        (
            "from a point",
            from_point([0.0, 0.0, -15.0]),
            from_point([0.0, 0.0, -30.0]),
        ),
    ] {
        let named = all_names(&ops);
        for wall in &walls {
            assert!(named.contains(wall), "{what}: no wall named {wall:016x}");
        }
        assert_eq!(all_names(&taller), named, "{what}: the point further off");
    }
    let closed = from_faces_and_points()
        .into_iter()
        .find(|(case, _)| *case == "closed loft")
        .map(|(_, ops)| ops)
        .unwrap();
    let named = all_names(&closed);
    for wall in &walls {
        assert!(named.contains(wall), "closed: no wall named {wall:016x}");
    }
    assert_eq!(all_names(&closed), named, "closed: rebuilt");
}

/// A side face of the solid turned about a line in its own plane names
/// its walls after the faces round it, as the top does: the block's
/// top and bottom and the two sides beside it.
#[test]
fn a_side_face_turned_about_a_line_in_its_plane_names_its_walls() {
    let ops = on_block(SolidOp::SweepFaceAbout {
        face: FaceProbe {
            point: [20.0, 0.0, 5.0],
            normal: [1.0, 0.0, 0.0],
            name: 0,
        },
        plane: ProfilePlane {
            origin: [20.0, 0.0, 0.0],
            x_axis: [0.0, 1.0, 0.0],
            y_axis: [0.0, 0.0, 1.0],
            normal: [1.0, 0.0, 0.0],
        },
        kind: SweepKind::Revolve {
            axis_origin: [0.0, 14.0],
            axis_dir: [1.0, 0.0],
            angle_deg: 90.0,
            second_angle_deg: None,
            midplane: false,
            reversed: false,
            termination: RevolveTermination::Angle,
        },
        op: BooleanOp::Fuse,
    });
    let named = all_names(&ops);
    let round = [
        naming::child(1007, b"start"),
        naming::child(1007, b"end"),
        naming::child(1007, &naming::name_of(&[1]).to_le_bytes()),
        naming::child(1007, &naming::name_of(&[3]).to_le_bytes()),
    ];
    for face in round {
        let wall = naming::child(2007, &face.to_le_bytes());
        assert!(named.contains(&wall), "no wall named {wall:016x}");
    }
}

/// A sheet swept from curves names each face after the curve segment it
/// was swept from, as the kernel's record says: a sketch's line by its
/// name, the block's edge by its two faces'. The names are the same on
/// every build and when the sheet is swept further.
#[test]
fn a_sheet_names_its_faces_after_its_curves() {
    let sides: Vec<TopoName> = (1..=3u8)
        .map(|i| naming::child(1007, &naming::name_of(&[i]).to_le_bytes()))
        .collect();
    let mut faces = [
        naming::child(1007, b"end"),
        naming::child(1007, &naming::name_of(&[1]).to_le_bytes()),
    ];
    faces.sort_unstable();
    let edge = naming::name_of(&[faces[0].to_le_bytes(), faces[1].to_le_bytes()].concat());
    let off_edge = vec![naming::child(2007, &edge.to_le_bytes())];
    let (short, long) = (sheets(10.0), sheets(16.0));
    for ((what, ops), (_, further)) in short.into_iter().zip(long) {
        let want = if what.contains("block") {
            &off_edge
        } else {
            &sides
        };
        let named = all_names(&ops);
        for name in want {
            assert!(named.contains(name), "{what}: no face named {name:016x}");
        }
        assert_eq!(all_names(&ops), named, "{what}: rebuilt");
        assert_eq!(all_names(&further), named, "{what}: swept further");
    }
}

/// A sheet lofted between two chains names each face after the segment
/// of the first chain it was lofted from, as a sheet extruded from it
/// does.
#[test]
fn a_lofted_sheet_names_its_faces_after_its_first_chain() {
    let lofted = |length: f64| {
        vec![SolidOp::Surface(SurfaceOp::Loft {
            sections: vec![chain_at(0.0), chain_at(length)],
            closed: false,
        })]
    };
    let named = all_names(&lofted(10.0));
    for i in 1..=3u8 {
        let side = naming::child(1007, &naming::name_of(&[i]).to_le_bytes());
        assert!(named.contains(&side), "no face named {side:016x}");
    }
    assert_eq!(all_names(&lofted(16.0)), named, "lofted further");
}

/// A rib names the faces of its web after the chain's segment each grew
/// from, as a pad names its walls after its sketch's.
#[test]
fn a_ribs_web_is_named_after_its_chain() {
    let mut ops = channel();
    ops.push(SolidOp::Rib {
        profile: Profile {
            plane: plane(12.0),
            wires: vec![ProfileWire {
                segments: vec![ProfileSegment::Line {
                    start: [-4.0, -10.0],
                    end: [-4.0, 10.0],
                }],
                names: vec![naming::name_of(b"chain")],
            }],
        },
        form: RibForm {
            thickness: 2.0,
            side: RibSide::Front,
            along_normal: true,
        },
    });
    let tag = ops.len() as u64 * 1000 + 7;
    let wall = naming::child(tag, &naming::name_of(b"chain").to_le_bytes());
    assert!(all_names(&ops).contains(&wall), "no face named {wall:016x}");
}
