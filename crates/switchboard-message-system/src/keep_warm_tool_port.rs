#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes prompt-cache keep-warm operations over the enrolled Mac's work link.
use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    keep_warm_rpc::{
        CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmCallRequest,
        KeepWarmCommandReply, KeepWarmCommandRpc, KeepWarmOperation, KeepWarmResult,
        KeepWarmScopeWire,
    },
};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::keep_warm_tools::{
    AdmittedLocalSession, KeepWarmCoordinationPort, KeepWarmOperationFuture, KeepWarmRequest,
    KeepWarmScopeInput, KeepWarmToolRefusal,
};

use crate::wake_tool_port::LocalSessionProofProvider;
use crate::{
    CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort, RegisteredWorkLink,
    WorkLinkEnrollment,
};

/// Bounded strictly below the 30s collaboration client request timeout so the server
/// settles and returns `AnswerLost` before the client can time out.
const KEEP_WARM_COMMAND_BUDGET: Duration = Duration::from_secs(20);

/// Describes one committed local keep-warm mutation so idle warm observers only refresh
/// matching sessions instead of fanning out globally.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmChangeNotice {
    pub scope: KeepWarmScopeWire,
    pub harness: HarnessKind,
}

/// Callback notified on this Mac whenever a local keep-warm mutation commits.
pub type KeepWarmChangeHook = Arc<dyn Fn(&KeepWarmChangeNotice) + Send + Sync>;

/// Coordinates authenticated MCP/CLI keep-warm calls on the enrolled Mac's work link.
#[derive(Clone)]
pub struct KeepWarmCoordinator {
    link: CentralWorkPort,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    clock: Arc<dyn RuntimeClock>,
    on_policy_changed: Option<KeepWarmChangeHook>,
}

impl KeepWarmCoordinator {
    #[must_use]
    pub fn new(
        link: CentralWorkPort,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            link,
            proof_provider,
            clock,
            on_policy_changed: None,
        }
    }

    #[must_use]
    pub fn with_change_hook(mut self, hook: KeepWarmChangeHook) -> Self {
        self.on_policy_changed = Some(hook);
        self
    }

    /// Resolves the effective policy for one registered session using a pinned `RegisteredWorkLink`.
    pub async fn resolve_for_session_on(
        &self,
        registered: &RegisteredWorkLink,
        session_id: CentralSessionId,
        budget: Duration,
    ) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
        resolve_for_session_with_link(
            &self.link,
            self.clock.as_ref(),
            registered,
            session_id,
            budget,
        )
        .await
    }
}

/// Hook-free runtime lookup client used by the Mac's prompt-cache warm observer.
/// Holds no change hook, preventing reference cycles with warm observers.
#[derive(Clone)]
pub struct KeepWarmRuntimePolicyClient {
    link: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
}

impl KeepWarmRuntimePolicyClient {
    #[must_use]
    pub fn new(link: CentralWorkPort, clock: Arc<dyn RuntimeClock>) -> Self {
        Self { link, clock }
    }

    #[must_use]
    pub fn registered_link(&self) -> Option<RegisteredWorkLink> {
        self.link.registered_link().ok()
    }

    pub async fn resolve_for_session_on(
        &self,
        registered: &RegisteredWorkLink,
        session_id: CentralSessionId,
        budget: Duration,
    ) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
        resolve_for_session_with_link(
            &self.link,
            self.clock.as_ref(),
            registered,
            session_id,
            budget,
        )
        .await
    }
}

async fn resolve_for_session_with_link(
    link: &CentralWorkPort,
    clock: &dyn RuntimeClock,
    registered: &RegisteredWorkLink,
    session_id: CentralSessionId,
    budget: Duration,
) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
    let deadline = clock.monotonic_now().after(budget);
    let outcome = link
        .call_on::<KeepWarmCommandRpc>(
            registered,
            registered.enrollment().organization_id.clone(),
            KeepWarmCallRequest::ResolveForRegisteredSession { session_id },
            deadline,
        )
        .await;
    match keep_warm_reply(outcome, false)? {
        KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective { effective },
        } => {
            let enrollment = registered.enrollment();
            if effective.subject.organization_id != enrollment.organization_id
                || effective.subject.machine_id != enrollment.machine_id
            {
                return Err(KeepWarmToolRefusal::UnexpectedReply {});
            }
            Ok(effective)
        }
        KeepWarmResult::Answered { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
        KeepWarmResult::Refused { code, message } => {
            Err(KeepWarmToolRefusal::CentralRefused { code, message })
        }
    }
}

impl KeepWarmCoordinationPort for KeepWarmCoordinator {
    fn check_available(&self) -> Result<(), KeepWarmToolRefusal> {
        self.link
            .is_connected()
            .then_some(())
            .ok_or(KeepWarmToolRefusal::NoCentralLink {})
    }

    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer> {
        Box::pin(async move {
            let registered = self
                .link
                .registered_link()
                .map_err(|_| KeepWarmToolRefusal::NoCentralLink {})?;
            let proof = self
                .proof_provider
                .proof_for(caller)
                .await
                .map_err(|_| KeepWarmToolRefusal::TransportUnavailable {})?
                .ok_or(KeepWarmToolRefusal::SessionProofRequired {})?;
            let enrollment = registered.enrollment();
            if proof.organization_id != enrollment.organization_id {
                return Err(KeepWarmToolRefusal::SessionProofRequired {});
            }
            let is_write = request.is_write();
            let change_notice = match &request {
                KeepWarmRequest::Set { scope, harness, .. }
                | KeepWarmRequest::Clear { scope, harness } => Some(KeepWarmChangeNotice {
                    scope: resolve_scope(scope.clone(), enrollment),
                    harness: harness.clone(),
                }),
                KeepWarmRequest::List { .. } | KeepWarmRequest::ResolveEffective { .. } => None,
            };
            let operation = resolve_operation(request, enrollment);
            let deadline = self.clock.monotonic_now().after(KEEP_WARM_COMMAND_BUDGET);
            let outcome = self
                .link
                .call_on::<KeepWarmCommandRpc>(
                    &registered,
                    enrollment.organization_id.clone(),
                    KeepWarmCallRequest::Session {
                        session_id: proof.central_session_id,
                        secret: proof.secret,
                        operation,
                    },
                    deadline,
                )
                .await;
            match keep_warm_reply(outcome, is_write) {
                Ok(KeepWarmResult::Answered { answer }) => {
                    if let KeepWarmAnswer::Effective { ref effective } = answer
                        && effective.subject.organization_id != enrollment.organization_id
                    {
                        return Err(KeepWarmToolRefusal::UnexpectedReply {});
                    }
                    if matches!(
                        answer,
                        KeepWarmAnswer::Set { .. } | KeepWarmAnswer::Cleared { cleared: true }
                    ) && let (Some(hook), Some(notice)) =
                        (&self.on_policy_changed, change_notice)
                    {
                        hook(&notice);
                    }
                    Ok(answer)
                }
                Ok(KeepWarmResult::Refused { code, message }) => {
                    Err(KeepWarmToolRefusal::CentralRefused { code, message })
                }
                Err(
                    refusal @ KeepWarmToolRefusal::AnswerLost {
                        operation_may_have_committed: true,
                    },
                ) => {
                    // Fail closed locally when a mutation may have committed on Central.
                    if let (Some(hook), Some(notice)) = (&self.on_policy_changed, change_notice) {
                        hook(&notice);
                    }
                    Err(refusal)
                }
                Err(refusal) => Err(refusal),
            }
        })
    }
}

fn resolve_scope(target: KeepWarmScopeInput, enrollment: &WorkLinkEnrollment) -> KeepWarmScopeWire {
    match target {
        KeepWarmScopeInput::Org { id } => KeepWarmScopeWire::Org {
            id: id.unwrap_or_else(|| enrollment.organization_id.clone()),
        },
        KeepWarmScopeInput::Workspace { id } => KeepWarmScopeWire::Workspace { id },
        KeepWarmScopeInput::Machine { id } => KeepWarmScopeWire::Machine {
            id: id.unwrap_or_else(|| enrollment.machine_id.clone()),
        },
        KeepWarmScopeInput::Session { id } => KeepWarmScopeWire::Session { id },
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
        KeepWarmRequest::ResolveEffective { session_id } => {
            KeepWarmOperation::ResolveEffective { session_id }
        }
    }
}

fn keep_warm_reply(
    outcome: CentralWorkOutcome<KeepWarmCommandReply>,
    operation_may_have_committed: bool,
) -> Result<KeepWarmResult, KeepWarmToolRefusal> {
    match outcome {
        CentralWorkOutcome::Answered(reply) => Ok(reply.result),
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted) => {
            Err(KeepWarmToolRefusal::SessionProofRequired {})
        }
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::AuthorityLapsed { .. })
        | CentralWorkOutcome::RefusedByLink(_) => Err(KeepWarmToolRefusal::NoCentralLink {}),
        CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame)
        | CentralWorkOutcome::AnswerLost(CallEnding::InvalidFrame) => {
            Err(KeepWarmToolRefusal::UnexpectedReply {})
        }
        CentralWorkOutcome::NotReached(_)
        | CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::UnknownCall
            | LinkCallRefusal::WrongTarget
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::CentralFault,
        ) => Err(KeepWarmToolRefusal::TransportUnavailable {}),
        CentralWorkOutcome::AnswerLost(
            CallEnding::Deadline
            | CallEnding::WriterWindowElapsed
            | CallEnding::CarrierClosed(_)
            | CallEnding::TransportLost
            | CallEnding::EnrollmentEnded(_)
            | CallEnding::DeliveryConsumerStalled
            | CallEnding::SettingsChanged
            | CallEnding::Shutdown
            | CallEnding::DriverDropped
            | CallEnding::CallerCancelled,
        ) => Err(KeepWarmToolRefusal::AnswerLost {
            operation_may_have_committed,
        }),
    }
}
