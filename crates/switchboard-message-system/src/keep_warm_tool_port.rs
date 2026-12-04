#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes D99 keep-warm operations over the enrolled Mac's work link.
use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    keep_warm_rpc::{
        EffectiveKeepWarmView, KeepWarmAnswer, KeepWarmCommandReply, KeepWarmCommandRpc,
        KeepWarmOperation, KeepWarmResult, KeepWarmScopeWire, KeepWarmSubjectWire,
    },
};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmCoordinationPort, KeepWarmOperationFuture, KeepWarmRequest, KeepWarmScopeTarget,
    KeepWarmToolRefusal,
};

use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort, WorkLinkEnrollment};

const KEEP_WARM_COMMAND_BUDGET: Duration = Duration::from_secs(30);

/// Callback notified on this Mac whenever a local keep-warm mutation commits.
pub type KeepWarmChangeHook = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct KeepWarmCoordinator {
    link: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    on_policy_changed: Option<KeepWarmChangeHook>,
}

impl KeepWarmCoordinator {
    #[must_use]
    pub fn new(link: CentralWorkPort, clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            link,
            clock,
            on_policy_changed: None,
        }
    }

    #[must_use]
    pub fn with_change_hook(mut self, hook: KeepWarmChangeHook) -> Self {
        self.on_policy_changed = Some(hook);
        self
    }

    /// Resolves the effective D99 policy for one session subject using the enrolled link.
    pub async fn resolve_effective(
        &self,
        subject: KeepWarmSubjectWire,
        budget: Duration,
    ) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
        let registered = self
            .link
            .registered_link()
            .map_err(|_| KeepWarmToolRefusal::NoCentralLink {})?;
        let deadline = self.clock.monotonic_now().after(budget);
        let outcome = self
            .link
            .call::<KeepWarmCommandRpc>(
                registered.enrollment().organization_id.clone(),
                KeepWarmOperation::ResolveEffective { subject },
                deadline,
            )
            .await;
        match keep_warm_reply(outcome)? {
            KeepWarmResult::Answered {
                answer: KeepWarmAnswer::Effective { effective },
            } => Ok(effective),
            KeepWarmResult::Answered { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
            KeepWarmResult::Refused { code, message } => {
                Err(KeepWarmToolRefusal::CentralRefused { code, message })
            }
        }
    }
}

impl KeepWarmCoordinationPort for KeepWarmCoordinator {
    fn run<'call>(
        &'call self,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer> {
        Box::pin(async move {
            let registered = self
                .link
                .registered_link()
                .map_err(|_| KeepWarmToolRefusal::NoCentralLink {})?;
            let enrollment = registered.enrollment();
            let operation = resolve_operation(request, enrollment);
            let deadline = self.clock.monotonic_now().after(KEEP_WARM_COMMAND_BUDGET);
            let outcome = self
                .link
                .call::<KeepWarmCommandRpc>(enrollment.organization_id.clone(), operation, deadline)
                .await;
            match keep_warm_reply(outcome)? {
                KeepWarmResult::Answered { answer } => {
                    if matches!(
                        answer,
                        KeepWarmAnswer::Set { .. } | KeepWarmAnswer::Cleared { cleared: true }
                    ) && let Some(hook) = &self.on_policy_changed
                    {
                        hook();
                    }
                    Ok(answer)
                }
                KeepWarmResult::Refused { code, message } => {
                    Err(KeepWarmToolRefusal::CentralRefused { code, message })
                }
            }
        })
    }
}

fn resolve_scope(
    target: KeepWarmScopeTarget,
    enrollment: &WorkLinkEnrollment,
) -> KeepWarmScopeWire {
    match target {
        KeepWarmScopeTarget::Org(id) => KeepWarmScopeWire::Org {
            id: id.unwrap_or_else(|| enrollment.organization_id.clone()),
        },
        KeepWarmScopeTarget::Workspace(id) => KeepWarmScopeWire::Workspace { id },
        KeepWarmScopeTarget::Machine(id) => KeepWarmScopeWire::Machine {
            id: id.unwrap_or_else(|| enrollment.machine_id.clone()),
        },
        KeepWarmScopeTarget::Session(id) => KeepWarmScopeWire::Session { id },
    }
}

fn resolve_operation(
    request: KeepWarmRequest,
    enrollment: &WorkLinkEnrollment,
) -> KeepWarmOperation {
    match request {
        KeepWarmRequest::Set {
            scope,
            harness,
            policy,
        } => KeepWarmOperation::Set {
            scope: resolve_scope(scope, enrollment),
            harness,
            policy,
        },
        KeepWarmRequest::Clear { scope, harness } => KeepWarmOperation::Clear {
            scope: resolve_scope(scope, enrollment),
            harness,
        },
        KeepWarmRequest::List { after, limit } => KeepWarmOperation::List { after, limit },
        KeepWarmRequest::ResolveEffective {
            organization,
            workspace,
            machine,
            session,
            harness,
        } => KeepWarmOperation::ResolveEffective {
            subject: KeepWarmSubjectWire {
                organization: organization.unwrap_or_else(|| enrollment.organization_id.clone()),
                workspace,
                machine: machine.unwrap_or_else(|| enrollment.machine_id.clone()),
                session,
                harness,
            },
        },
    }
}

fn keep_warm_reply(
    outcome: CentralWorkOutcome<KeepWarmCommandReply>,
) -> Result<KeepWarmResult, KeepWarmToolRefusal> {
    match outcome {
        CentralWorkOutcome::Answered(reply) => Ok(reply.result),
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::AuthorityLapsed { .. })
        | CentralWorkOutcome::RefusedByLink(_) => Err(KeepWarmToolRefusal::NoCentralLink {}),
        CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame)
        | CentralWorkOutcome::AnswerLost(CallEnding::InvalidFrame) => {
            Err(KeepWarmToolRefusal::UnexpectedReply {})
        }
        CentralWorkOutcome::AnswerLost(_) => Err(KeepWarmToolRefusal::AnswerLost {}),
        CentralWorkOutcome::NotReached(_)
        | CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::UnknownCall
            | LinkCallRefusal::WrongTarget
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::SessionProofNotAccepted
            | LinkCallRefusal::CentralFault,
        ) => Err(KeepWarmToolRefusal::TransportUnavailable {}),
    }
}
