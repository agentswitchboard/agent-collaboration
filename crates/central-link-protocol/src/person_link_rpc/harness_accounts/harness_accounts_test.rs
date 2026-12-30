use super::*;
use crate::person_link_rpc::closed_wire_test_support::{assert_closed_round_trip, assert_refused};
use hegel::generators as gs;
use serde_json::{Value, json};

const ID: &str = "019ac19f-aa00-7000-8000-0000000000aa";
const ALGORITHM: &str = "ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2";

fn closed<T>(wire: &Value) -> T
where
    T: serde::de::DeserializeOwned + serde::Serialize + std::fmt::Debug + Eq,
{
    let value: T = serde_json::from_value(wire.clone()).unwrap();
    assert_closed_round_trip(&value, wire);
    assert_refused::<T>(&json!([wire]));
    value
}

#[test]
fn policy_keeps_omission_clear_and_zero_distinct() {
    let base = json!({"operationId":ID,"machineId":ID,"harness":"codex","profileId":ID});
    assert_refused::<SetMachineProfilePolicy>(&base);
    let mut patch = base.clone();
    patch["creditPolicy"] = json!("allow");
    assert_eq!(
        closed::<SetMachineProfilePolicy>(&patch).weekly_quota_floor_bps,
        None
    );
    for (floor, expected) in [
        (Value::Null, None),
        (json!(0), Some(0)),
        (json!(10000), Some(10000)),
        (json!(10001), Some(10001)),
        (json!(u16::MAX), Some(u16::MAX)),
    ] {
        let mut patch = base.clone();
        patch["weeklyQuotaFloorBps"] = floor;
        assert_eq!(
            closed::<SetMachineProfilePolicy>(&patch).weekly_quota_floor_bps,
            Some(expected)
        );
    }
    for invalid in [json!(-1), json!(65536), json!("1")] {
        patch["weeklyQuotaFloorBps"] = invalid;
        assert_refused::<SetMachineProfilePolicy>(&patch);
    }
    patch["harness"] = json!("cursor");
    patch["weeklyQuotaFloorBps"] = json!(1);
    closed::<SetMachineProfilePolicy>(&patch);
    patch["weeklyQuotaFloorBps"] = json!(0);
    closed::<SetMachineProfilePolicy>(&patch);
    assert_refused::<SetMachineProfilePolicy>(&json!([ID, ID, "cursor", ID, "allow", 0]));
}

fn zero_bytes(count: usize) -> String {
    let length = count.div_ceil(3) * 4;
    let pad = (3 - count % 3) % 3;
    "A".repeat(length - pad) + &"=".repeat(pad)
}

fn envelope() -> Value {
    json!({"ceremonyId":ID,"algorithm":ALGORITHM,"kemCiphertextB64":zero_bytes(1088),
        "nonceB64":zero_bytes(12),"aeadCiphertextB64":zero_bytes(17)})
}

#[test]
fn only_closed_bounded_v2_envelopes_can_enter_the_relay() {
    let valid = json!({"operation":"submitEnvelope","operationId":ID,"ceremonyId":ID,"envelope":envelope()});
    closed::<MachineOnboardingOp>(&valid);
    for (key, bad) in [
        ("secret", json!("plaintext")),
        ("token", json!("plaintext")),
        ("algorithm", json!(ALGORITHM.replace("-v2", "-v1"))),
        ("kemCiphertextB64", json!(zero_bytes(1087))),
        ("kemCiphertextB64", json!(zero_bytes(1089))),
        ("nonceB64", json!(zero_bytes(11))),
        ("nonceB64", json!("!".repeat(16))),
        ("aeadCiphertextB64", json!(zero_bytes(16))),
        ("aeadCiphertextB64", json!(zero_bytes(65553))),
        ("aeadCiphertextB64", json!("AAAAAAAAAAAAAAAAAAAAAAB=")),
    ] {
        let mut wire = valid.clone();
        wire["envelope"][key] = bad;
        assert_refused::<MachineOnboardingOp>(&wire);
    }
    let mut full = envelope();
    full["aeadCiphertextB64"] = json!(zero_bytes(65552));
    assert!(serde_json::from_value::<SealedHandoffEnvelopeWire>(full).is_ok());
    assert_refused::<SealedHandoffEnvelopeWire>(&json!([
        ID,
        ALGORITHM,
        zero_bytes(1088),
        zero_bytes(12),
        zero_bytes(17)
    ]));
}

#[test]
fn challenges_preserve_every_signed_field_and_redact_the_device_code() {
    let mut common = json!({"ceremonyId":ID,"machineId":ID,"harness":"claude","expiresAtMs":123,
        "kid":format!("mldsa65-sha512-{}","a".repeat(32)),"mlDsa65SignatureB64":zero_bytes(3309)});
    let mut device = common.clone();
    device["kind"] = json!("signedDeviceCode");
    device["verificationUri"] = json!("https://example.invalid/device");
    device["userCode"] = json!("SYNTHETIC-CODE");
    let signed = closed::<OnboardingChallengeWire>(&device);
    assert!(!format!("{signed:?}").contains("SYNTHETIC-CODE"));
    common["kind"] = json!("sealedMachineHandoff");
    common["algorithm"] = json!(ALGORITHM);
    common["method"] = json!("setupToken");
    common["authorizationUri"] = Value::Null;
    common["ephemeralMlKem768EkB64"] = json!(zero_bytes(1184));
    closed::<OnboardingChallengeWire>(&common);
    let mut browser = common.clone();
    browser["method"] = json!("browserCodePaste");
    browser["authorizationUri"] = json!("https://Sign-In.example:443/auth?state=%2f");
    closed::<OnboardingChallengeWire>(&browser);
    for key in [
        "machineId",
        "harness",
        "method",
        "authorizationUri",
        "ceremonyId",
        "expiresAtMs",
        "kid",
    ] {
        let mut incomplete = common.clone();
        incomplete.as_object_mut().unwrap().remove(key);
        assert_refused::<OnboardingChallengeWire>(&incomplete);
    }
    common["mlDsa65SignatureB64"] = json!(zero_bytes(3308));
    assert_refused::<OnboardingChallengeWire>(&common);
}

fn assert_invalid_upsert_content(wire: &Value) {
    let WorkspaceExtensionsOp::UpsertBundle { skills, .. } = closed(wire) else {
        panic!("expected skill upsert")
    };
    assert!(WorkspaceSkillEntryWire::check_skills(&skills).is_err());
    assert_refused::<WorkspaceExtensionBundleWire>(&json!({
        "workspaceId":ID,"bundleRevision":1,"digest":"a".repeat(128),
        "skills":skills,"updatedByPersonId":ID,"updatedAt":100
    }));
}

#[test]
fn skill_bundles_refuse_executable_fields_traversal_and_aliases() {
    let file = json!({"path":"SKILL.md","content":"# Guide"});
    let mut wire = json!({"operation":"upsertBundle","operationId":ID,"workspaceId":ID,
        "expectedRevision":null,"skills":[{"name":"guide","relativeFiles":[file,{"path":"docs/note.txt","content":"help"}]}]});
    closed::<WorkspaceExtensionsOp>(&wire);
    for path in [
        "../escape.md",
        "/etc/test.md",
        "a/../x.md",
        "a//x.md",
        "a\\x.md",
        "skill.MD",
        "skill.md",
        "SKILL.md/x.txt",
        "x\0.md",
    ] {
        let mut bad = wire.clone();
        bad["skills"][0]["relativeFiles"][1]["path"] = json!(path);
        assert_invalid_upsert_content(&bad);
    }
    for key in ["mcpServers", "commandOrUrl", "args", "plugins"] {
        let mut bad = wire.clone();
        bad[key] = json!([]);
        assert_refused::<WorkspaceExtensionsOp>(&bad);
    }
    for malformed in [
        json!(["file.md", "text"]),
        json!({"path":"file.md","content":1}),
    ] {
        let mut bad = wire.clone();
        bad["skills"][0]["relativeFiles"][1] = malformed;
        assert_refused::<WorkspaceExtensionsOp>(&bad);
    }
    let mut duplicate = wire.clone();
    duplicate["skills"] = json!([wire["skills"][0], wire["skills"][0]]);
    assert_invalid_upsert_content(&duplicate);
    wire["skills"][0]["relativeFiles"][1]["content"] = json!("bad\0content");
    assert_invalid_upsert_content(&wire);
}

fn snapshot(index: u16) -> Value {
    json!({"machineId":format!("019ac19f-aa00-7000-8000-{index:012x}"),"enrollmentId":ID,"routerRunId":ID,
        "harness":"codex","snapshotRevision":"18446744073709551615",
        "observedAtMs":100,"handoffKey":null,"profiles":[{"profileId":ID,"principalSlotId":null,"label":"Work",
        "harness":"codex","ownerPersonId":ID,"authMethod":"oauth","extensionDiscoveries":[],"adminStatus":"enabled",
        "healthState":"healthy","principalState":"authenticated","runtimeState":"ready",
        "creditPolicy":"disallow","creditsSummary":{"kind":"limited","balance":"12.25"},"creditsBlockedByPolicy":false,
        "weeklyQuotaFloorBps":0,"windows":[],"ineligibilityReason":null,"load":{"activeSessions":0,
        "inFlightReservations":0,"fiveMinLoadUnits":0,"runRateBpsPerHour":null,"confidence":"unknown"}}],
        "exhaustion":{"exhaustionEpisodeStateTag":"available","earliestResetAtMs":null,"timeUntilEarliestResetMs":null,
        "usableCount":1,"blockedCount":0,"blockedWithCreditsCount":0,"reasons":[]}})
}

#[test]
fn snapshots_are_scoped_and_revisions_are_exact() {
    let mut wire = snapshot(1);
    closed::<MachineHarnessSnapshotWire>(&wire);
    for (harness, floor) in [("codex", 10001), ("cursor", 1)] {
        let mut profile = wire["profiles"][0].clone();
        profile["harness"] = json!(harness);
        profile["weeklyQuotaFloorBps"] = json!(floor);
        assert_refused::<MachineProfileStatusWire>(&profile);
    }
    for v in [
        json!(1),
        json!("0"),
        json!("01"),
        json!("18446744073709551616"),
    ] {
        let mut bad = wire.clone();
        bad["snapshotRevision"] = v;
        assert_refused::<MachineHarnessSnapshotWire>(&bad);
    }
    let mut other = wire["profiles"][0].clone();
    other["ownerPersonId"] = json!("019ac19f-aa00-7000-8000-0000000000bb");
    wire["profiles"].as_array_mut().unwrap().push(other);
    assert_refused::<MachineHarnessSnapshotWire>(&wire);
}

#[test]
fn both_pages_count_the_cursor_and_advance_without_skipping_rows() {
    let rows: Vec<MachineHarnessSnapshotWire> = (1..=24)
        .map(|i| serde_json::from_value(snapshot(i)).unwrap())
        .collect();
    let first = ListMachineHarnessSnapshotsReply::Page {
        snapshots: rows[..1].to_vec(),
        next: Some(rows[0].cursor()),
    };
    let minimum = serde_json::to_vec(&first).unwrap().len();
    let limit = MachineHarnessPageLimit::try_from(10).unwrap();
    assert!(
        ListMachineHarnessSnapshotsReply::fill_within(rows.clone(), false, limit, minimum - 1)
            .is_err()
    );
    assert_eq!(
        ListMachineHarnessSnapshotsReply::fill_within(rows.clone(), false, limit, minimum).unwrap(),
        first
    );
    assert!(MachineHarnessPageLimit::try_from(0).is_err());
    assert!(MachineHarnessPageLimit::try_from(101).is_err());
    let mut reached = [0usize; 3];
    hegel::Hegel::new(|case| {
        let count = case.draw(gs::integers::<usize>().min_value(1).max_value(24));
        let cap = case.draw(gs::integers::<u16>().min_value(1).max_value(12));
        let budget = case.draw(
            gs::integers::<usize>()
                .min_value(minimum)
                .max_value(minimum * 9),
        );
        let limit = MachineHarnessPageLimit::try_from(cap).unwrap();
        let mut start = 0;
        while start < count {
            let page = ReadWorkspaceHarnessUsageReply::fill_within(
                rows[start..count].to_vec(),
                false,
                limit,
                budget,
            )
            .unwrap();
            assert!(serde_json::to_vec(&page).unwrap().len() <= budget);
            let ReadWorkspaceHarnessUsageReply::Page { snapshots, next } = page else {
                panic!("expected page")
            };
            assert!(!snapshots.is_empty() && snapshots.len() <= usize::from(cap));
            let end = start + snapshots.len();
            assert_eq!(snapshots, rows[start..end]);
            assert_eq!(next, (end < count).then(|| rows[end - 1].cursor()));
            if end == count {
                reached[0] += 1;
            } else if snapshots.len() == usize::from(cap) {
                reached[1] += 1;
            } else {
                reached[2] += 1;
            }
            start = end;
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    assert!(reached.iter().all(|n| *n > 0), "{reached:?}");
    eprintln!("terminal, count, byte cutoffs {reached:?}");
}

fn target() -> Value {
    json!({"organizationId":ID,"machineId":ID,"enrollmentId":ID,"routerRunId":ID})
}

#[test]
fn all_five_mac_calls_require_advertisement_and_correlate_the_run_and_reply() {
    use crate::{
        MacCall, MacCallAddress, MacCallKind, MacCallSkip, MacCapabilities, SocketMacCallState,
        TypedCallResult,
    };
    let target = target();
    let other = "019ac19f-aa00-7000-8000-0000000000bb";
    let mut previous = None;
    for (name, kind, body) in [
        (
            "applyMachineProfilePolicy",
            MacCallKind::ApplyMachineProfilePolicy,
            json!({"policy":{"operationId":ID,"machineId":ID,"profileId":ID,"creditPolicy":"allow","harness":"cursor"}}),
        ),
        (
            "beginMachineOnboarding",
            MacCallKind::BeginMachineOnboarding,
            json!({"ceremonyId":ID,"harness":"claude","method":"deviceCode","profileLabel":"Work","targetProfileId":null,"expiresAtMs":500}),
        ),
        (
            "submitMachineOnboardingEnvelope",
            MacCallKind::SubmitMachineOnboardingEnvelope,
            json!({"envelope":envelope()}),
        ),
        (
            "cancelMachineOnboarding",
            MacCallKind::CancelMachineOnboarding,
            json!({"ceremonyId":ID}),
        ),
        (
            "syncWorkspaceExtensions",
            MacCallKind::SyncWorkspaceExtensions,
            json!({"operationId":ID,"harness":"grok","bundle":{
            "workspaceId":ID,"bundleRevision":1,"digest":"a".repeat(128),"skills":[],"updatedByPersonId":ID,"updatedAt":100}}),
        ),
    ] {
        let wire = json!({"call":name,"envelope":{"target":target,"body":body}});
        let request: MacCall = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
        assert_eq!(request.announceable_kind(), Some(kind));
        let mut socket = SocketMacCallState::default();
        assert_eq!(
            socket.check_request(&request),
            Err(MacCallSkip::KindNotAdvertised)
        );
        socket
            .announce(MacCapabilities {
                handled_calls: vec![kind].try_into().unwrap(),
            })
            .unwrap();
        socket.check_request(&request).unwrap();
        let address = MacCallAddress::from(&request);
        let machine = ID.parse().unwrap();
        let run = ID.parse().unwrap();
        let org = ID.to_owned().try_into().unwrap();
        let enrollment = ID.to_owned().try_into().unwrap();
        assert!(address.permits(&org, &machine, &enrollment, Some(&run)));
        assert!(!address.permits(&org, &machine, &enrollment, None));
        assert!(!address.matches_mac_and_run(&machine, &other.parse().unwrap()));
        let reply = |target: &Value| TypedCallResult::Answered {
            reply: serde_json::from_value(
                json!({"call":name,"envelope":{"target":target,"body":{"result":"accepted"}}}),
            )
            .unwrap(),
        };
        let accepted = reply(&target);
        assert!(address.matches_reply(&accepted));
        if let Some(other_kind) = previous {
            assert!(!address.matches_reply(&other_kind));
        }
        previous = Some(accepted);
        for key in ["organizationId", "machineId", "enrollmentId", "routerRunId"] {
            let mut wrong = target.clone();
            wrong[key] = json!(other);
            assert!(!address.matches_reply(&reply(&wrong)));
        }
    }
}

#[test]
fn machine_reports_round_trip_only_as_registered_central_calls() {
    use crate::{CentralCall, CentralCallReply};
    let key = json!({"enrollmentId":ID,"kid":format!("mldsa65-sha512-{}","a".repeat(32)),"mlDsa65PublicKeyB64":zero_bytes(1952)});
    for (name, body) in [
        (
            "registerMachineHandoffKey",
            json!({"operationId":ID,"key":key}),
        ),
        (
            "publishMachineHarnessSnapshot",
            json!({"snapshot":snapshot(1)}),
        ),
        (
            "reportMachineOnboardingChallenge",
            json!({"ceremonyId":ID,"challenge":{"kind":"localCliInstruction","commandHint":"sign in"}}),
        ),
        (
            "settleMachineOnboardingCeremony",
            json!({"ceremonyId":ID,"outcome":{"kind":"unknownOutcome"}}),
        ),
        (
            "reportWorkspaceExtensionProjection",
            json!({"projection":{"workspaceId":ID,"machineId":ID,"harness":"cursor","targetRevision":1,"observedRevision":null,"observedDigest":null,"state":"syncing","lastErrorCode":null,"updatedAt":100}}),
        ),
    ] {
        let wire = json!({"call":name,"envelope":{"target":target(),"body":body}});
        let call: CentralCall = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(call).unwrap(), wire);
        assert_refused::<crate::MacCall>(&wire);
        let answer =
            json!({"call":name,"envelope":{"target":target(),"body":{"result":"accepted"}}});
        let reply: CentralCallReply = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(serde_json::to_value(reply).unwrap(), answer);
    }
}

#[test]
fn tags_are_strings_and_skill_content_is_opaque() {
    assert_refused::<HarnessAccountKindWire>(&json!({"claude":null}));
    assert_refused::<HandoffAlgorithmWire>(&json!({(ALGORITHM):null}));
    for content in [
        "[link](https://user:pass@example.invalid)",
        "https://example.invalid?a=1&token=example",
        "https://example.invalid/#access_token=example",
    ] {
        closed::<WorkspaceSkillFileWire>(
            &json!({"path":"scripts/run","content":format!("#!/bin/sh\n# {content}")}),
        );
    }
}

#[test]
fn discovery_requires_exact_missing_names_and_consistent_status() {
    for (written, observed, error, found, missing, status) in [
        ("failed", None, None, vec![], vec!["one", "two"], "failed"),
        (
            "syncing",
            Some(1),
            None,
            vec![],
            vec!["one", "two"],
            "unchecked",
        ),
        (
            "projected",
            None,
            None,
            vec![],
            vec!["one", "two"],
            "unchecked",
        ),
        (
            "projected",
            Some(1),
            Some("error"),
            vec!["one", "two"],
            vec![],
            "failed",
        ),
        (
            "projected",
            Some(1),
            None,
            vec![],
            vec!["one", "two"],
            "failed",
        ),
        (
            "projected",
            Some(1),
            None,
            vec!["two"],
            vec!["one"],
            "partial",
        ),
        (
            "projected",
            Some(1),
            None,
            vec!["two", "one"],
            vec![],
            "matched",
        ),
    ] {
        let mut wire = json!({"workspaceId":ID,"bundleRevision":1,"writtenState":written,
            "discoveryStatus":status,"expectedSkillNames":["one","two"],"discoveredSkillNames":found,
            "missingSkillNames":missing,"observedAtMs":observed,"errorCode":error});
        closed::<ProfileExtensionDiscoveryWire>(&wire);
        wire["discoveryStatus"] = json!(if status == "matched" {
            "failed"
        } else {
            "matched"
        });
        assert_refused::<ProfileExtensionDiscoveryWire>(&wire);
        wire["discoveryStatus"] = json!(status);
        wire["missingSkillNames"] = json!(["other"]);
        assert_refused::<ProfileExtensionDiscoveryWire>(&wire);
    }
}

#[test]
fn oversized_snapshot_pages_split_before_the_central_frame_limit() {
    use crate::{
        CentralLinkRpc, DataFrame, LINK_MAX_EGRESS_TEXT_BYTES, LinkFrame, TypedCallResult,
        encode_central_egress,
    };
    use fleet_rpc::Envelope;
    let mut all = Vec::new();
    for i in 1..=100 {
        let mut wire = snapshot(i);
        let profile = wire["profiles"][0].clone();
        wire["profiles"] = Value::Array(
            (1..=32)
                .map(|n| {
                    let mut row = profile.clone();
                    row["profileId"] = json!(format!("019ac19f-aa00-7000-8001-{n:012x}"));
                    row
                })
                .collect(),
        );
        wire["exhaustion"]["usableCount"] = json!(32);
        all.push(serde_json::from_value::<MachineHarnessSnapshotWire>(wire).unwrap());
    }
    assert!(serde_json::to_vec(&all).unwrap().len() > LINK_MAX_EGRESS_TEXT_BYTES);
    let mut sent = 0;
    while sent < all.len() {
        let page = ListMachineHarnessSnapshotsReply::fill_within(
            all[sent..].to_vec(),
            false,
            MachineHarnessPageLimit::default(),
            usize::MAX,
        )
        .unwrap();
        let ListMachineHarnessSnapshotsReply::Page { snapshots, next } = &page else {
            panic!("expected page")
        };
        assert!(!snapshots.is_empty());
        let end = sent + snapshots.len();
        assert_eq!(snapshots.as_slice(), &all[sent..end]);
        assert_eq!(*next, (end < all.len()).then(|| all[end - 1].cursor()));
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: ID.parse().unwrap(),
            result: Box::new(TypedCallResult::Answered {
                reply: ListMachineHarnessSnapshotsRpc::reply(Envelope {
                    target: ID.to_owned().try_into().unwrap(),
                    body: page,
                }),
            }),
        });
        let (text, oversized) = encode_central_egress(&frame, crate::EgressReader::Person)
            .unwrap()
            .into_parts();
        assert_eq!(oversized, None);
        assert!(text.len() <= LINK_MAX_EGRESS_TEXT_BYTES);
        sent = end;
    }
}

#[test]
fn snapshot_body_reserves_exactly_four_kib() {
    let limit = crate::person_link_rpc::MACHINE_PAGE_BODY_BUDGET_BYTES - 4096;
    assert!(harness_snapshot_fits(limit));
    assert!(!harness_snapshot_fits(limit + 1));
}
