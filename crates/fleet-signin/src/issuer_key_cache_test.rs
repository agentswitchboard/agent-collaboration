//! Issuer cache and parser observations use explicit injected receipt times.
use super::{IssuerKeyCache, IssuerKeySet};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_contracts::{IssuerKeyId, IssuerKeysUnavailable};
use fleet_runtime_ports::RawJwks;
use serde_json::{Value, json};

const FIRST: &str = "019f0000-0000-7000-8000-00000000aa07";
const SECOND: &str = "019f0000-0000-7000-8000-00000000aa08";
const SOURCE: &str = "https://issuer.example.invalid/jwks";
const NOW_MILLIS: i64 = 1_793_462_400_000;

fn at(offset_millis: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(NOW_MILLIS + offset_millis).unwrap()
}

fn key_id(value: &str) -> IssuerKeyId {
    IssuerKeyId::try_from(value.to_owned()).unwrap()
}

fn published_key(identity: &str, byte: u8) -> Value {
    json!({
        "kid":identity,
        "kty":"AKP",
        "pub":URL_SAFE_NO_PAD.encode([byte;1952]),
        "alg":"ML-DSA-65",
        "use":"sig"
    })
}

fn response(keys: Vec<Value>, cache_control: Option<&str>) -> RawJwks {
    ordered(keys, cache_control, 0, 1)
}

fn ordered(keys: Vec<Value>, cache_control: Option<&str>, epoch: u64, generation: u64) -> RawJwks {
    RawJwks {
        body: serde_json::to_vec(
            &json!({"key_set_order":{"restore_epoch":epoch,"generation":generation},"keys":keys}),
        )
        .unwrap(),
        cache_control: cache_control.map(str::to_owned),
    }
}

// The one-minute cap is local receipt time, not an issuer timestamp.
#[test]
fn issuer_keys_expire_at_the_one_minute_boundary() {
    for header in [None, Some("public, max-age=3600")] {
        let cache = IssuerKeyCache::default();
        cache
            .remember(
                SOURCE.to_owned(),
                response(vec![published_key(FIRST, 7)], header),
                at(0),
            )
            .unwrap();
        let retained = cache.fresh(SOURCE, at(59_999)).unwrap().unwrap();
        assert_eq!(
            retained.key(&key_id(FIRST)).unwrap().public_key(),
            &[7; 1952]
        );
        assert!(cache.fresh(SOURCE, at(60_000)).unwrap().is_none());
    }
}

#[test]
fn issuer_keys_preserve_short_positive_lifetimes_and_retain_zero_age_for_thirty_seconds() {
    let cache = IssuerKeyCache::default();
    cache
        .remember(
            SOURCE.to_owned(),
            response(vec![published_key(FIRST, 1)], Some("max-age=1")),
            at(0),
        )
        .unwrap();
    assert!(cache.fresh(SOURCE, at(999)).unwrap().is_some());
    assert!(cache.fresh(SOURCE, at(1000)).unwrap().is_none());
    cache
        .remember(
            SOURCE.to_owned(),
            ordered(vec![published_key(SECOND, 2)], Some("max-age=0"), 0, 2),
            at(1000),
        )
        .unwrap();
    assert!(cache.fresh(SOURCE, at(30_999)).unwrap().is_some());
    assert!(cache.fresh(SOURCE, at(31_000)).unwrap().is_none());
}

#[test]
fn issuer_keys_from_another_configured_source_are_never_reused() {
    let cache = IssuerKeyCache::default();
    cache
        .remember(
            SOURCE.to_owned(),
            response(vec![published_key(FIRST, 3)], None),
            at(0),
        )
        .unwrap();
    assert!(
        cache
            .fresh("https://another.example.invalid/jwks", at(0))
            .unwrap()
            .is_none()
    );
}

#[test]
fn unknown_keys_are_distinct_from_a_malformed_empty_set() {
    let keys = IssuerKeySet::decode(&response(vec![published_key(FIRST, 4)], None).body).unwrap();
    assert!(keys.key(&key_id("unknown")).is_none());
    assert!(matches!(
        IssuerKeySet::decode(&response(vec![], None).body),
        Err(IssuerKeysUnavailable::MalformedKeySet)
    ));
}

#[test]
fn malformed_key_sets_cannot_partially_replace_a_retained_set() {
    let cache = IssuerKeyCache::default();
    cache
        .remember(
            SOURCE.to_owned(),
            response(vec![published_key(FIRST, 5)], None),
            at(0),
        )
        .unwrap();
    let mut malformed = published_key("019f0000-0000-7000-8000-00000000aa09", 6);
    malformed["pub"] = json!(URL_SAFE_NO_PAD.encode([0; 31]));
    assert!(matches!(
        cache.remember(
            SOURCE.to_owned(),
            response(vec![published_key(SECOND, 8), malformed], None),
            at(1),
        ),
        Err(IssuerKeysUnavailable::MalformedKeySet)
    ));
    let retained = cache.fresh(SOURCE, at(1)).unwrap().unwrap();
    assert_eq!(
        retained.key(&key_id(FIRST)).unwrap().public_key(),
        &[5; 1952]
    );
    assert!(retained.key(&key_id(SECOND)).is_none());
}

#[test]
fn ambiguous_or_wrong_kind_keys_are_refused() {
    let first = published_key(FIRST, 9);
    assert!(matches!(
        IssuerKeySet::decode(&response(vec![first.clone(), first], None).body),
        Err(IssuerKeysUnavailable::MalformedKeySet)
    ));
    for (field, value) in [
        ("kid", json!("")),
        ("kty", json!("RSA")),
        ("crv", json!("X25519")),
        ("alg", json!("RS256")),
        ("use", json!("enc")),
        ("pub", json!("not base64")),
    ] {
        let mut invalid = published_key(FIRST, 9);
        invalid[field] = value;
        assert!(matches!(
            IssuerKeySet::decode(&response(vec![invalid], None).body),
            Err(IssuerKeysUnavailable::MalformedKeySet)
        ));
    }
}

#[hegel::test(test_cases = 256)]
fn the_last_valid_receipt_controls_key_bytes_and_expiry(case: hegel::TestCase) {
    use hegel::generators as gs;
    let cache = IssuerKeyCache::default();
    let mut retained = None;
    let mut receipt = 0;
    for key_byte in 1..=case.draw(gs::integers::<u8>().min_value(1).max_value(32)) {
        receipt += case.draw(gs::integers::<i64>().max_value(301_000).min_value(0));
        let (header, lifetime) = match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => (Some("max-age=0"), 30_000),
            1 => (Some("max-age=2"), 2_000),
            _ => (Some("max-age=303"), 60_000),
        };
        if case.draw(gs::booleans()) {
            cache
                .remember(
                    SOURCE.to_owned(),
                    ordered(
                        vec![published_key(FIRST, key_byte)],
                        header,
                        0,
                        u64::from(key_byte),
                    ),
                    at(receipt),
                )
                .unwrap();
            retained = Some((key_byte, receipt + lifetime));
        } else {
            assert!(matches!(
                cache.remember(
                    SOURCE.to_owned(),
                    RawJwks {
                        body: b"{}".to_vec(),
                        cache_control: None
                    },
                    at(receipt)
                ),
                Err(IssuerKeysUnavailable::MalformedKeySet)
            ));
        }
        let expiry = retained.map_or(receipt, |(_, expiry)| expiry);
        for sample in [receipt, expiry - 1, expiry] {
            let actual = cache
                .fresh(SOURCE, at(sample))
                .unwrap()
                .map(|keys| *keys.key(&key_id(FIRST)).unwrap().public_key());
            let expected = retained
                .filter(|(_, expiry)| sample < *expiry)
                .map(|(value, _)| [value; 1952]);
            assert_eq!(actual, expected, "receipt={receipt}, sample={sample}");
        }
    }
}

#[test]
fn only_closed_canonical_akp_documents_with_safe_order_are_accepted() {
    let keys = (1..=4)
        .map(|n| published_key(&format!("019f0000-0000-7000-8000-00000000aa0{n}"), n))
        .collect::<Vec<_>>();
    let max = 9_007_199_254_740_991;
    assert!(IssuerKeySet::decode(&ordered(keys.clone(), None, max, max).body).is_err());
    let raw = ordered(keys.into_iter().take(3).collect(), None, max, max);
    assert!(IssuerKeySet::decode(&raw.body).is_ok());
    let valid: Value = serde_json::from_slice(&raw.body).unwrap();
    let refuse = |body: &Value| {
        assert_eq!(
            IssuerKeySet::decode(&serde_json::to_vec(body).unwrap()).err(),
            Some(IssuerKeysUnavailable::MalformedKeySet)
        );
    };
    for (path, field) in [
        ("", "unexpected"),
        ("/key_set_order", "unexpected"),
        ("/keys/1", "d"),
    ] {
        let mut body = valid.clone();
        body.pointer_mut(path).unwrap()[field] = json!("extra");
        refuse(&body);
    }
    for (path, field) in [
        ("", "key_set_order"),
        ("/key_set_order", "generation"),
        ("/key_set_order", "restore_epoch"),
        ("/keys/0", "use"),
        ("/keys/0", "alg"),
    ] {
        let mut body = valid.clone();
        body.pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(field);
        refuse(&body);
    }
    for path in ["/key_set_order/generation", "/key_set_order/restore_epoch"] {
        let mut body = valid.clone();
        *body.pointer_mut(path).unwrap() = json!(max + 1);
        refuse(&body);
    }
    for (field, bad) in [
        ("kid", FIRST.to_uppercase()),
        ("kid", FIRST.replace("-7000", "-4000")),
        ("kid", FIRST.replace("-8000", "-0000")),
        ("kty", "OKP".into()),
        ("alg", "EdDSA".into()),
        ("pub", format!("{}B", "A".repeat(2602))),
        ("pub", format!("{}=", "A".repeat(2602))),
        ("pub", "A".repeat(2604)),
    ] {
        let mut body = valid.clone();
        body["keys"][1][field] = json!(bad);
        refuse(&body);
    }
}

#[test]
fn remember_set_retains_order_across_expiry_and_resets_for_another_source() {
    use super::{IssuerCacheMachine, StateMachine};
    let cache = IssuerKeyCache::default();
    let rows = IssuerCacheMachine::transitions();
    assert_eq!(
        rows.iter()
            .map(|row| (row.from, row.event, row.to))
            .collect::<Vec<_>>(),
        [
            ("empty", "rememberSet", "retained"),
            ("retained", "rememberSet", "retained")
        ]
    );
    let pair = || vec![published_key(FIRST, 1), published_key(SECOND, 2)];
    let remember = |keys, epoch, generation, ms| {
        cache.remember(
            SOURCE.into(),
            ordered(keys, None, epoch, generation),
            at(ms),
        )
    };
    assert!(remember(pair(), 1, 8, 0).is_ok());
    assert!(remember(pair(), 1, 8, 1_000).is_ok());
    assert!(cache.fresh(SOURCE, at(60_000)).unwrap().is_some());
    let mut reversed = pair();
    reversed.reverse();
    assert_eq!(
        remember(reversed, 1, 8, 60_000).err(),
        Some(IssuerKeysUnavailable::ConflictingKeySetAtSameOrder)
    );
    assert!(cache.fresh(SOURCE, at(61_000)).unwrap().is_none());
    assert_eq!(
        remember(pair(), 0, 9, 61_000).err(),
        Some(IssuerKeysUnavailable::RegressiveKeySetOrder)
    );
    let newer = remember(vec![published_key(SECOND, 2)], 2, 0, 61_001).unwrap();
    assert!(newer.key(&key_id(FIRST)).is_none());
    assert!(
        cache
            .remember("other".into(), ordered(pair(), None, 0, 0), at(61_002))
            .is_ok()
    );
    assert!(cache.fresh(SOURCE, at(61_002)).unwrap().is_none());
}

#[hegel::test(test_cases = 256)]
fn only_monotonic_publications_can_change_membership_or_expiry(case: hegel::TestCase) {
    use hegel::generators as gs;
    let cache = IssuerKeyCache::default();
    let mut model = None;
    let mut now = 0;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(2).max_value(24)) {
        now += case.draw(gs::integers::<i64>().min_value(0).max_value(70_000));
        let epoch = case.draw(gs::integers::<u64>().max_value(3));
        let generation = case.draw(gs::integers::<u64>().max_value(4));
        let id = if case.draw(gs::booleans()) {
            FIRST
        } else {
            SECOND
        };
        let byte = case.draw(gs::integers::<u8>().max_value(2));
        let order = (epoch, generation);
        let expected_error = match model {
            Some((prior, _, _, _)) if prior > order => {
                Some(IssuerKeysUnavailable::RegressiveKeySetOrder)
            }
            Some((prior, kid, key, _)) if prior == order && (kid, key) != (id, byte) => {
                Some(IssuerKeysUnavailable::ConflictingKeySetAtSameOrder)
            }
            _ => {
                model = Some((order, id, byte, now + 60_000));
                None
            }
        };
        let actual = cache.remember(
            SOURCE.into(),
            ordered(vec![published_key(id, byte)], None, epoch, generation),
            at(now),
        );
        assert_eq!(actual.err(), expected_error);
        let (_, kid, key, expiry) = model.unwrap();
        for sample in [now, expiry - 1, expiry] {
            let fresh = cache.fresh(SOURCE, at(sample)).unwrap();
            assert_eq!(fresh.is_some(), sample < expiry);
            if let Some(entry) = fresh {
                for candidate in [FIRST, SECOND] {
                    let observed = entry
                        .key(&key_id(candidate))
                        .map(|value| value.public_key());
                    assert_eq!(observed, (candidate == kid).then_some(&[key; 1952]));
                }
            }
        }
    }
}

#[test]
fn jwks_records_must_be_objects_even_when_positional_fields_are_well_typed() {
    let key = published_key(FIRST, 1);
    let order = json!({"restore_epoch":0,"generation":1});
    for invalid in [
        json!([[key], order]),
        json!({"keys":[key],"key_set_order":[0,1]}),
        json!({"keys":[[FIRST,"AKP","ML-DSA-65","sig",key["pub"]]],"key_set_order":order}),
    ] {
        assert_eq!(
            IssuerKeySet::decode(&serde_json::to_vec(&invalid).unwrap()).err(),
            Some(IssuerKeysUnavailable::MalformedKeySet)
        );
    }
}
