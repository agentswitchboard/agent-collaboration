//! Fixture ports a real message system runs behind in a journey test: sign-in discovery and
//! token refresh, a recipient directory, and a sink for custody's events.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "fixture literals are valid and a journey stops at the first broken precondition"
)]
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use switchboard_coordination_ports::message_tools::SessionId;
use switchboard_link_lease::DiscoverySource;
use switchboard_machine_enrollment::{
    DiscoveryAnswer, EnrollmentId, RefreshAnswer, RefreshCredential, RefreshSource, SecretValue,
    SignInFailure, TokenGrant, decode_discovery,
};
use switchboard_message_custody::{
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    outbox_dispatch::FlushReport,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use tokio::sync::mpsc;

/// The instant journey tests start their one manual clock at.
pub const EPOCH: &str = "2030-03-17T17:46:40Z";

/// Answers sign-in discovery with the fixture link template, telling `0` each time.
#[derive(Clone)]
pub struct FixtureDiscovery(pub mpsc::UnboundedSender<()>);

impl DiscoverySource for FixtureDiscovery {
    async fn discover(&self) -> Result<DiscoveryAnswer, SignInFailure> {
        let _ = self.0.send(());
        Ok(decode_discovery(br#"{"client_id":"019f0000-0000-7000-8000-000000000063","link_url":"https://central.example/v1/organizations/{organization_id}/link"}"#)
            .expect("fixture discovery decodes"))
    }
}

/// Rotates every refresh to the bearer Central granted this enrollment.
#[derive(Clone)]
pub struct FixtureRefresh {
    pub enrollment_id: EnrollmentId,
    pub bearer: SecretValue,
}

impl RefreshSource for FixtureRefresh {
    async fn refresh(&self, _: &RefreshCredential) -> RefreshAnswer {
        RefreshAnswer::Rotated(TokenGrant {
            access_token: self.bearer.clone(),
            expires_in: Duration::from_secs(600),
            credential: RefreshCredential {
                enrollment_id: self.enrollment_id,
                refresh_token: SecretValue::new("fixture-rotated-refresh".to_owned())
                    .expect("fixture refresh token"),
            },
            owner_person_id: None,
        })
    }
}

/// Rotates every refresh to the bearer most recently granted this enrollment. A journey that
/// runs past the bearer's lifetime renews it with a fresh grant from Central, as sign-in would.
#[derive(Clone)]
pub struct RenewableFixtureRefresh {
    enrollment_id: EnrollmentId,
    bearer: Arc<Mutex<SecretValue>>,
}

impl RenewableFixtureRefresh {
    #[must_use]
    pub fn new(enrollment_id: EnrollmentId, bearer: SecretValue) -> Self {
        Self {
            enrollment_id,
            bearer: Arc::new(Mutex::new(bearer)),
        }
    }

    /// The bearer every later refresh rotates to.
    pub fn renew(&self, bearer: SecretValue) {
        *self
            .bearer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = bearer;
    }

    fn current(&self) -> SecretValue {
        self.bearer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl RefreshSource for RenewableFixtureRefresh {
    async fn refresh(&self, _: &RefreshCredential) -> RefreshAnswer {
        RefreshAnswer::Rotated(TokenGrant {
            access_token: self.current(),
            expires_in: Duration::from_secs(600),
            credential: RefreshCredential {
                enrollment_id: self.enrollment_id,
                refresh_token: SecretValue::new("fixture-rotated-refresh".to_owned())
                    .expect("fixture refresh token"),
            },
            owner_person_id: None,
        })
    }
}

/// Knows exactly one session on this Mac.
pub struct KnownRecipient(pub SessionId);

impl RecipientSessionDirectory for KnownRecipient {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(std::future::ready(if session_id == &self.0 {
            RecipientSessionAnswer::KnownOnce
        } else {
            RecipientSessionAnswer::UnknownSession
        }))
    }
}

/// Forwards every custody event to `0`.
pub struct RecordCustody(pub mpsc::UnboundedSender<CustodyTaskEvent>);

impl CustodyEventSink for RecordCustody {
    fn record_event(&self, event: CustodyTaskEvent) {
        let _ = self.0.send(event);
    }
}

/// The next flush custody reports, passing over receipts.
///
/// # Panics
/// When custody stops or fails before it reports a flush.
pub async fn next_flush(events: &mut mpsc::UnboundedReceiver<CustodyTaskEvent>) -> FlushReport {
    loop {
        match events.recv().await {
            Some(CustodyTaskEvent::Flush(report)) => return report,
            Some(CustodyTaskEvent::Receipt(_)) => {}
            failure => panic!("custody failed before observing a real batch: {failure:?}"),
        }
    }
}
