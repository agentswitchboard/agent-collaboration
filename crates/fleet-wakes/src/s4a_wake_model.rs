#![deny(clippy::wildcard_enum_match_arm)]
//! The S4a wake vocabulary: who made a wake and who may manage it, the message it saves,
//! the admission request, the admitted definition, and every typed refusal.
use central_engine_model::{EngineTime, RefusalTag};
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, PersonId, SessionRef, WakeId};
use workspace_model::PostText;
use workspace_model::automation_timing::{
    DeliveryId, ExpiryRule, OccurrenceId, TimingRule, WakeState,
};
use workspace_model::central_mail::{MessageDelivery, TimingRequirement};

/// Who made a wake. Recorded on every wake and named when its slot is taken.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeCreator {
    /// An agent session.
    Session { session: SessionRef },
    /// The organization owner.
    Owner { person_id: PersonId },
}

/// Who asks for a change, as proven by the boundary that received the request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeCaller {
    /// An agent session.
    Session { session: SessionRef },
    /// The organization owner.
    Owner { person_id: PersonId },
}

impl WakeCaller {
    /// The creator this caller is recorded as when it creates a wake.
    #[must_use]
    pub fn as_creator(&self) -> WakeCreator {
        match self {
            Self::Session { session } => WakeCreator::Session {
                session: session.clone(),
            },
            Self::Owner { person_id } => WakeCreator::Owner {
                person_id: person_id.clone(),
            },
        }
    }

    /// Only the owner, or the session that created the wake.
    #[must_use]
    pub fn is_owner_or_creator(&self, creator: &WakeCreator) -> bool {
        match (self, creator) {
            (Self::Owner { .. }, WakeCreator::Session { .. } | WakeCreator::Owner { .. }) => true,
            (Self::Session { session }, WakeCreator::Session { session: made_by }) => {
                session == made_by
            }
            (Self::Session { .. }, WakeCreator::Owner { .. }) => false,
        }
    }

    /// Pause, resume, cancel and replace (MS-10): the creator, the target session or the owner.
    #[must_use]
    pub fn may_manage(&self, creator: &WakeCreator, target: &SessionRef) -> bool {
        match self {
            Self::Owner { .. } => true,
            Self::Session { session } => session == target || self.is_owner_or_creator(creator),
        }
    }

    /// The organization owner can inspect another caller's operation receipts.
    #[must_use]
    pub fn is_owner(&self) -> bool {
        match self {
            Self::Owner { .. } => true,
            Self::Session { .. } => false,
        }
    }
}

/// The ordinary message a wake delivers, saved whole at creation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedWakeMessage {
    pub target: SessionRef,
    pub text: PostText,
    pub delivery: MessageDelivery,
    /// The session incarnation the message must reach; another incarnation at the same
    /// address does not receive it. `None` delivers to whichever incarnation holds the address.
    pub generation_guard: Option<CentralSessionId>,
}

/// What a request does when its target session already holds a wake.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnExistingWake {
    /// Refuse with `WakeExists`, naming the wake and its creator.
    Refuse,
    /// Cancel the existing wake and activate this one, when the caller may.
    Replace,
}

/// A request to create a wake, before any rule has been applied.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeAdmissionRequest {
    pub caller: WakeCaller,
    pub message: SavedWakeMessage,
    pub timing: TimingRule,
    /// `None` is only valid for a one-shot, whose end defaults to 24 hours after its due time.
    pub expiry: ExpiryRule,
    pub on_existing: OnExistingWake,
}

/// Whether a wake fires once or repeats; the timing form decides it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WakeRepetition {
    OneShot,
    Repeating,
}

impl WakeRepetition {
    #[must_use]
    pub fn of(timing: &TimingRule) -> Self {
        match timing {
            TimingRule::At { .. } | TimingRule::After { .. } => Self::OneShot,
            TimingRule::Interval { .. } | TimingRule::Cron { .. } => Self::Repeating,
        }
    }
}

/// A wake's definition as admitted: fixed for its whole life, through pause and resume.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdmittedWake {
    pub wake_id: WakeId,
    pub creator: WakeCreator,
    pub message: SavedWakeMessage,
    pub timing: TimingRule,
    /// The anchor every occurrence counts from.
    pub created_at: EngineTime,
    pub first_due_at: EngineTime,
    /// Exclusive: an occurrence at or after it never fires.
    pub expires_at: EngineTime,
}

impl AdmittedWake {
    #[must_use]
    pub fn repetition(&self) -> WakeRepetition {
        WakeRepetition::of(&self.timing)
    }
}

/// The wake's first delivered occurrence, kept once it exists.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeFirstFire {
    pub occurrence_id: OccurrenceId,
    pub due_at: EngineTime,
    pub fired_at: EngineTime,
}

/// What the wake last learned about its latest delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryView {
    /// Pending or waiting for its one retry: nothing has left Central.
    Undispatched,
    /// A hand-off is in flight.
    Dispatching,
    /// A hand-off's result was lost; it may have been delivered.
    Uncertain,
    /// The session accepted it.
    Accepted,
    /// It ended without reaching the session: failed, retired, or discarded before any
    /// hand-off could have reached it.
    NotDelivered {
        #[serde(default)]
        reason: Option<workspace_model::s4a_wake_wire::WakeDeliveryFailureReason>,
    },
    /// It was discarded after a hand-off whose result was lost: the session may already have
    /// it, so it is never reported as undelivered.
    DiscardedPossiblyDelivered,
}

impl DeliveryView {
    #[must_use]
    pub fn failure_reason(
        self,
    ) -> Option<workspace_model::s4a_wake_wire::WakeDeliveryFailureReason> {
        if let Self::NotDelivered { reason } = self {
            reason
        } else {
            None
        }
    }
    /// Undispatched and dispatching deliveries absorb later due ticks (R6).
    /// An uncertain delivery does not: the next due time creates a new delivery and marks the
    /// uncertain one so a known failure discards it.
    #[must_use]
    pub fn is_open(self) -> bool {
        match self {
            Self::Undispatched | Self::Dispatching => true,
            Self::Uncertain
            | Self::Accepted
            | Self::NotDelivered { .. }
            | Self::DiscardedPossiblyDelivered => false,
        }
    }
}

/// The wake's latest delivery and the ticks it covers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeDeliveryLink {
    pub delivery_id: DeliveryId,
    pub occurrence_id: OccurrenceId,
    /// The latest due tick this delivery stands for; later ticks collapse into it.
    pub covered_through_at: EngineTime,
    #[serde(deserialize_with = "read_delivery_view")]
    pub view: DeliveryView,
}

// The original unit variant was stored as a JSON string, without an object payload.
fn read_delivery_view<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<DeliveryView, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StoredView {
        Current(DeliveryView),
        Legacy(LegacyFailure),
    }
    #[derive(Deserialize)]
    enum LegacyFailure {
        #[serde(rename = "notDelivered")]
        NotDelivered,
    }
    Ok(match StoredView::deserialize(input)? {
        StoredView::Current(view) => view,
        StoredView::Legacy(LegacyFailure::NotDelivered) => {
            DeliveryView::NotDelivered { reason: None }
        }
    })
}

/// One wake as the wake machine sees it: its fixed definition and where it is now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackedWake {
    pub definition: AdmittedWake,
    pub state: WakeState,
    /// The next occurrence to fire. Frozen while paused; `None` once the wake has ended.
    pub next_due_at: Option<EngineTime>,
    pub first_fire: Option<WakeFirstFire>,
    pub delivery: Option<WakeDeliveryLink>,
}

impl TrackedWake {
    /// A newly admitted wake: active, first due at its first occurrence, nothing delivered.
    #[must_use]
    pub fn admitted(definition: AdmittedWake) -> Self {
        Self {
            next_due_at: Some(definition.first_due_at),
            definition,
            state: WakeState::Active,
            first_fire: None,
            delivery: None,
        }
    }
}

/// Every reason a wake request or change is refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeRefusal {
    /// The named field breaks a timing rule; never rounded.
    TimingViolation {
        field: String,
        requirement: TimingRequirement,
    },
    /// The named time is outside Central's supported range.
    TimeOutOfRange {
        field: String,
    },
    /// The named field does not hold a valid value (a cron expression, a timezone, an expiry
    /// that is not after the wake's start).
    InvalidInput {
        field: String,
    },
    /// A repeating wake must say when it ends.
    ExpiryRequired,
    LifetimeTooLong {
        max_seconds: u32,
    },
    /// The target session already holds a wake.
    WakeExists {
        existing_wake_id: WakeId,
        creator: WakeCreator,
    },
    NotAuthorized,
    InvalidState {
        current: WakeState,
        required: WakeState,
    },
    /// The timing has no occurrence before the wake's end.
    NoOccurrence,
    /// The outcome names an attempt that is not the one in flight.
    StaleAttempt,
    /// The injected identifier source gave something other than a UUIDv7.
    InvalidIdentifier,
    /// The wake has moved on to a newer delivery; this one can no longer be re-armed.
    DeliverySuperseded,
    /// The wake already has a pending, in-flight or uncertain delivery (R6).
    DeliveryAlreadyOpen,
    /// The wake has reached its end; nothing is delivered at or after it (CO2).
    WakeExpired,
}

impl WakeRefusal {
    pub(crate) fn timing(field: &str, requirement: TimingRequirement) -> Self {
        Self::TimingViolation {
            field: field.to_owned(),
            requirement,
        }
    }
    pub(crate) fn out_of_range(field: &str) -> Self {
        Self::TimeOutOfRange {
            field: field.to_owned(),
        }
    }
    pub(crate) fn invalid(field: &str) -> Self {
        Self::InvalidInput {
            field: field.to_owned(),
        }
    }
}

impl RefusalTag for WakeRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::TimingViolation { .. } => "timing_violation",
            Self::TimeOutOfRange { .. } => "time_out_of_range",
            Self::InvalidInput { .. } => "invalid_input",
            Self::ExpiryRequired => "expiry_required",
            Self::LifetimeTooLong { .. } => "lifetime_too_long",
            Self::WakeExists { .. } => "wake_exists",
            Self::NotAuthorized => "not_authorized",
            Self::InvalidState { .. } => "invalid_state",
            Self::NoOccurrence => "no_occurrence",
            Self::StaleAttempt => "stale_attempt",
            Self::InvalidIdentifier => "invalid_identifier",
            Self::DeliverySuperseded => "delivery_superseded",
            Self::DeliveryAlreadyOpen => "delivery_already_open",
            Self::WakeExpired => "wake_expired",
        }
    }
}

/// Mints one UUIDv7 identifier of the requested kind from the injected source.
pub(crate) fn mint<Id: TryFrom<String>>(
    ids: &mut dyn central_engine_model::IdSource,
) -> Result<Id, WakeRefusal> {
    let raw = ids.next_id();
    if raw.get_version_num() != 7 {
        return Err(WakeRefusal::InvalidIdentifier);
    }
    Id::try_from(raw.hyphenated().to_string()).map_err(|_| WakeRefusal::InvalidIdentifier)
}
