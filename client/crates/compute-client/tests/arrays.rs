use compute_protocol::domain::{JobDef, digest};

#[test]
fn owner_gpu_examples_bind_each_input_and_require_no_funds() {
    for (definition, inputs) in [
        (
            include_str!("../../../examples/gpu-owner.json"),
            [
                include_str!("../../../examples/vector-0.json"),
                include_str!("../../../examples/vector-1.json"),
            ],
        ),
        (
            include_str!("../../../examples/gpu-embeddings-owner.json"),
            [
                include_str!("../../../examples/gpu-input-0.txt"),
                include_str!("../../../examples/gpu-input-1.txt"),
            ],
        ),
    ] {
        let job: JobDef = serde_json::from_str(definition).unwrap();
        job.validate().unwrap();
        assert_eq!(job.tasks.len(), inputs.len());
        assert_eq!(job.isolation, compute_protocol::wire::GPU_PROFILE);
        assert_eq!(job.resources.gpus, 1);
        assert_eq!(job.quote.asset, "owner");
        assert_eq!(job.quote.budget, 0);
        for (task, input) in job.tasks.iter().zip(inputs) {
            assert_eq!(task.input_sha256, digest(input.as_bytes()));
        }
    }
}
#[test]
fn ten_thousand_distinct_shards_fit_but_next_is_rejected() {
    let mut job: JobDef =
        serde_json::from_str(include_str!("../../../examples/gpu-array.json")).unwrap();
    let first = job.tasks[0].clone();
    job.tasks = (0u32..10000)
        .map(|idx| {
            let mut t = first.clone();
            t.input_sha256 = digest(&idx.to_be_bytes());
            t
        })
        .collect();
    job.concurrency = 10000;
    job.validate().unwrap();
    assert!(serde_json::to_vec(&job).unwrap().len() < compute_protocol::domain::MAX_BLOB);
    job.tasks.push(first);
    assert!(job.validate().is_err());
}
#[test]
fn confidential_execution_requires_qualified_host() {
    let mut job: JobDef = serde_json::from_str(include_str!("../../../examples/cpu.json")).unwrap();
    job.confidentiality = compute_protocol::domain::Confidentiality::AttestedHost;
    assert!(job.validate().is_err());
}

#[test]
fn customers_cannot_override_execution_or_silently_relax_assurance() {
    use compute_protocol::domain::JobDef;
    let base: serde_json::Value =
        serde_json::from_slice(include_bytes!("../../../examples/cpu.json")).unwrap();
    for field in [
        "command",
        "entrypoint",
        "env",
        "network",
        "devices",
        "mounts",
        "cap_add",
        "privileged",
        "runtime_args",
        "image",
    ] {
        let mut job = base.clone();
        job[field] = serde_json::json!("unapproved");
        assert!(serde_json::from_value::<JobDef>(job).is_err(), "{field}");
    }
    for field in ["script", "plugins", "remote_model_code", "url"] {
        let mut job = base.clone();
        job["tasks"][0]["parameters"][field] = serde_json::json!("unapproved");
        assert!(serde_json::from_value::<JobDef>(job).is_err(), "{field}");
    }
    let mut job = base.clone();
    job["execution_assurance"] = serde_json::json!("fresh-attested-execution");
    assert!(
        serde_json::from_value::<JobDef>(job)
            .unwrap()
            .validate()
            .is_err()
    );
    let mut job = base;
    job["quote"]["hardware_class"] = serde_json::json!("nvidia-exclusive-compute");
    assert!(
        serde_json::from_value::<JobDef>(job)
            .unwrap()
            .validate()
            .is_err()
    );
}

#[test]
fn paid_arrays_require_a_known_board_and_consistent_rate() {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/gpu-array.json")).unwrap();
    let mut job: JobDef = serde_json::from_value(value.clone()).unwrap();
    assert!(job.validate().is_ok());
    for (compute, memory) in [(0, 2), (2, 0), (0, 0)] {
        let mut partial = job.clone();
        let board = partial.quote.gpu_board.as_mut().unwrap();
        board.compute_unit_rate = compute;
        board.vram_gib_rate = memory;
        partial.quote.gpu_rate = board.active_second_rate();
        assert!(partial.validate().is_err());
    }
    job.quote.gpu_rate += 1;
    assert!(job.validate().is_err());
    job.quote.gpu_board = None;
    job.quote.meter = "cpu+gpu-active-v1".into();
    assert!(job.validate().is_err());
    value["quote"]["gpu_board"]["board"] = "unreviewed-device".into();
    assert!(serde_json::from_value::<JobDef>(value).is_err());
}
