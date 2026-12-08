//! The typed body a harness fills for one item, before the hub gives it an id and a place.
//!
//! The harness makes the body from the agent's messages; the session hub alone gives the
//! Router's id, the item's place and its group (session-stream D25). These values never
//! cross a wire: they travel from the harness through the session owner to the hub.

use switchboard_session_payloads::{AssistantBody, SessionBody, UserBody};

/// One of the agent's id namespaces. Ids from different families never name the same
/// item, even when the agent uses the same string for both (R25).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ItemFamily {
    UserMessage,
    AgentMessage,
    AgentThought,
    ToolCall,
    Plan,
    /// An item about the session itself: a notice, a setting change, usage.
    SessionNote,
}

/// How the harness names an item to the hub.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SourceItemKey {
    /// The agent's own id, kept beside the Router's id for as long as the session is held.
    AgentNamed(String),
    /// A handle the harness made for an item the agent did not name. It lasts one run.
    LocalHandle(u64),
}

/// The agent-side identity of one item: its family and its key within that family.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ItemCorrelation {
    pub family: ItemFamily,
    pub source_key: SourceItemKey,
}

/// An item's body as the harness filled it. An assistant body is placed in its group by
/// the hub, so the harness cannot write a tool call or thinking outside a group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftItemBody {
    User(UserBody),
    Assistant(AssistantBody),
    Session(SessionBody),
}

/// One change the harness reports about a typed item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TypedItemFact {
    /// The item's latest whole body. The first draft for a correlation places the item;
    /// later drafts replace only its body.
    Drafted {
        correlation: ItemCorrelation,
        body: DraftItemBody,
    },
    /// The agent finished the item.
    Completed { correlation: ItemCorrelation },
}

impl TypedItemFact {
    #[must_use]
    pub const fn correlation(&self) -> &ItemCorrelation {
        match self {
            Self::Drafted { correlation, .. } | Self::Completed { correlation } => correlation,
        }
    }
}
