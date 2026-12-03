#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Canonical value objects on the bilateral workspace-collaboration wire (`workspace-collaboration/D1`).
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::marker::PhantomData;
use workspace_ids::{ThreadId, WorkspaceId};

/// Deserialize strictly from a Serde map (JSON object), rejecting positional arrays and scalars.
pub(super) fn deserialize_map_only<'de, D, T>(
    deserializer: D,
    expecting: &'static str,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct MapOnlyVisitor<T> {
        expecting: &'static str,
        marker: PhantomData<T>,
    }

    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for MapOnlyVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(self.expecting)
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(MapOnlyVisitor {
        expecting,
        marker: PhantomData,
    })
}

/// The lifecycle state of a bilateral workspace collaboration (`workspace-collaboration/D1`).
/// Wire and stored text match `0017_actor_machine_sessions.sql` (`proposed` | `active` | `revoked`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceCollaborationState {
    Proposed,
    Active,
    Revoked,
}

impl WorkspaceCollaborationState {
    /// Stored SQLite/DO column spelling, identical to the wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }

    /// Parse stored SQLite/DO column text strictly; unknown values return `None`.
    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        match stored {
            "proposed" => Some(Self::Proposed),
            "active" => Some(Self::Active),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for WorkspaceCollaborationState {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct StateVisitor;

        impl serde::de::Visitor<'_> for StateVisitor {
            type Value = WorkspaceCollaborationState;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a collaboration state string (proposed, active, or revoked)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                WorkspaceCollaborationState::from_stored(value)
                    .ok_or_else(|| E::unknown_variant(value, &["proposed", "active", "revoked"]))
            }
        }

        input.deserialize_str(StateVisitor)
    }
}

/// Which half of a canonical workspace pair (`workspaceAId < workspaceBId`) a workspace occupies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CollaborationSide {
    SideA,
    SideB,
}

impl CollaborationSide {
    /// The other side of the bilateral pair.
    #[must_use]
    pub const fn peer(self) -> Self {
        match self {
            Self::SideA => Self::SideB,
            Self::SideB => Self::SideA,
        }
    }
}

impl<'de> Deserialize<'de> for CollaborationSide {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        struct SideVisitor;

        impl serde::de::Visitor<'_> for SideVisitor {
            type Value = CollaborationSide;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a collaboration side string (sideA or sideB)")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                match value {
                    "sideA" => Ok(CollaborationSide::SideA),
                    "sideB" => Ok(CollaborationSide::SideB),
                    _ => Err(E::unknown_variant(value, &["sideA", "sideB"])),
                }
            }
        }

        input.deserialize_str(SideVisitor)
    }
}

/// Why two workspace IDs fail to form a canonical bilateral pair.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorkspacePairError {
    /// A workspace cannot collaborate with itself.
    #[error("a workspace cannot form a bilateral collaboration with itself")]
    SameWorkspace,
    /// Ordered wire/storage construction requires `workspaceAId < workspaceBId`.
    #[error("workspaceAId must sort strictly before workspaceBId")]
    NonCanonicalOrder,
}

/// Raw wire fields for [`CanonicalWorkspacePair`] prior to canonical-order validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CanonicalWorkspacePairParts {
    pub workspace_a_id: WorkspaceId,
    pub workspace_b_id: WorkspaceId,
}

impl<'de> Deserialize<'de> for CanonicalWorkspacePairParts {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            workspace_a_id: WorkspaceId,
            workspace_b_id: WorkspaceId,
        }

        let raw: Raw = deserialize_map_only(input, "a canonical workspace pair object")?;
        Ok(Self {
            workspace_a_id: raw.workspace_a_id,
            workspace_b_id: raw.workspace_b_id,
        })
    }
}

/// An unordered pair of two distinct workspaces stored canonically as `workspaceAId < workspaceBId`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CanonicalWorkspacePair {
    workspace_a_id: WorkspaceId,
    workspace_b_id: WorkspaceId,
}

impl CanonicalWorkspacePair {
    /// Canonicalize two distinct workspaces so `workspace_a_id < workspace_b_id`.
    pub fn new(one: WorkspaceId, other: WorkspaceId) -> Result<Self, WorkspacePairError> {
        match one.as_str().cmp(other.as_str()) {
            Ordering::Equal => Err(WorkspacePairError::SameWorkspace),
            Ordering::Less => Ok(Self {
                workspace_a_id: one,
                workspace_b_id: other,
            }),
            Ordering::Greater => Ok(Self {
                workspace_a_id: other,
                workspace_b_id: one,
            }),
        }
    }

    /// Construct from already-ordered workspaces, rejecting self-pairs and reversed order.
    pub fn from_ordered(
        workspace_a_id: WorkspaceId,
        workspace_b_id: WorkspaceId,
    ) -> Result<Self, WorkspacePairError> {
        match workspace_a_id.as_str().cmp(workspace_b_id.as_str()) {
            Ordering::Equal => Err(WorkspacePairError::SameWorkspace),
            Ordering::Greater => Err(WorkspacePairError::NonCanonicalOrder),
            Ordering::Less => Ok(Self {
                workspace_a_id,
                workspace_b_id,
            }),
        }
    }

    #[must_use]
    pub fn workspace_a_id(&self) -> &WorkspaceId {
        &self.workspace_a_id
    }

    #[must_use]
    pub fn workspace_b_id(&self) -> &WorkspaceId {
        &self.workspace_b_id
    }

    #[must_use]
    pub fn workspace_for(&self, side: CollaborationSide) -> &WorkspaceId {
        match side {
            CollaborationSide::SideA => &self.workspace_a_id,
            CollaborationSide::SideB => &self.workspace_b_id,
        }
    }

    #[must_use]
    pub fn contains(&self, id: &WorkspaceId) -> bool {
        self.side_of(id).is_some()
    }

    #[must_use]
    pub fn peer_of(&self, id: &WorkspaceId) -> Option<&WorkspaceId> {
        self.side_of(id).map(|side| self.workspace_for(side.peer()))
    }

    #[must_use]
    pub fn side_of(&self, id: &WorkspaceId) -> Option<CollaborationSide> {
        if id == &self.workspace_a_id {
            Some(CollaborationSide::SideA)
        } else if id == &self.workspace_b_id {
            Some(CollaborationSide::SideB)
        } else {
            None
        }
    }
}

impl TryFrom<CanonicalWorkspacePairParts> for CanonicalWorkspacePair {
    type Error = WorkspacePairError;

    fn try_from(parts: CanonicalWorkspacePairParts) -> Result<Self, Self::Error> {
        Self::from_ordered(parts.workspace_a_id, parts.workspace_b_id)
    }
}

impl<'de> Deserialize<'de> for CanonicalWorkspacePair {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = CanonicalWorkspacePairParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}

/// A collaboration wire value outside its stated bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{field} {requirement}")]
pub struct CollaborationWireValueError {
    pub field: &'static str,
    pub requirement: &'static str,
}

pub const DEFAULT_COLLABORATION_PAGE_LIMIT: u16 = 50;
pub const MAX_COLLABORATION_PAGE_LIMIT: u16 = 100;

/// How many collaborations or shared threads one page holds: 1 to 100, 50 when unstated.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct CollaborationPageLimit(u16);

impl CollaborationPageLimit {
    pub fn new(limit: u16) -> Result<Self, CollaborationWireValueError> {
        if (1..=MAX_COLLABORATION_PAGE_LIMIT).contains(&limit) {
            Ok(Self(limit))
        } else {
            Err(CollaborationWireValueError {
                field: "limit",
                requirement: "must be between 1 and 100",
            })
        }
    }

    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl Default for CollaborationPageLimit {
    fn default() -> Self {
        Self(DEFAULT_COLLABORATION_PAGE_LIMIT)
    }
}

impl TryFrom<u16> for CollaborationPageLimit {
    type Error = CollaborationWireValueError;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        Self::new(limit)
    }
}

impl From<CollaborationPageLimit> for u16 {
    fn from(value: CollaborationPageLimit) -> Self {
        value.0
    }
}

impl JsonSchema for CollaborationPageLimit {
    fn schema_name() -> Cow<'static, str> {
        "CollaborationPageLimit".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_COLLABORATION_PAGE_LIMIT,
            "default": DEFAULT_COLLABORATION_PAGE_LIMIT
        })
    }
}

/// Composite keyset cursor for lossless `ListSharedThreads` pagination, matching
/// the exact `(thread_id, host_workspace_id, invited_workspace_id)` sort order.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedThreadCursor {
    pub thread_id: ThreadId,
    pub host_workspace_id: WorkspaceId,
    pub invited_workspace_id: WorkspaceId,
}

impl<'de> Deserialize<'de> for SharedThreadCursor {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "SharedThreadCursor",
            rename_all = "camelCase",
            deny_unknown_fields
        )]
        struct Raw {
            thread_id: ThreadId,
            host_workspace_id: WorkspaceId,
            invited_workspace_id: WorkspaceId,
        }

        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Wrapper(#[serde(with = "Raw")] SharedThreadCursor);

        let wrapped: Wrapper = deserialize_map_only(input, "a shared thread cursor object")?;
        Ok(wrapped.0)
    }
}
