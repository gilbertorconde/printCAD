use super::*;
use kernel_api::{BooleanOp, Placement, PrimitiveKind, TriMesh};

const IDENTITY: [[f64; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn measure(
    worker: &mut KernelWorker,
    first: MeasureOperand,
    second: MeasureOperand,
    second_in_first: [[f64; 4]; 4],
) -> Result<LeastDistance, String> {
    let body = Uuid::new_v4();
    let token = 37;
    let request = KernelRequest::MinDistance {
        body_id: body,
        token,
        first,
        second,
        second_in_first,
    };
    // The serialized request also exercises the worker's transport contract.
    let bytes = serde_json::to_vec(&request).unwrap();
    worker.request_min_distance(serde_json::from_slice(&bytes).unwrap());
    let response = worker
        .rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the minimum-distance request must be answered");
    let KernelResponse::MinDistance {
        body_id,
        token: returned,
        result,
    } = response
    else {
        panic!("the worker must answer with a minimum distance");
    };
    assert_eq!(body_id, body);
    assert_eq!(returned, token);
    result
}

fn assert_distance((distance, a, b): LeastDistance, expected: f64) {
    // Analytic millimetre fixtures: 1e-6 is above the kernel's confusion
    // tolerance but far below the mesh fixtures' exactly represented units.
    const EPS: f64 = 1e-6;
    assert!(
        (distance - expected).abs() < EPS,
        "{distance} != {expected}"
    );
    let points_distance = a
        .into_iter()
        .zip(b)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>()
        .sqrt();
    assert!((points_distance - expected).abs() < EPS, "{a:?}, {b:?}");
}

fn square(z: f32, half: f32) -> MeasureOperand {
    MeasureOperand::Patch(Arc::new(TriMesh {
        positions: vec![
            [-half, -half, z],
            [half, -half, z],
            [half, half, z],
            [-half, half, z],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..TriMesh::default()
    }))
}

fn ring() -> MeasureOperand {
    MeasureOperand::Patch(Arc::new(TriMesh {
        positions: vec![
            [-2.0, -2.0, 0.0],
            [2.0, -2.0, 0.0],
            [2.0, 2.0, 0.0],
            [-2.0, 2.0, 0.0],
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
        ],
        indices: vec![
            0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7,
        ],
        ..TriMesh::default()
    }))
}

#[test]
fn minimum_distance_mesh_primitives_preserve_interiors_boundaries_and_holes() {
    let mut worker = KernelWorker::spawn();
    let along_x = MeasureOperand::Segment([[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
    for (first, second, expected) in [
        (
            along_x.clone(),
            MeasureOperand::Segment([[0.0, -1.0, 3.0], [0.0, 1.0, 3.0]]),
            3.0,
        ),
        (
            MeasureOperand::Polyline(Arc::new(vec![
                [[-2.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
                [[0.0, 2.0, 0.0], [2.0, 0.0, 0.0]],
            ])),
            MeasureOperand::Segment([[1.0, -1.0, -1.0], [1.0, -1.0, 1.0]]),
            2.0_f64.sqrt(),
        ),
        (
            square(0.0, 2.0),
            MeasureOperand::Segment([[0.25, -0.25, -1.0], [0.25, -0.25, 1.0]]),
            0.0,
        ),
        (
            MeasureOperand::Segment([[-3.0, 0.5, 5.0], [3.0, 0.5, 5.0]]),
            square(0.0, 2.0),
            5.0,
        ),
        (square(0.0, 2.0), square(4.0, 1.0), 4.0),
        (
            ring(),
            MeasureOperand::Segment([[0.0, 0.0, -1.0], [0.0, 0.0, 1.0]]),
            1.0,
        ),
        (ring(), square(3.0, 0.25), (9.0_f64 + 0.75 * 0.75).sqrt()),
    ] {
        assert_distance(
            measure(&mut worker, first, second, IDENTITY).unwrap(),
            expected,
        );
    }
    let quarter_turn_and_rise = [
        [0.0, -1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 3.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert_distance(
        measure(&mut worker, along_x.clone(), along_x, quarter_turn_and_rise).unwrap(),
        3.0,
    );
}

fn brep(kind: PrimitiveKind) -> Arc<Vec<u8>> {
    let ops = [SolidOp::Primitive {
        kind,
        placement: Placement::default(),
        op: BooleanOp::NewSolid,
    }];
    let built = OgeomKernel::new()
        .execute_solid_chain(kernel_ogeom::ChainRequest::new(
            &ops,
            &TessellationSettings::default(),
        ))
        .unwrap();
    Arc::new(built.brep_blob)
}

#[test]
fn minimum_distance_mixed_curves_and_transformed_operands_stay_exact() {
    let mut worker = KernelWorker::spawn();
    let sphere = brep(PrimitiveKind::Sphere {
        radius: 2.0,
        angle1_deg: -90.0,
        angle2_deg: 90.0,
        angle3_deg: 360.0,
    });
    let face = MeasureOperand::Brep {
        blob: sphere,
        part: MeasuredPart::Face,
        near: [2.0, 0.0, 0.0],
    };
    let segment = MeasureOperand::Segment([[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
    let quarter_turn_and_shift = [
        [0.0, -1.0, 0.0, 4.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let result = measure(&mut worker, face.clone(), segment, quarter_turn_and_shift).unwrap();
    assert_distance(result, 2.0);
    assert!(
        result
            .1
            .into_iter()
            .zip([2.0, 0.0, 0.0])
            .all(|(a, b)| (a - b).abs() < 1e-6)
    );
    assert!(
        result
            .2
            .into_iter()
            .zip([4.0, 0.0, 0.0])
            .all(|(a, b)| (a - b).abs() < 1e-6)
    );
    assert_distance(
        measure(&mut worker, face.clone(), square(4.0, 1.0), IDENTITY).unwrap(),
        2.0,
    );
    let mut lowered = IDENTITY;
    lowered[2][3] = -2.0;
    let result = measure(&mut worker, square(4.0, 1.0), face.clone(), lowered).unwrap();
    assert_distance(result, 4.0);
    assert!((result.1[2] - 4.0).abs() < 1e-6);
    assert!(result.2[2].abs() < 1e-6);
    let mut separated = IDENTITY;
    separated[0][3] = 6.0;
    assert_distance(
        measure(&mut worker, face.clone(), face, separated).unwrap(),
        2.0,
    );

    let circle = MeasureOperand::Brep {
        blob: brep(PrimitiveKind::Cylinder {
            radius: 2.0,
            height: 4.0,
            angle_deg: 360.0,
        }),
        part: MeasuredPart::Edge,
        near: [0.0, 2.0, 4.0],
    };
    assert_distance(
        measure(
            &mut worker,
            circle,
            MeasureOperand::Segment([[-1.0, 0.0, 7.0], [1.0, 0.0, 7.0]]),
            IDENTITY,
        )
        .unwrap(),
        10.0_f64.sqrt(),
    );
}

#[test]
fn minimum_distance_bad_patch_is_an_error_and_the_worker_answers_the_next_request() {
    let mut worker = KernelWorker::spawn();
    let malformed = MeasureOperand::Patch(Arc::new(TriMesh {
        positions: vec![[0.0; 3]],
        indices: vec![0, 1, 2],
        ..TriMesh::default()
    }));
    let error = measure(&mut worker, malformed, square(1.0, 1.0), IDENTITY).unwrap_err();
    assert!(error.contains("vertex 1 of a mesh of 1"), "{error}");
    let error = measure(
        &mut worker,
        MeasureOperand::Patch(Arc::new(TriMesh::default())),
        square(1.0, 1.0),
        IDENTITY,
    )
    .unwrap_err();
    assert!(error.contains("no triangles"), "{error}");
    let error = measure(
        &mut worker,
        MeasureOperand::Polyline(Arc::new(Vec::new())),
        square(1.0, 1.0),
        IDENTITY,
    )
    .unwrap_err();
    assert!(error.contains("no segments"), "{error}");
    assert_distance(
        measure(&mut worker, square(0.0, 1.0), square(2.0, 1.0), IDENTITY).unwrap(),
        2.0,
    );
}
