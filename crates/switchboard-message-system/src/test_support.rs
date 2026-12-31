//! External ports for sending through a real Central fixture with local credentials.

use std::{future::Future, sync::Arc};

use central_link_protocol::ticket_authority_feed::TicketAuthorityFeedFrame;
use router_clock::RuntimeClock;
use switchboard_central_link::link_driver::LinkDriver;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
pub use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, DirectMessageWrite, MessageDeliveryObservation, MessageInboxPage,
    MessageInboxRead, MessageSendOutcome, MessageStatus, MessageToolResult, MessageUnitPort,
    MessageWriteStatus, message_inbox_text, message_send_text, message_status_text,
};
use switchboard_link_lease::{DiscoverySource, EnrollmentLeaseSource};
use switchboard_machine_enrollment::{EnrollmentKey, MachineId, RefreshOwner, RefreshSource};
use switchboard_machine_enrollment_store::MachineEnrollmentStore;
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent, recipient_sessions::RecipientSessionDirectory,
};
use tokio::sync::{mpsc, watch};

use crate::{
    MessageRoots, MessageSystem, MessageSystemEvents,
    interpreter::{MessageInputs, OpenedEnrollment},
    message_unit::UnitLinkInputs,
};

pub use crate::status::StatusPublicationHold;

mod enrolled_fixture_mac;
mod fixture_ports;
pub use enrolled_fixture_mac::{EnrolledFixtureMac, LeaseAcquisitions, RunningFixtureMac};
pub use fixture_ports::{
    EPOCH, FixtureDiscovery, FixtureRefresh, KnownRecipient, RecordCustody,
    RenewableFixtureRefresh, next_flush,
};
pub use switchboard_central_link::driver_wait::DriverWait;

impl MessageSystemEvents {
    /// Observe the Host's real feed receiver after it accepts a ready frame.
    #[must_use]
    pub fn with_ticket_readiness(mut self, ready: watch::Sender<bool>) -> Self {
        self.ticket_authority = Arc::new(ObservedTicketAuthority {
            sink: self.ticket_authority,
            ready,
        });
        self
    }

    #[must_use]
    pub fn with_status_publication_hold(mut self, hold: StatusPublicationHold) -> Self {
        self.status_publication_hold = Some(hold);
        self
    }

    /// Route custody events to `sink` so test fixtures can await flushes deterministically.
    #[must_use]
    pub fn with_custody_observer(mut self, sink: mpsc::UnboundedSender<CustodyTaskEvent>) -> Self {
        self.custody = Arc::new(RecordCustody(sink));
        self
    }
}

struct ObservedTicketAuthority {
    sink: Arc<dyn TicketAuthoritySink>,
    ready: watch::Sender<bool>,
}

impl TicketAuthoritySink for ObservedTicketAuthority {
    fn begin(&self, sync_id: workspace_ids::TicketAuthoritySyncId) {
        self.ready.send_replace(false);
        self.sink.begin(sync_id);
    }

    fn link_lost(&self) {
        self.sink.link_lost();
        self.ready.send_replace(false);
    }

    fn receive(&self, frame: TicketAuthorityFeedFrame) -> bool {
        let ready = matches!(frame, TicketAuthorityFeedFrame::Ready(_));
        let accepted = self.sink.receive(frame);
        if ready || !accepted {
            self.ready.send_replace(accepted);
        }
        accepted
    }
}

/// The ticket authority feed sink for journeys that read no sessions: every connection still
/// subscribes, as in production, and every frame is accepted and set aside. A journey about the
/// feed uses the real receiver instead.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnreadTicketAuthority;

impl switchboard_central_link::ticket_authority_lane::TicketAuthoritySink
    for UnreadTicketAuthority
{
    fn begin(&self, _sync_id: workspace_ids::TicketAuthoritySyncId) {}

    fn link_lost(&self) {}

    fn receive(
        &self,
        _frame: central_link_protocol::ticket_authority_feed::TicketAuthorityFeedFrame,
    ) -> bool {
        true
    }
}

/// Events with [`RecordCustody`]-style custody and the feed set aside, for journeys that
/// read no sessions.
#[must_use]
pub fn events_without_reads(
    custody: Arc<dyn switchboard_message_custody::custody_task::CustodyEventSink>,
) -> MessageSystemEvents {
    MessageSystemEvents::new(custody, Arc::new(UnreadTicketAuthority))
}

type FixtureDriver = LinkDriver<EnrollmentKey, EnrollmentLeaseSource>;

/// Request the live supervisor's normal metadata reread after a fixture changes its read boundary.
pub fn metadata_reread(system: &MessageSystem) -> impl Fn() -> bool + Send + use<> {
    system.metadata_reread()
}

pub struct LinkFixture<Discovery, Refresh, RunDriver> {
    pub discovery: Discovery,
    pub refresh: Refresh,
    pub run_driver: RunDriver,
}

/// Runs the production interpreter with fixture discovery and token issuance
/// at sign-in's boundary and with a caller-owned enrollment store.
pub fn start_with_link_fixture<Run: Future<Output = ()> + Send + 'static>(
    roots: MessageRoots,
    machine_id: MachineId,
    store: MachineEnrollmentStore,
    clock: Arc<dyn RuntimeClock>,
    recipients: Arc<dyn RecipientSessionDirectory>,
    events: MessageSystemEvents,
    fixture: LinkFixture<
        impl DiscoverySource + Clone + 'static,
        impl RefreshSource + Clone + 'static,
        impl Fn(FixtureDriver) -> Run + Send + Sync + 'static,
    >,
) -> MessageSystem {
    start_with_rotation_store(
        roots,
        machine_id,
        (store.clone(), store),
        clock,
        recipients,
        events,
        fixture,
    )
}

/// Run with a controlled credential writer while retaining real enrollment
/// metadata, supervisor, lease adapter and driver lifetimes.
pub fn start_with_rotation_store<Run: Future<Output = ()> + Send + 'static>(
    roots: MessageRoots,
    machine_id: MachineId,
    stores: (
        MachineEnrollmentStore,
        impl switchboard_machine_enrollment::CredentialStore + Clone + 'static,
    ),
    clock: Arc<dyn RuntimeClock>,
    recipients: Arc<dyn RecipientSessionDirectory>,
    events: MessageSystemEvents,
    fixture: LinkFixture<
        impl DiscoverySource + Clone + 'static,
        impl RefreshSource + Clone + 'static,
        impl Fn(FixtureDriver) -> Run + Send + Sync + 'static,
    >,
) -> MessageSystem {
    let (store, rotation_store) = stores;
    let fixture = Arc::new(fixture);
    MessageSystem::start_with_parts(
        MessageInputs {
            roots,
            clock,
            recipients,
            events,
        },
        Some(OpenedEnrollment::new(machine_id, store)),
        move |inputs| {
            let fixture = fixture.clone();
            let refresh_owner = RefreshOwner::new(
                rotation_store.clone(),
                fixture.refresh.clone(),
                inputs.clock.clone(),
                inputs.context.clone(),
            );
            Ok(UnitLinkInputs {
                discovery: fixture.discovery.clone(),
                refresh_owner,
                run_driver: move |driver| (fixture.run_driver)(driver),
            })
        },
    )
}
