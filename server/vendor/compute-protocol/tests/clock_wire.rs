use compute_protocol::clock::UtcInstant;
use compute_protocol::{
    crypto::sign,
    domain::{DateException, Window},
};
#[test]
fn legacy_wire_encoding() {
    let stamps: Vec<UtcInstant> = [
        "2026-11-01T01:00:00-07:00",
        "1969-12-31T23:59:59.4Z",
        "2030-03-04T00:00:00.1212Z",
        "2030-03-04T00:00:00.123456700Z",
    ]
    .into_iter()
    .map(|s| s.parse().unwrap())
    .collect();
    let window: Window =
        serde_json::from_str(r#"{"weekdays":[2],"start":"01:05:17.4","end":"11:00:00"}"#).unwrap();
    let closed: DateException =
        serde_json::from_str(r#"{"from":"2027-01-02","through":"2027-01-03"}"#).unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&[0; 32]);
    let envelope = sign(&key, "clock-fixture", &(stamps, window, closed)).unwrap();
    // Signed by the pre-migration protocol using the same synthetic test key.
    let legacy: compute_protocol::crypto::Envelope=serde_json::from_str(r#"{"kid":"139e3940e64b5491722088d9a0d741628fc826e09475d341a780acde3c4b8070","purpose":"clock-fixture","payload":"[[\"2026-11-01T08:00:00Z\",\"1969-12-31T23:59:59.400Z\",\"2030-03-04T00:00:00.121200Z\",\"2030-03-04T00:00:00.123456700Z\"],{\"end\":\"11:00:00\",\"start\":\"01:05:17.400\",\"weekdays\":[2]},{\"from\":\"2027-01-02\",\"through\":\"2027-01-03\"}]","signature":"f1f43d49cc1a80511f25dae44b0521088c0c1f2d5a48d3072325fb228ea2d909e36b99c2946bd8df91528332c0e797893f780828b70443b1f7836878d7db3a01"}"#).unwrap();
    assert_eq!(legacy.payload, envelope.payload);
    assert_eq!(legacy.signature, envelope.signature);
    compute_protocol::crypto::verify::<(Vec<UtcInstant>, Window, DateException)>(
        &key.verifying_key(),
        "clock-fixture",
        &legacy,
    )
    .unwrap();
}

#[test]
fn postgres_precision_and_signed_epoch() {
    let instant: UtcInstant = "1969-12-31T23:59:59.999999999Z".parse().unwrap();
    assert_eq!(instant.timestamp(), -1);
    assert_eq!(instant.timestamp_millis(), -1);
    assert_eq!(
        instant.truncate_to_micros().to_rfc3339(),
        "1969-12-31T23:59:59.999999+00:00"
    );
    assert_eq!(
        UtcInstant::from_timestamp_millis(-1).unwrap().to_string(),
        "1969-12-31T23:59:59.999Z"
    );
    assert!(UtcInstant::from_timestamp_millis(i64::MAX).is_none());
    assert!(UtcInstant::from_timestamp(i64::MIN, 0).is_none());
    assert!(UtcInstant::from_timestamp(0, 1_000_000_000).is_none());
}

#[test]
fn reject_missing_offsets_and_lossy_or_invalid_timestamps() {
    for text in [
        "2028-02-29T12:00:00",
        "2026-02-29T11:59:59Z",
        "2026-11-01T12:00:00.1234567890Z",
        "2016-12-31T23:59:60Z",
        "9999-12-31T23:59:59-05:00",
        "2026-11-01T12:00:00Z ",
    ] {
        assert!(text.parse::<UtcInstant>().is_err(), "{text}");
    }
}

#[test]
fn offset_digits_do_not_count_towards_fraction_precision() {
    for precision in 0..=9 {
        let fraction = &".123456789"[..if precision == 0 { 0 } else { precision + 1 }];
        let expected: UtcInstant = format!("2026-12-11T08:00:00{fraction}Z").parse().unwrap();
        for (time, offset) in [
            ("00:00:00", "-08:00"),
            ("08:00:00", "+00:00"),
            ("13:30:00", "+05:30"),
        ] {
            let input = format!("2026-12-11T{time}{fraction}{offset}");
            assert_eq!(input.parse::<UtcInstant>().unwrap(), expected, "{input}");
        }
        assert_eq!(
            expected.to_rfc3339().parse::<UtcInstant>().unwrap(),
            expected
        );
    }
    assert!(
        "01:02:03.1234567890"
            .parse::<compute_protocol::clock::WallTime>()
            .is_err()
    );
}
