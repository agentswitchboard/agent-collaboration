//! Calls through the command owner's port (`SessionCommandPort`) as a server makes them: the
//! verified principals (the Mac's local owner, and a person holding a workspace ticket that
//! may drive), the request forms, and the answers. Needs `switchboard-session-ports` with its
//! `test-support` feature as a dev-dependency of this crate.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A request the rig cannot form, or an unexpected answer, fails its test."
)]

use provider_session_machines::session_turn_machine::SessionTurn;
use switchboard_session_calls::{
    CommandAction, CommandEnding, CommandRequest, CommandResponse, ExpectedIdleState, PromptPart,
    PromptSettings, ReadContractVersion,
};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::TurnId;
use switchboard_session_ports::{
    SessionCommandPort, TicketAuthorityFloors, VerifiedReadPrincipal,
    test_support::{drive_grant, fixture_feed_epoch, local_owner_reader, workspace_ticket_reader},
};
use workspace_ids::{
    AttachmentGeneration, CentralSessionId, MachineId, PersonId, RequestId, SessionReadAddress,
    WorkspaceId,
};

use super::rig::{FixtureAgent, MACHINE, Rig, RigSession, session_id};

/// How long a command stays admissible, on the rig's clock.
const REQUEST_LIFETIME_MS: u64 = 3_600_000;
const FLOORS: TicketAuthorityFloors = TicketAuthorityFloors {
    organization_revision: 1,
    person_revision: 1,
};

pub(super) fn person(last: u8) -> PersonId {
    format!("01a22cde-9655-7901-9dfd-3bd58f3b10{last:02x}")
        .parse()
        .expect("person")
}

pub(super) fn workspace(last: u8) -> WorkspaceId {
    format!("01a22cde-9655-7901-9dfd-3bd58f3b20{last:02x}")
        .parse()
        .expect("workspace")
}

/// The Mac's local owner, admitted without a ticket.
pub(super) fn local_owner(person_id: PersonId) -> VerifiedReadPrincipal {
    local_owner_reader(person_id).expect("local owner")
}

/// A person whose workspace ticket may read and drive `workspace` (D43).
pub(super) fn driver(person_id: PersonId, workspace_id: &WorkspaceId) -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        person_id,
        FLOORS,
        vec![drive_grant(workspace_id.clone(), 1, 1)],
    )
    .expect("driver")
}

/// The rig with its release gate ready for the fixture feed session, so ticket principals'
/// commands may take effect.
pub(super) async fn start(agent: FixtureAgent, sessions: usize) -> Rig {
    Rig::start(agent, sessions, |gate| {
        gate.authority_ready(fixture_feed_epoch());
    })
    .await
}

/// The read address of the rig's `index`th session.
pub(super) fn address(index: usize) -> SessionReadAddress {
    SessionReadAddress {
        machine_id: MACHINE.parse::<MachineId>().expect("machine"),
        session_id: session_id(index),
        attachment_generation: AttachmentGeneration::INITIAL,
    }
}

pub(super) fn text(words: &str) -> Vec<PromptPart> {
    vec![PromptPart::Text {
        text: words.to_owned(),
    }]
}

pub(super) fn auto(words: &str) -> CommandAction {
    CommandAction::AutoPrompt {
        parts: text(words),
        settings: PromptSettings::unchanged(),
    }
}

pub(super) fn queue(words: &str) -> CommandAction {
    CommandAction::QueuePrompt {
        parts: text(words),
        settings: PromptSettings::unchanged(),
    }
}

pub(super) fn steer(words: &str, target_turn_id: &TurnId) -> CommandAction {
    CommandAction::ExplicitSteer {
        parts: text(words),
        target_turn_id: target_turn_id.clone(),
    }
}

pub(super) fn start_on(words: &str, expected_idle_state: ExpectedIdleState) -> CommandAction {
    CommandAction::ExplicitStart {
        parts: text(words),
        settings: PromptSettings::unchanged(),
        expected_idle_state,
    }
}

/// A turn id no turn of any rig ever had.
pub(super) fn stale_turn() -> TurnId {
    "01a22cde-9655-7901-9dfd-3bd58f3b40ff"
        .parse()
        .expect("turn id")
}

/// The turn and the Router's item id of a `Started` answer; anything else fails the test.
pub(super) fn started(ending: &CommandEnding) -> (TurnId, switchboard_session_payloads::ItemId) {
    match ending {
        CommandEnding::Started {
            turn_id, item_id, ..
        } => (turn_id.clone(), item_id.clone()),
        other => panic!("expected a started turn, got {other:?}"),
    }
}

impl Rig {
    /// A command for the `index`th session under `request_id`, admissible for an hour.
    pub(super) fn command(
        &self,
        index: usize,
        request_id: &RequestId,
        action: CommandAction,
    ) -> CommandRequest {
        CommandRequest {
            side_lease_id: None,
            address: address(index),
            read_version: ReadContractVersion::SERVED,
            request_id: request_id.clone(),
            display_alias: None,
            sender_sequence: None,
            expires_at_ms: self.now_ms() + REQUEST_LIFETIME_MS,
            action,
        }
    }

    /// The ending the command owner decided for `request`; any other answer fails the test.
    pub(super) async fn ending(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandEnding {
        match self.service.submit_command(principal, request).await {
            CommandResponse::Answered { ending, .. } => ending,
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    /// Sends `action` to the `index`th session under a fresh request id; its id and ending.
    pub(super) async fn send(
        &self,
        principal: &VerifiedReadPrincipal,
        index: usize,
        action: CommandAction,
    ) -> (RequestId, CommandEnding) {
        let request_id = self.new_request_id();
        let request = self.command(index, &request_id, action);
        (request_id.clone(), self.ending(principal, request).await)
    }

    /// The idle state a screen showing the session now would name (R64).
    pub(super) async fn idle_state(&self, session: &RigSession) -> ExpectedIdleState {
        let (head, last_turn) = self
            .writer
            .current_idle_head(&session.key)
            .await
            .expect("idle head")
            .expect("the session has a log");
        ExpectedIdleState {
            history_id: head.history_id.as_str().parse().expect("history id"),
            last_event_number: head.newest_event_number,
            last_turn_id: last_turn.map(|turn| turn.as_str().parse().expect("turn id")),
            issued_at_ms: self.now_ms(),
        }
    }

    /// Yields until the log the hub saved holds the end of `turn` and every save is answered.
    pub(super) async fn until_turn_end_logged(&self, session: &RigSession, turn: &TurnId) {
        loop {
            let ended = self
                .hub
                .durable_events(&session.board)
                .await
                .into_iter()
                .any(|event| {
                    matches!(&event.record.payload,
                        SessionLogEventPayload::TurnEnded { turn_id, .. } if turn_id == turn)
                });
            if ended && self.writer.is_idle() {
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    /// Whether the session owner is running exactly `turn` now.
    pub(super) fn owner_runs(&self, session: &RigSession, turn: &TurnId) -> bool {
        matches!(
            self.supervisor
                .owner_session_snapshot_for_test(&session.target)
                .map(|snapshot| snapshot.turn),
            Some(SessionTurn::Running { turn: running }) if running.0.to_string() == turn.as_str()
        )
    }

    /// Binds Central's registration with `workspace` to the session's log header (D43).
    pub(super) async fn bind_workspace(&self, session: &RigSession, workspace: &WorkspaceId) {
        let central: CentralSessionId = self
            .writer
            .mint_event_id()
            .as_str()
            .parse()
            .expect("central id");
        self.writer
            .bind_registration(&session.key, &central, Some(workspace))
            .await
            .expect("bind registration");
    }
}
