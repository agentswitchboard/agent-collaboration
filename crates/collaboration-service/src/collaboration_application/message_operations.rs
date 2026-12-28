//! Local caller admission and direct-message operations.
use std::{future::Future, pin::Pin, sync::Arc};

use central_tool_port::MessageCallerRefusal;
use collaboration_protocol::UuidIdentity;
use router_clock::RuntimeClock;
use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, DirectMessageWrite, MachineId, MessageAddress, MessageOperationFuture,
    MessageSendOutcome, MessageToolRefusal, MessageUnitPort, MessageWriteStatus, PostText,
    RequestId, SessionId, SessionRef,
};
use switchboard_coordination_ports::message_tools::{MessageInboxPage, MessageInboxRead};

/// The W1 directory adapter reports what it knows about one exact session ID on this Mac.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageSessionPresence {
    KnownOnce,
    SessionClosed,
    UnknownSession,
    AmbiguousSession,
    CouldNotTell,
}

/// The composition owner supplies the W1 directory's exact local lookup to v0 admission.
pub trait MessageSessionDirectory: Send + Sync {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>>;
}

/// A closed caller's read permission cannot be used to submit a write.
pub struct AdmittedInboxReader(AdmittedLocalSession);

#[derive(Clone, Copy)]
enum AdmissionPurpose {
    ActiveCaller,
    InboxRead,
}

/// The local admission owner supplies the identity for message tools.
pub trait MessageCallerAdmission: Send + Sync {
    fn admit(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedLocalSession>;

    fn admit_inbox_reader(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedInboxReader> {
        Box::pin(async move { self.admit(reported).await.map(AdmittedInboxReader) })
    }
}

/// Composition builds this named v0 stub over the local Fleet identity and W1 directory.
pub struct V0MessageAdmission {
    machine_id: MachineId,
    directory: Arc<dyn MessageSessionDirectory>,
}

impl V0MessageAdmission {
    pub fn new(machine_id: MachineId, directory: Arc<dyn MessageSessionDirectory>) -> Self {
        Self {
            machine_id,
            directory,
        }
    }

    async fn admit_v0(
        &self,
        reported: Option<SessionId>,
        purpose: AdmissionPurpose,
    ) -> Result<AdmittedLocalSession, MessageCallerRefusal> {
        let session_id = reported.ok_or(MessageCallerRefusal::CallerRequired)?;
        match self.directory.lookup(&session_id).await {
            MessageSessionPresence::SessionClosed
                if matches!(purpose, AdmissionPurpose::ActiveCaller) =>
            {
                Err(MessageCallerRefusal::SessionClosed)
            }
            MessageSessionPresence::KnownOnce | MessageSessionPresence::SessionClosed => Ok(
                AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
                    machine_id: self.machine_id.clone(),
                    session_id,
                }),
            ),
            MessageSessionPresence::UnknownSession => Err(MessageCallerRefusal::UnknownSession),
            MessageSessionPresence::AmbiguousSession => Err(MessageCallerRefusal::AmbiguousSession),
            MessageSessionPresence::CouldNotTell => Err(MessageCallerRefusal::CouldNotTell),
        }
    }
}

impl MessageCallerAdmission for V0MessageAdmission {
    fn admit(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedLocalSession> {
        Box::pin(async move {
            self.admit_v0(reported, AdmissionPurpose::ActiveCaller)
                .await
                .map_err(MessageToolRefusal::Caller)
        })
    }

    fn admit_inbox_reader(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedInboxReader> {
        Box::pin(async move {
            self.admit_v0(reported, AdmissionPurpose::InboxRead)
                .await
                .map(AdmittedInboxReader)
                .map_err(MessageToolRefusal::Caller)
        })
    }
}

struct MessageServices {
    admission: Arc<dyn MessageCallerAdmission>,
    unit: Arc<dyn MessageUnitPort>,
    clock: Arc<dyn RuntimeClock>,
}

/// The collaboration application holds one family configured by the Host's composition owner.
#[derive(Clone, Default)]
pub struct MessageOperations {
    services: Option<Arc<MessageServices>>,
    /// This Router's local serviceId, stamped by the application so a send addressed to it is
    /// refused before the outbox. It is never a message address.
    local_service_id: Option<String>,
}

impl MessageOperations {
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        unit: Arc<dyn MessageUnitPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            services: Some(Arc::new(MessageServices {
                admission,
                unit,
                clock,
            })),
            local_service_id: None,
        }
    }

    /// The application records its own serviceId so CLI and MCP sends share one check.
    pub(super) fn with_local_service_id(mut self, service_id: &UuidIdentity) -> Self {
        self.local_service_id = Some(String::from(service_id.clone()));
        self
    }

    fn bindings(&self) -> Result<&MessageServices, MessageToolRefusal> {
        self.services
            .as_deref()
            .ok_or(MessageToolRefusal::NoMessageLink)
    }

    /// The address the message system stamps as this caller's sender. The caller has already
    /// passed [`Self::admit_caller`], so this is the same address a send carries.
    #[must_use]
    pub fn address(&self, caller: &AdmittedLocalSession) -> MessageAddress {
        MessageAddress {
            address: caller.address().clone(),
        }
    }

    /// Checks the v0 transport report before either message operation can reach the outbox.
    pub async fn admit_caller(
        &self,
        reported: Option<SessionId>,
    ) -> Result<AdmittedLocalSession, MessageToolRefusal> {
        let services = self.bindings()?;
        services.unit.check_available()?;
        services.admission.admit(reported).await
    }

    pub async fn send(
        &self,
        caller: &AdmittedLocalSession,
        to: SessionRef,
        body: PostText,
        requested_id: Option<RequestId>,
    ) -> Result<MessageSendOutcome, MessageToolRefusal> {
        let bindings = self.bindings()?;
        if self
            .local_service_id
            .as_deref()
            .is_some_and(|service_id| service_id == to.machine_id.as_str())
        {
            return Err(MessageToolRefusal::RouterServiceIdAddress);
        }
        let request_id = match requested_id {
            Some(id) => id,
            None => mint_request_id(bindings.clock.as_ref())?,
        };
        bindings
            .unit
            .submit(
                caller,
                DirectMessageWrite {
                    request_id,
                    to,
                    body,
                },
            )
            .await
    }

    pub async fn request_status(
        &self,
        caller: &AdmittedLocalSession,
        request_id: RequestId,
    ) -> Result<MessageWriteStatus, MessageToolRefusal> {
        self.bindings()?
            .unit
            .request_status(caller, request_id)
            .await
    }

    pub async fn inbox(
        &self,
        reported: Option<SessionId>,
        limit: Option<u16>,
        message_id: Option<switchboard_coordination_ports::message_tools::MessageId>,
        link: Option<&str>,
    ) -> Result<MessageInboxPage, MessageToolRefusal> {
        let services = self.bindings()?;
        services.unit.check_available()?;
        let AdmittedInboxReader(caller) = services.admission.admit_inbox_reader(reported).await?;
        let read = MessageInboxRead::from_selection(limit, message_id, link)?;
        services.unit.read_inbox(&caller, read).await
    }
}

fn mint_request_id(clock: &dyn RuntimeClock) -> Result<RequestId, MessageToolRefusal> {
    super::request_id_mint::mint_request_id(clock).ok_or(MessageToolRefusal::RequestIdUnavailable)
}

#[cfg(test)]
#[path = "message_operations_test.rs"]
mod tests;
