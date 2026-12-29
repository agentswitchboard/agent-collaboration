//! Directional conflicts between one admission and an existing operation.

use collaboration_protocol::{
    ConversationOperationFailureKind, OperationId, ProviderOperationKind, SessionRef,
};
use provider_session_machines::session_owner::{
    BEING_CLOSED, earlier_outcome_unknown_answer, earlier_send_in_flight_answer,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DispatchMark {
    BeforeHandoff,
    Deferred,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeAdmissionPlacement {
    StartTurn,
    SteerExactTurn,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmissionClass {
    Independent,
    OwnerPlaced,
    Notice { placement: NoticeAdmissionPlacement },
    RefuseWhileRunning { foreground: uuid::Uuid },
}

impl AdmissionClass {
    pub(crate) const fn holds_admission(self) -> bool {
        matches!(self, Self::Independent)
    }

    pub(crate) const fn is_notice(self) -> bool {
        matches!(self, Self::Notice { .. })
    }
}

#[derive(Clone, Copy)]
pub struct AdmissionMode {
    /// The account a create runs on. It is the create's scope: only a create on the
    /// same account waits for it.
    pub(crate) account: Option<uuid::Uuid>,
    pub(crate) mark: DispatchMark,
    pub(crate) class: AdmissionClass,
    pub(crate) cancel_target: Option<uuid::Uuid>,
    /// It loads the session first, so what a load may pass does not hold it.
    pub(crate) loads_session: bool,
}

impl AdmissionMode {
    pub const HANDOFF: Self = Self {
        mark: DispatchMark::BeforeHandoff,
        class: AdmissionClass::Independent,
        cancel_target: None,
        account: None,
        loads_session: false,
    };

    pub const fn deferred(class: AdmissionClass) -> Self {
        Self {
            mark: DispatchMark::Deferred,
            class,
            cancel_target: None,
            account: None,
            loads_session: false,
        }
    }

    pub(crate) fn canceling(target: &OperationId) -> Self {
        Self {
            cancel_target: uuid::Uuid::parse_str(target.as_str()).ok(),
            ..Self::HANDOFF
        }
    }
}

#[derive(Clone, Copy)]
pub struct AdmissionRequest<'a> {
    pub operation: &'a OperationId,
    pub kind: ProviderOperationKind,
    pub target: Option<&'a SessionRef>,
    pub mode: AdmissionMode,
}

pub(crate) enum EarlierOperation<'a> {
    Unknown,
    InFlight { target: Option<&'a SessionRef> },
}

impl AdmissionRequest<'_> {
    /// Only a lane mark leaves the exact cancel and its input to the owner.
    pub(crate) fn is_own_cancel_holder(
        self,
        holder_kind: Option<ProviderOperationKind>,
        target: Option<uuid::Uuid>,
    ) -> bool {
        holder_kind == Some(ProviderOperationKind::ConversationCancel)
            && target.is_some()
            && uuid::Uuid::parse_str(self.operation.as_str()).ok() == target
    }
    pub(crate) fn checks_blockers(self) -> bool {
        self.kind != ProviderOperationKind::ConversationCancel
    }

    pub(crate) fn blocked_by(
        self,
        earlier: &OperationId,
        evidence: EarlierOperation<'_>,
        unconfirmed_cancel: Option<&str>,
    ) -> bool {
        use ProviderOperationKind::ConversationClose;

        if !self.checks_blockers() {
            return false;
        }
        match evidence {
            // Close may recover its own unconfirmed foreground cancel.
            EarlierOperation::Unknown => {
                self.kind != ConversationClose || unconfirmed_cancel != Some(earlier.as_str())
            }
            // Close can interrupt live work. Line placement belongs
            // to the owner, and same-ID reuse consults the existing operation.
            EarlierOperation::InFlight { .. }
                if self.kind == ConversationClose
                    || matches!(
                        self.mode.class,
                        AdmissionClass::OwnerPlaced
                            | AdmissionClass::Notice {
                                placement: NoticeAdmissionPlacement::SteerExactTurn
                            }
                    )
                    || self.operation == earlier =>
            {
                false
            }
            EarlierOperation::InFlight { target: None } => true,
            EarlierOperation::InFlight { target: Some(held) } => {
                self.target == Some(held)
                    && !matches!(self.mode.class, AdmissionClass::RefuseWhileRunning { foreground }
                        if uuid::Uuid::parse_str(earlier.as_str()).ok() == Some(foreground))
            }
        }
    }
}

/// The two blocker types retain their existing caller guidance.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AdmissionBlockers {
    pub unknown: Vec<OperationId>,
    pub in_flight: Vec<OperationId>,
}

impl AdmissionBlockers {
    /// While the session is being closed it does not help to wait and send again.
    pub(crate) fn failure_kind(
        &self,
        kind_of: impl Fn(&OperationId) -> Option<ProviderOperationKind>,
    ) -> ConversationOperationFailureKind {
        let is_close =
            |operation| kind_of(operation) == Some(ProviderOperationKind::ConversationClose);
        if self.in_flight.iter().any(is_close) {
            ConversationOperationFailureKind::SessionClosed
        } else {
            ConversationOperationFailureKind::Busy
        }
    }

    /// What the caller can do. `kind_of` names an operation's kind where it is known: only a
    /// prompt's outcome is settled by a reconcile, and a close in flight is no earlier send.
    pub fn answer(
        &self,
        kind_of: impl Fn(&OperationId) -> Option<ProviderOperationKind>,
    ) -> Option<String> {
        use ProviderOperationKind as Kind;
        let (mut prompts, mut closings, mut others) = (Vec::new(), Vec::new(), Vec::new());
        let mut clauses = Vec::new();
        for operation in &self.unknown {
            match kind_of(operation) {
                None => clauses.push(earlier_outcome_unknown_answer(operation.as_str())),
                Some(Kind::ConversationPrompt) => prompts.push(operation.clone()),
                Some(Kind::ConversationClose | Kind::ConversationReopen) => {
                    closings.push(operation.clone());
                }
                Some(
                    Kind::ConversationLoad
                    | Kind::ConversationResume
                    | Kind::ConversationCancel
                    | Kind::ConversationCreate,
                ) => others.push(operation.clone()),
            }
        }
        let ids = |operations: &[OperationId]| {
            operations
                .iter()
                .map(OperationId::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !prompts.is_empty() {
            clauses.push(format!(
                "an earlier prompt's outcome is unknown; check the session, then run operation reconcile for {}",
                ids(&prompts)
            ));
        }
        if !closings.is_empty() {
            clauses.push(format!(
                "nobody knows whether an earlier close or reopen of this session took effect; close or reopen it again, and if it still waits, it takes work again after its program has restarted ({})",
                ids(&closings)
            ));
        }
        if !others.is_empty() {
            clauses.push(format!(
                "an earlier cancel or restore of this session has an unknown outcome, and a reconcile cannot settle it; the session takes work again after its program has restarted ({})",
                ids(&others)
            ));
        }
        let (closes, sends): (Vec<_>, Vec<_>) = self
            .in_flight
            .iter()
            .cloned()
            .partition(|operation| kind_of(operation) == Some(Kind::ConversationClose));
        if !closes.is_empty() {
            clauses.push(BEING_CLOSED.to_owned());
        }
        if !sends.is_empty() {
            clauses.push(earlier_send_in_flight_answer(ids(&sends)));
        }
        (!clauses.is_empty()).then(|| clauses.join("; "))
    }
}

#[cfg(test)]
#[path = "provider_admission_policy_test.rs"]
mod tests;
