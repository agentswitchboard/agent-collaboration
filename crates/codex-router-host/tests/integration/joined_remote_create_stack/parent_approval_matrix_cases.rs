//! `approvals/DEL-15` V13 (R48–R50) refusal and outcome matrix through the real path: two live
//! parents on Mac A, each with a delegate child raised on real Tokio Central.
//!
//! Every Hop 1 refusal (no bearer, a forged bearer, a spoofed caller) happens before the
//! approval unit looks up any session proof and before any call reaches Central's transaction.
//! A request routed to the other parent, and one that does not exist, answer `notVisible` alike
//! to read, decide and pass-on, with nothing changed. Each outcome carries its exact typed
//! fields. A lost pass-on recovers its first answer just inside Central's 24-hour retention
//! and is evaluated afresh at and past it, adding no destination. No credential reaches any
//! log line the process writes.

use std::sync::atomic::{AtomicU16, Ordering};

use approval_request_protocol::OptionLifetime;
use central_storage::SqlValue;
use serde_json::{Value, json};
use workspace_ids::CentralSessionId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_cases::{
    expired_age, long_expired_age, retained_age, write_with_reply_held,
};
use super::parent_approval_probes::{CentralDispatchWatch, LogCapture, destinations, ended_at};
use super::parent_approval_support::{
    ChildHolder, ToolAnswer, age_retained_operation, coordination, parent_proof, request_log_size,
    request_state, retained_operation, text,
};

const FIRST_PARENT: &str = "019a0000-0000-7000-8000-00000000d191";
const SECOND_PARENT: &str = "019a0000-0000-7000-8000-00000000d192";
const ABSENT_REQUEST: &str = "019a0000-0000-7000-8000-00000000d1fe";
const FORGED_BEARER: &str =
    "sb_mcp_0000000000000000000000000000000000000000000000000000000000000000";

fn decide(request: &str, operation_id: &str) -> Value {
    json!({"requestId": request, "operationId": operation_id,
        "answer": {"kind": "approval", "optionId": 1}})
}

fn pass_on(request: &str, operation_id: &str) -> Value {
    json!({"requestId": request, "operationId": operation_id})
}

/// A distinct fixed UUIDv7 operation id for each call of the case.
fn operation() -> String {
    static NEXT: AtomicU16 = AtomicU16::new(1);
    format!(
        "019a0000-0000-7000-8000-0000000e{:04x}",
        NEXT.fetch_add(1, Ordering::SeqCst)
    )
}

/// Where a request passed on by `parent` (whose own parent is no session) now stands.
fn routed_to_people(parent: &CentralSessionId) -> Vec<Vec<SqlValue>> {
    vec![
        vec![text("parent_session"), text(parent.as_str())],
        vec![text("people"), text("")],
    ]
}

#[tokio::test]
async fn refusals_touch_nothing_other_sessions_requests_stay_hidden_and_outcomes_are_typed() {
    // Arrange: every log line of this process is captured from here on.
    let logs = LogCapture::install();
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (first, first_central, bearer) = stack
        .mac_a
        .start_operator_session(
            FIRST_PARENT,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let (second, second_central, other_bearer) = stack
        .mac_a
        .start_operator_session(
            SECOND_PARENT,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let first_proof = parent_proof(&stack, &first).await;
    let second_proof = parent_proof(&stack, &second).await;
    let mut holder = ChildHolder::open(&stack).await;
    let first_child = holder.numbered_delegate_of(&stack, &first_central, 1).await;
    let second_child = holder
        .numbered_delegate_of(&stack, &second_central, 2)
        .await;
    let mine = holder.raise(&first_child, 1).await;
    tap.next().await.release().await;
    let theirs = holder.raise(&second_child, 2).await;
    let told = tap.next().await;
    assert_eq!(told.session_id, String::from(second.session_id.clone()));
    told.release().await;
    let theirs_routed = destinations(&stack, &theirs).await;
    assert_eq!(
        theirs_routed,
        vec![vec![text("parent_session"), text(second_central.as_str())]]
    );

    // Act: every Hop 1 refusal, while Central's parent-approval transaction is watched.
    let lookups = stack.mac_a.proof_lookups.lookups();
    let log_size = request_log_size(&stack).await;
    let watch = CentralDispatchWatch::arm(&stack).await;
    let refusals = watch
        .none_reach_central(async {
            let mut refusals = Vec::new();
            for (tool, arguments) in [
                ("approval_list", json!({})),
                ("approval_read", json!({"requestId": mine})),
                ("approval_decide", decide(mine.as_str(), &operation())),
                ("approval_pass_on", pass_on(mine.as_str(), &operation())),
            ] {
                let bearerless = coordination(&stack, None, tool, arguments.clone()).await;
                let forged =
                    coordination(&stack, Some(FORGED_BEARER), tool, arguments.clone()).await;
                let mut spoofing = arguments;
                spoofing["callerSessionId"] = json!(String::from(second.session_id.clone()));
                let spoofed = coordination(&stack, Some(&bearer), tool, spoofing).await;
                refusals.push((tool, bearerless, forged, spoofed));
            }
            refusals
        })
        .await;

    // Assert (R49): each stage refused distinctly, with no proof looked up and nothing sent.
    for (tool, bearerless, forged, spoofed) in &refusals {
        assert_eq!(
            bearerless.gate_refusal()["kind"],
            "authenticationRequired",
            "{tool}"
        );
        assert!(
            matches!(forged, ToolAnswer::Http(401)),
            "{tool}: {forged:?}"
        );
        assert_eq!(spoofed.gate_refusal()["kind"], "callerMismatch", "{tool}");
    }
    assert_eq!(stack.mac_a.proof_lookups.lookups(), lookups);
    assert_eq!(request_log_size(&stack).await, log_size);

    // Act / Assert (R50): the other parent's real request and an absent one look the same
    // to read, decide and pass-on, and none of them changes the other parent's request.
    for hidden in [theirs.as_str(), ABSENT_REQUEST] {
        let read = coordination(
            &stack,
            Some(&bearer),
            "approval_read",
            json!({"requestId": hidden}),
        )
        .await;
        let decided = coordination(
            &stack,
            Some(&bearer),
            "approval_decide",
            decide(hidden, &operation()),
        )
        .await;
        let passed = coordination(
            &stack,
            Some(&bearer),
            "approval_pass_on",
            pass_on(hidden, &operation()),
        )
        .await;
        for answer in [&read, &decided, &passed] {
            assert_eq!(
                *answer.returned(),
                json!({"kind": "notVisible"}),
                "{hidden}"
            );
        }
    }
    assert_eq!(destinations(&stack, &theirs).await, theirs_routed);
    assert_eq!(request_state(&stack, &theirs).await[0][0], text("waiting"));
    let owned = coordination(
        &stack,
        Some(&other_bearer),
        "approval_read",
        json!({"requestId": theirs}),
    )
    .await;
    assert_eq!(owned.returned()["kind"], "request", "{owned:?}");

    // Act / Assert (R48): an option only a person may choose is refused as such and the
    // request still waits; passing it on routes it to people, its exact new destination.
    let lasting = holder
        .raise_lasting(&first_child, 3, OptionLifetime::NotVerified {})
        .await;
    tap.next().await.release().await;
    let person_only = coordination(
        &stack,
        Some(&bearer),
        "approval_decide",
        decide(lasting.as_str(), &operation()),
    )
    .await;
    assert_eq!(*person_only.returned(), json!({"kind": "personRequired"}));
    assert_eq!(request_state(&stack, &lasting).await[0][0], text("waiting"));
    let passed = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        pass_on(lasting.as_str(), &operation()),
    )
    .await;
    assert_eq!(
        *passed.returned(),
        json!({"kind": "passedOn", "to": {"kind": "people"}})
    );
    assert_eq!(
        destinations(&stack, &lasting).await,
        routed_to_people(&first_central)
    );

    // Act / Assert: a decision names exactly who made it, and every later write is answered
    // with exactly that decider and the time Central ended the request.
    let saved = coordination(
        &stack,
        Some(&bearer),
        "approval_decide",
        decide(mine.as_str(), &operation()),
    )
    .await;
    let by = json!({"kind": "session", "session": first_central.as_str()});
    assert_eq!(
        *saved.returned(),
        json!({"kind": "savedDecision", "decision": {
            "answer": {"kind": "approval", "optionId": 1}, "by": by}})
    );
    let ended = ended_at(&stack, &mine).await;
    for (tool, arguments) in [
        ("approval_decide", decide(mine.as_str(), &operation())),
        ("approval_pass_on", pass_on(mine.as_str(), &operation())),
    ] {
        let late = coordination(&stack, Some(&bearer), tool, arguments).await;
        let late = late.returned();
        assert_eq!(late["kind"], "alreadyDecided", "{tool}: {late}");
        assert_eq!(late["by"], by, "{tool}");
        let at = chrono::DateTime::parse_from_rfc3339(late["at"].as_str().unwrap()).unwrap();
        assert_eq!(at, ended, "{tool}");
    }

    // Assert: the capture saw the run, and no credential reached any line of it.
    assert_no_credential_logged(
        &logs,
        &[
            ("first parent's bearer", &bearer),
            ("second parent's bearer", &other_bearer),
            ("first parent's secret", first_proof.secret.expose_secret()),
            (
                "second parent's secret",
                second_proof.secret.expose_secret(),
            ),
        ],
    );
    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn a_lost_pass_on_keeps_its_answer_until_24h_and_is_evaluated_afresh_at_and_past_it() {
    // Arrange: a live parent with three of its delegate's requests waiting.
    let logs = LogCapture::install();
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, bearer) = stack
        .mac_a
        .start_operator_session(
            FIRST_PARENT,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let first = &holder.raise(&child, 1).await;
    tap.next().await.release().await;
    let second = &holder.raise(&child, 2).await;
    tap.next().await.release().await;
    let third = &holder.raise(&child, 3).await;
    tap.next().await.release().await;
    let routed = routed_to_people(&parent_central);
    let people = json!({"kind": "passedOn", "to": {"kind": "people"}});

    // Act: an omitted-id pass-on whose reply Central holds past the Mac's budget.
    let lost = write_with_reply_held(
        &stack,
        &bearer,
        "approval_pass_on",
        json!({"requestId": first}),
    )
    .await;
    assert_eq!(destinations(&stack, first).await, routed);

    // Assert (R48): written 24h - 1ms ago, the id recovers the exact first answer, leaving
    // Central's retained row and the request's destinations as they were.
    let retained = age_retained_operation(&stack, &lost, retained_age()).await;
    let recovered = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        pass_on(first.as_str(), &lost),
    )
    .await;
    assert_eq!(*recovered.returned(), people);
    assert_eq!(retained_operation(&stack, &lost).await, retained);
    assert_eq!(destinations(&stack, first).await, routed);

    // Assert: written exactly 24h ago, the same id is evaluated afresh. The parent is no
    // longer the request's destination, so it no longer sees it, and nothing is routed again.
    age_retained_operation(&stack, &lost, expired_age()).await;
    let fresh = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        pass_on(first.as_str(), &lost),
    )
    .await;
    assert_eq!(*fresh.returned(), json!({"kind": "notVisible"}));
    assert_eq!(destinations(&stack, first).await, routed);

    // Assert: and 24h + 1ms ago, for another lost pass-on.
    let lost = write_with_reply_held(
        &stack,
        &bearer,
        "approval_pass_on",
        json!({"requestId": second}),
    )
    .await;
    age_retained_operation(&stack, &lost, long_expired_age()).await;
    let fresh = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        pass_on(second.as_str(), &lost),
    )
    .await;
    assert_eq!(*fresh.returned(), json!({"kind": "notVisible"}));
    assert_eq!(destinations(&stack, second).await, routed);

    // Assert: the third request, never passed on, still waits for this parent alone.
    assert_eq!(request_state(&stack, third).await[0][0], text("waiting"));
    assert_eq!(
        destinations(&stack, third).await,
        vec![vec![text("parent_session"), text(parent_central.as_str())]]
    );
    assert_no_credential_logged(
        &logs,
        &[
            ("bearer", &bearer),
            ("secret", proof.secret.expose_secret()),
        ],
    );

    drop(holder);
    stack.close().await;
}

/// No named credential appears in any captured line; a leak is reported redacted.
fn assert_no_credential_logged(logs: &LogCapture, credentials: &[(&str, &str)]) {
    let logged = logs.text();
    assert!(!logged.is_empty(), "the log capture saw nothing");
    for (name, credential) in credentials {
        let leaked: Vec<String> = logged
            .lines()
            .filter(|line| line.contains(credential))
            .map(|line| line.replace(credential, "<REDACTED>"))
            .collect();
        assert!(leaked.is_empty(), "the {name} was logged: {leaked:#?}");
    }
}
