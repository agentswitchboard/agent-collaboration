//! A session's wake calls as the organization loan applies them, on the real Central schema:
//! the call is refused unless it is addressed to the connection's organization, the link's
//! authority still stands and the secret proves a live session of the connection's
//! enrollment; an admitted session acts as itself and sees only its own wakes.
use std::sync::Arc;

use central_link_protocol::{
    CentralCallReply, LinkCallRefusal,
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc, WakeSessionCall},
};
use fleet_identity_protocol::{OrganizationId, SessionSecret};
use fleet_rpc::Envelope;
use serde_json::{Value, json};
use workspace_model::s4a_wake_wire::{
    FirstFireAnswer, FirstFireReply, FirstFireResult, WakeAnswer, WakeErrorCode,
    WakeOperationStatus, WakeResult,
};

use super::check_wake_target;
use super::{ValidatedMachineConnection, WakeApplied, WakeLinkCall, apply_wake_call};
use crate::composition_test_store::{
    ATTACHMENT_EXPIRES_MS, CompositionStore, CountingIds, FixedClock, organization,
};

/// Within the seeded attachment's day: sessions register at one second, calls run at a minute.
const REGISTERED_MS: i64 = 1_000;
const CALLED_MS: i64 = 60_000;
/// The first five-minute mark after the calls.
const DUE: &str = "1970-01-01T00:05:00Z";
const UNKNOWN_WAKE: &str = "019ac19f-aa00-7000-8000-00000000a1e0";

struct Session {
    id: workspace_ids::CentralSessionId,
    secret: SessionSecret,
    agent: &'static str,
}

struct Harness {
    store: CompositionStore,
    machine: ValidatedMachineConnection,
    ids: Arc<CountingIds>,
}

impl Harness {
    async fn new() -> Self {
        let store = CompositionStore::open().await;
        let machine = store.machine().await;
        Self {
            store,
            machine,
            ids: Arc::new(CountingIds::default()),
        }
    }

    async fn session(&self, agent: &'static str, number: u8) -> Session {
        let (id, secret) = self
            .store
            .register_session(&self.machine, agent, number, REGISTERED_MS)
            .await;
        Session { id, secret, agent }
    }

    fn address(&self, session: &Session) -> Value {
        json!({"machineId": self.machine.machine_id(), "sessionId": session.agent})
    }

    /// One call on its own loan with the clock at `at_ms`, committed when it applied.
    async fn apply(&self, call: WakeLinkCall, at_ms: i64) -> WakeApplied {
        self.apply_marked(call, at_ms).await.0
    }

    /// One call, and whether it asked its commit to publish the Engine alarm.
    async fn apply_marked(&self, call: WakeLinkCall, at_ms: i64) -> (WakeApplied, bool) {
        let mut loan = self.store.loan().await;
        let applied = apply_wake_call(
            &mut loan,
            self.machine.clone(),
            call,
            Arc::new(FixedClock(at_ms)),
            self.ids.clone(),
        )
        .await;
        let marked = loan.alarm_marked();
        match applied {
            Ok(applied) => {
                loan.commit().await;
                (applied, marked)
            }
            Err(failure) => panic!("the wake call rolled back: {failure:?}"),
        }
    }

    async fn command(&self, session: &Session, operation: Value) -> WakeResult {
        let applied = self.apply(command(session, operation), CALLED_MS).await;
        let WakeApplied::Answered(reply, _) = applied else {
            panic!("expected a wake command reply, got {applied:?}");
        };
        let CentralCallReply::WakeCommand(envelope) = *reply else {
            panic!("expected a wake command reply, got {reply:?}");
        };
        assert_eq!(envelope.target, organization());
        envelope.body.result
    }

    async fn answer(&self, session: &Session, operation: Value) -> WakeAnswer {
        let result = self.command(session, operation).await;
        let WakeResult::Answered(answer) = result else {
            panic!("expected an answer, got {result:?}");
        };
        answer
    }

    async fn wait(&self, session: &Session, wake_id: &str, after: Option<&str>) -> FirstFireReply {
        let input = json!({"waitId": operation(90), "wakeId": wake_id, "afterCursor": after});
        let applied = self.apply(wait(session, input), CALLED_MS).await;
        let WakeApplied::Answered(reply, _) = applied else {
            panic!("expected a first-fire reply, got {applied:?}");
        };
        let CentralCallReply::WaitWakeFirstFire(envelope) = *reply else {
            panic!("expected a first-fire reply, got {reply:?}");
        };
        envelope.body
    }

    /// A one-shot wake `session` sets on itself, due at the next mark.
    async fn send(&self, session: &Session, number: u32) -> String {
        let answer = self
            .answer(session, send(&self.address(session), number))
            .await;
        let WakeAnswer::Created { wake_id, .. } = answer else {
            panic!("expected a created wake, got {answer:?}");
        };
        wake_id.to_string()
    }

    async fn wakes_stored(&self) -> i64 {
        self.store
            .count("SELECT COUNT(*) FROM automation_wakes")
            .await
    }
}

fn operation(number: u32) -> String {
    format!("019ac19f-aa00-7000-8000-0000000b{number:04x}")
}

fn send(target: &Value, number: u32) -> Value {
    json!({
        "kind": "send", "operationId": operation(number), "target": target,
        "timing": {"kind": "at", "at": DUE}, "expiry": {"kind": "none"},
        "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
    })
}

fn command(session: &Session, input: Value) -> WakeLinkCall {
    WakeLinkCall::Command(WakeSessionCall {
        session_id: session.id.clone(),
        secret: session.secret.clone(),
        input: serde_json::from_value(input).unwrap(),
    })
}

fn wait(session: &Session, input: Value) -> WakeLinkCall {
    WakeLinkCall::Wait(WakeSessionCall {
        session_id: session.id.clone(),
        secret: session.secret.clone(),
        input: serde_json::from_value(input).unwrap(),
    })
}

fn refused_with(applied: &WakeApplied) -> Option<LinkCallRefusal> {
    match applied {
        WakeApplied::Refused(reason) => Some(*reason),
        WakeApplied::Answered(_, _) => None,
    }
}

fn failed_with(result: &WakeResult) -> Option<WakeErrorCode> {
    match result {
        WakeResult::Failed(error) => Some(error.code),
        WakeResult::Answered(_) => None,
    }
}

#[tokio::test]
async fn a_wake_call_for_another_organization_is_refused_as_a_wrong_target() {
    // Arrange
    let harness = Harness::new().await;
    let session = harness.session("agent-a", 1).await;
    let WakeLinkCall::Command(listed) = command(&session, json!({"kind": "list"})) else {
        panic!("a command call");
    };
    let WakeLinkCall::Wait(waited) = wait(
        &session,
        json!({"waitId": operation(1), "wakeId": UNKNOWN_WAKE}),
    ) else {
        panic!("a wait call");
    };
    let other =
        OrganizationId::try_from("019ac19f-aa00-7000-8000-00000000a1ff".to_owned()).unwrap();

    // Act
    let command_elsewhere = check_wake_target::<WakeCommandRpc>(
        &harness.machine,
        Envelope {
            target: other.clone(),
            body: listed.clone(),
        },
    );
    let wait_elsewhere = check_wake_target::<WaitWakeFirstFireRpc>(
        &harness.machine,
        Envelope {
            target: other,
            body: waited,
        },
    );
    let own = check_wake_target::<WakeCommandRpc>(
        &harness.machine,
        Envelope {
            target: organization(),
            body: listed.clone(),
        },
    );

    // Assert
    assert_eq!(command_elsewhere.err(), Some(LinkCallRefusal::WrongTarget));
    assert_eq!(wait_elsewhere.err(), Some(LinkCallRefusal::WrongTarget));
    assert_eq!(own.ok(), Some(listed));
}

#[tokio::test]
async fn a_wake_call_whose_link_authority_lapsed_is_refused_as_lapsed_and_writes_nothing() {
    // Arrange
    let harness = Harness::new().await;
    let session = harness.session("agent-a", 1).await;
    let call = command(&session, send(&harness.address(&session), 1));

    // Act: the attachment lapsed before the loan rechecked it.
    let applied = harness.apply(call, ATTACHMENT_EXPIRES_MS).await;

    // Assert
    assert!(matches!(
        refused_with(&applied),
        Some(LinkCallRefusal::AuthorityLapsed { .. })
    ));
    assert_eq!(harness.wakes_stored().await, 0);
}

#[tokio::test]
async fn only_an_admitted_wake_write_asks_its_commit_to_publish_the_alarm() {
    // Arrange
    let harness = Harness::new().await;
    let session = harness.session("agent-a", 1).await;
    let target = harness.address(&session);
    let forged = Session {
        id: session.id.clone(),
        secret: SessionSecret::from_bytes(&[99; 32]),
        agent: session.agent,
    };

    // Act
    let lapsed = harness
        .apply_marked(command(&session, send(&target, 1)), ATTACHMENT_EXPIRES_MS)
        .await;
    let unproven = harness
        .apply_marked(command(&forged, send(&target, 1)), CALLED_MS)
        .await;
    let sent = harness
        .apply_marked(command(&session, send(&target, 1)), CALLED_MS)
        .await;
    let repeated = harness
        .apply_marked(command(&session, send(&target, 1)), CALLED_MS)
        .await;
    let WakeApplied::Answered(reply, _) = &sent.0 else {
        panic!("expected the send's reply, got {:?}", sent.0);
    };
    let CentralCallReply::WakeCommand(envelope) = reply.as_ref() else {
        panic!("expected a wake command reply, got {reply:?}");
    };
    let WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) = &envelope.body.result else {
        panic!("expected a created wake, got {envelope:?}");
    };
    let wake = wake_id.to_string();
    let mut reads = Vec::new();
    for read in [
        json!({"kind": "list"}),
        json!({"kind": "show", "wakeId": wake}),
    ] {
        reads.push(
            harness
                .apply_marked(command(&session, read), CALLED_MS)
                .await
                .1,
        );
    }
    let input = json!({"waitId": operation(9), "wakeId": wake});
    reads.push(
        harness
            .apply_marked(wait(&session, input), CALLED_MS)
            .await
            .1,
    );

    // Assert: a refusal never publishes, so no alarm failure can stand in for it; an admitted
    // write and its repeat do; reads and waits never do.
    assert!(matches!(
        lapsed,
        (
            WakeApplied::Refused(LinkCallRefusal::AuthorityLapsed { .. }),
            false
        )
    ));
    assert!(matches!(
        unproven,
        (
            WakeApplied::Refused(LinkCallRefusal::SessionProofNotAccepted),
            false
        )
    ));
    assert!(sent.1 && repeated.1);
    assert!(matches!(repeated.0, WakeApplied::Answered(_, _)));
    assert_eq!(reads, [false, false, false]);
}

#[tokio::test]
async fn a_wrong_secret_an_unknown_session_or_an_ended_one_proves_nothing_and_writes_nothing() {
    // Arrange: one live session, and one whose Router gave it up.
    let harness = Harness::new().await;
    let live = harness.session("agent-a", 1).await;
    let ended = harness.session("agent-b", 2).await;
    harness
        .store
        .end_session(&harness.machine, &ended.id, REGISTERED_MS + 1)
        .await;
    let wrong_secret = Session {
        id: live.id.clone(),
        secret: SessionSecret::from_bytes(&[99; 32]),
        agent: live.agent,
    };
    let unknown = Session {
        id: "019ac19f-aa00-7000-8000-00000000a1e1".parse().unwrap(),
        secret: live.secret.clone(),
        agent: live.agent,
    };

    // Act
    let mut refusals = Vec::new();
    for caller in [&wrong_secret, &unknown, &ended] {
        let target = harness.address(caller);
        refusals.push(refused_with(
            &harness
                .apply(command(caller, send(&target, 1)), CALLED_MS)
                .await,
        ));
        let input = json!({"waitId": operation(2), "wakeId": UNKNOWN_WAKE});
        refusals.push(refused_with(
            &harness.apply(wait(caller, input), CALLED_MS).await,
        ));
    }

    // Assert
    assert_eq!(
        refusals,
        [Some(LinkCallRefusal::SessionProofNotAccepted); 6]
    );
    assert_eq!(harness.wakes_stored().await, 0);
}

#[tokio::test]
async fn a_live_session_runs_every_command_on_its_own_wake_as_itself() {
    // Arrange
    let harness = Harness::new().await;
    let session = harness.session("agent-a", 1).await;
    let target = harness.address(&session);

    // Act
    let created = harness.command(&session, send(&target, 1)).await;
    let repeated = harness.command(&session, send(&target, 1)).await;
    let WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) = &created else {
        panic!("expected a created wake, got {created:?}");
    };
    let wake = wake_id.to_string();
    let shown = harness
        .answer(&session, json!({"kind": "show", "wakeId": wake}))
        .await;
    let listed = harness.answer(&session, json!({"kind": "list"})).await;
    let paused = harness
        .answer(
            &session,
            json!({"kind": "pause", "operationId": operation(2), "wakeId": wake}),
        )
        .await;
    let resumed = harness
        .answer(
            &session,
            json!({"kind": "resume", "operationId": operation(3), "wakeId": wake}),
        )
        .await;
    let cancelled = harness
        .answer(
            &session,
            json!({"kind": "cancel", "operationId": operation(4), "wakeId": wake}),
        )
        .await;
    let looked_up = harness
        .answer(
            &session,
            json!({"kind": "operationShow", "operationId": operation(1)}),
        )
        .await;

    // Assert: a repeated send answers its recorded receipt; the session made and sees its wake.
    assert_eq!(repeated, created);
    assert!(
        matches!(&shown, WakeAnswer::Shown { wake: summary, .. } if summary.wake_id.to_string() == wake)
    );
    assert!(matches!(&listed, WakeAnswer::Listed { wakes, .. } if wakes.len() == 1));
    assert!(matches!(paused, WakeAnswer::Paused { .. }), "{paused:?}");
    assert!(matches!(resumed, WakeAnswer::Resumed { .. }), "{resumed:?}");
    assert!(
        matches!(cancelled, WakeAnswer::Cancelled { .. }),
        "{cancelled:?}"
    );
    assert!(matches!(
        looked_up,
        WakeAnswer::OperationShown {
            status: WakeOperationStatus::Applied { .. },
            ..
        }
    ));
    assert_eq!(harness.wakes_stored().await, 1);
    // The first admitted call confirmed the session's secret, in its own commit (F9).
    assert_eq!(
        harness
            .store
            .count(
                "SELECT COUNT(*) FROM actor_machine_sessions WHERE secret_binding_state='confirmed'"
            )
            .await,
        1
    );
}

#[tokio::test]
async fn another_session_may_neither_see_nor_cancel_a_wake_it_neither_made_nor_is_woken_by() {
    // Arrange
    let harness = Harness::new().await;
    let maker = harness.session("agent-a", 1).await;
    let stranger = harness.session("agent-b", 2).await;
    let wake = harness.send(&maker, 1).await;

    // Act
    let shown = harness
        .command(&stranger, json!({"kind": "show", "wakeId": wake}))
        .await;
    let cancelled = harness
        .command(
            &stranger,
            json!({"kind": "cancel", "operationId": operation(5), "wakeId": wake}),
        )
        .await;

    // Assert
    assert_eq!(failed_with(&shown), Some(WakeErrorCode::NotAuthorized));
    assert_eq!(failed_with(&cancelled), Some(WakeErrorCode::NotAuthorized));
}

#[tokio::test]
async fn a_first_fire_wait_answers_where_the_wake_stands_without_waiting() {
    // Arrange
    let harness = Harness::new().await;
    let maker = harness.session("agent-a", 1).await;
    let stranger = harness.session("agent-b", 2).await;
    let wake = harness.send(&maker, 1).await;

    // Act
    let pending = harness.wait(&maker, &wake, Some("obs-1")).await;
    harness
        .answer(
            &maker,
            json!({"kind": "pause", "operationId": operation(2), "wakeId": wake}),
        )
        .await;
    let paused = harness.wait(&maker, &wake, None).await;
    harness
        .answer(
            &maker,
            json!({"kind": "cancel", "operationId": operation(3), "wakeId": wake}),
        )
        .await;
    let cancelled = harness.wait(&maker, &wake, None).await;
    let unknown = harness.wait(&maker, UNKNOWN_WAKE, None).await;
    let foreign = harness.wait(&stranger, &wake, None).await;

    // Assert: a wake still to fire answers at once with a cursor to continue from; the reply
    // echoes the cursor the wait continued from.
    assert_eq!(
        pending.after_cursor.as_ref().map(|cursor| cursor.as_str()),
        Some("obs-1")
    );
    assert!(matches!(
        &pending.result,
        FirstFireResult::Answered(FirstFireAnswer::TimedOut { cursor })
            if cursor.as_str() == format!("obs-{CALLED_MS}")
    ));
    assert_eq!(
        paused.result,
        FirstFireResult::Answered(FirstFireAnswer::Paused {})
    );
    assert_eq!(
        cancelled.result,
        FirstFireResult::Answered(FirstFireAnswer::Cancelled {})
    );
    for (reply, code) in [
        (&unknown, WakeErrorCode::WakeNotFound),
        (&foreign, WakeErrorCode::NotAuthorized),
    ] {
        let FirstFireResult::Failed(error) = &reply.result else {
            panic!("expected a refused wait, got {reply:?}");
        };
        assert_eq!(error.code, code);
        assert_eq!(error.wake_id.as_ref(), Some(&reply.wake_id));
    }
}

#[tokio::test]
async fn wake_lifecycle_wakes_the_same_machine_once_and_never_on_replay() {
    let harness = Harness::new().await;
    let session = harness.session("agent-a", 1).await;
    let wake = harness.send(&session, 1).await;
    for (kind, key) in [("pause", 2), ("cancel", 3)] {
        let input = json!({"kind":kind,"operationId":operation(key),"wakeId":wake});
        let first = harness
            .apply(command(&session, input.clone()), CALLED_MS)
            .await;
        let replay = harness.apply(command(&session, input), CALLED_MS).await;
        let WakeApplied::Answered(reply, changes) = first else {
            panic!("wake call refused")
        };
        assert_eq!(
            changes,
            vec![collaboration_central_core::CommittedMachineChangeNotice {
                target: collaboration_central_core::MachineChangeTarget::Machine {
                    organization_id: harness.machine.organization_id().clone(),
                    machine_id: harness.machine.machine_id().clone(),
                    enrollment_id: None
                },
                topic: central_link_protocol::MachineChangeTopic::WakeChanged {
                    wake_id: wake.parse().unwrap()
                },
            }]
        );
        assert!(
            matches!(replay,WakeApplied::Answered(again,changes) if again==reply && changes.is_empty())
        );
    }
}
