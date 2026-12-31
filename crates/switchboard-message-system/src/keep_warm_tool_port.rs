#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes prompt-cache keep-warm operations over the enrolled Mac's work link.
use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    keep_warm_rpc::{
        CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmCallRequest,
        KeepWarmCommandReply, KeepWarmCommandRpc, KeepWarmModelWire, KeepWarmOperation,
        KeepWarmPolicyWire, KeepWarmResult, KeepWarmScopeWire,
    },
};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::keep_warm_tools::{
    AdmittedLocalSession, KeepWarmCoordinationPort, KeepWarmRequest, KeepWarmScopeInput,
};
pub use switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmOperationFuture, KeepWarmToolRefusal,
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

/// Names the model a local session runs, when the Router has seen it confirmed.
pub type KeepWarmSessionModelSource =
    Arc<dyn Fn(&AdmittedLocalSession) -> Option<KeepWarmModelWire> + Send + Sync>;

/// Resolve the target on the caller's machine without opening its secret.
pub trait LocalToCentralSessionLookup: Send + Sync {
    fn central_id<'a>(
        &'a self,
        address: &'a workspace_ids::SessionRef,
        link: &'a RegisteredWorkLink,
    ) -> KeepWarmOperationFuture<'a, Option<CentralSessionId>>;
}

/// Coordinates authenticated MCP/CLI keep-warm calls on the enrolled Mac's work link.
#[derive(Clone)]
pub struct KeepWarmCoordinator {
    link: CentralWorkPort,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    clock: Arc<dyn RuntimeClock>,
    on_policy_changed: Option<KeepWarmChangeHook>,
    lookup: Option<Arc<dyn LocalToCentralSessionLookup>>,
    session_model: Option<KeepWarmSessionModelSource>,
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
            session_model: None,
            lookup: None,
        }
    }

    #[must_use]
    pub fn with_session_lookup(mut self, lookup: Arc<dyn LocalToCentralSessionLookup>) -> Self {
        self.lookup = Some(lookup);
        self
    }
    #[must_use]
    pub fn with_change_hook(mut self, hook: KeepWarmChangeHook) -> Self {
        self.on_policy_changed = Some(hook);
        self
    }

    /// A self-toggle that names no model is sent for the model this source
    /// reports the caller runs, so Central answers with the policy the
    /// caller's own warm lookup resolves.
    #[must_use]
    pub fn with_session_model_source(mut self, source: KeepWarmSessionModelSource) -> Self {
        self.session_model = Some(source);
        self
    }

    /// Resolves the effective policy for one registered session using a pinned `RegisteredWorkLink`.
    pub async fn resolve_for_session_on(
        &self,
        registered: &RegisteredWorkLink,
        session_id: CentralSessionId,
        model: Option<KeepWarmModelWire>,
        budget: Duration,
    ) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
        resolve_for_session_with_link(&self.link, registered, (session_id, model), budget).await
    }
}

/// Hook-free runtime lookup client used by the Mac's prompt-cache warm observer.
/// Holds no change hook, preventing reference cycles with warm observers.
#[derive(Clone)]
pub struct KeepWarmRuntimePolicyClient {
    link: CentralWorkPort,
}

impl KeepWarmRuntimePolicyClient {
    #[must_use]
    pub fn new(link: CentralWorkPort) -> Self {
        Self { link }
    }

    /// Use one registered link for the local lookup and Central reply. A missing
    /// answer leaves the terminal policy unknown, even if the old link was replaced.
    pub async fn resolve_terminal_claude_policy(
        &self,
        lookup: &dyn LocalToCentralSessionLookup,
        session: &str,
        budget: Duration,
    ) -> Option<KeepWarmPolicyWire> {
        let link = self.registered_link()?;
        let address = workspace_ids::SessionRef {
            machine_id: link.enrollment().machine_id.clone(),
            session_id: session.to_owned().try_into().ok()?,
        };
        let id = lookup.central_id(&address, &link).await.ok()??;
        let effective = self
            .resolve_for_session_on(&link, id.clone(), None, budget)
            .await
            .ok()?;
        (effective.subject.harness == HarnessKind::Claude
            && effective.subject.session_id == id
            && self.registered_link().as_ref() == Some(&link))
        .then_some(effective.policy)
    }

    /// One stream per unresolved lookup. Poll again only after another failure.
    /// Dropping the stream on settlement or session exit withdraws its slot.
    pub fn owed_policy_wakes(&self) -> Option<futures_util::stream::BoxStream<'static, ()>> {
        let lane = self.link.current_lane()?;
        let slot = lane.owed_work_slot();
        Some(Box::pin(futures_util::stream::unfold(
            (lane, slot),
            |(lane, slot)| async move {
                slot.after_fast_retries((), lane.call_deadline(Duration::ZERO)?);
                slot.wait_due().await;
                Some(((), (lane, slot)))
            },
        )))
    }

    /// Terminal sessions may be seen before their first admission.
    pub fn terminal_changes(&self) -> futures_util::stream::BoxStream<'static, ()> {
        use futures_util::StreamExt as _;
        let admissions = futures_util::stream::unfold(
            self.link.changes.session_admission_changes(),
            |mut changes| async move {
                changes.changed().await.ok()?;
                Some(((), changes))
            },
        );
        Box::pin(futures_util::stream::select(
            self.changes().map(|_| ()),
            admissions,
        ))
    }

    pub fn changes(&self) -> futures_util::stream::BoxStream<'static, crate::KeepWarmInvalidation> {
        let mut registrations = self.link.subscribe_registered_link();
        registrations.skip_current();
        let pushes = self.link.keep_warm_changes();
        Box::pin(futures_util::stream::unfold(
            (registrations, pushes),
            |(mut registrations, mut pushes)| async move {
                let change = tokio::select! {
                    permit = registrations.next_reconnect() => {
                        permit?;
                        crate::KeepWarmInvalidation::default()
                    }
                    change = pushes.changed() => change?,
                };
                Some((change, (registrations, pushes)))
            },
        ))
    }

    #[must_use]
    pub fn registered_link(&self) -> Option<RegisteredWorkLink> {
        self.link.registered_link().ok()
    }

    /// Reads the persisted active local enrollment backing this message unit, even while the
    /// live Central work link is disconnected.
    pub async fn current_local_enrollment(&self) -> Option<WorkLinkEnrollment> {
        self.link.current_local_enrollment().await
    }

    /// Resolves the effective policy for one registered session, naming the
    /// model it runs when the Host knows it.
    pub async fn resolve_for_session_on(
        &self,
        registered: &RegisteredWorkLink,
        session_id: CentralSessionId,
        model: Option<KeepWarmModelWire>,
        budget: Duration,
    ) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
        resolve_for_session_with_link(&self.link, registered, (session_id, model), budget).await
    }
}

async fn resolve_for_session_with_link(
    link: &CentralWorkPort,
    registered: &RegisteredWorkLink,
    (session_id, model): (CentralSessionId, Option<KeepWarmModelWire>),
    budget: Duration,
) -> Result<EffectiveKeepWarmView, KeepWarmToolRefusal> {
    let outcome = link
        .call_on_with_budget::<KeepWarmCommandRpc>(
            registered,
            registered.enrollment().organization_id.clone(),
            KeepWarmCallRequest::ResolveForRegisteredSession { session_id, model },
            budget,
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
            let request = match request {
                KeepWarmRequest::SetSessionToggle {
                    enabled,
                    model: None,
                } => KeepWarmRequest::SetSessionToggle {
                    enabled,
                    model: self
                        .session_model
                        .as_ref()
                        .and_then(|source| source(caller)),
                },
                other @ (KeepWarmRequest::Set { .. }
                | KeepWarmRequest::Clear { .. }
                | KeepWarmRequest::List { .. }
                | KeepWarmRequest::ResolveEffective { .. }
                | KeepWarmRequest::SetSessionToggle { .. }) => other,
            };
            let is_write = request.is_write();
            let change_notices = match &request {
                KeepWarmRequest::Set { scope, harness, .. }
                | KeepWarmRequest::Clear { scope, harness, .. } => vec![KeepWarmChangeNotice {
                    scope: resolve_scope(scope.clone(), enrollment),
                    harness: harness.clone(),
                }],
                // The caller's own toggle reaches only its own session, whatever its harness.
                KeepWarmRequest::SetSessionToggle { .. } => [
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::Cursor,
                    HarnessKind::Antigravity,
                ]
                .into_iter()
                .map(|harness| KeepWarmChangeNotice {
                    scope: KeepWarmScopeWire::Session {
                        id: proof.central_session_id.clone(),
                    },
                    harness,
                })
                .collect(),
                KeepWarmRequest::List { .. } | KeepWarmRequest::ResolveEffective { .. } => {
                    Vec::new()
                }
            };
            let operation = resolve_operation(request, &registered, self.lookup.as_deref()).await?;
            let deadline = self.clock.monotonic_now().after(KEEP_WARM_COMMAND_BUDGET);
            // RAII drop guard: if the caller's future is dropped mid-await (for example
            // when an MCP client disconnects after the write was dispatched to Central),
            // Drop still invalidates affected local warm cells so stale policy cannot persist.
            let mut drop_guard = WriteInvalidationGuard {
                hook: self.on_policy_changed.as_ref(),
                notices: change_notices,
                armed: is_write,
            };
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
            let not_reached = matches!(
                outcome,
                CentralWorkOutcome::NotReached(_)
                    | CentralWorkOutcome::RefusedByLink(_)
                    | CentralWorkOutcome::RefusedByCentral(_)
            );
            match keep_warm_reply(outcome, is_write) {
                Ok(KeepWarmResult::Answered { answer }) => {
                    if let KeepWarmAnswer::Effective { ref effective }
                    | KeepWarmAnswer::SessionToggle { ref effective, .. } = answer
                        && effective.subject.organization_id != enrollment.organization_id
                    {
                        drop_guard.fire_now();
                        return Err(KeepWarmToolRefusal::UnexpectedReply {});
                    }
                    if matches!(
                        answer,
                        KeepWarmAnswer::Set { .. }
                            | KeepWarmAnswer::Cleared { cleared: true }
                            | KeepWarmAnswer::SessionToggle { .. }
                    ) {
                        drop_guard.fire_now();
                    } else {
                        drop_guard.disarm();
                    }
                    Ok(answer)
                }
                Ok(KeepWarmResult::Refused { code, message }) => {
                    drop_guard.disarm();
                    Err(KeepWarmToolRefusal::CentralRefused { code, message })
                }
                Err(
                    refusal @ KeepWarmToolRefusal::AnswerLost {
                        operation_may_have_committed: true,
                    },
                ) => {
                    drop_guard.fire_now();
                    Err(refusal)
                }
                Err(refusal) => {
                    if not_reached {
                        drop_guard.disarm();
                    }
                    Err(refusal)
                }
            }
        })
    }
}

struct WriteInvalidationGuard<'a> {
    hook: Option<&'a KeepWarmChangeHook>,
    notices: Vec<KeepWarmChangeNotice>,
    armed: bool,
}

impl WriteInvalidationGuard<'_> {
    fn disarm(&mut self) {
        self.armed = false;
    }

    fn fire_now(&mut self) {
        if self.armed {
            self.armed = false;
            if let Some(hook) = self.hook {
                for notice in &self.notices {
                    hook(notice);
                }
            }
        }
    }
}

impl Drop for WriteInvalidationGuard<'_> {
    fn drop(&mut self) {
        self.fire_now();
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

async fn resolve_operation(
    request: KeepWarmRequest,
    registered: &RegisteredWorkLink,
    lookup: Option<&dyn LocalToCentralSessionLookup>,
) -> Result<KeepWarmOperation, KeepWarmToolRefusal> {
    let enrollment = registered.enrollment();
    Ok(match request {
        KeepWarmRequest::Set {
            scope,
            harness,
            model,
            policy,
        } => KeepWarmOperation::Set {
            scope: resolve_scope(scope, enrollment),
            harness,
            model,
            policy,
        },
        KeepWarmRequest::Clear {
            scope,
            harness,
            model,
        } => KeepWarmOperation::Clear {
            scope: resolve_scope(scope, enrollment),
            harness,
            model,
        },
        KeepWarmRequest::List { after, limit } => KeepWarmOperation::List { after, limit },
        KeepWarmRequest::ResolveEffective { session_id, model } => {
            let address = workspace_ids::SessionRef {
                machine_id: enrollment.machine_id.clone(),
                session_id,
            };
            let local = match lookup {
                Some(owner) => owner.central_id(&address, registered).await?,
                None => None,
            };
            let session_id = local
                .or_else(|| address.session_id.as_str().parse().ok())
                .ok_or_else(|| KeepWarmToolRefusal::InvalidArguments {
                    detail: format!(
                        "Unknown or unregistered local session {:?}",
                        address.session_id.as_str()
                    ),
                })?;
            KeepWarmOperation::ResolveEffective { session_id, model }
        }
        KeepWarmRequest::SetSessionToggle { enabled, model } => {
            KeepWarmOperation::SetSessionToggle { enabled, model }
        }
    })
}

fn keep_warm_reply(
    outcome: CentralWorkOutcome<KeepWarmCommandReply>,
    operation_may_have_committed: bool,
) -> Result<KeepWarmResult, KeepWarmToolRefusal> {
    match outcome {
        CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline) => {
            Err(KeepWarmToolRefusal::WaitLineDeadline {})
        }
        CentralWorkOutcome::RefusedByLink(reason)
            if reason.status == crate::CentralWorkRefusalStatus::LinkChanged =>
        {
            Err(KeepWarmToolRefusal::LinkChanged {})
        }
        CentralWorkOutcome::RefusedByLink(reason)
            if reason.status == crate::CentralWorkRefusalStatus::RunRetired =>
        {
            Err(KeepWarmToolRefusal::RunRetired {})
        }
        CentralWorkOutcome::Answered(reply) => Ok(reply.result),
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted) => {
            Err(KeepWarmToolRefusal::SessionProofRequired {})
        }
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::AuthorityLapsed { .. })
        | CentralWorkOutcome::RefusedByLink(_) => Err(KeepWarmToolRefusal::NoCentralLink {}),
        CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => {
            Err(KeepWarmToolRefusal::CentralBusy {})
        }
        CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame)
        | CentralWorkOutcome::AnswerLost(CallEnding::InvalidFrame) => {
            Err(KeepWarmToolRefusal::UnexpectedReply {})
        }
        CentralWorkOutcome::NotReached(CallNotReached::Ended(_))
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

#[cfg(test)]
#[path = "keep_warm_tool_port_test.rs"]
mod tests;
