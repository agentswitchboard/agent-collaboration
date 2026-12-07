//! The read edge's version gate: a reader names the read-contract version it speaks;
//! a version the Router does not serve is refused before any item is handed out, and
//! an item kind or tool action newer than that version is handed out as "other",
//! keeping its id, turn, place and group (session-stream R26, M14).
//!
//! The live `/mcp/session` serving that calls this seam belongs to mac-cutover DEL-15.

use std::fmt;

use switchboard_session_payloads::{
    AssistantBody, Item, ItemBody, RawInput, SessionBody, ToolAction,
};

/// The read-contract version a reader asked for.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ReadProtocolVersion(u32);

impl ReadProtocolVersion {
    /// The first published read contract, which every item kind and action so far belongs to.
    pub const FIRST: Self = Self(1);

    #[must_use]
    pub const fn new(version: u32) -> Self {
        Self(version)
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for ReadProtocolVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// A published kind that has an "other" form to fall back to. A user body has no
/// "other" form, so a new user kind needs a contract version with its own fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublishedKind {
    Assistant(&'static str),
    Session(&'static str),
    ToolAction(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadVersionError {
    /// The Router does not serve this version at all; nothing was handed out.
    UnsupportedVersion {
        requested: ReadProtocolVersion,
        oldest: ReadProtocolVersion,
        newest: ReadProtocolVersion,
    },
}

impl fmt::Display for ReadVersionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion {
                requested,
                oldest,
                newest,
            } => write!(
                formatter,
                "read-contract version {requested} is not served; ask for a version from {oldest} to {newest}"
            ),
        }
    }
}

impl std::error::Error for ReadVersionError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadVersionTableError {
    OldestAfterNewest,
    IntroductionOutsideServedVersions {
        kind: PublishedKind,
        version: ReadProtocolVersion,
    },
}

impl fmt::Display for ReadVersionTableError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OldestAfterNewest => {
                formatter.write_str("the oldest served version is after the newest")
            }
            Self::IntroductionOutsideServedVersions { kind, version } => write!(
                formatter,
                "{kind:?} is introduced in version {version}, outside the served versions"
            ),
        }
    }
}

impl std::error::Error for ReadVersionTableError {}

/// The served versions and the version each kind newer than the oldest entered in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadVersionTable {
    oldest: ReadProtocolVersion,
    newest: ReadProtocolVersion,
    introductions: Vec<(PublishedKind, ReadProtocolVersion)>,
}

impl ReadVersionTable {
    /// Today's table: version 1 only; every kind and action published so far is in it.
    /// A kind added in a later version is listed here with that version when it ships.
    #[must_use]
    pub fn current() -> Self {
        Self {
            oldest: ReadProtocolVersion::FIRST,
            newest: ReadProtocolVersion::FIRST,
            introductions: Vec::new(),
        }
    }

    pub fn new(
        oldest: ReadProtocolVersion,
        newest: ReadProtocolVersion,
        introductions: Vec<(PublishedKind, ReadProtocolVersion)>,
    ) -> Result<Self, ReadVersionTableError> {
        if oldest > newest {
            return Err(ReadVersionTableError::OldestAfterNewest);
        }
        if let Some((kind, version)) = introductions
            .iter()
            .find(|(_, version)| *version < oldest || *version > newest)
        {
            return Err(ReadVersionTableError::IntroductionOutsideServedVersions {
                kind: *kind,
                version: *version,
            });
        }
        Ok(Self {
            oldest,
            newest,
            introductions,
        })
    }

    fn check_served(&self, requested: ReadProtocolVersion) -> Result<(), ReadVersionError> {
        if requested < self.oldest || requested > self.newest {
            return Err(ReadVersionError::UnsupportedVersion {
                requested,
                oldest: self.oldest,
                newest: self.newest,
            });
        }
        Ok(())
    }

    fn is_newer_than(&self, kind: PublishedKind, version: ReadProtocolVersion) -> bool {
        self.introductions
            .iter()
            .any(|(listed, introduced)| *listed == kind && *introduced > version)
    }
}

/// Where assembled items go: the read call's answer being built.
pub trait ItemPublishSink {
    fn publish(&mut self, item: Item);
}

/// The Router-side read assembly that hands items to a reader at the version it asked for.
#[derive(Clone, Debug)]
pub struct SessionReadAssembler {
    table: ReadVersionTable,
}

impl SessionReadAssembler {
    #[must_use]
    pub const fn new(table: ReadVersionTable) -> Self {
        Self { table }
    }

    /// Refuses an unserved version before publishing anything; otherwise publishes every
    /// record in order, each kind or action newer than `version` turned into "other".
    pub fn assemble_items(
        &self,
        version: ReadProtocolVersion,
        records: &[Item],
        sink: &mut dyn ItemPublishSink,
    ) -> Result<(), ReadVersionError> {
        self.table.check_served(version)?;
        for record in records {
            sink.publish(self.item_at_version(version, record.clone()));
        }
        Ok(())
    }

    fn item_at_version(&self, version: ReadProtocolVersion, item: Item) -> Item {
        let body = match item.body {
            ItemBody::User { body } => ItemBody::User { body },
            ItemBody::Assistant { group, body } => ItemBody::Assistant {
                group,
                body: self.assistant_at_version(version, body),
            },
            ItemBody::Session { body } => ItemBody::Session {
                body: self.session_at_version(version, body),
            },
        };
        Item { body, ..item }
    }

    fn assistant_at_version(
        &self,
        version: ReadProtocolVersion,
        body: AssistantBody,
    ) -> AssistantBody {
        let kind = assistant_kind(&body);
        if self
            .table
            .is_newer_than(PublishedKind::Assistant(kind), version)
        {
            return AssistantBody::Other {
                source_kind: kind.to_owned(),
                text: None,
            };
        }
        match body {
            AssistantBody::ToolCall { mut call } => {
                let action_kind = tool_action_kind(&call.action);
                if self
                    .table
                    .is_newer_than(PublishedKind::ToolAction(action_kind), version)
                {
                    call.action = ToolAction::Other {
                        input: action_as_raw_input(&call.action),
                    };
                }
                AssistantBody::ToolCall { call }
            }
            other => other,
        }
    }

    fn session_at_version(&self, version: ReadProtocolVersion, body: SessionBody) -> SessionBody {
        let kind = session_kind(&body);
        if self
            .table
            .is_newer_than(PublishedKind::Session(kind), version)
        {
            return SessionBody::Other {
                source_kind: kind.to_owned(),
                text: None,
            };
        }
        body
    }
}

// The action's own published form is the input an older reader can still show.
fn action_as_raw_input(action: &ToolAction) -> RawInput {
    match serde_json::to_value(action) {
        Ok(value) => RawInput::Value { value },
        // Encoding a typed action has no failing case; if one appears, say nothing was reported
        // rather than invent a value.
        Err(_) => RawInput::NotReported,
    }
}

// Exhaustive on purpose: a new variant must be named here before it can be published.
const fn assistant_kind(body: &AssistantBody) -> &'static str {
    match body {
        AssistantBody::Message { .. } => "message",
        AssistantBody::Thinking { .. } => "thinking",
        AssistantBody::ToolCall { .. } => "toolCall",
        AssistantBody::Plan { .. } => "plan",
        AssistantBody::Other { .. } => "other",
    }
}

const fn session_kind(body: &SessionBody) -> &'static str {
    match body {
        SessionBody::Notice { .. } => "notice",
        SessionBody::SettingChange { .. } => "settingChange",
        SessionBody::Usage { .. } => "usage",
        SessionBody::OversizedNotice { .. } => "oversizedNotice",
        SessionBody::Other { .. } => "other",
    }
}

const fn tool_action_kind(action: &ToolAction) -> &'static str {
    match action {
        ToolAction::NotReported => "notReported",
        ToolAction::Shell { .. } => "shell",
        ToolAction::FileChange { .. } => "fileChange",
        ToolAction::FileRead { .. } => "fileRead",
        ToolAction::Search { .. } => "search",
        ToolAction::Fetch { .. } => "fetch",
        ToolAction::SubAgent { .. } => "subAgent",
        ToolAction::Other { .. } => "other",
    }
}

#[cfg(test)]
#[path = "session_item_version_fallback_test.rs"]
mod tests;
