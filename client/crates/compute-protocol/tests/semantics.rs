use compute_protocol::clock::UtcInstant;
use compute_protocol::{
    crypto::{generate_signing_key, sign, verify},
    domain::*,
    schedule::{Timing, upcoming},
    usage::*,
};
use serde_json::json;
fn instant(s: &str) -> UtcInstant {
    s.parse().unwrap()
}

#[test]
fn transfer_lifetime_handles_the_end_of_the_timestamp_range() {
    use compute_protocol::peer::{Content, Permit};
    let expires = instant("9999-12-31T23:59:59.999999999Z");
    let permit = Permit {
        transfer: uuid::Uuid::nil(),
        result_recipient: String::new(),
        source: "a".repeat(64),
        receiver: "b".repeat(64),
        tenant: uuid::Uuid::nil(),
        attempt: uuid::Uuid::nil(),
        fence: 1,
        content: Content::Input,
        sha256: "c".repeat(64),
        bytes: 1,
        expires,
    };
    let check = |seconds| {
        permit.authorize(
            &permit.source,
            &permit.receiver,
            expires - time::Duration::seconds(seconds),
        )
    };
    assert!(check(1).is_ok());
    assert!(check(65).is_ok());
    assert!(check(66).is_err());
    assert!(check(0).is_err());
}

#[test]
fn cpu_receipts_cannot_settle_a_gpu_quote() {
    let mut resources = Resources {
        cpu_millis: 1000,
        ram_mib: 256,
        scratch_mib: 16,
        gpus: 0,
    };
    let mut quote = Quote {
        asset: "contribution".into(),
        meter: "cpu-v1".into(),
        hardware_class: None,
        gpu_board: None,
        gpu_overflow: None,
        cpu_rate: 30,
        gpu_rate: 0,
        budget: 50000,
    };
    assert_eq!(
        cpu_receipt_charge(&resources, &quote, 7_000_000).unwrap(),
        210
    );
    resources.gpus = 1;
    assert!(cpu_receipt_charge(&resources, &quote, 7_000_000).is_err());
    quote.meter = "cpu+gpu-active-v1".into();
    quote.gpu_rate = 400;
    assert!(quote.valid(true));
    assert!(cpu_receipt_charge(&resources, &quote, 7_000_000).is_err());
    // Pure tariff arithmetic using a supplied estimate, without claiming a GPU run.
    assert_eq!(price(7_000_000, 350_000_000, 30, 400).unwrap(), 1610);
}
#[test]
fn saved_cron_fields_preserve_their_calendar_meaning() {
    let next = |expression: &str, after: &str| {
        upcoming(
            &Timing::Cron {
                expression: expression.into(),
                timezone: "UTC".into(),
            },
            instant(after),
            1,
        )
    };
    for (expression, after, expected) in [
        (
            "0 0 1 * Monday",
            "2024-01-01T00:00:00Z",
            "2024-04-01T00:00:00Z",
        ),
        (
            "2/15 10 * * THURS",
            "2024-01-04T10:02:00Z",
            "2024-01-04T10:17:00Z",
        ),
        (
            "0 0 29 FEB *",
            "2024-02-29T00:00:00Z",
            "2028-02-29T00:00:00Z",
        ),
        ("0 0 31 * *", "2024-01-31T23:59:00Z", "2024-03-31T00:00:00Z"),
        (
            "0 0 ? * MON",
            "2024-01-05T00:00:59.50Z",
            "2024-01-08T00:00:00Z",
        ),
        (
            "0 9 * * 7",
            "2024-01-05T09:00:59.50Z",
            "2024-01-06T09:00:00Z",
        ),
        (
            "* * * * *",
            "2024-01-01T00:00:59.99Z",
            "2024-01-01T00:01:00Z",
        ),
    ] {
        assert_eq!(
            next(expression, after).unwrap(),
            [instant(expected)],
            "{expression}"
        );
    }
    for invalid in ["0 9 * * 0", "60 * * * *", "0 24 * * *", "* * * ? *"] {
        assert!(next(invalid, "2024-01-01T00:00:00Z").is_err());
    }
}

#[test]
fn vancouver_gap_skips_day() {
    let t = Timing::Cron {
        expression: "30 2 * * *".into(),
        timezone: "America/Vancouver".into(),
    };
    assert_eq!(
        upcoming(&t, instant("2024-03-10T00:00:00Z"), 1).unwrap(),
        [instant("2024-03-11T09:30:00Z")]
    );
}
#[test]
fn vancouver_fold_uses_earlier_once() {
    let t = Timing::Cron {
        expression: "30 1 * * *".into(),
        timezone: "America/Vancouver".into(),
    };
    assert_eq!(
        upcoming(&t, instant("2024-11-03T00:00:00Z"), 2).unwrap(),
        [
            instant("2024-11-03T08:30:00Z"),
            instant("2024-11-04T09:30:00Z")
        ]
    );
}
#[test]
fn named_local_start_uses_the_same_rules_as_recurrence() {
    use compute_protocol::schedule::LocalStart;

    let resolve = |date: &str, time: &str, timezone: &str| {
        LocalStart {
            date: date.into(),
            time: time.into(),
            timezone: timezone.into(),
        }
        .candidates()
    };
    assert_eq!(
        resolve("2030-01-10", "13:15", "America/Vancouver").unwrap(),
        ["2030-01-10T13:15:00-07:00"]
    );
    assert_eq!(
        resolve("2030-11-03", "01:30", "America/Toronto").unwrap(),
        ["2030-11-03T01:30:00-04:00", "2030-11-03T01:30:00-05:00"]
    );
    assert!(
        resolve("2030-03-10", "02:30", "America/Toronto")
            .unwrap()
            .is_empty()
    );
    assert!(resolve("2030-02-30", "09:00", "UTC").is_err());
    assert!(resolve("2030-01-10", "09:00", "America/Nowhere").is_err());
}

#[test]
fn guided_weekdays_and_named_weekday_use_local_clock_time() {
    use compute_protocol::schedule::{Timing, upcoming};

    let after = instant("2026-10-30T16:00:00Z");
    let occurrences = |expression: &str| {
        upcoming(
            &Timing::Cron {
                expression: expression.into(),
                timezone: "America/Vancouver".into(),
            },
            after,
            2,
        )
        .unwrap()
    };
    assert_eq!(
        occurrences("30 8 * * MON-FRI"),
        [
            instant("2026-11-02T15:30:00Z"),
            instant("2026-11-03T15:30:00Z")
        ]
    );
    assert_eq!(occurrences("0 9 * * 1"), occurrences("0 9 * * SUN"));
    assert_eq!(
        occurrences("45 16 * * WED"),
        [
            instant("2026-11-04T23:45:00Z"),
            instant("2026-11-11T23:45:00Z")
        ]
    );
}

#[test]
fn strict_parameters() {
    assert!(
        serde_json::from_value::<Parameters>(
            json!({"kind":"embeddings","max_tokens":32,"trust_remote_code":true})
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<Shard>(
            r#"{"input_sha256":"a","input_sha256":"b","parameters":{"kind":"line-stats"}}"#
        )
        .is_err()
    );
}
#[test]
fn previous_ed25519_keys_and_envelopes_remain_compatible() {
    use compute_protocol::crypto::{Envelope, verifying};

    // Generated by ed25519-dalek 2.2.0 with a public test seed.
    let key =
        verifying("ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c").unwrap();
    let signature = concat!(
        "112c21aadb4b8cef9fb6b7b0f893212fa362602baece1a50568273a93e2ad529",
        "768feee6069ef9d970bd28f2d890634ef425e62650cfd8ef6854f171f21dce02"
    );
    let old = Envelope {
        kid: "fe812c12f3ab4ce6ac5db69ac352f906cb1b11ef43fb33e252ef7ff552263889".into(),
        purpose: "compatibility-test".into(),
        payload: r#"{"fixture":"legacy peer"}"#.into(),
        signature: signature.into(),
    };
    let data: serde_json::Value = verify(&key, &old.purpose, &old).unwrap();
    assert_eq!(data, json!({"fixture": "legacy peer"}));
    let stored_key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    assert_eq!(stored_key.verifying_key(), key);
    assert_eq!(
        sign(&stored_key, &old.purpose, &data).unwrap().signature,
        signature
    );
}

#[test]
fn signing_domain_integrity() {
    let k = generate_signing_key().expect("test signing key");
    let mut e = sign(&k, "test", &json!({"x":1})).unwrap();
    assert!(verify::<serde_json::Value>(&k.verifying_key(), "lease", &e).is_err());
    e.payload = "{\"x\":2}".into();
    assert!(verify::<serde_json::Value>(&k.verifying_key(), "test", &e).is_err());
}
#[test]
fn samples_and_rate() {
    let mut g = GpuUsage::default();
    g.add(1_000_000, Some(80)).unwrap();
    g.add(1_000_000, Some(0)).unwrap();
    g.add(1_000_000, None).unwrap();
    assert_eq!(g.allocated_us, 3_000_000);
    assert_eq!(g.covered_us, 2_000_000);
    assert_eq!(price(40_000_000, g.active_pct_us, 2, 10).unwrap(), 88);
    assert!(g.add(100, Some(101)).is_err());
}
#[test]
fn known_answer() {
    let s: serde_json::Value = serde_json::from_slice(&line_stats(b"a b\nc\n").unwrap()).unwrap();
    assert_eq!(s["words"], 3);
    assert_eq!(s["lines"], 2);
    assert_eq!(s["bytes"], 6);
    assert!(line_stats(&[255]).is_err());
}

#[test]
fn split_cpu_usage_conserves_earnings_at_negotiated_rates() {
    use rand::{Rng, SeedableRng};
    let mut rng = rand::rngs::StdRng::seed_from_u64(2048);
    let resources = Resources {
        cpu_millis: 1000,
        ram_mib: 256,
        scratch_mib: 16,
        gpus: 0,
    };
    let mut quote = Quote {
        asset: "contribution".into(),
        meter: "cpu-v2".into(),
        hardware_class: None,
        gpu_board: None,
        gpu_overflow: None,
        cpu_rate: 1,
        gpu_rate: 0,
        budget: i64::MAX,
    };
    let mut carry = 0;
    let mut charged = 0i128;
    let mut exact = 0i128;
    for _ in 0..10_000 {
        let cpu_us = rng.gen_range(0..=2_000_000);
        quote.cpu_rate = rng.gen_range(0..=1_000_000);
        let (amount, next) = cpu_settlement(&resources, &quote, cpu_us, carry).unwrap();
        assert!(amount <= quote.attempt_maximum(&resources, 2).unwrap().total);
        charged += i128::from(amount);
        exact += i128::from(quote.cpu_rate) * i128::from(cpu_us);
        carry = next;
        assert_eq!(charged * 1_000_000 + i128::from(carry), exact);
    }
    for invalid in [-1, 1_000_000] {
        assert!(cpu_settlement(&resources, &quote, 1, invalid).is_err());
    }
    assert!(cpu_receipt_charge(&resources, &quote, 1).is_err());
    quote.meter = "cpu-v1".into();
    assert!(cpu_settlement(&resources, &quote, 1, 1).is_err());
}

#[test]
fn gpu_board_pricing_separates_activity_capacity_and_unobserved_time() {
    use compute_protocol::domain::Quote;
    use compute_protocol::gpu_tariff::{GpuBoardTariff, NvidiaBoard};
    use compute_protocol::usage::{GpuUsage, price};

    let tariff = GpuBoardTariff {
        board: NvidiaBoard::Rtx4070Ti,
        compute_unit_rate: 2,
        vram_gib_rate: 2,
    };
    let larger = GpuBoardTariff {
        board: NvidiaBoard::Rtx5070Ti,
        ..tariff
    };
    assert_eq!((tariff.compute_rate(), tariff.memory_rate()), (80, 24));
    assert_eq!((larger.compute_rate(), larger.memory_rate()), (88, 32));
    let mut usage = GpuUsage::default();
    usage.add(4_000_000, Some(50)).unwrap();
    usage.add(3_000_000, Some(0)).unwrap();
    usage.add(3_000_000, None).unwrap();
    assert_eq!(
        (usage.allocated_us, usage.covered_us),
        (10_000_000, 7_000_000)
    );
    for (board, charge) in [(tariff, 208), (larger, 240)] {
        let mut quote = Quote {
            hardware_class: None,
            gpu_board: Some(board),
            gpu_overflow: None,
            asset: "contribution".into(),
            meter: "cpu+gpu-active-v2".into(),
            cpu_rate: 0,
            gpu_rate: board.active_second_rate(),
            budget: 1000,
        };
        assert!(quote.valid(true));
        assert!(!quote.valid(false));
        assert_eq!(
            price(0, usage.active_pct_us, 0, quote.gpu_rate).unwrap(),
            charge
        );
        quote.gpu_rate += 1;
        assert!(!quote.valid(true));
    }
}
