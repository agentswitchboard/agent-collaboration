use super::*;
use switchboard_harness_contracts::{InputId, OwnerIncarnation, SessionGeneration, TurnId};

fn fixture_uuid(last_digit: char) -> Uuid {
    Uuid::parse_str(&format!("00000000-0000-7000-8000-00000000000{last_digit}")).expect("UUIDv7")
}

#[test]
fn request_id_digest_matches_node_json_for_each_scalar_kind() {
    assert_eq!(
        json_sha512(&42).expect("numeric request id"),
        "39ca7ce9ecc69f696bf7d20bb23dd1521b641f806cc7a6b724aaa6cdbffb3a023ff98ae73225156b2c6c9ceddbfc16f5453e8fa49fc10e5d96a3885546a46ef4"
    );
    assert_eq!(
        json_sha512(&"42").expect("string request id"),
        "656f9a2b527d915e2753cdd576a120e3185c18c4067a2f7706f1bc122d8875f2182ba46a4b317e6157d5e62c9b83f5726828772b55975814f40b99dab3c44d8b"
    );
}

#[test]
fn authorization_fingerprint_covers_nonce_and_every_field() {
    let nonce = fixture_uuid('1');
    let authorization = DispatchAuthorization {
        incarnation: OwnerIncarnation(fixture_uuid('2')),
        run: SessionGeneration::from_number(3),
        input_id: InputId::new("opaque-input").expect("fixture input"),
        authorization_seq: 4,
        target: AuthorizationTarget::ExistingTurn {
            turn: TurnId(fixture_uuid('5')),
        },
    };
    let expected = "ce04a07f239ecf68edb6f3eaa8b4e951bfa3c5504cab06e59ba10f7dcedd69c1be6c1c01d400aa524deaa1f5275d9df5bb01afca016d8135591500c5c4b516bb";
    assert_eq!(
        authorization_fingerprint(nonce, &authorization).expect("fingerprint"),
        expected
    );
    let different = [
        DispatchAuthorization {
            incarnation: OwnerIncarnation(fixture_uuid('6')),
            ..authorization.clone()
        },
        DispatchAuthorization {
            run: SessionGeneration::from_number(6),
            ..authorization.clone()
        },
        DispatchAuthorization {
            input_id: InputId::new("other-input").expect("fixture input"),
            ..authorization.clone()
        },
        DispatchAuthorization {
            authorization_seq: 6,
            ..authorization.clone()
        },
        DispatchAuthorization {
            target: AuthorizationTarget::Session,
            ..authorization.clone()
        },
        DispatchAuthorization {
            target: AuthorizationTarget::ExistingTurn {
                turn: TurnId(fixture_uuid('6')),
            },
            ..authorization.clone()
        },
    ];
    for changed in different {
        assert_ne!(
            authorization_fingerprint(nonce, &changed).expect("changed fingerprint"),
            expected
        );
    }
    assert_ne!(
        authorization_fingerprint(fixture_uuid('6'), &authorization).expect("changed nonce"),
        expected
    );
}

#[test]
fn witness_appends_private_records_without_identifiers_or_message_bodies() {
    let directory = tempfile::tempdir().expect("witness directory");
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).expect("private root");
    let config = WitnessConfig {
        directory: directory.path().into(),
        nonce: fixture_uuid('1'),
    };
    let authorization = DispatchAuthorization {
        incarnation: OwnerIncarnation(fixture_uuid('2')),
        run: SessionGeneration::from_number(3),
        input_id: InputId::new("opaque-input").expect("fixture input"),
        authorization_seq: 4,
        target: AuthorizationTarget::NewTurn,
    };
    config.record(
        &authorization,
        WorkWitnessEvent::Offered {
            work_kind: WorkWitnessKind::Prompt,
        },
    );
    config.record(
        &authorization,
        WorkWitnessEvent::FrameId {
            method: "session/prompt",
            rpc_id_sha512: json_sha512(&"raw-fixture-id").expect("digest"),
        },
    );
    let path = directory.path().join(BINDING_FILE);
    assert!(is_private_file(
        &fs::metadata(&path).expect("witness metadata")
    ));
    let bytes = fs::read_to_string(path).expect("witness bytes");
    assert!(!bytes.contains("raw-fixture-id"));
    assert!(!bytes.contains("opaque-input"));
    let rows = bytes
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("witness row"))
        .collect::<Vec<_>>();
    let [offered, frame] = rows.as_slice() else {
        panic!("exactly two witness rows");
    };
    assert_eq!(offered["event"], "offered");
    assert_eq!(offered["workKind"], "prompt");
    assert_eq!(frame["event"], "frameId");
    assert_eq!(frame["method"], "session/prompt");
    assert_eq!(
        frame["rpcIdSha512"],
        "3c457f3180863eca98cb088c058f4578dcf69cfd583af30dd1219c46e1aaf6c7c5fe56b7c024f8a988192efb6c4b46504ea5fc41a0e41dc1d59de2c8fe937009"
    );
    assert!(frame.get("rpcIdSha256").is_none());
    assert_eq!(
        offered["authorizationFingerprint"],
        frame["authorizationFingerprint"]
    );
}
