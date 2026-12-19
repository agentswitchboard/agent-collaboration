use super::super::closed_wire_test_support::assert_closed_round_trip;
use super::*;
use hegel::generators as gs;
use serde_json::json;

#[test]
fn key_ids_require_canonical_uuid_v7() {
    for bad in [
        "not-a-key",
        "019f0000-0000-7000-8000-00000000F001",
        "019f0000-0000-5000-8000-00000000f001",
        "019f000000007000800000000000f001",
    ] {
        assert!(serde_json::from_value::<TicketSigningKeyId>(json!(bad)).is_err());
    }
}

#[hegel::test(test_cases = 180)]
fn owner_key_wire_round_trips(case: hegel::TestCase) {
    let kid = format!(
        "019f0000-0000-7000-8000-{:012x}",
        case.draw(gs::integers::<u32>())
    );
    let op = "019f0000-0000-7000-8000-00000000f005";
    let number = case.draw(gs::integers::<u8>().max_value(4));
    let operation = ["list", "stage", "activate", "retire", "revoke"][usize::from(number)];
    let mut request = json!({"operation":operation});
    if number > 0 {
        request["operationId"] = json!(op);
    }
    if number > 1 {
        request["kid"] = json!(kid);
    }
    assert_closed_round_trip(
        &serde_json::from_value::<OrganizationTicketSigningKeysRequest>(request.clone()).unwrap(),
        &request,
    );
    let ms = case.draw(gs::integers::<u32>());
    let key = json!({"kid":kid,"algorithm":"ML-DSA-65","lifecycle":"staged","lifecycleGeneration":1,"stagedAtMs":ms,"earliestActivateAtMs":u64::from(ms)+600000,"activatedAtMs":null,"gracedAtMs":null,"lastIssuedExpiresAtMs":null,"earliestRetireAtMs":null,"retiredAtMs":null,"revokedAtMs":null});
    let reply = match case.draw(gs::integers::<u8>().max_value(5)) {
        0 => {
            json!({"result":"listed","keys":[key],"nowMs":ms,"stageIntervalMs":600000,"retireSkewMs":30000})
        }
        1 => json!({"result":"staged","key":key}),
        2 => json!({"result":"activated","key":key,"gracedPreviousKid":kid}),
        3 => json!({"result":"retired","key":key}),
        4 => json!({"result":"revoked","key":key}),
        _ => json!({"result":"refused","reason":{"kind":"stagedKeyAlreadyExists","kid":kid}}),
    };
    assert_closed_round_trip(
        &serde_json::from_value::<OrganizationTicketSigningKeysReply>(reply.clone()).unwrap(),
        &reply,
    );
}
