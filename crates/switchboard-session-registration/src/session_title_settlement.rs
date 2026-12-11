//! What a publisher of the Router's own session title (`session-stream/DEL-15`, R75) is told
//! when its title has not reached Central. The publisher marks a title published only on `Ok`,
//! so every case here leaves the title owed and the publisher retries it.

use crate::session_title_projection::TitleProjectionStop;
use fleet_identity_protocol::SessionTitleError;

/// Central gave no answer for the update. The projection still holds the
/// title as its newest, so the caller observes it again once a link is up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TitleUpdateNotAnswered {
    #[error("no registered work link is available")]
    NoLink,
    #[error("the update may have reached Central but its answer was lost")]
    AnswerLost,
    #[error("the link or Central refused the call")]
    Refused,
    #[error("the update did not reach Central")]
    NotReached,
}

/// Why the Router's title for a session is not known to be stored by Central.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RouterTitlePublishError {
    #[error("the title is not a session title: {0}")]
    Invalid(SessionTitleError),
    #[error("the title producer has stopped")]
    ProducerStopped,
    #[error("the session is not a provider registration this Router holds")]
    NotRegistered,
    #[error("the session's registration ended before Central settled the title")]
    RegistrationEnded,
    #[error("Central did not answer the title update: {0}")]
    NotAnswered(TitleUpdateNotAnswered),
    #[error("Central accepts no more titles for the session: {0:?}")]
    ProjectionStopped(TitleProjectionStop),
    #[error("the enrollment's work link is gone for good")]
    LinkGone,
    #[error("the session's title lane ended before Central settled the title")]
    LaneEnded,
    #[error("Central did not settle the title within the call budget")]
    BudgetElapsed,
}

/// What a publisher waiting on one offered title is told.
pub(crate) type TitleSettlement = Result<(), RouterTitlePublishError>;
