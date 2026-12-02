//! notices/DEL-01 V1 Case 1 across the joined stack: a session sets its notice cadence through
//! the coordination endpoint with the CLI's own client; real Tokio Central keeps it across a
//! machine-link restart and writes the session's board notice at that cadence's due time, not
//! the default's.
//!
//! The notice's handover to a ready session on this Mac is proven over the real custody task in
//! `switchboard-message-custody`'s `board_notice_handover` cases: this Central queues the
//! notice row but does not yet offer it over the machine link, so it never reaches this Mac.
use central_storage::SqlValue;
use collaboration_client::{
    central_tool_port::{CentralMailAnswer, CentralMailResult, ReplyPayload},
    switchboard_coordination_ports::notice_tools::{NoticeCadence, NoticeCadenceSetArguments},
    switchboard_workspace_ports::link_tool_result::LinkToolResult,
};
use router_clock::RuntimeClock;
use runtime_primitives::SyncTime;
use serde_json::json;
use workspace_model::Timestamp;

use super::stack_fixture::{AUTHOR, JoinedBoardStack, NEIGHBOUR, move_clock, request, session};

const CASE: u8 = 0x4e;
const QUEUED_NOTICES: &str = "SELECT recipient_actor, created_at FROM mail_messages \
     WHERE message_kind = 'notice' AND state = 'queued'";
const ACTORS: &str = "SELECT actor_identity_id, identity FROM access_actor_identities";
/// Minute marks to step past the chosen due time before the journey has stalled.
const MARKS_PAST_DUE: i64 = 3;

/// The first instant strictly after `at` on the epoch grid of `cadence`, as Central computes a
/// board notice's due time.
fn due_after(at: Timestamp, cadence: NoticeCadence) -> Timestamp {
    let step = i64::from(cadence.seconds());
    Timestamp::from_timestamp((at.timestamp().div_euclid(step) + 1) * step, 0).unwrap()
}

fn text(value: &SqlValue) -> &str {
    let SqlValue::Text(text) = value else {
        panic!("Central stored {value:?} where text belongs");
    };
    text
}

/// Each queued board notice in Central: its recipient actor and when Central wrote it.
async fn queued_notices(stack: &JoinedBoardStack) -> Vec<(String, Timestamp)> {
    stack
        .read_central(QUEUED_NOTICES)
        .await
        .iter()
        .map(|row| {
            let [recipient, created_at] = row.as_slice() else {
                panic!("Central answered {row:?} for a queued notice");
            };
            (
                text(recipient).to_owned(),
                text(created_at).parse::<Timestamp>().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_session_s_cadence_survives_a_link_restart_and_times_its_board_notice() {
    // Arrange
    let mut stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();

    // Act: the author chooses notices every 55 minutes; the neighbour joins the thread.
    let cadence = stack
        .client
        .notice_cadence_set(NoticeCadenceSetArguments {
            caller_session_id: session(AUTHOR),
            cadence: NoticeCadence::M55,
            request_id: Some(request(CASE, 5)),
        })
        .await
        .unwrap();
    let joined = stack
        .client
        .thread_join(
            serde_json::from_value(json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
                "threadId":thread,"role":"participant","requestId":request(CASE, 6)}))
            .unwrap(),
        )
        .await
        .unwrap();
    // Central's machine link restarts while the neighbour posts; the post waits in the outbox.
    stack.interrupt_central().await;
    let posted = stack
        .client
        .thread_post(
            serde_json::from_value(json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
                "threadId":thread,"body":"Release notes are up","addressees":[],
                "requestId":request(CASE, 7)}))
            .unwrap(),
        )
        .await
        .unwrap();
    let LinkToolResult::InOutbox { flush_at, .. } = posted.result else {
        panic!("the neighbour's post was not kept in the outbox: {posted:?}");
    };
    stack.resume_central().await;
    let landed = stack
        .flush_until_answered(SyncTime::from_unix_millis(flush_at.timestamp_millis()))
        .await;
    let landed_at = stack.clock.utc_now();
    let chosen = due_after(landed_at, NoticeCadence::M55);
    let default = due_after(landed_at, NoticeCadence::M15);
    // Step the shared clock a minute at a time past the default's due time, then past the
    // chosen one, letting Central's alarm run at each mark.
    let mut mark = (landed_at.timestamp() / 60 + 1) * 60;
    let mut at_default = None;
    while mark <= chosen.timestamp() + MARKS_PAST_DUE * 60 {
        move_clock(
            &stack.clock,
            stack
                .clock
                .wall_deadline(SyncTime::from_unix_millis(mark * 1_000)),
        );
        for _ in 0..2_000 {
            tokio::task::yield_now().await;
        }
        if mark == default.timestamp() + 60 {
            at_default = Some(queued_notices(&stack).await);
        }
        mark += 60;
    }
    let queued = queued_notices(&stack).await;
    let author_actor = stack
        .read_central(ACTORS)
        .await
        .iter()
        .find(|row| text(&row[1]).contains(&format!("\"sessionId\":\"{AUTHOR}\"")))
        .map(|row| text(&row[0]).to_owned())
        .unwrap();

    // Assert: Central applied the cadence and the board writes.
    assert!(
        matches!(
            &cadence.result,
            LinkToolResult::Answered {
                reply: ReplyPayload::Mail(CentralMailResult::Done(
                    CentralMailAnswer::NoticeCadenceSet {
                        cadence: NoticeCadence::M55
                    }
                ))
            }
        ),
        "{cadence:?}"
    );
    assert_eq!(
        cadence.text,
        "Notice cadence set: m55. Central writes your board notices every 55 minutes."
    );
    assert!(joined.result.succeeded(), "{joined:?}");
    assert_eq!(landed.answered.len(), 1, "{landed:?}");
    assert!(default < chosen, "the case needs distinct due times");
    // Nothing was written at the default cadence's due time.
    assert_eq!(
        at_default,
        Some(vec![]),
        "a notice was written at {default}"
    );
    // One board notice for the author, written exactly at the chosen cadence's due time.
    assert_eq!(
        queued,
        [(author_actor, chosen)],
        "Central's board notice for the author (the default would be due {default})"
    );
    stack.close().await;
}
