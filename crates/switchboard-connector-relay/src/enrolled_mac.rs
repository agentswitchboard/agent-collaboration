//! This Mac's own answers: who a session is, from its registration and the link, and the
//! machine token, from the enrollment's one refresh owner.

use central_link_protocol::WorkLinkEnrollment;
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use std::sync::{Arc, OnceLock};
use switchboard_message_system::{
    CentralWorkNextMove, CentralWorkPort, CentralWorkRefusal, RegisteredLinkWatcher,
    machine_token_port::{MachineTokenRefusal, MachineTokenVersion},
};
use switchboard_session_registration::{ProviderSessionRegistration, RegisteredSessionScope};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::{
    ConnectorSession, ConnectorSessions, MachineAccess, MachineAccessTokens, SessionChanges,
    SessionUnavailable, TokenText,
};

#[derive(Clone)]
pub struct EnrolledMac {
    central: CentralWorkPort,
    /// Filled while the Router starts; no session is registered before that.
    registration: Arc<OnceLock<ProviderSessionRegistration>>,
}

impl EnrolledMac {
    #[must_use]
    pub const fn new(
        central: CentralWorkPort,
        registration: Arc<OnceLock<ProviderSessionRegistration>>,
    ) -> Self {
        Self {
            central,
            registration,
        }
    }

    async fn standing(&self, session: &SessionRef) -> Result<ConnectorSession, SessionUnavailable> {
        let (link, router_run_id) = self.central.registered_run().map_err(unlinked)?;
        let registration = self
            .registration
            .get()
            .ok_or(SessionUnavailable::NotRegistered)?;
        let scope = registration
            .registered_session_scope(session)
            .await
            .map_err(|_| SessionUnavailable::StoreUnreadable)?;
        let (central_session_id, attachment) = match scope {
            RegisteredSessionScope::Registered {
                central_session_id,
                attachment,
            } => (central_session_id, attachment),
            RegisteredSessionScope::NotRegistered => return Err(SessionUnavailable::NotRegistered),
            RegisteredSessionScope::Ended => return Err(SessionUnavailable::SessionEnded),
        };
        let enrollment = link.enrollment().clone();
        let same_enrollment = attachment.machine_id == enrollment.machine_id
            && attachment.organization_id.as_str() == enrollment.organization_id.as_str()
            && attachment.enrollment_id.as_str() == enrollment.enrollment_id.as_str();
        if !same_enrollment {
            return Err(SessionUnavailable::EarlierEnrollment);
        }
        Ok(ConnectorSession {
            central_session_id,
            workspace_id: attachment.workspace_id,
            enrollment,
            router_run_id,
        })
    }
}

fn unlinked(refusal: CentralWorkRefusal) -> SessionUnavailable {
    match refusal.valid_move() {
        CentralWorkNextMove::Wait => SessionUnavailable::CentralNotConnected,
        CentralWorkNextMove::EnrollThisMac => SessionUnavailable::MacNotEnrolled,
        CentralWorkNextMove::EnrollThisMacAgain => SessionUnavailable::EnrollmentEnded,
        CentralWorkNextMove::NoneForThisRun => SessionUnavailable::RouterStopping,
    }
}

impl ConnectorSessions for EnrolledMac {
    fn find<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<ConnectorSession, SessionUnavailable>> {
        Box::pin(self.standing(session))
    }

    fn changes(&self) -> BoxFuture<'_, Box<dyn SessionChanges>> {
        Box::pin(async move {
            let link = Some(self.central.subscribe_registered_link());
            let rows = match self.registration.get() {
                Some(registration) => Some(registration.subscribe_session_rows().await),
                None => None,
            };
            Box::new(MacChanges { link, rows }) as Box<dyn SessionChanges>
        })
    }
}

/// A source that is gone can report nothing more; the other one is still watched.
struct MacChanges {
    link: Option<RegisteredLinkWatcher>,
    rows: Option<watch::Receiver<u64>>,
}

impl SessionChanges for MacChanges {
    fn changed(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            loop {
                let Self { link, rows } = self;
                let link_changed = async {
                    match link {
                        Some(link) => link.changed().await.is_ok(),
                        None => std::future::pending().await,
                    }
                };
                let rows_changed = async {
                    match rows {
                        Some(rows) => rows.changed().await.is_ok(),
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    alive = link_changed => if alive { return } else { self.link = None },
                    alive = rows_changed => if alive { return } else { self.rows = None },
                }
            }
        })
    }
}

impl MachineAccessTokens for EnrolledMac {
    fn access<'a>(
        &'a self,
        enrollment: &'a WorkLinkEnrollment,
        newer_than: Option<MachineTokenVersion>,
    ) -> BoxFuture<'a, Result<MachineAccess, MachineTokenRefusal>> {
        Box::pin(async move {
            let machine = self.central.machine_token(enrollment, newer_than).await?;
            Ok(MachineAccess {
                token: TokenText::new(Zeroizing::new(machine.token.into()))
                    .ok_or(MachineTokenRefusal::RouterFault)?,
                version: machine.version,
                usable_until: machine.usable_until,
                sign_in_origin: machine.sign_in_origin,
            })
        })
    }
}
