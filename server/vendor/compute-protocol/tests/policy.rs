use compute_protocol::clock::UtcInstant;
use compute_protocol::{
    crypto::{generate_signing_key, sign, verify},
    domain::*,
};
use std::collections::BTreeSet;
use time::Duration;
use uuid::Uuid;
fn set<T: Ord>(x: T) -> BTreeSet<T> {
    BTreeSet::from([x])
}
fn window(weekday: u32, start: &str, end: &str) -> Window {
    Window {
        weekdays: vec![weekday],
        start: start.parse().unwrap(),
        end: end.parse().unwrap(),
        clip: None,
    }
}

#[test]
fn sharing_hours_agree_with_admission_and_keep_the_current_finish_deadline() {
    let (_, mut manifest, mut policy) = fixture();
    let now = "2026-12-07T15:01:00Z".parse::<UtcInstant>().unwrap();
    policy.windows = vec![
        window(1, "08:00:00", "08:03:00"),
        window(1, "08:02:00", "11:00:00"),
    ];
    manifest.issued = now;
    manifest.launch_by = now + Duration::seconds(20);
    manifest.expires = now + Duration::seconds(120);

    let status = policy.availability(now).unwrap();
    assert!(status.inside_hours);
    assert_eq!(
        status.finish_by.unwrap().to_rfc3339(),
        "2026-12-07T08:03:00-07:00"
    );
    assert_eq!(
        status.next_change.unwrap().to_rfc3339(),
        "2026-12-07T11:00:00-07:00"
    );
    assert!(policy.evaluate(&manifest, now).is_ok());
    manifest.expires += Duration::seconds(1);
    assert!(policy.evaluate(&manifest, now).is_err());

    policy.finish_before_close = false;
    assert!(policy.availability(now).unwrap().finish_by.is_none());
    assert!(policy.evaluate(&manifest, now).is_ok());
    assert!(
        !policy
            .availability(now - Duration::minutes(2))
            .unwrap()
            .inside_hours
    );
}

#[test]
fn offers_close_before_the_last_possible_start_and_reopen_after_dates_off() {
    let (_, _, mut policy) = fixture();
    let closing: UtcInstant = "2026-01-06T14:00:00Z".parse().unwrap();
    let minimum = Duration::seconds(21);
    let open = |p: &Policy, now| p.can_offer_at(now, now + minimum).unwrap();
    assert!(open(&policy, closing - minimum));
    assert!(!open(
        &policy,
        closing - minimum + Duration::microseconds(1)
    ));
    policy.finish_before_close = false;
    assert!(open(&policy, closing - Duration::microseconds(1)));
    assert!(!open(&policy, closing));
    policy.date_exceptions = vec![date_exception("2026-01-06", "2026-01-06")];
    assert!(!open(&policy, closing - minimum));
    let next_week = closing + Duration::days(7) - minimum;
    assert!(open(&policy, next_week));
    policy.paused = true;
    assert!(!open(&policy, next_week));
    policy.paused = false;
    policy.concurrency = 0;
    assert!(!open(&policy, next_week));
    policy.concurrency = 1;
    policy.max_seconds = 0;
    assert!(!open(&policy, next_week));
}

#[test]
fn offer_gate_matches_the_displayed_window_across_clock_changes() {
    let (_, _, mut policy) = fixture();
    policy.windows = vec![
        window(6, "22:00:00", "01:30:00"),
        window(7, "01:00:00", "02:15:00"),
        window(7, "01:45:00", "04:00:00"),
    ];
    for day in ["2024-11-03T04:00:00Z", "2026-03-08T04:00:00Z"] {
        let start: UtcInstant = day.parse().unwrap();
        for minute in (0..600).step_by(5) {
            let now = start + Duration::minutes(minute);
            let status = policy.availability(now).unwrap();
            for length in [21, 120, 3600] {
                let finish = now + Duration::seconds(length);
                let expected = status.inside_hours
                    && status.finish_by.is_some_and(|end| finish <= end.to_utc());
                assert_eq!(policy.can_offer_at(now, finish).unwrap(), expected);
            }
        }
    }
}

#[test]
fn sharing_hours_preserve_conservative_boundaries_when_clocks_change() {
    let (overnight, _, mut policy) = fixture();
    let snapshot = policy.availability(overnight).unwrap();
    assert!(snapshot.inside_hours);
    assert_eq!(
        snapshot.next_change.unwrap().to_rfc3339(),
        "2026-01-06T06:00:00-08:00"
    );

    let status = |policy: &Policy, utc: &str| policy.availability(utc.parse().unwrap()).unwrap();
    policy.windows = vec![window(7, "01:15:00", "02:00:00")];
    let first = status(&policy, "2024-11-03T08:30:00Z");
    assert!(!first.inside_hours);
    assert_eq!(
        first.next_change.unwrap().to_rfc3339(),
        "2024-11-03T01:15:00-08:00"
    );
    assert!(status(&policy, "2024-11-03T09:30:00Z").inside_hours);
    policy.windows = vec![window(7, "00:30:00", "01:45:00")];
    assert!(status(&policy, "2024-11-03T08:44:59Z").inside_hours);
    assert!(!status(&policy, "2024-11-03T08:45:00Z").inside_hours);
    policy.windows = vec![window(7, "01:15:00", "01:45:00")];
    assert!(!status(&policy, "2024-11-03T09:30:00Z").inside_hours);
    policy.windows = vec![window(7, "02:15:00", "05:00:00")];
    assert!(!status(&policy, "2024-03-10T10:30:00Z").inside_hours);
    assert!(status(&policy, "2024-03-17T10:30:00Z").inside_hours);
}

#[test]
fn shorter_sharing_hours_preserve_overnight_anchors_and_dst_closures() {
    let (_, mut manifest, mut policy) = fixture();
    let status = |policy: &Policy, time: &str| policy.availability(time.parse().unwrap()).unwrap();
    let weekday = window(1, "22:00:00", "06:00:00");
    let restriction = WindowClip {
        opens_after_seconds: 3 * 3600,
        closes_before_seconds: 3600,
    };
    assert!(weekday.allows_clip(&restriction));
    policy.windows = vec![Window {
        clip: Some(restriction),
        ..weekday
    }];
    assert!(!status(&policy, "2026-01-06T08:59:59Z").inside_hours);
    assert_eq!(
        status(&policy, "2026-01-06T09:00:00Z")
            .finish_by
            .unwrap()
            .to_rfc3339(),
        "2026-01-06T05:00:00-08:00"
    );
    assert!(!status(&policy, "2026-01-06T13:00:00Z").inside_hours);
    let signer = generate_signing_key().expect("test signing key");
    for (time, duration, allowed) in [
        ("2026-01-06T08:59:59Z", 120, false),
        ("2026-01-06T09:00:00Z", 120, true),
        ("2026-01-06T12:59:00Z", 120, false),
    ] {
        let now = time.parse::<UtcInstant>().unwrap();
        manifest.issued = now;
        manifest.launch_by = now + Duration::seconds(10);
        manifest.expires = now + Duration::seconds(duration);
        let signed = sign(&signer, "dispatch", &manifest).unwrap();
        let verified: Manifest = verify(&signer.verifying_key(), "dispatch", &signed).unwrap();
        assert_eq!(policy.evaluate(&verified, now).is_ok(), allowed);
    }

    policy.windows = vec![Window {
        clip: Some(WindowClip {
            opens_after_seconds: 3600,
            closes_before_seconds: 0,
        }),
        ..window(7, "02:15:00", "05:00:00")
    }];
    assert!(!status(&policy, "2024-03-10T10:30:00Z").inside_hours);
    assert!(status(&policy, "2024-03-17T10:30:00Z").inside_hours);
    policy.windows = vec![Window {
        clip: Some(WindowClip {
            opens_after_seconds: 0,
            closes_before_seconds: 3600,
        }),
        ..window(7, "00:00:00", "02:15:00")
    }];
    assert!(!status(&policy, "2024-03-10T08:30:00Z").inside_hours);
    policy.windows = vec![Window {
        clip: Some(WindowClip {
            opens_after_seconds: 2700,
            closes_before_seconds: 4500,
        }),
        ..window(7, "00:30:00", "03:00:00")
    }];
    assert!(!status(&policy, "2024-11-03T08:30:00Z").inside_hours);
    assert!(!status(&policy, "2024-11-03T09:30:00Z").inside_hours);
}

fn date_exception(from: &str, through: &str) -> DateException {
    DateException {
        from: from.parse().unwrap(),
        through: through.parse().unwrap(),
    }
}

#[test]
fn date_exception_closes_both_sides_of_overnight_work_and_limits_admission() {
    let (_, mut manifest, mut policy) = fixture();
    policy.windows = vec![
        window(1, "22:00:00", "06:00:00"),
        window(2, "22:00:00", "06:00:00"),
    ];
    policy.date_exceptions = vec![date_exception("2026-01-06", "2026-01-06")];
    let before = "2026-01-06T07:59:00Z".parse::<UtcInstant>().unwrap();
    let status = policy.availability(before).unwrap();
    assert_eq!(
        status.finish_by.unwrap().to_rfc3339(),
        "2026-01-06T00:00:00-08:00"
    );
    assert!(status.inside_hours);
    manifest.issued = before;
    manifest.launch_by = before + Duration::seconds(10);
    manifest.expires = before + Duration::seconds(120);
    assert!(policy.evaluate(&manifest, before).is_err());
    policy.finish_before_close = false;
    assert!(policy.evaluate(&manifest, before).is_ok());

    let during = before + Duration::minutes(1);
    let status = policy.availability(during).unwrap();
    assert!(!status.inside_hours);
    assert!(status.date_exception_active);
    assert_eq!(status.local_date.to_string(), "2026-01-06");
    assert_eq!(
        status.next_change.unwrap().to_rfc3339(),
        "2026-01-07T00:00:00-08:00"
    );
    manifest.issued = during;
    manifest.launch_by = during + Duration::seconds(10);
    manifest.expires = during + Duration::seconds(120);
    assert!(policy.evaluate(&manifest, during).is_err());
}

#[test]
fn overlapping_date_exceptions_follow_local_dst_and_reopen_on_weekly_hours() {
    let (_, _, mut policy) = fixture();
    policy.windows = (1..=7)
        .map(|day| window(day, "00:00:00", "00:00:00"))
        .collect();
    policy.date_exceptions = vec![
        date_exception("2026-03-09", "2026-03-10"),
        date_exception("2026-03-08", "2026-03-09"),
        date_exception("2024-11-03", "2024-11-03"),
    ];
    let status = |value: &str| policy.availability(value.parse().unwrap()).unwrap();
    assert!(!status("2026-03-08T07:59:59Z").date_exception_active);
    assert!(status("2026-03-08T08:00:00Z").date_exception_active);
    let spring = status("2026-03-09T07:00:00Z");
    assert!(!spring.inside_hours);
    assert_eq!(
        spring.next_change.unwrap().to_rfc3339(),
        "2026-03-11T00:00:00-07:00"
    );
    assert!(status("2026-03-11T07:00:00Z").inside_hours);
    assert!(status("2024-11-04T07:59:59Z").date_exception_active);
    assert!(status("2024-11-04T08:00:00Z").inside_hours);
    assert!(!date_exception("2026-01-02", "2026-01-01").valid());
    assert!(!date_exception("2026-01-01", "2027-01-02").valid());
}

fn fixture() -> (UtcInstant, Manifest, Policy) {
    let now: UtcInstant = "2026-01-06T09:00:00Z".parse().unwrap();
    let tenant = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let resources = Resources {
        cpu_millis: 1000,
        ram_mib: 256,
        scratch_mib: 8,
        gpus: 0,
    };
    let image = format!("pool/line-stats@sha256:{}", "a".repeat(64));
    let template = Template {
        kind: Kind::LineStats,
        version: 1,
        image: image.clone(),
        publisher: "review".into(),
        sbom_sha256: "b".repeat(64),
        provenance_sha256: "c".repeat(64),
        license: "Apache-2.0".into(),
        max: resources.clone(),
        timeout_s: 120,
        output_bytes: 1024,
    };
    let m = Manifest {
        credit_share: None,
        protocol: compute_protocol::PROTOCOL,
        node: Uuid::new_v4(),
        tenant,
        job: Uuid::new_v4(),
        occurrence: Uuid::new_v4(),
        task: Uuid::new_v4(),
        attempt,
        fence: 1,
        template,
        shard: Shard {
            input_sha256: "d".repeat(64),
            parameters: Parameters::LineStats {},
        },
        pool: "demo".into(),
        isolation: "runsc-cpu-v1".into(),
        resources: resources.clone(),
        gpu_vram_mib: None,
        gpu_uuids: vec![],
        quote: Quote {
            hardware_class: None,
            gpu_board: None,
            gpu_overflow: None,
            asset: "owner".into(),
            meter: "cpu-v1".into(),
            cpu_rate: 0,
            gpu_rate: 0,
            budget: 0,
        },
        max_output_bytes: 1024,
        output: format!("attempts/{tenant}/{attempt}/result"),
        timeout_s: 100,
        recovery_s: 180,
        result_recipient: "age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29".into(),
        issued: now,
        launch_by: now + Duration::seconds(20),
        expires: now + Duration::seconds(120),
    };
    let p = Policy {
        revision: 3,
        owner: tenant,
        organizations: set(tenant),
        pools: set("demo".into()),
        templates: set("line-stats/1".into()),
        images: set(image),
        profiles: set("runsc-cpu-v1".into()),
        gpu_uuids: BTreeSet::new(),
        limits: resources,
        concurrency: 1,
        max_seconds: 200,
        timezone: "America/Vancouver".into(),
        windows: vec![Window {
            weekdays: vec![1],
            start: "22:00:00".parse().unwrap(),
            end: "06:00:00".parse().unwrap(),
            clip: None,
        }],
        date_exceptions: Vec::new(),
        finish_before_close: true,
        assets: set("owner".into()),
        paid_gpu_results: false,
        paid_cpu_meter: Default::default(),
        min_cpu_rate: 0,
        min_gpu_rate: 0,
        asset_rate_floors: None,
        paused: false,
    };
    (now, m, p)
}

#[test]
fn signed_dispatch_cannot_expand_provider_policy() {
    let (now, m, mut p) = fixture();
    let key = generate_signing_key().expect("test signing key");
    let dispatch = sign(&key, "dispatch", &m).unwrap();
    let verified: Manifest = verify(&key.verifying_key(), "dispatch", &dispatch).unwrap();
    p.evaluate(&verified, now).unwrap();
    p.limits.cpu_millis = 500;
    assert!(p.evaluate(&verified, now).is_err());
    p.limits.cpu_millis = 1000;
    p.paused = true;
    assert!(p.evaluate(&verified, now).is_err());
    p.paused = false;
    assert!(p.evaluate(&verified, m.launch_by).is_err());
    let mut tampered = dispatch;
    tampered.payload = tampered.payload.replace("cpu-v1", "gpu-v1");
    assert!(verify::<Manifest>(&key.verifying_key(), "dispatch", &tampered).is_err());
}

#[test]
fn gpu_memory_failure_requires_bound_measurements_and_explicit_billing() -> anyhow::Result<()> {
    use compute_protocol::{
        gpu_memory::{GpuMemoryFailure, OverflowTerms, RetryClass, retry_class},
        gpu_tariff::{GpuBoardTariff, NvidiaBoard::*},
        wire::TerminationRecord,
    };
    let (_, mut m, _) = fixture();
    let board = GpuBoardTariff {
        board: Rtx4070Ti,
        compute_unit_rate: 2,
        vram_gib_rate: 2,
    };
    let larger = GpuBoardTariff {
        board: Rtx5070Ti,
        ..board
    };
    m.resources.gpus = 1;
    m.gpu_uuids = vec!["GPU-fixture".into()];
    m.quote.asset = "contribution".into();
    m.quote.hardware_class = None;
    m.quote.meter = "cpu+gpu-active-v2".into();
    m.quote.cpu_rate = 20;
    m.quote.gpu_board = Some(board);
    m.quote.gpu_rate = board.active_second_rate();
    m.quote.gpu_overflow = Some(OverflowTerms {
        charge_verified_usage: true,
        retry_boards: vec![larger],
    });
    let mut evidence = GpuMemoryFailure {
        termination: TerminationRecord::for_manifest(&m)?,
        gpu_uuid: "GPU-fixture".into(),
        usable_vram_mib: 12200,
        cpu_us: Some(1_000_000),
        gpu_coverage_us: 2_000_000,
        gpu_active_pct_us: 100_000_000,
    };
    assert_eq!(evidence.verify_usage(&m, 4_000_000)?, 124);
    evidence.gpu_coverage_us = 0;
    assert!(evidence.verify_usage(&m, 4_000_000).is_err());
    evidence.gpu_active_pct_us = 0;
    assert_eq!(evidence.verify_usage(&m, 4_000_000)?, 20);
    evidence.gpu_uuid = "GPU-other".into();
    assert!(evidence.verify_usage(&m, 4_000_000).is_err());
    evidence.gpu_uuid = "GPU-fixture".into();
    m.quote.gpu_overflow.as_mut().unwrap().charge_verified_usage = false;
    assert!(evidence.verify_usage(&m, 4_000_000).is_err());
    evidence.termination = TerminationRecord::for_manifest(&m)?;
    assert_eq!(evidence.verify_usage(&m, 4_000_000)?, 0);
    assert_eq!(retry_class(1, 1, 2), Some(RetryClass::SameVram));
    assert_eq!(retry_class(2, 2, 2), Some(RetryClass::LargerVram));
    assert_eq!(retry_class(3, 3, 3), None);
    assert_eq!(retry_class(2, 2, 1), None);
    assert_eq!(
        RetryClass::SameVram.quotes(&m.quote, Rtx4070Ti),
        vec![m.quote.clone()]
    );
    let approved = RetryClass::LargerVram.quotes(&m.quote, Rtx4070Ti);
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0].gpu_board, Some(larger));
    assert_eq!(approved[0].budget, m.quote.budget);
    assert!(
        RetryClass::LargerVram
            .quotes(&m.quote, Rtx5070Ti)
            .is_empty()
    );
    Ok(())
}

#[test]
fn signed_class_and_rates_must_match_the_providers_offer() {
    let (now, mut m, mut p) = fixture();
    let key = generate_signing_key().expect("test signing key");
    let allowed = |m: &Manifest, p: &Policy| {
        let envelope = sign(&key, "dispatch", m).unwrap();
        let signed = verify(&key.verifying_key(), "dispatch", &envelope).unwrap();
        p.evaluate(&signed, now).is_ok()
    };
    p.assets = set("contribution".into());
    p.min_cpu_rate = 30;
    p.min_gpu_rate = 400;
    m.quote.asset = "contribution".into();
    m.quote.budget = 100_000;
    m.quote.cpu_rate = 30;
    assert!(!allowed(&m, &p)); // A provider cannot earn credits on its own job.
    p.owner = Uuid::new_v4();
    m.quote.budget = 3_059;
    assert!(!allowed(&m, &p));
    m.quote.budget = 3_060;
    assert!(allowed(&m, &p));
    let mut legacy = serde_json::to_value(&p).unwrap();
    legacy.as_object_mut().unwrap().remove("paid_cpu_meter");
    let legacy: Policy = serde_json::from_value(legacy).unwrap();
    p.paid_cpu_meter = PaidCpuMeter::Accumulated;
    assert!(!allowed(&m, &p));
    m.quote.meter = "cpu-v2".into();
    assert!(!allowed(&m, &legacy));
    assert!(allowed(&m, &p));
    m.quote.cpu_rate = 29;
    assert!(!allowed(&m, &p));
    m.quote.cpu_rate = 30;
    m.quote.gpu_rate = 400;
    assert!(!allowed(&m, &p));

    m.template.kind = Kind::VectorAdd;
    m.template.max.gpus = 1;
    m.shard.parameters = Parameters::VectorAdd {
        elements: 16,
        seed: 1,
    };
    m.resources.gpus = 1;
    m.gpu_uuids = vec!["GPU-local-approved".into()];
    m.isolation = "runsc-nvidia-v1".into();
    m.quote.meter = "cpu+gpu-active-v1".into();
    p.templates = set("vector-add/1".into());
    p.profiles = set(m.isolation.clone());
    p.limits.gpus = 1;
    p.gpu_uuids = set(m.gpu_uuids[0].clone());
    // Pricing an activity tariff never authorizes shared-device execution.
    m.quote.budget = 43_860;
    assert_eq!(m.maximum().unwrap(), 43_860);
    assert!(p.accepts_rates("contribution", 30, Some(400)));
    assert!(!p.accepts_rates("contribution", 30, Some(399)));
    assert!(!p.accepts_rates("contribution", 29, Some(400)));
    assert!(!allowed(&m, &p));
    let floors = serde_json::json!({"contribution":{"cpu":10,"gpu":399},"purchased-usd":{"cpu":31,"gpu":420}});
    p.asset_rate_floors = Some(serde_json::from_value(floors.clone()).unwrap());
    assert!(p.accepts_rates("contribution", 30, Some(400)));
    assert!(!p.accepts_rates("contribution", 30, Some(399)));
    assert!(!p.accepts_rates("purchased-usd", 30, Some(420)));
    assert!(!p.accepts_rates("purchased-usd", 31, Some(419)));
    assert!(p.accepts_rates("purchased-usd", 31, Some(420)));
    p.asset_rate_floors.as_mut().unwrap().purchased_usd = None;
    assert!(!p.accepts_rates("purchased-usd", 31, Some(420)));
    let mut bad_policy = serde_json::to_value(&p).unwrap();
    bad_policy["asset_rate_floors"]["purchased_usd"] = floors["purchased-usd"].clone();
    assert!(serde_json::from_value::<Policy>(bad_policy).is_err());
    p.min_cpu_rate = -1;
    assert!(!p.accepts_rates("contribution", 30, Some(400)));
    p.min_cpu_rate = 0;
    p.min_gpu_rate = 0;
    p.asset_rate_floors = None;
    m.quote.meter = "gpu-result-v1".into();
    m.quote.cpu_rate = 0;
    m.quote.gpu_rate = 0;
    m.quote.budget = CREDIT;
    m.credit_share = m.quote.credit_share(0, 3);
    assert!(!allowed(&m, &p));
    p.paid_gpu_results = true;
    assert!(allowed(&m, &p));
    m.credit_share = None;
    assert!(!allowed(&m, &p));
    m.credit_share = m.quote.credit_share(3, 3);
    assert!(!allowed(&m, &p));
    m.credit_share = m.quote.credit_share(0, 3);
    m.quote.budget = CREDIT - 1;
    assert!(!allowed(&m, &p));
    m.quote.budget = CREDIT;
    assert!(allowed(&m, &p));
    m.gpu_uuids[0] = "GPU-unshared".into();
    assert!(!allowed(&m, &p));
    m.gpu_uuids[0] = "GPU-local-approved".into();
    p.limits.ram_mib -= 1;
    assert!(!allowed(&m, &p));
}

#[test]
fn template_license_metadata_is_bounded() {
    let (_, mut manifest, _) = fixture();
    manifest.template.license = "MIT OR Apache-2.0".into();
    assert!(manifest.template.validate().is_ok());
    manifest.template.license = "x".repeat(513);
    assert!(manifest.template.validate().is_err());
}

#[test]
fn attempt_maximum_rounds_fractional_cpu_up_once() {
    let (_, mut manifest, _) = fixture();
    manifest.resources.cpu_millis = 125;
    manifest.quote.asset = "contribution".into();
    manifest.quote.cpu_rate = 3;
    let cost = manifest
        .quote
        .attempt_maximum(&manifest.resources, 1)
        .unwrap();
    assert_eq!((cost.cpu, cost.gpu, cost.total), (2, 0, 2));
}

#[test]
fn result_recipient_requires_a_valid_native_encryption_key() {
    use bech32::{ToBase32, Variant, encode};
    let valid = "age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29";
    assert!(result_recipient_ok(valid));
    let mut checksum = valid.to_owned();
    checksum.replace_range(61.., "q");
    assert!(!result_recipient_ok(&checksum));
    assert!(!result_recipient_ok(&valid.to_uppercase()));
    for first in [0, 1] {
        let mut raw = [0u8; 32];
        raw[0] = first;
        assert!(!result_recipient_ok(
            &encode("age", raw.to_base32(), Variant::Bech32).unwrap()
        ));
    }
    assert!(!result_recipient_ok(
        &encode("age", [9u8; 32].to_base32(), Variant::Bech32m).unwrap()
    ));
    assert!(!result_recipient_ok(
        &encode("age", [9u8; 31].to_base32(), Variant::Bech32).unwrap()
    ));
}

#[test]
fn signed_dispatch_cannot_select_a_malformed_result_key() {
    let (now, mut manifest, policy) = fixture();
    manifest.result_recipient = format!("age1{}", "a".repeat(58));
    let signer = generate_signing_key().expect("test signing key");
    let envelope = sign(&signer, "dispatch", &manifest).unwrap();
    let verified: Manifest = verify(&signer.verifying_key(), "dispatch", &envelope).unwrap();
    assert!(policy.evaluate(&verified, now).is_err());
}

#[test]
fn customer_validation_is_bound_to_the_signed_dispatch() -> anyhow::Result<()> {
    use compute_protocol::peer::{Address, Content, Delivery, Permit, ResultRead, Ticket};
    let (now, mut manifest, _) = fixture();
    manifest.template.kind = Kind::WavFlac;
    manifest.shard.parameters = Parameters::WavFlac { compression: 5 };
    let key = ed25519_dalek::SigningKey::from_bytes(&[11; 32]);
    let authorization = sign(&key, "dispatch", &manifest)?;
    let permit = Permit {
        source: "a".repeat(64),
        receiver: "b".repeat(64),
        transfer: Uuid::new_v4(),
        content: Content::EncryptedResult,
        sha256: "c".repeat(64),
        bytes: 400,
        fence: manifest.fence,
        attempt: manifest.attempt,
        tenant: manifest.tenant,
        result_recipient: manifest.result_recipient.clone(),
        expires: now + Duration::seconds(30),
    };
    let read = ResultRead {
        tenant: manifest.tenant,
        attempt: Some(manifest.attempt),
        result_sha256: permit.sha256.clone(),
        receiver: permit.receiver.clone(),
        expires: permit.expires,
        direct: Vec::new(),
    };
    let mut delivery = Delivery {
        ticket: Ticket {
            peer: Address {
                id: permit.source.clone(),
                direct: vec![],
            },
            permit: sign(&key, "peer-read", &permit)?,
        },
        job: manifest.job,
        task: manifest.task,
        template: "wav-flac".into(),
        parameters: manifest.shard.parameters.clone(),
        input_sha256: manifest.shard.input_sha256.clone(),
    };
    let check = |delivery: &Delivery| {
        delivery.verify_dispatch(
            &key.verifying_key(),
            &authorization,
            &read,
            &manifest.result_recipient,
            now,
        )
    };
    assert_eq!(check(&delivery)?, manifest);
    delivery.input_sha256 = "e".repeat(64);
    assert!(check(&delivery).is_err());
    delivery.input_sha256 = manifest.shard.input_sha256.clone();
    delivery.parameters = Parameters::WavFlac { compression: 3 };
    assert!(check(&delivery).is_err());
    delivery.parameters = manifest.shard.parameters.clone();
    delivery.task = Uuid::new_v4();
    assert!(check(&delivery).is_err());
    delivery.task = manifest.task;
    assert!(
        delivery
            .verify_dispatch(
                &key.verifying_key(),
                &authorization,
                &read,
                "different-recipient",
                now
            )
            .is_err()
    );
    let mut different = permit.clone();
    different.fence += 1;
    delivery.ticket.permit = sign(&key, "peer-read", &different)?;
    assert!(check(&delivery).is_err());
    different = permit;
    different.bytes = manifest.max_output_bytes + 1;
    delivery.ticket.permit = sign(&key, "peer-read", &different)?;
    assert!(check(&delivery).is_err());
    Ok(())
}

#[test]
fn equivalent_noncanonical_envelopes_are_rejected() {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let signed = sign(&key, "peer-admitted", &42u32).unwrap();
    assert_eq!(
        verify::<u32>(&key.verifying_key(), "peer-admitted", &signed).unwrap(),
        42
    );
    for signature in [
        signed.signature.to_uppercase(),
        signed.signature.repeat(2),
        signed.signature[2..].to_string(),
    ] {
        assert_ne!(signature, signed.signature);
        let mut altered = signed.clone();
        altered.signature = signature;
        assert!(verify::<u32>(&key.verifying_key(), "peer-admitted", &altered).is_err());
    }
}

#[test]
fn cpu_minimum_does_not_double_count_usage_or_fractional_carry() -> anyhow::Result<()> {
    use compute_protocol::usage::accepted_charge;
    let (now, mut m, mut p) = fixture();
    p.owner = Uuid::new_v4();
    p.assets = set("contribution".into());
    m.quote.asset = "contribution".into();
    m.quote.meter = "cpu-v3".into();
    m.quote.cpu_rate = 500_000;
    m.quote.budget = 51 * CREDIT;
    m.credit_share = m.quote.credit_share(0, 1);
    assert!(p.evaluate(&m, now).is_err());
    p.paid_cpu_meter = PaidCpuMeter::JobMinimum;
    p.evaluate(&m, now)?;
    assert_eq!(m.maximum()?, 51 * CREDIT);
    assert_eq!(accepted_charge(&m, 1, 500_000)?, (CREDIT, 500_000));
    assert_eq!(accepted_charge(&m, 3_000_001, 500_000)?, (1_500_001, 0));
    for count in [1, 3, 9, 100, 199, 10000] {
        let total = (0..count)
            .map(|index| {
                m.credit_share = m.quote.credit_share(index, count);
                accepted_charge(&m, 1, 0).unwrap().0
            })
            .sum::<i64>();
        assert_eq!(total, CREDIT);
    }
    Ok(())
}
