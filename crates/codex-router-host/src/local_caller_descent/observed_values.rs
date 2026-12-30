//! Construct the portable observations from the platform and registry results.
use claude_code_peer_messaging::ClaudeRunSessionObservation as Record;
use switchboard_harness_baseline::{
    ClaudeRunSessionClaim as Claim, ObservedProcessSignature as Signature,
    ObservedSignatureCategory as Category,
};
use switchboard_local_peer_auth::{self as mac, SignatureCategory};

pub(super) fn claim(record: Record) -> Claim {
    match record {
        Record::Matched {
            session_id,
            conflicting_live_pids,
        } => Claim::Matched {
            session_id: session_id.into(),
            conflicting_live_pids: conflicting_live_pids
                .into_iter()
                .filter_map(|pid| i32::try_from(pid).ok())
                .collect(),
        },
        Record::StaleStartTime {
            recorded_seconds,
            expected_seconds,
        } => Claim::StaleStartTime {
            recorded_seconds,
            expected_seconds,
        },
        Record::MissingProcStart { session_id } => Claim::MissingProcStart {
            session_id: session_id.map(Into::into),
        },
        Record::PidMismatch => Claim::PidMismatch,
        Record::NotFound => Claim::NotFound,
        Record::Unreadable => Claim::Unreadable,
    }
}

pub(super) fn signature(sig: mac::ProcessSignature) -> Signature {
    Signature {
        category: match sig.category {
            SignatureCategory::Platform => Category::Platform,
            SignatureCategory::DeveloperId => Category::DeveloperId,
            SignatureCategory::Other(v) => Category::Other(v),
            SignatureCategory::Unsupported => Category::Unsupported,
        },
        status_flags: sig.status_flags,
        team_id: sig.team_id,
        identifier: sig.identifier,
        cdhash_hex: sig
            .cdhash
            .map(|hash| hash.iter().map(|byte| format!("{byte:02x}")).collect()),
        entitlement_keys: sig.entitlement_keys,
        has_non_empty_der_entitlements: sig.has_non_empty_der_entitlements,
    }
}
