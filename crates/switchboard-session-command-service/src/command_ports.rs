//! What the command owner asks of the agent and of Central (M19, M21). The Host implements
//! both over its session owners and its Central registration; a test puts a made-up agent and a
//! stand-in for Central's list behind them. Every outcome is typed so the owner reports what
//! really happened: a lost answer is "lost", never "done" (R61, R65, R73).

use std::future::Future;
use std::pin::Pin;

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

/// Where the agent's session stands now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentLiveState {
    /// An agent program runs the session in this Router run.
    pub loaded: bool,
    pub running_turn: Option<TurnId>,
    /// None until a managed session has a connection on its pinned account.
    pub capabilities: Option<AgentCapabilities>,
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

/// Where the hub put a prompt's user message, which the log saves exactly (M12): the turn the
/// agent took the prompt into, its place, the id the hub knows it by and when the hub first saw
/// it. The id and first sight are the prompt's own unless the agent's echo of it was placed
/// first, whose id and first sight the message then keeps (R25).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubPlacement {
    pub turn_id: TurnId,
    pub place: ItemOrder,
    pub item_id: ItemId,
    pub first_seen_at_ms: FirstSeenAtMs,
}

/// How a start or a steer ended at the agent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlacementOutcome {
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
pub enum CloseOutcome {
    Closed,
    AlreadyClosed,
    Refused,
    Lost,
}

/// The agent behind a session, as the command owner drives it.
pub trait CommandAgentPort: Send + Sync {
    fn compact_session<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _turn: &'a TurnId,
        _sender: CommandSender,
    ) -> PortCall<'a, CompactOutcome>;
    fn close_session<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _sender: CommandSender,
    ) -> PortCall<'a, CloseOutcome>;
    /// The ending observed for this exact turn, if known.
    fn turn_ending(&self, _session: &SessionLogKey, _turn: &TurnId) -> Option<TurnEnding> {
        None
    }

    /// The session's live state; `None` when no agent program could be asked.
    fn live_state<'call>(
        &'call self,
        session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>>;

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
