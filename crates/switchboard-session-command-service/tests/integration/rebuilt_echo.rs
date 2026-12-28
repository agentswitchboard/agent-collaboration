//! The command owner and the live hub share one writer and one manual clock.
use std::{num::NonZeroUsize, sync::Arc, time::Duration};

use session_event_model::{
    DraftItemBody, InputId, ItemCorrelation, ItemFamily, SessionEvent, SessionState, SkillView,
    SourceItemKey, TypedItemFact,
};
use switchboard_session_calls::CommandEnding;
use switchboard_session_command_service::PortCall;
use switchboard_session_events::{
    DurablePublicationOutcome::Shown,
    DurablePublisher, ProviderSessionEventHub, SessionRegistrationScopeLookup,
    hub_session_for_log_key,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
    },
};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{AssistantBody, BoundedText, CommandReceiptState, UserBody};
use switchboard_session_read_service::SessionDirectoryEntry;
use tokio_util::sync::CancellationToken;
use workspace_ids::{
    AttachmentGeneration, CentralSessionId, SessionId, SessionReadAddress, WorkspaceId,
};

use crate::support::command_rig::{MACHINE, Rig, TestSession, local_owner, person, steer, turn};

struct LocalSession;

impl SessionRegistrationScopeLookup for LocalSession {
    fn lookup_registered_scope<'a>(
        &'a self,
        _: &'a SessionId,
    ) -> PortCall<'a, Option<(CentralSessionId, WorkspaceId)>> {
        Box::pin(async { None })
    }
}

fn completed(name: &str, body: DraftItemBody) -> [HubPublicationFact; 2] {
    let correlation = ItemCorrelation {
        family: match &body {
            DraftItemBody::User(_) => ItemFamily::UserMessage,
            DraftItemBody::Assistant(_) => ItemFamily::AgentMessage,
            DraftItemBody::Session(_) => panic!("expected a message"),
        },
        source_key: SourceItemKey::AgentNamed(name.into()),
    };
    [
        HubPublicationFact::Item(TypedItemFact::Drafted {
            correlation: correlation.clone(),
            body,
        }),
        HubPublicationFact::Item(TypedItemFact::Completed { correlation }),
    ]
}

const PROMPT: &str = "use the second option";

fn echoed() -> [HubPublicationFact; 2] {
    completed(
        "echo",
        DraftItemBody::User(UserBody::Message {
            text: BoundedText::whole(PROMPT),
            sender: String::new(),
            display_alias: None,
            body_ref: None,
        }),
    )
}

fn output(name: &str) -> [HubPublicationFact; 2] {
    completed(
        name,
        DraftItemBody::Assistant(AssistantBody::Message {
            text: BoundedText::whole(name),
        }),
    )
}

#[tokio::test]
async fn adopted_echo_keeps_its_saved_place_but_answers_in_the_rebuilt_view() {
    let rig = Rig::open().await;
    let address = SessionReadAddress {
        machine_id: MACHINE.parse().expect("machine"),
        session_id: "rebuilt".parse().expect("session"),
        attachment_generation: AttachmentGeneration::INITIAL,
    };
    let entry = SessionDirectoryEntry::for_hub_session(
        MACHINE,
        "claude-local",
        address.session_id.as_str(),
        address.attachment_generation,
        true,
    );
    rig.directory.put(address.session_id.clone(), entry.clone());
    let session = TestSession {
        key: entry.log_key,
        address,
    };
    let board = hub_session_for_log_key(&session.key).expect("board session");
    let hub = Arc::new(
        ProviderSessionEventHub::new(rig.clock.clone(), Arc::new(LocalSession))
            .with_session_log(rig.writer.clone()),
    );
    let (inbox, task) = hub.owner_inbox(board.clone(), NonZeroUsize::new(16).expect("capacity"));
    let incarnation = rig
        .writer
        .mint_event_id()
        .as_str()
        .parse()
        .expect("incarnation");
    inbox.install_incarnation(None, incarnation).expect("owner");
    let stop = CancellationToken::new();
    let worker = tokio::spawn(task.expect("worker").run(stop.clone()));
    let publisher = DurablePublisher::for_hub_session(&hub, &board, inbox);
    let stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };
    let baseline = HubPublicationBaseline {
        state: SessionState::Idle,
        turn_running: false,
        active_turn_id: None,
        capabilities: None,
        settings: None,
        skills: SkillView::Unknown,
        history: HubHistoryAvailability::Available,
    };
    let running = turn("running");
    rig.agent.begin_turn(running.clone());
    assert_eq!(
        publisher.publish_rebase(stamp(1), baseline.clone()).await,
        Shown
    );
    let start = HubPublicationFact::Event(SessionEvent::TurnStarted {
        turn_id: running.as_str().into(),
        input_id: InputId::new("input").expect("input"),
    });
    assert_eq!(
        publisher.publish_commit(stamp(2), vec![start], 0).await,
        Shown
    );
    // A completed user echo stays open in the log until adoption or the turn's end.
    assert_eq!(
        publisher.publish_commit(stamp(3), echoed().into(), 0).await,
        Shown
    );
    let cut = rig
        .writer
        .durable_cut(&session.key, 0)
        .await
        .expect("read")
        .expect("log");
    let SessionLogEventPayload::ItemOpened { item: opened } =
        &cut.events.last().expect("echo").record.payload
    else {
        panic!("the echo was not saved open")
    };

    rig.clock.advance(Duration::from_millis(10)).expect("later");
    let rebuilt = HubPublicationBaseline {
        state: SessionState::Running,
        turn_running: true,
        active_turn_id: Some(running.as_str().into()),
        history: HubHistoryAvailability::Unavailable,
        ..baseline
    };
    assert_eq!(publisher.publish_rebase(stamp(4), rebuilt).await, Shown);
    let mut facts = Vec::from(output("earlier"));
    facts.extend(echoed());
    assert_eq!(publisher.publish_commit(stamp(5), facts, 0).await, Shown);
    let before = hub
        .typed_items_snapshot_live(&board)
        .await
        .expect("rebuilt");
    let [earlier, echo] = before.items.as_slice() else {
        panic!("expected output and echo")
    };
    assert_eq!(echo.id, opened.id);
    assert_ne!(echo.first_seen_at_ms, opened.first_seen_at_ms);
    assert!(opened.order < earlier.order && earlier.order < echo.order);
    rig.service
        .agent_output_placed(&session.key, &running, earlier.order)
        .await;

    rig.agent.place_next_steer_in_hub(hub.clone());
    let request = rig.new_request_id();
    let ending = rig
        .ending(
            &local_owner(person(1)),
            rig.command(&session, &request, steer(PROMPT, &running)),
        )
        .await;

    assert!(
        matches!(&ending, CommandEnding::Steered {item_id,turn_id,..} if item_id == &opened.id && turn_id == &running),
        "{ending:?}"
    );
    let saved = super::saved_user_item(&rig, &session, &request).await;
    assert_eq!(saved.id, opened.id);
    assert_eq!(saved.order, opened.order);
    assert_eq!(saved.first_seen_at_ms, opened.first_seen_at_ms);
    let live = hub
        .typed_items_snapshot_live(&board)
        .await
        .expect("after adoption");
    let [_, adopted] = live.items.as_slice() else {
        panic!("adoption duplicated the message")
    };
    assert_eq!(adopted.id, saved.id);
    assert_eq!(adopted.order, echo.order);
    assert_eq!(adopted.body, saved.body);
    let events = rig
        .writer
        .request_events(&session.key, request.as_str())
        .await
        .expect("receipt events");
    let [.., placed, finish] = events.as_slice() else {
        panic!("missing placement or finish")
    };
    assert_eq!(
        placed.record.payload,
        SessionLogEventPayload::Command {
            command: CommandEvent::Placed {
                turn_id: running.clone(),
                item_id: saved.id.clone(),
            },
        }
    );
    assert_eq!(
        finish.record.payload,
        SessionLogEventPayload::ItemFinished { item: saved }
    );
    assert_eq!(finish.event_number, placed.event_number + 1);
    let state = || async {
        rig.writer
            .receipt(&session.key, request.as_str())
            .await
            .expect("receipt")
            .expect("recorded")
            .state
    };
    assert_eq!(state().await, CommandReceiptState::Placed);
    assert_eq!(
        publisher
            .publish_commit(stamp(6), output("later").into(), 0)
            .await,
        Shown
    );
    let after = hub
        .typed_items_snapshot_live(&board)
        .await
        .expect("later output");
    let later = after.items.last().expect("output");
    assert!(later.order > echo.order);
    rig.service
        .agent_output_placed(&session.key, &running, later.order)
        .await;
    assert_eq!(state().await, CommandReceiptState::SeenAtAgent);
    stop.cancel();
    worker.await.expect("worker joined");
}
