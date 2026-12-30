#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Routes admitted local wake tools through Central's typed work link.

use std::{fmt, future::Future, pin::Pin, sync::Arc, time::Duration};

pub use central_link_protocol::wake_rpc::{CentralSessionId, OrganizationId, SessionSecret};
use central_link_protocol::{
    LinkCallRefusal,
    wake_rpc::{WaitFirstFireSessionInput, WaitWakeFirstFireRpc, WakeCommandRpc, WakeSessionCall},
};
use chrono::TimeDelta;
use router_clock::{ClockInstant, RuntimeClock};
pub use switchboard_coordination_ports::wake_tools::{
    AdmittedLocalSession, WakeOperationFuture, WakeToolRefusal,
};
use switchboard_coordination_ports::wake_tools::{
    FirstFireAnswer, FirstFireCursor, FirstFireWait, LostAnswer, MAX_FIRST_FIRE_WAITS_PER_ROUTER,
    WakeAnswer, WakeCoordinationPort, WakeOperation,
};
use tokio::sync::Semaphore;
use workspace_model::Timestamp;
use workspace_model::s4a_wake_wire::{
    FirstFireReply, FirstFireResult, WakeCommandReply, WakeResult,
};

use crate::{CallNotReached, CentralWorkOutcome, CentralWorkPort};

const WAKE_COMMAND_BUDGET: Duration = Duration::from_secs(25);

async fn wait_for_reconnect(registrations: &mut Option<crate::RegisteredLinkWatcher>) {
    if let Some(changes) = registrations
        && changes.next_reconnect().await.is_some()
    {
        return;
    }
    std::future::pending().await
}

/// The proof Central issued for exactly the admitted local session.
pub struct LocalSessionCentralProof {
    pub organization_id: OrganizationId,
    pub central_session_id: CentralSessionId,
    pub secret: SessionSecret,
}

impl fmt::Debug for LocalSessionCentralProof {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalSessionCentralProof")
            .field("organization_id", &self.organization_id)
            .field("central_session_id", &self.central_session_id)
            .finish_non_exhaustive()
    }
}

pub trait LocalSessionProofProvider: Send + Sync {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>>;
}

/// Fixture control for a Mac that has no registered session proof.
pub struct UnregisteredSessionProofProvider;

impl LocalSessionProofProvider for UnregisteredSessionProofProvider {
    fn proof_for<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async { Ok(None) })
    }
}

type WorkCall<'call, Reply> =
    Pin<Box<dyn Future<Output = CentralWorkOutcome<Reply>> + Send + 'call>>;

trait WakeWorkLink: Send + Sync {
    fn subscribe(
        &self,
    ) -> (
        crate::machine_change_notice_driver::WakePushWake,
        Option<crate::RegisteredLinkWatcher>,
    );
    fn is_connected(&self) -> bool;
    fn command(
        &self,
        organization: OrganizationId,
        call: WakeSessionCall<SessionSecret, WakeOperation>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, WakeCommandReply>;
    fn observe(
        &self,
        organization: OrganizationId,
        call: WakeSessionCall<SessionSecret, WaitFirstFireSessionInput>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, FirstFireReply>;
}

impl WakeWorkLink for CentralWorkPort {
    fn subscribe(
        &self,
    ) -> (
        crate::machine_change_notice_driver::WakePushWake,
        Option<crate::RegisteredLinkWatcher>,
    ) {
        let mut registrations = self.subscribe_registered_link();
        registrations.skip_current();
        (self.changes.wake_changes(), Some(registrations))
    }

    fn is_connected(&self) -> bool {
        self.is_connected()
    }

    fn command(
        &self,
        organization: OrganizationId,
        call: WakeSessionCall<SessionSecret, WakeOperation>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, WakeCommandReply> {
        Box::pin(self.call::<WakeCommandRpc>(organization, call, deadline))
    }

    fn observe(
        &self,
        organization: OrganizationId,
        call: WakeSessionCall<SessionSecret, WaitFirstFireSessionInput>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, FirstFireReply> {
        Box::pin(self.call::<WaitWakeFirstFireRpc>(organization, call, deadline))
    }
}

/// One coordinator per Router shares the first-fire limit across callers.
pub struct WakeCoordinator {
    link: Box<dyn WakeWorkLink>,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    clock: Arc<dyn RuntimeClock>,
    first_fire_slots: Arc<Semaphore>,
}

impl WakeCoordinator {
    pub fn new(
        link: CentralWorkPort,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self::with_link(Box::new(link), proof_provider, clock)
    }

    fn with_link(
        link: Box<dyn WakeWorkLink>,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            link,
            proof_provider,
            clock,
            first_fire_slots: Arc::new(Semaphore::new(MAX_FIRST_FIRE_WAITS_PER_ROUTER)),
        }
    }

    async fn required_proof(
        &self,
        caller: &AdmittedLocalSession,
    ) -> Result<LocalSessionCentralProof, WakeToolRefusal> {
        self.proof_provider
            .proof_for(caller)
            .await?
            .ok_or(WakeToolRefusal::SessionNotAdmitted)
    }
}

impl WakeCoordinationPort for WakeCoordinator {
    fn check_available(&self) -> Result<(), WakeToolRefusal> {
        self.link
            .is_connected()
            .then_some(())
            .ok_or(WakeToolRefusal::NoCentralLink)
    }

    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        operation: WakeOperation,
    ) -> WakeOperationFuture<'call, WakeAnswer> {
        Box::pin(async move {
            let proof = self.required_proof(caller).await?;
            let lost = LostAnswer::of(&operation);
            let call = WakeSessionCall {
                session_id: proof.central_session_id,
                secret: proof.secret,
                input: operation,
            };
            let deadline = self.clock.monotonic_now().after(WAKE_COMMAND_BUDGET);
            let reply = answered(
                self.link
                    .command(proof.organization_id, call, deadline)
                    .await,
                lost,
            )?;
            match reply.result {
                WakeResult::Answered(answer) => Ok(answer),
                WakeResult::Failed(error) => Err(WakeToolRefusal::Operation(Box::new(error))),
            }
        })
    }

    fn wait_first_fire<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        wait: FirstFireWait,
    ) -> WakeOperationFuture<'call, FirstFireAnswer> {
        Box::pin(async move {
            let _slot = self
                .first_fire_slots
                .clone()
                .try_acquire_owned()
                .map_err(|_| WakeToolRefusal::WaitCapacityReached)?;
            let timeout = Duration::from_secs(u64::from(wait.timeout.get()));
            let overall_deadline = self.clock.monotonic_now().after(timeout);
            let proof = self.required_proof(caller).await?;
            let (mut pushes, mut registrations) = self.link.subscribe();
            let mut last_cursor = wait.after_cursor;
            let mut observed_timeout = false;
            let mut central_cutoff: Option<CentralCutoff> = None;
            loop {
                let call = WakeSessionCall {
                    session_id: proof.central_session_id.clone(),
                    secret: proof.secret.clone(),
                    input: WaitFirstFireSessionInput {
                        wait_id: wait.wait_id.clone(),
                        wake_id: wait.wake_id.clone(),
                        timeout_seconds: wait.timeout,
                        after_cursor: last_cursor.clone(),
                    },
                };
                let call_started = self.clock.monotonic_now();
                let final_observation = call_started >= overall_deadline;
                let rpc_deadline = call_started.after(WAKE_COMMAND_BUDGET);
                // The observation at the deadline still needs time to reach Central.
                let deadline = if final_observation {
                    rpc_deadline
                } else {
                    rpc_deadline.min(overall_deadline)
                };
                let reply = answered(
                    self.link
                        .observe(proof.organization_id.clone(), call, deadline)
                        .await,
                    LostAnswer::Read {},
                )?;
                let reply_received = self.clock.monotonic_now();
                match reply.result {
                    FirstFireResult::Failed(error) => {
                        return Err(WakeToolRefusal::Operation(Box::new(error)));
                    }
                    FirstFireResult::Answered(answer @ FirstFireAnswer::Fired { fired_at, .. })
                        if final_observation =>
                    {
                        let cutoff = central_cutoff
                            .ok_or(WakeToolRefusal::AnswerLost(LostAnswer::Read {}))?;
                        if fired_at <= cutoff.earliest {
                            return Ok(answer);
                        }
                        if fired_at > cutoff.latest {
                            let cursor = last_cursor.ok_or(WakeToolRefusal::UnexpectedReply)?;
                            return Ok(FirstFireAnswer::TimedOut { cursor });
                        }
                        return Err(WakeToolRefusal::AnswerLost(LostAnswer::Read {}));
                    }
                    FirstFireResult::Answered(
                        answer @ (FirstFireAnswer::Fired { .. }
                        | FirstFireAnswer::Paused {}
                        | FirstFireAnswer::Cancelled {}
                        | FirstFireAnswer::FinishedWithoutFiring { .. }),
                    ) => return Ok(answer),
                    FirstFireResult::Answered(FirstFireAnswer::TimedOut {
                        cursor: next_cursor,
                    }) => {
                        if !observed_timeout {
                            observed_timeout = true;
                            central_cutoff = estimate_central_cutoff(
                                &next_cursor,
                                call_started,
                                reply_received,
                                overall_deadline,
                            );
                        }
                        if final_observation {
                            return Ok(FirstFireAnswer::TimedOut {
                                cursor: next_cursor,
                            });
                        }
                        last_cursor = Some(next_cursor);
                        tokio::select! {
                            () = self.clock.sleep_until(overall_deadline) => {},
                            () = pushes.changed(&wait.wake_id) => {},
                            () = wait_for_reconnect(&mut registrations) => {},
                        }
                    }
                }
            }
        })
    }
}

struct CentralCutoff {
    earliest: Timestamp,
    latest: Timestamp,
}

fn estimate_central_cutoff(
    cursor: &FirstFireCursor,
    call_started: ClockInstant,
    reply_received: ClockInstant,
    overall_deadline: ClockInstant,
) -> Option<CentralCutoff> {
    // A reply received past the deadline has no nonnegative lower-bound duration.
    if reply_received > overall_deadline {
        return None;
    }
    // Central sampled between request and receipt, then rounded down to a millisecond.
    let central_ms = cursor.as_str().strip_prefix("obs-")?.parse::<i64>().ok()?;
    let observation_floor = Timestamp::from_timestamp_millis(central_ms)?;
    let remaining_at_reply =
        TimeDelta::from_std(overall_deadline.saturating_duration_since(reply_received)).ok()?;
    let remaining_at_send =
        TimeDelta::from_std(overall_deadline.saturating_duration_since(call_started)).ok()?;
    Some(CentralCutoff {
        earliest: observation_floor.checked_add_signed(remaining_at_reply)?,
        latest: observation_floor
            .checked_add_signed(TimeDelta::milliseconds(1))?
            .checked_add_signed(remaining_at_send)?,
    })
}

fn answered<Reply>(
    outcome: CentralWorkOutcome<Reply>,
    lost: LostAnswer,
) -> Result<Reply, WakeToolRefusal> {
    match outcome {
        CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline) => {
            Err(WakeToolRefusal::WaitLineDeadline)
        }
        CentralWorkOutcome::RefusedByLink(reason)
            if reason.status == crate::CentralWorkRefusalStatus::LinkChanged =>
        {
            Err(WakeToolRefusal::LinkChanged)
        }
        CentralWorkOutcome::RefusedByLink(reason)
            if reason.status == crate::CentralWorkRefusalStatus::RunRetired =>
        {
            Err(WakeToolRefusal::RunRetired)
        }
        CentralWorkOutcome::Answered(reply) => Ok(reply),
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted) => {
            Err(WakeToolRefusal::InvalidCaller)
        }
        CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => {
            Err(WakeToolRefusal::CentralBusy)
        }
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::UnknownCall
            | LinkCallRefusal::WrongTarget
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::AuthorityLapsed { .. }
            | LinkCallRefusal::CentralFault,
        )
        | CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame | CallNotReached::Ended(_)) => {
            Err(WakeToolRefusal::TransportUnavailable)
        }
        CentralWorkOutcome::RefusedByLink(_) => Err(WakeToolRefusal::NoCentralLink),
        CentralWorkOutcome::AnswerLost(_) => Err(WakeToolRefusal::AnswerLost(lost)),
    }
}

#[cfg(test)]
#[path = "wake_tool_port_test.rs"]
mod tests;
