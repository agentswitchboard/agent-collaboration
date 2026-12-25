//! One live managed session per provider. The peer checks each wake's actual text and
//! method, including the absence of a second input while a queue wake waits.
use super::{NoticeScript, finish_notice_turn, managed_notice_fixture};
use crate::{
    composite_wake_delivery::WakeTierOutcome,
    provider_test_support::AcpFixtureScript,
    push_delivery_test_support::{MACHINE, manual_clock, wake_request_for},
};
use collaboration_protocol::ProviderKind;
use router_clock::RuntimeClock;
use serde_json::json;
use std::path::Path;
use switchboard_message_custody::wake_handover::{
    MessageDelivery::{Auto, Queue, Steer},
    MessageRefusal, WakeHandoverOutcome,
};

const SESSION: &str = "saved-notice-session";

pub(super) fn script(
    script: AcpFixtureScript,
    provider: ProviderKind,
    receipt: &Path,
) -> AcpFixtureScript {
    let prompt = |body: &str| {
        json!({
            "sessionId": SESSION,
            "prompt": [{"type":"text", "text": format!(
                "⏰ Router wake @Build Mac · \"{body}\" · router://{MACHINE}/push/019a0000-0000-7000-8000-000000000013"
            )}]
        })
    };
    let cancel = json!({
        "jsonrpc":"2.0", "method":"session/cancel", "params":{"sessionId":SESSION}
    });
    let script = script.expect_request("initial", "session/prompt", prompt("idle auto"));
    let (script, last) = match provider {
        ProviderKind::ClaudeCode => (
            script
                .expect_request("auto", "_session/steering", prompt("busy auto"))
                .respond("auto", json!({"outcome":"injected"}))
                .expect_request("steer", "_session/steering", prompt("busy steer"))
                .respond("steer", json!({"outcome":"injected"})),
            "initial",
        ),
        // The Cursor fixture advertises no steering support.
        ProviderKind::Cursor => (script, "initial"),
        // Antigravity accepts a steer by settling the previous prompt while the
        // next one remains open on the same turn.
        ProviderKind::Antigravity => (
            script
                .expect_request("auto", "session/prompt", prompt("busy auto"))
                .respond("initial", json!({"stopReason":"end_turn"}))
                .expect_request("steer", "session/prompt", prompt("busy steer"))
                .respond("auto", json!({"stopReason":"end_turn"})),
            "steer",
        ),
    };
    script
        .expect_message(cancel.clone())
        .respond(last, json!({"stopReason":"cancelled"}))
        .expect_request("queued", "session/prompt", prompt("queue"))
        .expect_message(cancel)
        .write_marker(&receipt.with_extension("complete"))
        .respond("queued", json!({"stopReason":"cancelled"}))
}

async fn check_wake_modes(provider: ProviderKind) {
    let clock = manual_clock();
    let rig = Box::pin(managed_notice_fixture(
        clock.clone(),
        NoticeScript::WakeModes,
        provider,
    ))
    .await;
    let tier = rig.supervisor.wake_delivery_tier(
        MACHINE.parse().unwrap(),
        "Build Mac".to_owned().try_into().unwrap(),
    );
    let accepted = WakeHandoverOutcome::Accepted {
        accepted_at: clock.utc_now(),
    };
    let refused = WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer);
    let deferred = WakeHandoverOutcome::Deferred;
    let (busy_auto, busy_steer) = match provider {
        ProviderKind::ClaudeCode | ProviderKind::Antigravity => (accepted, accepted),
        ProviderKind::Cursor => (deferred, refused),
    };

    for (running, mode, body, expected) in [
        (false, Steer, "idle steer", refused),
        (false, Auto, "idle auto", accepted),
        (true, Queue, "queue", deferred),
        (true, Auto, "busy auto", busy_auto),
        (true, Steer, "busy steer", busy_steer),
        (false, Queue, "queue", accepted),
    ] {
        let before = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
        assert_eq!(
            rig.supervisor.owner_session_activity(&rig.target),
            if running {
                crate::ProviderSessionActivity::Running
            } else {
                crate::ProviderSessionActivity::Idle
            }
        );
        let mut request = wake_request_for(SESSION, mode);
        request.text = body.to_owned().try_into().unwrap();
        let outcome = tier.offer_wake(&request).await;
        assert_eq!(
            outcome,
            WakeTierOutcome::Handled(Ok(expected)),
            "{provider:?} {body}"
        );
        let after = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
        assert_eq!(before.queue, after.queue);
        if running || expected != accepted {
            assert_eq!(before.turn, after.turn);
        }
        if (running && mode == Steer) || (!running && mode == Queue) {
            Box::pin(finish_notice_turn(&rig)).await;
        }
    }
    rig.supervisor.shutdown().await.unwrap();
    assert!(rig.receipt.with_extension("complete").is_file());
    assert!(
        !rig.receipt.exists(),
        "unexpected provider traffic: {:?}",
        std::fs::read_to_string(&rig.receipt)
    );
}

#[tokio::test]
async fn managed_claude_wake_modes() {
    Box::pin(check_wake_modes(ProviderKind::ClaudeCode)).await;
}

#[tokio::test]
async fn managed_cursor_wake_modes() {
    Box::pin(check_wake_modes(ProviderKind::Cursor)).await;
}

#[tokio::test]
async fn managed_antigravity_wake_modes() {
    Box::pin(check_wake_modes(ProviderKind::Antigravity)).await;
}
