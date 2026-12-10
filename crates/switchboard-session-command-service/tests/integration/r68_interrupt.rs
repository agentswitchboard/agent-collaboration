//! R68, D46, R73: an interrupt stops only the turn it names; a stale one is refused and the newer
//! turn untouched; no next turn starts until the stop settles; a stop retires every open stage;
//! and while the disk cannot write at all the stop is sent once, unrecorded, never repeated.

use std::num::NonZeroU64;
use std::sync::Arc;

use switchboard_session_calls::{
    BeginStageRequest, CommandEnding, CommandResponse, FinalizeStageRequest, PromptSettings,
    ReadContractVersion, RequestStatusOutcome, StageResponse, StagedVerb,
};
use switchboard_session_command_service::{StopOutcome, sha256_hex};
use switchboard_session_events::{RecordingBehindReason, RecordingHealth, SessionLogCommitFailure};
use switchboard_session_log::{SessionLogEventPayload, SessionLogSessionInput, SessionLogStore};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, CommandRefusalCode, FirstSeenAtMs, GroupPlace, Item, ItemBody,
    ItemOrder,
};
use switchboard_session_ports::SessionCommandPort;
use workspace_ids::CentralSessionId;

use crate::support::command_rig::{
    Rig, auto, driver, interrupt, person, session_key, turn, workspace,
};
use crate::support::made_up_agent::AgentCall;

#[tokio::test]
async fn a_stale_interrupt_is_refused_and_the_newer_turn_is_never_touched() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("stale", Some(&workspace(1))).await;
    let old = turn("turn-old");
    let newer = turn("turn-newer");
    rig.agent.begin_turn(old.clone());
    rig.end_turn(&session).await;
    rig.agent.begin_turn(newer.clone());

    let answer = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), interrupt(&old)),
        )
        .await;

    assert!(
        matches!(
            answer,
            CommandEnding::Refused {
                reason: CommandRefusalCode::TurnAlreadyEnded,
                ..
            }
        ),
        "{answer:?}"
    );
    assert_eq!(rig.agent.interrupts(), 0, "no stop was sent at all");
    assert_eq!(rig.agent.running(), Some(newer));
}

#[tokio::test]
async fn a_stop_fences_the_next_start_until_its_turn_settles_and_a_repeat_sends_nothing() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("fence", Some(&workspace(1))).await;
    let named = turn("turn-named");
    rig.agent.begin_turn(named.clone());
    let stop_request = rig.command(&session, &rig.new_request_id(), interrupt(&named));

    let stopped = rig.ending(&sender, stop_request.clone()).await;
    let repeated = rig.ending(&sender, stop_request).await;
    rig.agent.end_turn();
    let fenced = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("too soon")),
        )
        .await;
    rig.service.turn_ended(&session.key, &named).await;
    let after = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("settled")),
        )
        .await;

    assert!(
        matches!(&stopped, CommandEnding::StopRequested { turn_id, .. } if *turn_id == named),
        "{stopped:?}"
    );
    assert_eq!(repeated, stopped, "the same interrupt is the same request");
    assert!(
        matches!(
            fenced,
            CommandEnding::Refused {
                reason: CommandRefusalCode::StopNotSettled,
                ..
            }
        ),
        "{fenced:?}"
    );
    assert!(matches!(after, CommandEnding::Started { .. }), "{after:?}");
    let interrupts: Vec<AgentCall> = rig
        .agent
        .calls()
        .into_iter()
        .filter(|call| matches!(call, AgentCall::Interrupt { .. }))
        .collect();
    assert_eq!(
        interrupts,
        vec![AgentCall::Interrupt {
            turn_id: named.clone(),
            running_at_call: Some(named),
        }]
    );
}

#[tokio::test]
async fn a_stop_the_agent_cannot_aim_or_whose_answer_is_lost_is_never_reported_as_sent() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("aim", Some(&workspace(1))).await;
    let named = turn("turn-aimed");
    rig.agent.begin_turn(named.clone());
    rig.agent.set_stop(StopOutcome::Unsupported);
    let unsupported = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), interrupt(&named)),
        )
        .await;
    rig.agent.set_stop(StopOutcome::Lost);
    let lost = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), interrupt(&named)),
        )
        .await;

    assert!(
        matches!(unsupported, CommandEnding::Refused { .. }),
        "{unsupported:?}"
    );
    assert!(
        matches!(lost, CommandEnding::MayHaveHappened { .. }),
        "{lost:?}"
    );
    assert_eq!(rig.agent.interrupts(), 2);
}

#[tokio::test]
async fn a_stop_retires_an_open_stage_whose_later_finalize_starts_no_turn() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("staged-stop", Some(&workspace(1))).await;
    let named = turn("turn-staged");
    rig.agent.begin_turn(named.clone());
    let body = "a long paste";
    let begun = rig
        .service
        .begin_stage(
            &sender,
            BeginStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::FIRST,
                request_id: rig.new_request_id(),
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: rig.now_ms() + 60_000,
                verb: StagedVerb::Auto,
                settings: PromptSettings::unchanged(),
                encoded_len: NonZeroU64::new(u64::try_from(body.len()).expect("length"))
                    .expect("length"),
                sha256_hex: sha256_hex(body.as_bytes()),
                media_type: "text/plain".to_owned(),
                name: "paste.txt".to_owned(),
                is_text: true,
            },
        )
        .await;
    let StageResponse::Staging { stage_id, .. } = begun else {
        panic!("expected staging, got {begun:?}");
    };
    rig.ending(
        &sender,
        rig.command(&session, &rig.new_request_id(), interrupt(&named)),
    )
    .await;

    let finalized = rig
        .service
        .finalize_stage(
            &sender,
            FinalizeStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::FIRST,
                stage_id,
            },
        )
        .await;

    assert_eq!(
        finalized,
        CommandResponse::Refused,
        "the retired stage is never admitted"
    );
    assert!(
        rig.agent
            .calls()
            .iter()
            .all(|call| matches!(call, AgentCall::Interrupt { .. })),
        "no prompt reached the agent"
    );
}

/// A reply too large for a store capped at its current size.
fn oversized_reply() -> SessionLogEventPayload {
    SessionLogEventPayload::ItemFinished {
        item: Item {
            id: "item-oversized".parse().expect("item"),
            turn: Some(turn("turn-disk")),
            order: ItemOrder::from(1),
            first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
            body: ItemBody::Assistant {
                group: GroupPlace {
                    id: "group-1".parse().expect("group"),
                    order: ItemOrder::from(1),
                },
                body: AssistantBody::Message {
                    text: BoundedText::whole("a reply longer than the capped file ".repeat(4096)),
                },
            },
        },
    }
}

#[tokio::test]
async fn while_the_disk_cannot_write_a_stop_is_sent_once_unrecorded_and_never_repeated() {
    let folder = Arc::new(tempfile::tempdir().expect("folder"));
    let mut store = SessionLogStore::open(&folder.path().join("session-log.sqlite"))
        .await
        .expect("store");
    let key = session_key("disk-full");
    store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            },
            0,
        )
        .await
        .expect("session");
    let central: CentralSessionId = "01a22cde-9655-7901-9dfd-3bd58f3b3fff".parse().expect("id");
    store
        .bind_registration(&key, &central, Some(&workspace(1)), 0)
        .await
        .expect("bind");
    store.cap_file_pages(1).await.expect("cap the file");
    let rig = Rig::open_on_store(Arc::clone(&folder), store).await;
    let session = rig.adopt_session("disk-full");
    let sender = driver(person(1), &workspace(1));
    let running = turn("turn-disk");
    rig.agent.begin_turn(running.clone());
    let full = rig
        .writer
        .commit_events(
            key.clone(),
            None,
            vec![rig.writer.new_event(oversized_reply())],
        )
        .await;
    assert_eq!(
        full.map(|_| ()),
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Full
        ))
    );
    assert_eq!(
        rig.writer.recording_health(&key),
        RecordingHealth::Behind(RecordingBehindReason::Full)
    );
    let stop_id = rig.new_request_id();
    let stop_request = rig.command(&session, &stop_id, interrupt(&running));

    let stopped = rig.ending(&sender, stop_request.clone()).await;
    let status = rig.outcome(&sender, &session, &stop_id).await;
    let repeated = rig.ending(&sender, stop_request).await;
    rig.agent.end_turn();
    let next = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("after")),
        )
        .await;

    assert_eq!(
        stopped,
        CommandEnding::StopRequestedRecordingUnavailable { turn_id: running }
    );
    assert_eq!(status, RequestStatusOutcome::StopMayHaveBeenSent);
    assert!(
        matches!(
            repeated,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RequestIdConflict,
                ..
            }
        ),
        "never sent again: {repeated:?}"
    );
    assert!(
        matches!(next, CommandEnding::Refused { .. }),
        "no next turn: {next:?}"
    );
    assert_eq!(rig.agent.interrupts(), 1, "the stop was sent exactly once");
    assert_eq!(rig.agent.call_count(), 1, "nothing else reached the agent");
    assert!(
        rig.writer
            .receipt(&key, stop_id.as_str())
            .await
            .expect("receipt")
            .is_none(),
        "nothing records the stop as accepted"
    );
}
