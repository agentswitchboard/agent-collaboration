//! An older Central refuses both wait calls without ending the registered connection.
use central_link_protocol::{
    LinkCallRefusal, MacWorkRpc,
    message_wait_rpc::{MessageStatusDetailRpc, ReportMessageWaits, ReportMessageWaitsRpc},
    wake_rpc::{OrganizationId, WakeSessionCall},
};
use router_clock::{ClockInstant, RuntimeClock};
use std::sync::{Arc, Mutex, PoisonError};
use switchboard_central_link::central_call_lane::{
    CallSettlement, CentralCallHandle, CentralCallSubmission, RegisteredWorkLink,
};
use switchboard_message_custody::{
    handover_notice::NoticeFuture,
    message_waits::{DetailFailure, DetailResult, MessageWaitPort},
};

use switchboard_message_custody::session_proof::RequestSessionProofProvider;
use workspace_ids::{MessageId, SessionRef};

pub(crate) struct MessageWaitLink {
    proofs: Option<Arc<dyn RequestSessionProofProvider>>,
    clock: Arc<dyn RuntimeClock>,
    calls: CentralCallHandle,
    unsupported: Mutex<Option<RegisteredWorkLink>>,
}

impl MessageWaitLink {
    pub(crate) fn new(
        calls: CentralCallHandle,
        proofs: Option<Arc<dyn RequestSessionProofProvider>>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            proofs,
            clock,
            calls,
            unsupported: Mutex::new(None),
        }
    }

    fn supported_link(&self) -> Option<RegisteredWorkLink> {
        let link = self.calls.registered_work_link().ok()?;
        let unsupported = self
            .unsupported
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (unsupported.as_ref() != Some(&link)).then_some(link)
    }

    async fn call<R: MacWorkRpc<Target = OrganizationId>>(
        &self,
        link: RegisteredWorkLink,
        request: R::Request,
        deadline: ClockInstant,
    ) -> Result<R::Reply, DetailFailure> {
        if self.supported_link().as_ref() != Some(&link) {
            return Err(DetailFailure::Unsupported);
        }
        let call = R::work_request(link.enrollment().organization_id.clone(), request);
        let CentralCallSubmission::Accepted(receipt) = self.calls.submit_on(&link, call, deadline)
        else {
            return Err(DetailFailure::Unavailable);
        };
        match receipt.resolve().await {
            CallSettlement::Answered(reply) => {
                R::take_work_reply(*reply).ok_or(DetailFailure::Unavailable)
            }
            CallSettlement::RefusedByCentral(LinkCallRefusal::UnknownCall) => {
                if self.calls.registered_work_link().ok().as_ref() == Some(&link) {
                    *self
                        .unsupported
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(link);
                }
                Err(DetailFailure::Unsupported)
            }
            CallSettlement::RefusedByCentral(_)
            | CallSettlement::NotReached(_)
            | CallSettlement::AnswerLost(_) => Err(DetailFailure::Unavailable),
        }
    }
}

impl MessageWaitPort for MessageWaitLink {
    fn detail<'a>(
        &'a self,
        sender: &'a SessionRef,
        message: MessageId,
        deadline: ClockInstant,
    ) -> NoticeFuture<'a, DetailResult> {
        Box::pin(async move {
            let link = self.supported_link().ok_or(DetailFailure::Unsupported)?;
            if sender.machine_id != link.enrollment().machine_id {
                return Err(DetailFailure::Unavailable);
            }
            let provider = self.proofs.as_ref().ok_or(DetailFailure::Unsupported)?;
            let proof = tokio::select! {
                biased;
                () = self.clock.sleep_until(deadline) => return Err(DetailFailure::Unavailable),
                result = provider.current_proof(sender) => result.map_err(|_| DetailFailure::Unsupported)?,
            };
            self.call::<MessageStatusDetailRpc>(
                link,
                WakeSessionCall {
                    session_id: proof.central_session_id,
                    secret: proof.secret,
                    input: message,
                },
                deadline,
            )
            .await
        })
    }

    fn report(&self, batch: ReportMessageWaits, deadline: ClockInstant) -> NoticeFuture<'_, bool> {
        Box::pin(async move {
            let Some(link) = self.supported_link() else {
                return false;
            };
            self.call::<ReportMessageWaitsRpc>(link, batch, deadline)
                .await
                .is_ok()
        })
    }
}

#[cfg(test)]
#[path = "message_wait_link_test.rs"]
mod tests;
