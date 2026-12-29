//! Samples of vocabulary 6 (variants 87..97): the harness account calls a Mac makes and
//! answers. The first five are Central's answers, the other five its own calls.

use serde_json::{Value, json};

use super::samples::{SampleIds, call_reply, mac_call};
use crate::LinkFrame;

/// Canonical base64 of `length` zero bytes.
fn zero_bytes(length: usize) -> String {
    let padding = (3 - length % 3) % 3;
    format!(
        "{}{}",
        "A".repeat(length.div_ceil(3) * 4 - padding),
        "=".repeat(padding)
    )
}

pub(super) fn harness_account_sample(ids: &SampleIds, variant: usize) -> (&'static str, LinkFrame) {
    let SampleIds {
        id,
        org,
        machine,
        other,
        ..
    } = ids;
    let target = json!({
        "organizationId": org, "machineId": machine, "enrollmentId": other, "routerRunId": id
    });
    let answer = |label: &'static str, call: &str| {
        (
            label,
            call_reply(id, call, target.clone(), json!({ "result": "accepted" })),
        )
    };
    let request = |label: &'static str, call: &str, body: Value| {
        (label, mac_call(id, call, target.clone(), body))
    };
    match variant {
        87 => answer(
            "reply:registerMachineHandoffKey",
            "registerMachineHandoffKey",
        ),
        88 => answer(
            "reply:publishMachineHarnessSnapshot",
            "publishMachineHarnessSnapshot",
        ),
        89 => answer(
            "reply:reportMachineOnboardingChallenge",
            "reportMachineOnboardingChallenge",
        ),
        90 => answer(
            "reply:settleMachineOnboardingCeremony",
            "settleMachineOnboardingCeremony",
        ),
        91 => answer(
            "reply:reportWorkspaceExtensionProjection",
            "reportWorkspaceExtensionProjection",
        ),
        92 => request(
            "call:applyMachineProfilePolicy",
            "applyMachineProfilePolicy",
            json!({ "policy": {
                "operationId": id, "machineId": machine, "harness": "codex",
                "profileId": other, "creditPolicy": "allow", "weeklyQuotaFloorBps": 100
            } }),
        ),
        93 => request(
            "call:beginMachineOnboarding",
            "beginMachineOnboarding",
            json!({
                "ceremonyId": other, "harness": "claude", "method": "deviceCode",
                "profileLabel": "Work", "targetProfileId": null, "expiresAtMs": 500
            }),
        ),
        94 => request(
            "call:submitMachineOnboardingEnvelope",
            "submitMachineOnboardingEnvelope",
            json!({ "envelope": {
                "ceremonyId": other,
                "algorithm": "ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2",
                "kemCiphertextB64": zero_bytes(1088),
                "nonceB64": zero_bytes(12),
                "aeadCiphertextB64": zero_bytes(17)
            } }),
        ),
        95 => request(
            "call:cancelMachineOnboarding",
            "cancelMachineOnboarding",
            json!({ "ceremonyId": other }),
        ),
        96 => request(
            "call:syncWorkspaceExtensions",
            "syncWorkspaceExtensions",
            json!({
                "operationId": id, "harness": "grok",
                "bundle": {
                    "workspaceId": other, "bundleRevision": 1, "digest": "a".repeat(128),
                    "skills": [], "updatedByPersonId": other, "updatedAt": 100
                }
            }),
        ),
        other => panic!("unexpected harness account variant index {other}"),
    }
}
