use std::{io, sync::Arc, time::Duration};

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, ApprovalReadReply,
    ApprovalRequestId,
};
use central_link_protocol::{
    CorrelationId, LinkCallRefusal,
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult, DecidePersonApproval,
        ListOrganizationWorkspaces, ListPersonApprovals, OrganizationWorkspaceListEntry,
        PERSON_WORKSPACE_PAGE_LIMIT, PersonApprovalPageLimit, PersonWorkspacePageLimit,
        ReadPersonApproval, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use fleet_rpc::Envelope;
use reqwest::{Certificate, Client, ClientBuilder};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use state_machine_core::{StateMachine, TransitionError};
use workspace_ids::{CentralSessionId, RequestId, WorkspaceId};

use crate::{
    FleetCredentialStore, FleetLoginError, FleetTarget, PersonLinkError, clock_uuid,
    connection_machine::{
        CallAttempt, ConnectionEffect, ConnectionEvent, ConnectionMachine, ConnectionRefusal,
        ConnectionState, PersonCall, PersonReply,
    },
    fleet_login,
    person_socket::{PersonSocket, encode_call, receive_event, send_call},
    refresh_coordinator::RefreshCoordinator,
};

#[path = "person_link_client/person/automation_calls.rs"]
mod automation_calls;
mod bot_calls;
mod collaboration_calls;
mod engine_calls;
mod machine_calls;
mod membership_calls;
mod owner_decision_calls;
#[path = "person_link_client/sessions/session_control_calls.rs"]
mod session_control_calls;
mod session_create_calls;
mod session_list_calls;
mod socket_opening;
mod ticket_authority_subscription;
#[path = "person_link_client/person/work_log_calls.rs"]
mod work_log_calls;

pub use bot_calls::WorkspaceBotOutcome;
pub use collaboration_calls::WorkspaceCollaborationOutcome;
pub use membership_calls::{WorkspaceMembershipOutcome, write_operation_id};
pub use owner_decision_calls::OwnerDecisionOutcome;
pub use ticket_authority_subscription::{
    PersonTicketAuthoritySubscription, TicketAuthoritySubscriptionEnd,
};

const CALL_BUDGET: Duration = Duration::from_secs(30);

#[derive(Debug, Eq, PartialEq)]
pub enum ApprovalDecisionOutcome {
    Reply(ApprovalDecideReply),
    Refused {
        reason: LinkCallRefusal,
    },
    /// A submission may have reached Central. Retry with the same request, answer and operation ID.
    Unknown {
        operation_id: RequestId,
        cause: PersonLinkError,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("Decision was not sent: {0}")]
pub struct ApprovalNotSent(#[source] PersonLinkError);

/// One sequential person connection shared by directory and approval calls.
pub struct PersonLinkClient {
    target: Arc<FleetTarget>,
    store: Arc<dyn FleetCredentialStore>,
    clock: Arc<dyn RuntimeClock>,
    http: Client,
    refresh_coordinator: Arc<RefreshCoordinator>,
    connection: tokio::sync::Mutex<PersonConnection>,
}

#[derive(Default)]
struct PersonConnection {
    state: Option<ConnectionState>,
    socket: Option<PersonSocket>,
}

impl PersonLinkClient {
    pub fn new(
        target: FleetTarget,
        store: Arc<dyn FleetCredentialStore>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Self, PersonLinkError> {
        Self::build(target, store, clock, Client::builder())
    }

    /// Connect to an issuer whose TLS root is outside the system trust bundle.
    pub fn with_trusted_root(
        target: FleetTarget,
        store: Arc<dyn FleetCredentialStore>,
        clock: Arc<dyn RuntimeClock>,
        root: Certificate,
    ) -> Result<Self, PersonLinkError> {
        Self::build(
            target,
            store,
            clock,
            Client::builder().add_root_certificate(root),
        )
    }

    fn build(
        target: FleetTarget,
        store: Arc<dyn FleetCredentialStore>,
        clock: Arc<dyn RuntimeClock>,
        builder: ClientBuilder,
    ) -> Result<Self, PersonLinkError> {
        let http = builder
            .https_only(true)
            .http1_only()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| PersonLinkError::HttpClient)?;
        Ok(Self {
            target: Arc::new(target),
            store,
            clock,
            http,
            refresh_coordinator: Arc::new(RefreshCoordinator::new()),
            connection: tokio::sync::Mutex::default(),
        })
    }

    /// Refuses new login refreshes from now on and waits for the running one, with its
    /// Keychain calls, to end. `false` when one still runs at `deadline`.
    pub async fn drain_refreshes(&self, deadline: ClockInstant) -> bool {
        self.refresh_coordinator
            .drain(self.clock.as_ref(), deadline)
            .await
    }

    pub async fn login(
        &mut self,
        show_instructions: impl FnOnce(&crate::DeviceLoginInstructions) -> io::Result<()>,
    ) -> Result<(), FleetLoginError> {
        self.login_with_progress(|instructions, _| show_instructions(instructions), |_| {})
            .await
    }

    /// Report delays separately so a broken progress stream cannot discard an approved login.
    pub async fn login_with_progress(
        &mut self,
        show_instructions: impl FnOnce(&crate::DeviceLoginInstructions, Duration) -> io::Result<()>,
        progress: impl FnMut(crate::DeviceLoginProgress),
    ) -> Result<(), FleetLoginError> {
        *self.connection.get_mut() = PersonConnection::default();
        fleet_login::login(
            &self.http,
            &self.target,
            self.store.clone(),
            self.clock.as_ref(),
            show_instructions,
            progress,
        )
        .await
    }

    /// Every workspace the person may see, each with their own membership.
    pub async fn list_workspaces(
        &mut self,
    ) -> Result<Vec<OrganizationWorkspaceListEntry>, PersonLinkError> {
        let limit = PersonWorkspacePageLimit::try_from(PERSON_WORKSPACE_PAGE_LIMIT)
            .map_err(|_| PersonLinkError::WorkspaceCursor)?;
        let operation = self.mint_operation_id()?;
        let mut after = None;
        let mut rows = Vec::new();
        loop {
            let reply = self
                .call(PersonCall::ListWorkspaces(ListOrganizationWorkspaces {
                    operation_id: operation.clone(),
                    after: after.clone(),
                    limit,
                }))
                .await
                .map_err(CallFailure::read_error)?;
            let PersonReply::Workspaces(page) = reply else {
                return Err(PersonLinkError::Protocol);
            };
            rows.extend(page.workspaces);
            match page.next {
                Some(next)
                    if after
                        .as_ref()
                        .is_none_or(|previous: &WorkspaceId| &next > previous) =>
                {
                    after = Some(next);
                }
                Some(_) => return Err(PersonLinkError::WorkspaceCursor),
                None => return Ok(rows),
            }
        }
    }

    pub async fn create_workspace(
        &mut self,
        name: WorkspaceCreateName,
        description: WorkspaceCreateDescription,
    ) -> Result<CreateOrganizationWorkspaceResult, PersonLinkError> {
        let operation_id = self.mint_operation_id()?;
        let reply = self
            .call(PersonCall::CreateWorkspace(CreateOrganizationWorkspace {
                operation_id,
                name,
                description,
            }))
            .await
            .map_err(CallFailure::read_error)?;
        let PersonReply::WorkspaceCreated(result) = reply else {
            return Err(PersonLinkError::Protocol);
        };
        Ok(result)
    }

    pub async fn list_approvals(
        &mut self,
        filter: ApprovalListFilter,
    ) -> Result<ApprovalListReply, PersonLinkError> {
        self.list_session_approvals(filter, None).await
    }

    /// A short or empty page may still have a continuation after expiry.
    pub async fn list_approvals_page(
        &self,
        filter: ApprovalListFilter,
        cursor: Option<ApprovalRequestId>,
        session_id: Option<CentralSessionId>,
        limit: PersonApprovalPageLimit,
    ) -> Result<ApprovalListReply, PersonLinkError> {
        let reply = self
            .call(PersonCall::ListApprovals(ListPersonApprovals {
                filter,
                cursor,
                session_id,
                limit,
            }))
            .await
            .map_err(CallFailure::read_error)?;
        let PersonReply::Approvals(page) = reply else {
            return Err(PersonLinkError::Protocol);
        };
        Ok(page)
    }

    /// Every page of the person's approvals, only those `session_id` raised when given.
    pub async fn list_session_approvals(
        &mut self,
        filter: ApprovalListFilter,
        session_id: Option<CentralSessionId>,
    ) -> Result<ApprovalListReply, PersonLinkError> {
        let mut cursor = None;
        let mut approvals = Vec::new();
        loop {
            let ApprovalListReply::Page { items, next } = self
                .list_approvals_page(
                    filter,
                    cursor.clone(),
                    session_id.clone(),
                    PersonApprovalPageLimit::default(),
                )
                .await?;
            approvals.extend(items);
            match next {
                Some(next) if cursor.as_ref().is_none_or(|previous| &next < previous) => {
                    cursor = Some(next);
                }
                Some(_) => return Err(PersonLinkError::ApprovalCursor),
                None => {
                    return Ok(ApprovalListReply::Page {
                        items: approvals,
                        next: None,
                    });
                }
            }
        }
    }

    pub async fn read_approval(
        &mut self,
        request_id: ApprovalRequestId,
    ) -> Result<ApprovalReadReply, PersonLinkError> {
        let reply = self
            .call(PersonCall::ReadApproval(ReadPersonApproval { request_id }))
            .await
            .map_err(CallFailure::read_error)?;
        let PersonReply::Approval(reply) = reply else {
            return Err(PersonLinkError::Protocol);
        };
        Ok(*reply)
    }

    pub async fn decide_approval(
        &mut self,
        request_id: ApprovalRequestId,
        operation_id: RequestId,
        answer: Answer,
    ) -> Result<ApprovalDecisionOutcome, ApprovalNotSent> {
        match self
            .call(PersonCall::DecideApproval(DecidePersonApproval {
                request_id,
                operation_id: operation_id.clone(),
                answer,
            }))
            .await
        {
            Ok(PersonReply::Decision(reply)) => Ok(ApprovalDecisionOutcome::Reply(reply)),
            Ok(_) => Ok(ApprovalDecisionOutcome::Unknown {
                operation_id,
                cause: PersonLinkError::Protocol,
            }),
            Err(CallFailure::AfterFirstWrite(PersonLinkError::CallRefused(reason))) => {
                Ok(ApprovalDecisionOutcome::Refused { reason })
            }
            Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(reason))) => {
                // The refusal answers the replay. The prior attempt still has no answer.
                Ok(ApprovalDecisionOutcome::Unknown {
                    operation_id,
                    cause: PersonLinkError::ReplayRefused(reason),
                })
            }
            Err(CallFailure::AfterFirstWrite(cause) | CallFailure::AfterReplay(cause)) => {
                Ok(ApprovalDecisionOutcome::Unknown {
                    operation_id,
                    cause,
                })
            }
            Err(CallFailure::BeforeWrite(cause)) => Err(ApprovalNotSent(cause)),
        }
    }

    async fn call(&self, body: PersonCall) -> Result<PersonReply, CallFailure> {
        self.call_with_progress(body)
            .await
            .map(|answered| answered.reply)
    }

    /// The reply together with how many times the call was written: a reply
    /// to a replay answers only that replay, not the attempt before it.
    async fn call_with_progress(&self, body: PersonCall) -> Result<Answered, CallFailure> {
        // A lost mutation needs reconciliation. Replaying Close could undo a later Reopen.
        let reconcile_on_disconnect = matches!(
            &body,
            PersonCall::CloseSession(_)
                | PersonCall::ReopenSession(_)
                | PersonCall::DeleteWorkLogText(_)
                | PersonCall::DisableSchedule(_)
                | PersonCall::ManageSchedule(central_link_protocol::person_link_rpc::PersonScheduleManagement::UpdateTiming{..}|central_link_protocol::person_link_rpc::PersonScheduleManagement::Import{..})
                | PersonCall::EnableSchedule(_)
                | PersonCall::RetryWakeDelivery(_)
                | PersonCall::DiscardWakeDelivery(_)
        );
        let deadline = self.clock.monotonic_now().after(CALL_BUDGET);
        let call = Envelope {
            target: self.target.organization().clone(),
            body,
        };
        // Shared page reads still own the connection exclusively for one exchange.
        let mut connection = timeout_at(self.clock.as_ref(), deadline, self.connection.lock())
            .await
            .map_err(|_| CallFailure::BeforeWrite(PersonLinkError::Deadline))?;
        let (mut state, mut effect) = match &connection.state {
            None => ConnectionMachine::begin(call),
            Some(state) => step(
                state,
                ConnectionEvent::Call(CallAttempt {
                    call,
                    correlation: self.mint_correlation(),
                }),
            )?,
        };
        // The in-flight future owns the socket so cancellation also drops the pending call.
        connection.state = None;
        let mut socket = connection.socket.take();
        let mut write_progress = WriteProgress::Unwritten;
        let mut write_error = None;
        loop {
            let event = match effect {
                ConnectionEffect::Upgrade => match self.open_socket(deadline).await {
                    Ok(opened) => {
                        socket = Some(opened);
                        ConnectionEvent::Upgraded(self.mint_correlation())
                    }
                    Err(error) => ConnectionEvent::Failed(error),
                },
                ConnectionEffect::Send(attempt) => {
                    let active = socket.as_mut().ok_or_else(|| {
                        CallFailure::from_progress(PersonLinkError::ConnectionState, write_progress)
                    })?;
                    let (event, error) = self
                        .send_attempt(active, attempt, deadline, &mut write_progress)
                        .await;
                    write_error = error;
                    event
                }
                ConnectionEffect::Receive => {
                    let active = socket.as_mut().ok_or_else(|| {
                        CallFailure::from_progress(PersonLinkError::ConnectionState, write_progress)
                    })?;
                    self.wait_for_call_event(active, deadline, write_error.clone())
                        .await
                }
                ConnectionEffect::RetireSocket => {
                    drop(socket.take());
                    ConnectionEvent::SocketRetired
                }
                ConnectionEffect::Finish(answer) => {
                    if matches!(state, ConnectionState::Connected(None)) {
                        connection.socket = socket;
                    }
                    connection.state = Some(state);
                    return answer
                        .map(|reply| Answered {
                            reply,
                            write_progress,
                        })
                        .map_err(|error| CallFailure::from_progress(error, write_progress));
                }
            };
            if reconcile_on_disconnect && matches!(&event, ConnectionEvent::LifetimeClosed) {
                return Err(CallFailure::from_progress(
                    PersonLinkError::Socket,
                    write_progress,
                ));
            }
            match ConnectionMachine::transition(&state, event) {
                Ok(transition) => {
                    (state, effect) = take_effect(transition)
                        .map_err(|error| CallFailure::from_progress(error, write_progress))?;
                }
                Err(TransitionError::Stale) => effect = ConnectionEffect::Receive,
                Err(error) => {
                    return Err(CallFailure::from_progress(
                        transition_error(error),
                        write_progress,
                    ));
                }
            }
        }
    }

    async fn send_attempt(
        &self,
        socket: &mut PersonSocket,
        attempt: CallAttempt,
        deadline: ClockInstant,
        write_progress: &mut WriteProgress,
    ) -> (ConnectionEvent, Option<PersonLinkError>) {
        let text = match encode_call(attempt) {
            Ok(text) => text,
            Err(error) => return (ConnectionEvent::Failed(error), None),
        };
        let write = async {
            write_progress.begin_attempt();
            send_call(socket, text).await
        };
        let write_error = match timeout_at(self.clock.as_ref(), deadline, write).await {
            Ok(outcome) => outcome.err(),
            Err(_) => return (ConnectionEvent::Failed(PersonLinkError::Deadline), None),
        };
        // A reply or reconnect can cross a failed write. Keep its error as a fallback through stale replies.
        (
            self.wait_for_call_event(socket, deadline, write_error.clone())
                .await,
            write_error,
        )
    }

    async fn wait_for_call_event(
        &self,
        socket: &mut PersonSocket,
        deadline: ClockInstant,
        write_error: Option<PersonLinkError>,
    ) -> ConnectionEvent {
        if self.clock.monotonic_now() >= deadline {
            return ConnectionEvent::Failed(write_error.unwrap_or(PersonLinkError::Deadline));
        }
        match timeout_at(self.clock.as_ref(), deadline, receive_event(socket)).await {
            Ok(Ok(event)) => event,
            Ok(Err(error)) => ConnectionEvent::Failed(write_error.unwrap_or(error)),
            Err(_) => ConnectionEvent::Failed(write_error.unwrap_or(PersonLinkError::Deadline)),
        }
    }

    fn mint_operation_id(&self) -> Result<RequestId, PersonLinkError> {
        RequestId::try_from(clock_uuid(self.clock.now().unix_millis()).to_string())
            .map_err(|_| PersonLinkError::RequestId)
    }

    fn write_id(&self, supplied: Option<RequestId>) -> Result<RequestId, PersonLinkError> {
        supplied.map_or_else(|| self.mint_operation_id(), Ok)
    }

    fn mint_correlation(&self) -> CorrelationId {
        central_link_protocol::FreshCorrelationId::mint_at(self.clock.now().unix_millis())
            .wire_id()
            .clone()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WriteProgress {
    Unwritten,
    FirstAttempt,
    Replay,
}

/// A reply and the write history of the call it answers.
struct Answered {
    reply: PersonReply,
    write_progress: WriteProgress,
}

impl WriteProgress {
    fn begin_attempt(&mut self) {
        *self = match self {
            Self::Unwritten => Self::FirstAttempt,
            Self::FirstAttempt | Self::Replay => Self::Replay,
        };
    }
}

enum CallFailure {
    BeforeWrite(PersonLinkError),
    AfterFirstWrite(PersonLinkError),
    AfterReplay(PersonLinkError),
}

impl CallFailure {
    fn from_progress(cause: PersonLinkError, progress: WriteProgress) -> Self {
        match progress {
            WriteProgress::Unwritten => Self::BeforeWrite(cause),
            WriteProgress::FirstAttempt => Self::AfterFirstWrite(cause),
            WriteProgress::Replay => Self::AfterReplay(cause),
        }
    }

    fn read_error(self) -> PersonLinkError {
        let cause = match self {
            Self::BeforeWrite(cause) | Self::AfterFirstWrite(cause) | Self::AfterReplay(cause) => {
                cause
            }
        };
        if matches!(cause, PersonLinkError::CallEncoding) {
            PersonLinkError::Protocol
        } else {
            cause
        }
    }
}

impl From<PersonLinkError> for CallFailure {
    fn from(error: PersonLinkError) -> Self {
        Self::BeforeWrite(error)
    }
}

#[cfg(test)]
#[path = "person_link_client_test.rs"]
mod tests;

#[cfg(test)]
#[path = "person_link_client_tls_matrix_test.rs"]
mod tls_matrix_tests;

fn step(
    state: &ConnectionState,
    event: ConnectionEvent,
) -> Result<(ConnectionState, ConnectionEffect), PersonLinkError> {
    take_effect(ConnectionMachine::transition(state, event).map_err(transition_error)?)
}

fn transition_error(error: TransitionError<ConnectionRefusal>) -> PersonLinkError {
    match error {
        TransitionError::Domain(ConnectionRefusal::AlreadyRefused(reason)) => reason,
        TransitionError::NotAllowed { .. } | TransitionError::Stale => {
            PersonLinkError::ConnectionState
        }
    }
}

fn take_effect(
    (state, effects): (ConnectionState, Vec<ConnectionEffect>),
) -> Result<(ConnectionState, ConnectionEffect), PersonLinkError> {
    Ok((
        state,
        effects
            .into_iter()
            .next()
            .ok_or(PersonLinkError::ConnectionState)?,
    ))
}
