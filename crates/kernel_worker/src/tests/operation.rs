use super::*;

#[test]
fn activity_keeps_the_oldest_job_and_cancellation_targets_only_its_token() {
    let worker = KernelWorker::spawn();
    let body = Uuid::new_v4();
    let feature = FeatureId(Uuid::new_v4());
    let build = watch_for(&worker.build_activities[0]);
    lock(&worker.build_activities[0]).begin(&build, Some(17), Some(body), Some(feature));
    let starting = worker.activity().expect("active before the first stage");
    assert_eq!(starting.status, None);
    assert_eq!(starting.progress, None);
    kernel_ogeom::watched(&build, || {
        kernel_ogeom::progress::context("Building feature");
        kernel_ogeom::progress::stage_at("ops", 2, 5);
    });
    let initial = worker.activity().unwrap();
    assert_eq!(initial.token, starting.token);
    assert_eq!(initial.serial, Some(17));
    assert_eq!(initial.body, Some(body));
    assert_eq!(initial.feature, Some(feature));
    assert_eq!(initial.status.as_deref(), Some("Building feature"));
    assert_eq!(initial.progress, Some((2, 5)));
    assert!(initial.cancellable);

    let import = watch_for(&worker.activity);
    lock(&worker.activity).begin(&import, None, None, None);
    kernel_ogeom::watched(&import, || {
        kernel_ogeom::progress::context("Importing bodies");
        kernel_ogeom::progress::stage_at("bodies", 7, 9);
    });
    let limit = watch_for(&worker.limit_activity);
    lock(&worker.limit_activity).begin(&limit, None, Some(body), Some(feature));
    let still_building = worker.activity().unwrap();
    assert_eq!(still_building.token, initial.token);
    assert_eq!(still_building.status, initial.status);
    assert_eq!(still_building.progress, initial.progress);
    assert!(still_building.elapsed >= initial.elapsed);
    assert!(worker.cancel_operation(initial.token));
    assert!(!worker.cancel_operation(initial.token));
    assert!(build.canceller().is_cancelled());
    assert!(!import.canceller().is_cancelled());
    assert!(!limit.canceller().is_cancelled());
    assert!(!worker.activity().unwrap().cancellable);

    let response = lock(&worker.build_activities[0])
        .finish(KernelResponse::SolidBuilt {
            body_id: body,
            result: Box::default(),
            elapsed: Duration::ZERO,
            probes: Vec::new(),
            projections: Vec::new(),
            op_features: vec![feature],
            kept: false,
            failed: None,
        })
        .unwrap();
    assert!(
        matches!(response, KernelResponse::SolidFailed { failure, nothing_built: false, .. }
        if failure.feature == Some(feature) && failure.error == CANCELLED)
    );

    let importing = worker.activity().unwrap();
    assert_ne!(importing.token, initial.token);
    assert_eq!(importing.serial, None);
    assert_eq!(importing.body, None);
    assert_eq!(importing.feature, None);
    assert_eq!(importing.status.as_deref(), Some("Importing bodies"));
    assert_eq!(importing.progress, Some((7, 9)));
    assert!(worker.cancel_operation(importing.token));
    assert!(!worker.cancel_operation(initial.token));
    lock(&worker.activity).finish(KernelResponse::StepFailed {
        path: "input.step".into(),
        error: "read failed".into(),
    });
    let reading = worker.activity().unwrap();
    assert_eq!(reading.body, Some(body));
    assert_eq!(reading.feature, Some(feature));
    assert!(reading.cancellable);
    assert!(worker.cancel_operation(reading.token));
    assert!(limit.canceller().is_cancelled());
}

/// A cancellation accepted after the last successful checkpoint must replace
/// every kind of prepared success before it can be delivered to the host.
#[test]
fn cancellation_after_the_final_checkpoint_cannot_publish_a_success() {
    let worker = KernelWorker::spawn();
    let body = Uuid::new_v4();
    let asset = Uuid::new_v4();
    let feature = FeatureId(Uuid::new_v4());
    let path = PathBuf::from("input.step");
    let from = Arc::new(vec![1, 2, 3]);
    let elapsed = Duration::from_millis(37);
    let responses = [
        KernelResponse::StepImported {
            path: path.clone(),
            model: ImportedModel::default(),
            raw_bytes: vec![1],
            detail: TessellationSettings::default(),
            elapsed,
        },
        KernelResponse::SolidBuilt {
            body_id: body,
            result: Box::default(),
            elapsed,
            probes: Vec::new(),
            projections: Vec::new(),
            op_features: vec![feature],
            kept: false,
            failed: None,
        },
        KernelResponse::ShapeRepaired {
            body_id: body,
            result: Default::default(),
            elapsed,
        },
        KernelResponse::SolidRead {
            body_id: body,
            asset,
            result: Ok(Default::default()),
            elapsed,
        },
        KernelResponse::Measured {
            body_id: body,
            revision: 29,
            result: Ok(Default::default()),
        },
        KernelResponse::MinDistance {
            body_id: body,
            token: 41,
            result: Ok((1.0, [0.0; 3], [1.0; 3])),
        },
        KernelResponse::MeshSolidBuilt {
            body_id: body,
            result: Default::default(),
            elapsed,
        },
        KernelResponse::ShapeRefined {
            body_id: body,
            result: Ok(Default::default()),
            elapsed,
        },
        KernelResponse::ShapeMirrored {
            body_id: body,
            from: Arc::clone(&from),
            result: Ok(vec![4, 5, 6]),
        },
        KernelResponse::SizeLimitRead {
            body_id: body,
            feature,
            reading: 53,
            limit: Default::default(),
            elapsed,
        },
    ];
    for (case, response) in responses.into_iter().enumerate() {
        let slot = Arc::clone(&worker.activity);
        let watch = watch_for(&slot);
        lock(&slot).begin(&watch, None, Some(body), Some(feature));
        let token = worker.activity().unwrap().token;
        let (ready_tx, ready_rx) = channel();
        let (finish_tx, finish_rx) = channel();
        let job = thread::spawn(move || {
            kernel_ogeom::watched(&watch, || {
                kernel_ogeom::progress::checkpoint().unwrap();
            });
            ready_tx.send(()).unwrap();
            finish_rx.recv().unwrap();
            lock(&slot).finish(response)
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(worker.cancel_operation(token), "case {case}");
        finish_tx.send(()).unwrap();
        let response = job.join().unwrap();
        assert!(
            !worker.cancel_operation(token),
            "retired token, case {case}"
        );
        match (case, response) {
            (
                0,
                Some(KernelResponse::StepFailed {
                    path: actual,
                    error,
                }),
            ) => {
                assert_eq!(actual, path);
                assert_eq!(error, CANCELLED);
            }
            (
                1,
                Some(KernelResponse::SolidFailed {
                    body_id,
                    failure,
                    nothing_built,
                }),
            ) => {
                assert_eq!(body_id, body);
                assert_eq!(failure.feature, Some(feature));
                assert_eq!(failure.error, CANCELLED);
                assert!(!nothing_built, "retain the last valid body shape");
            }
            (2, Some(KernelResponse::RepairFailed { body_id, error }))
            | (6, Some(KernelResponse::MeshSolidFailed { body_id, error })) => {
                assert_eq!(body_id, body);
                assert_eq!(error, CANCELLED);
            }
            (
                3,
                Some(KernelResponse::SolidRead {
                    body_id,
                    asset: actual,
                    result,
                    elapsed: actual_elapsed,
                }),
            ) => {
                assert_eq!(body_id, body);
                assert_eq!(actual, asset);
                assert_eq!(actual_elapsed, elapsed);
                assert_eq!(result.unwrap_err(), CANCELLED);
            }
            (
                4,
                Some(KernelResponse::Measured {
                    body_id,
                    revision,
                    result,
                }),
            ) => {
                assert_eq!(body_id, body);
                assert_eq!(revision, 29);
                assert_eq!(result.unwrap_err(), CANCELLED);
            }
            (
                5,
                Some(KernelResponse::MinDistance {
                    body_id,
                    token,
                    result,
                }),
            ) => {
                assert_eq!(body_id, body);
                assert_eq!(token, 41);
                assert_eq!(result.unwrap_err(), CANCELLED);
            }
            (
                7,
                Some(KernelResponse::ShapeRefined {
                    body_id,
                    result,
                    elapsed: actual_elapsed,
                }),
            ) => {
                assert_eq!(body_id, body);
                assert_eq!(actual_elapsed, elapsed);
                assert_eq!(result.unwrap_err(), CANCELLED);
            }
            (
                8,
                Some(KernelResponse::ShapeMirrored {
                    body_id,
                    from: actual,
                    result,
                }),
            ) => {
                assert_eq!(body_id, body);
                assert!(Arc::ptr_eq(&actual, &from));
                assert_eq!(result.unwrap_err(), CANCELLED);
            }
            (9, None) => {}
            _ => panic!("cancelled success escaped or response identity changed, case {case}"),
        }
    }
}

#[test]
fn a_retired_token_cannot_cancel_its_replacement_before_response_delivery() {
    let worker = KernelWorker::spawn();
    let slot = Arc::clone(&worker.activity);
    let watch = watch_for(&slot);
    let body = Uuid::new_v4();
    lock(&slot).begin(&watch, None, Some(body), None);
    let old = worker.activity().unwrap().token;
    let (retired_tx, retired_rx) = channel();
    let (publish_tx, publish_rx) = channel();
    let job = thread::spawn(move || {
        let response = lock(&slot).finish(KernelResponse::Measured {
            body_id: body,
            revision: 7,
            result: Ok(Default::default()),
        });
        retired_tx.send(()).unwrap();
        publish_rx.recv().unwrap();
        response
    });
    retired_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!worker.cancel_operation(old));
    let replacement = watch_for(&worker.activity);
    lock(&worker.activity).begin(&replacement, None, Some(body), None);
    assert_ne!(worker.activity().unwrap().token, old);
    assert!(!worker.cancel_operation(old));
    assert!(!replacement.canceller().is_cancelled());
    publish_tx.send(()).unwrap();
    assert!(
        matches!(job.join().unwrap(), Some(KernelResponse::Measured {
        body_id, revision: 7, result: Ok(_),
    }) if body_id == body)
    );
}

#[test]
fn live_features_follow_real_op_indices_when_a_chain_resumes() {
    use kernel_api::{BooleanOp, Placement, PrimitiveKind};

    let body = Uuid::new_v4();
    let first = FeatureId(Uuid::new_v4());
    let last = FeatureId(Uuid::new_v4());
    let shared = BuildShared::default();
    let worker = KernelWorker::spawn();
    let slot = Arc::clone(&worker.build_activities[0]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink_slot = Arc::clone(&slot);
    let sink_seen = Arc::clone(&seen);
    let watch = Watch::with_stage_sink(move |stage: kernel_ogeom::Stage<'_>| {
        if stage.name.starts_with(kernel_ogeom::CONTEXT_PREFIX) && stage.progress.is_none() {
            let activity = lock(&sink_slot);
            let operation = activity.operation.as_ref().unwrap();
            let current = (operation.op_index, operation.feature);
            let mut seen = lock(&sink_seen);
            if seen.last() != Some(&current) {
                seen.push(current);
            }
        }
    });
    let cube = |length, origin, op| SolidOp::Primitive {
        kind: PrimitiveKind::Box {
            length,
            width: 2.0,
            height: 2.0,
        },
        placement: Placement {
            origin,
            ..Placement::default()
        },
        op,
    };
    let mut kernel = OgeomKernel::new();
    for (serial, length, expected) in [
        (
            1,
            2.0,
            vec![
                (Some(0), Some(first)),
                (Some(1), Some(first)),
                (Some(2), Some(last)),
            ],
        ),
        (2, 2.5, vec![(Some(2), Some(last))]),
    ] {
        lock(&seen).clear();
        lock(&slot).begin(&watch, Some(serial), Some(body), None);
        let request = BuildRequest {
            body_id: body,
            ops: vec![
                cube(2.0, [0.0; 3], BooleanOp::NewSolid),
                SolidOp::Refine,
                cube(length, [1.0, 0.0, 0.0], BooleanOp::Fuse),
            ],
            op_features: vec![first, first, last],
            detail: TessellationSettings::default(),
            preview: None,
            probes: Vec::new(),
            projections: Vec::new(),
            serial,
        };
        let (answer, reading) = kernel_ogeom::watched(&watch, || {
            crate::build(&mut kernel, &shared, &slot, &watch, request)
        });
        assert!(reading.is_none());
        assert_eq!(*lock(&seen), expected);
        // Arbitrary label text must not change the typed feature identity.
        kernel_ogeom::watched(&watch, || {
            kernel_ogeom::progress::context("Feature 999/999");
        });
        assert_eq!(lock(&slot).snapshot().unwrap().feature, Some(last));
        let KernelResponse::SolidBuilt {
            result,
            failed: None,
            ..
        } = &answer
        else {
            panic!("the complete chain builds");
        };
        let (_, hi) = result.bounds_mm.unwrap();
        assert_eq!(hi[0], (1.0 + length) as f32, "two overlapping boxes' union");
        if serial == 2 {
            let token = worker.activity().unwrap().token;
            assert!(
                worker.cancel_operation(token),
                "cancel after the real chain's final checkpoint"
            );
            assert!(
                matches!(lock(&slot).finish(answer), Some(KernelResponse::SolidFailed {
                failure, nothing_built: false, ..
            }) if failure.feature == Some(last) && failure.op_index == 2 && failure.error == CANCELLED)
            );
            assert!(!worker.cancel_operation(token));
        } else {
            assert!(matches!(
                lock(&slot).finish(answer),
                Some(KernelResponse::SolidBuilt { .. })
            ));
        }
        lock(&shared.book).running.remove(&serial);
    }
}
