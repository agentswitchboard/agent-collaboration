use approval_request_protocol::{
    Answer, CentralTime, InvalidAnswer, QuestionAnswer, QuestionFieldId, RequestView,
};
use central_engine_model::{Context, IdSource, Machine, TransitionError};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::{Clock, workspace_decode_error::corrupt};
use workspace_ids::WorkspaceId;

use crate::{
    ApprovalCommitScope, ApprovalEffect, ApprovalEvent, ApprovalLifecycle, ApprovalReceipt,
    ApprovalRefusal, ApprovalReplyAddress, ApprovalState, CommittedApprovalEffects,
    CommittedApprovalNotice, CommittedApprovalOffer, PendingApprovalEffects, PendingApprovalReply,
    approval_store_scope::{ApprovalHolderScope, ApprovalRequestRowId},
    approval_store_transaction::ApprovalStoreTransaction,
    approval_store_writes::{
        approval_due_key, plan_approval_due, plan_approval_state_change,
        plan_register_approval_deadline,
    },
};

#[path = "approval_leases/activations.rs"]
mod activations;
#[path = "approval_store_destination_commands.rs"]
mod destination_commands;
#[path = "approval_leases/commands.rs"]
mod lease_commands;
#[path = "approval_leases/queries.rs"]
mod lease_queries;
#[path = "approval_leases/store.rs"]
mod leases;
pub use lease_commands::LeaseAnswer;
#[path = "approval_store_erasure.rs"]
mod erasure;
#[path = "approval_store_fixture_destinations.rs"]
#[cfg(feature = "test-support")]
mod fixture_destinations;
#[path = "approval_store_holder_commands.rs"]
mod holder_commands;
#[path = "approval_store_parent_decisions.rs"]
mod parent_decisions;
#[path = "approval_store_parent_forward.rs"]
mod parent_forward;
pub use parent_decisions::{CallerOfferCompatibility, SessionDecisionApply};
#[path = "approval_store_notice_recovery.rs"]
mod notice_recovery;
#[path = "approval_store_parent_reads.rs"]
mod parent_reads;
pub use notice_recovery::{ApprovalNoticeCursor, ApprovalNoticeRecovery};
pub use parent_reads::SessionReadApply;
#[path = "approval_store_person_application.rs"]
mod person_application;
#[path = "approval_store_person_commands.rs"]
mod person_commands;
#[path = "approval_store_person_decide.rs"]
mod person_decide;
pub use person_application::{
    PersonApprovalStoreOutput, PersonApprovalStoreReply, apply_person_command,
    apply_person_with_capabilities,
};
#[path = "approval_store_run_commands.rs"]
mod run_commands;

pub use holder_commands::{ApprovalEndingCursor, ApprovalHolderCommand, ApprovalHolderReply};

#[derive(Debug)]
pub enum ApprovalApplyFailure {
    Store(StoreFailure),
    Lifecycle(ApprovalRefusal),
    /// The enclosing transaction must roll back its preceding writes.
    GuardChanged,
}

impl From<StoreFailure> for ApprovalApplyFailure {
    fn from(failure: StoreFailure) -> Self {
        Self::Store(failure)
    }
}

struct ApprovalTransitionOutput<Reply> {
    reply: Reply,
    ending_offers: Vec<CommittedApprovalOffer>,
}

impl<Reply> ApprovalTransitionOutput<Reply> {
    fn with_reply(reply: Reply) -> Self {
        Self {
            reply,
            ending_offers: Vec::new(),
        }
    }

    fn replace_reply<NewReply>(self, reply: NewReply) -> ApprovalTransitionOutput<NewReply> {
        ApprovalTransitionOutput {
            reply,
            ending_offers: self.ending_offers,
        }
    }
}

#[derive(Debug)]
pub struct ApprovalReadPage {
    pub requests: Vec<RequestView>,
    pub next_after: Option<ApprovalRequestRowId>,
}

/// Owns the approval transitions on an applying transaction lent by Central.
pub struct ApprovalApplyingStore<'loan, Transaction, Sessions> {
    commit: &'loan ApprovalCommitScope,
    transaction: &'loan mut Transaction,
    sessions: &'loan Sessions,
    clock: &'loan dyn Clock,
    row_ids: &'loan mut dyn IdSource,
    lease_deliveries: Vec<crate::ApprovalLeaseDelivery>,
    capabilities: Option<&'loan dyn crate::ApprovalRunCapabilities>,
    person_visible_changed: bool,
    holder_offers: Vec<CommittedApprovalOffer>,
    notice_offers: Vec<CommittedApprovalNotice>,
    settled_mac_calls: Vec<crate::SettledApprovalMacCall>,
}

impl<'loan, Transaction, Sessions> ApprovalApplyingStore<'loan, Transaction, Sessions>
where
    Transaction: ApprovalStoreTransaction,
{
    pub fn new(
        commit: &'loan ApprovalCommitScope,
        transaction: &'loan mut Transaction,
        sessions: &'loan Sessions,
        clock: &'loan dyn Clock,
        row_ids: &'loan mut dyn IdSource,
    ) -> Self {
        Self {
            commit,
            transaction,
            sessions,
            clock,
            row_ids,
            lease_deliveries: Vec::new(),
            capabilities: None,
            person_visible_changed: false,
            holder_offers: Vec::new(),
            notice_offers: Vec::new(),
            settled_mac_calls: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_lease_capabilities(
        mut self,
        capabilities: &'loan dyn crate::ApprovalRunCapabilities,
    ) -> Self {
        self.capabilities = Some(capabilities);
        self
    }

    pub fn finish_effects(self) -> PendingApprovalEffects {
        self.commit.pending_effects(CommittedApprovalEffects {
            leases: self.lease_deliveries,
            person_visible_changed: self.person_visible_changed,
            endings: self.holder_offers,
            notices: self.notice_offers,
            settled_mac_calls: self.settled_mac_calls,
        })
    }

    fn stage_reply<Reply>(
        &mut self,
        address: ApprovalReplyAddress,
        mut transition: ApprovalTransitionOutput<Reply>,
    ) -> PendingApprovalReply<Reply> {
        self.holder_offers.append(&mut transition.ending_offers);
        self.commit.pending_reply(address, transition.reply)
    }

    fn sample_applying_time(&self) -> Result<CentralTime, StoreFailure> {
        CentralTime::from_timestamp_millis(self.clock.now().unix_millis())
            .ok_or_else(|| corrupt("approval_store.applying_time"))
    }

    async fn apply_request_event(
        &mut self,
        row_id: Option<&ApprovalRequestRowId>,
        scope: &ApprovalHolderScope,
        prior: &ApprovalState,
        event: ApprovalEvent,
        at: CentralTime,
    ) -> Result<ApprovalTransitionOutput<Option<ApprovalReceipt>>, ApprovalApplyFailure> {
        Ok(self
            .apply_request_event_with_workspace(row_id, scope, prior, event, at, None)
            .await?
            .0)
    }

    async fn apply_request_event_changed(
        &mut self,
        row_id: Option<&ApprovalRequestRowId>,
        scope: &ApprovalHolderScope,
        prior: &ApprovalState,
        event: ApprovalEvent,
        at: CentralTime,
    ) -> Result<(ApprovalTransitionOutput<Option<ApprovalReceipt>>, bool), ApprovalApplyFailure>
    {
        self.apply_request_event_with_workspace(row_id, scope, prior, event, at, None)
            .await
    }

    async fn apply_request_event_with_workspace(
        &mut self,
        row_id: Option<&ApprovalRequestRowId>,
        scope: &ApprovalHolderScope,
        prior: &ApprovalState,
        event: ApprovalEvent,
        at: CentralTime,
        workspace: Option<&WorkspaceId>,
    ) -> Result<(ApprovalTransitionOutput<Option<ApprovalReceipt>>, bool), ApprovalApplyFailure>
    {
        let mut context = Context {
            now: at,
            ids: &mut *self.row_ids,
        };
        let (next, effects) = match ApprovalLifecycle::transition(prior, event, &mut context) {
            Ok(transition) => transition,
            Err(TransitionError::Stale) => {
                return Ok((ApprovalTransitionOutput::with_reply(None), false));
            }
            Err(TransitionError::Domain(refusal)) => {
                return Err(ApprovalApplyFailure::Lifecycle(refusal));
            }
            Err(TransitionError::NotAllowed { .. }) => {
                return Err(corrupt("approval_store.transition").into());
            }
        };

        let mut output = ApprovalTransitionOutput::with_reply(None);
        let mut due_writes = fleet_engine::DueWritePlan::default();
        let changed = prior != &next;
        let new_row_id = if changed && row_id.is_none() {
            Some(ApprovalRequestRowId::mint(context.ids)?)
        } else {
            None
        };
        let row_id = row_id.or(new_row_id.as_ref());

        for effect in effects {
            match effect {
                ApprovalEffect::Reply(receipt) => output.reply = Some(receipt),
                ApprovalEffect::OfferEnding { holder, request } => {
                    if holder != scope.run {
                        return Err(corrupt("approval_requests.ending_holder").into());
                    }
                    output
                        .ending_offers
                        .push(CommittedApprovalOffer::new(scope.clone(), request));
                }
                ApprovalEffect::StoreSessionNotice { key, session } => {
                    // This notice is the initial parent destination's durable notice slot.
                    let retained = next
                        .retained()
                        .ok_or_else(|| corrupt("approval_requests.notice"))?;
                    if retained.key != key
                        || retained.destinations.current_session() != Some(&session)
                    {
                        return Err(corrupt("approval_requests.notice").into());
                    }
                    self.notice_offers.push(CommittedApprovalNotice::new(
                        scope.organization_id.clone(),
                        session,
                        key.request_id,
                    ));
                }
                ApprovalEffect::RegisterDue { key, deadline } => {
                    let row_id = row_id.ok_or_else(|| corrupt("approval_requests.due_key"))?;
                    if next.key() != Some(&key) {
                        return Err(corrupt("approval_requests.due_key").into());
                    }
                    due_writes.append(plan_register_approval_deadline(row_id, deadline, at)?);
                }
                ApprovalEffect::ClearDue { key } => {
                    let row_id = row_id.ok_or_else(|| corrupt("approval_requests.due_key"))?;
                    if prior.key() != Some(&key) {
                        return Err(corrupt("approval_requests.due_key").into());
                    }
                    let ApprovalState::Ended { closed, .. } = &next else {
                        return Err(corrupt("approval_requests.erase_after_ms").into());
                    };
                    let cutoff = crate::approval_retention::cutoff_at(closed.ended_at)?;
                    let key = approval_due_key(row_id);
                    due_writes.push(fleet_engine::plan_due_item_attempt_clear(&key));
                    due_writes.append(plan_approval_due(key, cutoff, at)?);
                }
            }
        }

        if let Some(row_id) = row_id {
            let writes =
                plan_approval_state_change(row_id, scope, prior, &next, workspace, &mut context)?;
            for write in writes {
                self.execute_guarded_write(write).await?;
            }
            self.execute_due_writes(due_writes).await?;
        }
        let waiting_for_people = |state: &ApprovalState| {
            matches!(state,
            ApprovalState::Waiting { saved } if matches!(saved.destinations, crate::approval_lifecycle_values::ApprovalDestinations::People { .. }))
        };
        self.person_visible_changed |=
            changed && waiting_for_people(prior) != waiting_for_people(&next);
        self.record_settled_mac_calls(scope, prior, &next);
        Ok((output, changed))
    }

    fn record_settled_mac_calls(
        &mut self,
        scope: &ApprovalHolderScope,
        prior: &ApprovalState,
        next: &ApprovalState,
    ) {
        let ApprovalState::Ended { saved, closed } = next else {
            return;
        };
        match prior {
            ApprovalState::Waiting { .. } => {
                self.settled_mac_calls
                    .extend(saved.destinations.sessions().cloned().map(|destination| {
                        crate::SettledApprovalMacCall::Notice {
                            organization: scope.organization_id.clone(),
                            destination,
                            request_id: saved.key.request_id.clone(),
                        }
                    }));
            }
            ApprovalState::Ended {
                closed: previous, ..
            } if previous.delivery == (approval_request_protocol::Delivery::Owed {})
                && closed.delivery != (approval_request_protocol::Delivery::Owed {}) =>
            {
                self.settled_mac_calls
                    .push(crate::SettledApprovalMacCall::Ending {
                        holder: scope.clone(),
                        request_id: saved.key.request_id.clone(),
                    });
            }
            ApprovalState::Unraised
            | ApprovalState::StoppedBeforeRaise { .. }
            | ApprovalState::Ended { .. } => {}
        }
    }

    // Every guarded write marks this loan dirty. Its owner publishes with
    // the commit for requests and at the end of the pass for due deadlines.
    async fn execute_due_writes(
        &mut self,
        plan: fleet_engine::DueWritePlan,
    ) -> Result<(), ApprovalApplyFailure> {
        for write in plan.into_batch().statements {
            self.execute_guarded_write(write).await?;
        }
        Ok(())
    }

    async fn execute_guarded_write(
        &mut self,
        write: GuardedStatement,
    ) -> Result<(), ApprovalApplyFailure> {
        let rows_changed = self
            .transaction
            .execute_approval_statement(write.statement)
            .await?;
        if !write.expect.admits(rows_changed) {
            return Err(ApprovalApplyFailure::GuardChanged);
        }
        Ok(())
    }
}

pub(super) fn oversized_question_answer_reason(
    answer: &Answer,
    max_field_ordinal: Option<u8>,
) -> InvalidAnswer {
    let field_id = match answer {
        Answer::Question {
            answer: QuestionAnswer::Answered { fields },
        } => fields
            .as_slice()
            .first()
            .map(|entry| entry.field_id.clone())
            .filter(|id| max_field_ordinal.is_none_or(|limit| id.get() <= limit)),
        Answer::Approval { .. }
        | Answer::Question {
            answer: QuestionAnswer::Declined {},
        } => None,
    };
    match field_id.or_else(|| QuestionFieldId::new(1).ok()) {
        Some(field_id) => InvalidAnswer::WrongValueType { field_id },
        None => InvalidAnswer::WrongKind {},
    }
}

#[cfg(test)]
#[path = "approval_applying_store_guard_test.rs"]
mod guard_tests;
