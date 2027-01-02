//! What the command owner asks of the agent and of Central (M19, M21). The Host implements
//! both over its session owners and its Central registration; a test puts a made-up agent and a
//! stand-in for Central's list behind them. Every outcome is typed so the owner reports what
//! really happened: a lost answer is "lost", never "done" (R61, R65, R73).

use std::future::Future;
use std::pin::Pin;

use switchboard_session_payloads::side_question::{
    SideQuestionAction, SideQuestionRefusalReason, SideQuestionReply,
};

use switchboard_session_events::{PlacedRouterUserMessage, RouterUserMessage};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{
    BoundedText, CommandRefusalCode, FirstSeenAtMs, ItemId, ItemOrder, LargeBodyRef, TurnId,
};
use workspace_ids::{CentralSessionId, PersonId, RequestId, SessionId, WorkspaceId};

/// One call to a port.
pub type PortCall<'call, Answer> = Pin<Box<dyn Future<Output = Answer> + Send + 'call>>;

/// What the agent can do, as it says when it starts (harness-contract D83).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AgentCapabilities {
    /// It takes text into a running turn.
    pub steer: bool,
    /// It forks a session natively.
    pub fork: bool,
    pub compact: bool,
}

/// The turn the agent has under way, if any.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentTurn {
    Idle,
    Running(TurnId),
    /// A stop was sent for this turn, by any client, and it has not ended yet.
    Stopping(TurnId),
}

/// Where the agent's session stands now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentLiveState {
    /// An agent program runs the session in this Router run.
    pub loaded: bool,
    pub turn: AgentTurn,
    /// A non-terminal rejection for this exact running turn.
    pub turn_stalled_on_quota: bool,
    /// Last end in this run, observed in the same snapshot as the active turn.
    pub last_ended: Option<(TurnId, TurnEnding)>,
    /// None until a managed session has a connection on its pinned account.
    pub capabilities: Option<AgentCapabilities>,
}

impl AgentLiveState {
    /// The turn that has not ended yet, whether or not it is being stopped.
    #[must_use]
    pub fn running_turn(&self) -> Option<&TurnId> {
        match &self.turn {
            AgentTurn::Idle => None,
            AgentTurn::Running(turn) | AgentTurn::Stopping(turn) => Some(turn),
        }
    }

    /// The turn that is being stopped.
    #[must_use]
    pub fn stopping_turn(&self) -> Option<&TurnId> {
        match &self.turn {
            AgentTurn::Idle | AgentTurn::Running(_) => None,
            AgentTurn::Stopping(turn) => Some(turn),
        }
    }
}

/// Who sent a prompt, as the agent is told (Lead ruling B2). Only a sender admitted without a
/// workspace ticket is the Mac's local owner; anyone admitted under a ticket is a person and is
/// never shown to the agent as the owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommandSender {
    LocalOwner,
    Person(PersonId),
}

/// The user message a prompt becomes, field for field as the hub places it and the log keeps
/// it (D25, Lead ruling B1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptUserMessage {
    pub text: BoundedText,
    /// The sender's person id, as the item names it.
    pub sender: String,
    pub display_alias: Option<String>,
    pub body_ref: Option<LargeBodyRef>,
    pub first_seen_at_ms: FirstSeenAtMs,
}

/// A prompt handed to the agent, already verified whole (R79).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPrompt {
    pub attachments: Vec<AgentAttachment>,
    pub request_id: RequestId,
    /// The Router's id for the user message it becomes (D44).
    pub item_id: ItemId,
    /// The whole text the agent receives.
    pub text: String,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub sender: CommandSender,
    pub user_message: PromptUserMessage,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentAttachment {
    pub id: switchboard_session_payloads::AttachmentId,
    pub media_type: String,
    pub encoded: String,
}
impl AgentPrompt {
    /// Match the agent's echo against the whole prompt even when the item shows a preview.
    #[must_use]
    pub fn router_message(&self, turn: TurnId) -> RouterUserMessage {
        RouterUserMessage {
            item_id: self.item_id.clone(),
            turn,
            text: self.user_message.text.clone(),
            sender: self.user_message.sender.clone(),
            display_alias: self.user_message.display_alias.clone(),
            body_ref: self.user_message.body_ref.clone(),
            first_seen_at_ms: self.user_message.first_seen_at_ms,
            echo_match_text: self.text.clone(),
        }
    }
}

/// A prompt's user message retains its echo's first place and time in the log (R25).
/// The current view can have a different numbering after a rebuild.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubPlacement {
    pub turn_id: TurnId,
    /// Where the log saves the message.
    pub place: ItemOrder,
    /// Where the agent's answering output must follow a steer.
    pub live_place: ItemOrder,
    pub item_id: ItemId,
    pub first_seen_at_ms: FirstSeenAtMs,
}

impl HubPlacement {
    #[must_use]
    pub fn from_hub(turn_id: TurnId, placed: PlacedRouterUserMessage) -> Self {
        Self {
            turn_id,
            place: placed.order,
            live_place: placed.live_order,
            item_id: placed.id,
            first_seen_at_ms: placed.first_seen_at_ms,
        }
    }
}

/// How a start or a steer ended at the agent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlacementOutcome {
    /// The provider refused before effect because its account needs sign-in.
    AgentSignInRequired,
    /// The agent took the prompt and the hub placed its user message.
    Placed(HubPlacement),
    /// Nothing was sent. A waiting prompt can be tried again.
    NotNow(CommandRefusalCode),
    /// The agent refused before any effect.
    Refused(CommandRefusalCode),
    /// No answer came back: it may have happened (R61).
    Lost,
}

/// The observed terminal outcome of one named turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnEnding {
    /// A stop of this turn had been asked for, however the agent then ended it.
    Cancelled,
    Finished,
    Failed,
}

/// How an interrupt ended at the agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopOutcome {
    /// The stop was sent for exactly the named turn.
    Sent,
    /// This exact turn is already cancelling.
    AlreadyStopping,
    /// The named turn had already ended; nothing was stopped.
    TurnAlreadyEnded,
    /// The agent cannot aim a stop at one turn exactly (R73).
    Unsupported,
    Lost,
}

/// How a restore of an unloaded session ended (R64).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreOutcome {
    /// The exact saved history is running again.
    Restored,
    /// It could not be restored exactly; nothing is sent.
    NotExact,
    Lost,
}

/// How a native fork ended (R76).
#[derive(Debug)]
pub enum ForkOutcome {
    Forked { child_session_id: SessionId },
    Unsupported,
    Refused(CommandRefusalCode),
    Lost,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompactOutcome {
    Started { turn_id: TurnId },
    Unsupported,
    Refused(CommandRefusalCode),
    Lost,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionControl {
    Close,
    Reopen,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlOutcome {
    Saved,
    Refused(CommandRefusalCode),
    Lost,
}

/// Operation the Host checks against the saved session before dispatch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavedSessionCommand {
    Prompt,
    Steer,
    Queue,
    Resume,
    Rename,
    Interrupt,
    Compact,
    Fork,
    Close,
    Reopen,
    Archive,
}

/// Only these two successful checks require special work in the local log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavedAdmission {
    Allowed,
    ReopeningClosed,
    CompletingArchive,
}

#[derive(Debug, Eq, PartialEq)]
pub enum SessionFolder {
    Available(String),
    Missing,
    StoreUnavailable,
}

/// The agent behind a session, as the command owner drives it.
pub trait CommandAgentPort: Send + Sync {
    fn session_quota(
        &self,
        _key: &SessionLogKey,
        _profile: uuid::Uuid,
    ) -> Option<switchboard_session_payloads::session_account::SessionAccountQuotaSummary> {
        None
    }

    fn managed_front(
        &self,
        _key: &SessionLogKey,
        _profile: uuid::Uuid,
    ) -> Option<acp_provider_adapters::antigravity_chat_migration::holders::ManagedFront> {
        None
    }

    fn close_for_switch<'a>(
        &'a self,
        _key: &'a SessionLogKey,
        _operation: RequestId,
    ) -> PortCall<'a, bool> {
        Box::pin(async { false })
    }

    fn rebind_pool(&self, _key: &SessionLogKey, _from: uuid::Uuid, _to: uuid::Uuid) -> bool {
        false
    }

    fn side_question<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _id: workspace_ids::RequestId,
        _action: SideQuestionAction,
    ) -> PortCall<'a, SideQuestionReply> {
        Box::pin(async {
            SideQuestionReply::Refused {
                reason: SideQuestionRefusalReason::NotOfferedByAgent,
            }
        })
    }
    fn attachment_limits<'a>(
        &'a self,
        key: &'a SessionLogKey,
    ) -> PortCall<'a, Option<switchboard_session_payloads::session_client::AttachmentLimits>> {
        Box::pin(async move {
            self.capabilities_for_client(key, true, false, true)
                .await
                .filter(|v| {
                    v.state == switchboard_session_payloads::session_client::AgentLoadState::Loaded
                })
                .map(|v| v.attachments)
        })
    }
    fn is_codex_session(&self, _: &SessionLogKey) -> bool {
        false
    }

    fn needs_approval(&self, _session: &SessionLogKey, _mode: &str) -> bool {
        true
    }

    fn change_setting<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _person: &'a PersonId,
        setting: switchboard_session_calls::session_client::ClientSetting,
        _value: String,
        _expected_model: Option<String>,
    ) -> PortCall<
        'a,
        Result<
            switchboard_session_calls::session_client::SessionChoices,
            switchboard_session_calls::session_client::SettingRefusal,
        >,
    > {
        Box::pin(async move {
            Err(switchboard_session_calls::session_client::SettingRefusal {
                setting,
                reason: switchboard_session_calls::session_client::SettingReason::NotKnown,
                detail: "Session unavailable".into(),
            })
        })
    }

    fn file_search(&self) -> Option<&dyn switchboard_session_ports::SessionFileSearch> {
        None
    }

    fn start_agents(
        &self,
    ) -> PortCall<'_, Vec<switchboard_session_calls::session_client::StartAgent>> {
        Box::pin(async { Vec::new() })
    }

    fn working_directory<'a>(&'a self, _session: &'a SessionLogKey) -> PortCall<'a, SessionFolder> {
        Box::pin(async { SessionFolder::Missing })
    }

    fn owns_machine(&self, _person: &PersonId) -> bool {
        false
    }

    fn capabilities_for_client<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _driver: bool,
        _owner: bool,
        _open: bool,
    ) -> PortCall<'a, Option<switchboard_session_calls::session_client::SessionCapabilities>> {
        Box::pin(async { None })
    }
    fn compact_session<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _turn: &'a TurnId,
        _sender: CommandSender,
    ) -> PortCall<'a, CompactOutcome>;
    fn save_control<'a>(
        &'a self,
        session: &'a SessionLogKey,
        change: SessionControl,
    ) -> PortCall<'a, ControlOutcome>;
    /// Check the durable work gate without querying or restoring the harness.
    fn check_saved_state<'call>(
        &'call self,
        session: &'call SessionLogKey,
        command: SavedSessionCommand,
    ) -> PortCall<'call, Result<(SavedAdmission, u64), CommandRefusalCode>>;

    /// The session's live state; `None` when no agent program could be asked.
    fn live_state<'call>(
        &'call self,
        session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>>;

    /// Resolves when this turn is no longer active or the snapshot stream closes.
    /// A port without a live stream cannot supply a wake.
    fn subscribe_turn_settled(
        &self,
        _session: &SessionLogKey,
        _ended_turn: &TurnId,
    ) -> Option<PortCall<'static, ()>> {
        None
    }

    /// Reattach after a queue save if the earlier watch found no log.
    fn ensure_turn_end_watch(&self, _session: &SessionLogKey) {}

    /// Starts a new turn `turn_id` with `prompt`.
    fn start_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome>;

    /// Puts `prompt` into the running turn `turn_id`, or refuses.
    fn steer_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome>;

    /// Stops exactly the turn `turn_id` (R68).
    fn interrupt_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
    ) -> PortCall<'call, StopOutcome>;

    /// Restores an idle saved session for a prompt (R64).
    fn restore_session<'call>(
        &'call self,
        session: &'call SessionLogKey,
    ) -> PortCall<'call, RestoreOutcome>;

    /// Forks natively at the user message `cut`, or whole (R76).
    fn fork_session<'call>(
        &'call self,
        person: &'call workspace_ids::PersonId,
        session: &'call SessionLogKey,
        cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome>;
}

/// Why Central did not take a publish or a registration; the caller retries a title.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("Central did not take the change: {0}")]
pub struct CentralRefused(pub String);

/// The expected local address and workspace of a registered fork.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForkedChild {
    pub parent: SessionLogKey,
    pub child: SessionLogKey,
    pub child_session_id: SessionId,
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArchiveOutcome {
    Archived,
    EndedElsewhere,
}

/// Central's list and registry, as the command owner changes them.
pub trait CentralSessionCommandPort: Send + Sync {
    fn end_session<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _generation: workspace_ids::AttachmentGeneration,
    ) -> PortCall<'a, Result<ArchiveOutcome, CentralRefused>>;
    /// Publishes the Router's title for a session to Central's list (R75).
    fn publish_title<'call>(
        &'call self,
        session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>>;

    /// Local lookup only. None means the binding ended or changed, an error is retryable.
    fn fork_binding<'call>(
        &'call self,
        child: &'call ForkedChild,
    ) -> PortCall<'call, Result<Option<CentralSessionId>, CentralRefused>>;
}
