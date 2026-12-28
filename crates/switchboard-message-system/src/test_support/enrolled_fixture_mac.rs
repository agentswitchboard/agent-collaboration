//! One fixture Mac enrolled with a real Central: its own root, machine ID and enrollment store,
//! and a running message system that dials the Central link at a loopback address.
//!
//! Central's side of the grant is the caller's: this module names no Central implementation.
#![expect(
    clippy::expect_used,
    reason = "a journey stops at the first broken fixture precondition"
)]

use std::{future::Future, os::unix::fs::DirBuilderExt as _, path::PathBuf, sync::Arc};

use router_clock::RuntimeClock;
use switchboard_central_link::{
    DialAddress,
    driver_wait::{DriverWait, observe_driver_waits},
    lease_source::{
        ApprovalServiceTarget, EnrollmentEnd, LeaseFailure, LeaseFuture, LeaseSource,
        WorkLinkEnrollment,
    },
    link_driver::{DriverSettings, LinkDriver},
    link_policy::LeaseVersion,
};
use switchboard_coordination_ports::message_tools::SessionRef;
use switchboard_credentials_store::load_or_create_machine_id_with_clock;
use switchboard_machine_enrollment::{
    EnrollmentId, MachineId, OrganizationId, PersonId, SecretValue,
};
use switchboard_machine_enrollment_store::test_support::{
    open_fixture_store, write_fixture_enrollment_for_owner,
};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent, handover_notice::ManagedNoticePort,
    recipient_sessions::RecipientSessionDirectory,
};
use tokio::sync::{mpsc, watch};

use super::{
    FixtureDiscovery, LinkFixture, RecordCustody, RenewableFixtureRefresh, start_with_link_fixture,
};
use crate::{MessageFront, MessageRoots, MessageSystem, MessageSystemEvents, MessageSystemStatus};

/// A Mac whose enrollment is written into its store, not yet running.
pub struct EnrolledFixtureMac {
    root: PathBuf,
    /// The Mac's machine ID and the session named after the fixture.
    pub address: SessionRef,
    refresh: RenewableFixtureRefresh,
}

/// A running fixture Mac: its message system, front and custody events, the refresh source a
/// journey renews when it runs past the bearer's lifetime, its link's lease acquisitions, and
/// what its link driver waits for, as the driver itself publishes it.
pub struct RunningFixtureMac {
    pub system: MessageSystem,
    pub front: MessageFront,
    pub events: mpsc::UnboundedReceiver<CustodyTaskEvent>,
    pub refresh: RenewableFixtureRefresh,
    pub lease_acquisitions: watch::Receiver<LeaseAcquisitions>,
    pub driver_waits: watch::Receiver<DriverWait>,
}

/// How many lease acquisitions the Mac's link has begun and finished (a dropped one counts as
/// finished). A journey that drives the one clock moves time only while none is in flight:
/// an acquisition does real store I/O, which the manual clock must not outrun.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LeaseAcquisitions {
    pub begun: usize,
    pub finished: usize,
}

/// The link's own lease source, counting each acquisition.
struct CountedLeases<Source> {
    inner: Arc<Source>,
    acquisitions: watch::Sender<LeaseAcquisitions>,
}

/// Counts its acquisition finished when dropped, whether it completed or was cancelled.
struct FinishedOnDrop<'source>(&'source watch::Sender<LeaseAcquisitions>);

impl Drop for FinishedOnDrop<'_> {
    fn drop(&mut self) {
        self.0
            .send_modify(|acquisitions| acquisitions.finished += 1);
    }
}

impl<Binding: Sync, Source: LeaseSource<Binding>> LeaseSource<Binding> for CountedLeases<Source> {
    fn registration_target(
        &self,
        binding: &Binding,
    ) -> Result<ApprovalServiceTarget, LeaseFailure> {
        self.inner.registration_target(binding)
    }

    fn work_enrollment(
        &self,
        binding: &Binding,
    ) -> Result<Option<WorkLinkEnrollment>, LeaseFailure> {
        self.inner.work_enrollment(binding)
    }

    fn acquire<'source>(
        &'source self,
        binding: &'source Binding,
        newer_than: Option<LeaseVersion>,
    ) -> LeaseFuture<'source, Binding> {
        self.acquisitions
            .send_modify(|acquisitions| acquisitions.begun += 1);
        let finished = FinishedOnDrop(&self.acquisitions);
        let acquiring = self.inner.acquire(binding, newer_than);
        Box::pin(async move {
            let _finished = finished;
            acquiring.await
        })
    }

    fn end(&self, binding: &Binding, cause: EnrollmentEnd) {
        self.inner.end(binding, cause);
    }
}

impl EnrolledFixtureMac {
    /// The Mac's own root directory, holding its store and secrets.
    #[must_use]
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// Creates `<parent>/<name>` owner-only, its machine ID, and an enrollment Central granted
    /// through `grant`, which answers the enrollment ID and bearer for the machine ID it is
    /// given. The grant names no enrolling person.
    pub async fn enroll<Grant, Granted>(
        parent: &std::path::Path,
        name: &str,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
        organization_id: OrganizationId,
        grant: Grant,
    ) -> Self
    where
        Grant: FnOnce(MachineId) -> Granted,
        Granted: Future<Output = (EnrollmentId, SecretValue)>,
    {
        Self::enroll_for_owner(parent, name, clock, organization_id, grant, None).await
    }

    /// [`Self::enroll`] for a grant whose access token named `owner_person_id` as the enrolling
    /// person (`initiative/D135`), so the Mac's enrollment names its owner.
    pub async fn enroll_for_owner<Grant, Granted>(
        parent: &std::path::Path,
        name: &str,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
        organization_id: OrganizationId,
        grant: Grant,
        owner_person_id: Option<PersonId>,
    ) -> Self
    where
        Grant: FnOnce(MachineId) -> Granted,
        Granted: Future<Output = (EnrollmentId, SecretValue)>,
    {
        let root = Self::create_root(parent, name);
        Self::enroll_in_root(root, name, clock, organization_id, grant, owner_person_id).await
    }

    /// Prepare a private fixture directory before seeding a particular machine identity.
    pub fn create_root(parent: &std::path::Path, name: &str) -> PathBuf {
        let root = parent.join(name);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .expect("fixture Mac root");
        root
    }

    /// Enroll using the identity read from the prepared root, minting one only if absent.
    pub async fn enroll_in_root<Grant, Granted>(
        root: PathBuf,
        name: &str,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
        organization_id: OrganizationId,
        grant: Grant,
        owner_person_id: Option<PersonId>,
    ) -> Self
    where
        Grant: FnOnce(MachineId) -> Granted,
        Granted: Future<Output = (EnrollmentId, SecretValue)>,
    {
        let machine_id = load_or_create_machine_id_with_clock(
            &root,
            clock.as_ref(),
            clock.utc_now().timestamp_millis(),
        )
        .await
        .expect("fixture machine ID");
        let (enrollment_id, bearer) = grant(machine_id.clone()).await;
        let store = open_fixture_store(&root, machine_id.clone(), clock).await;
        write_fixture_enrollment_for_owner(
            &store,
            machine_id.clone(),
            organization_id,
            enrollment_id,
            owner_person_id,
        )
        .await;
        store.request_close();
        assert!(
            store
                .join()
                .await
                .expect("fixture store joins")
                .outcome
                .is_ok()
        );
        let address = SessionRef {
            machine_id,
            session_id: name.parse().expect("fixture session ID"),
        };
        Self {
            root,
            address,
            refresh: RenewableFixtureRefresh::new(enrollment_id, bearer),
        }
    }

    /// Starts the Mac's real message system, dialing `link` once the link is configured, and
    /// waits until it is connected.
    pub async fn start(
        &self,
        link: DialAddress,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
        recipients: Arc<dyn RecipientSessionDirectory>,
        notice: Option<Arc<dyn ManagedNoticePort>>,
    ) -> RunningFixtureMac {
        self.start_with_events(link, clock, recipients, move |events| match notice {
            Some(port) => events.with_managed_notice(move |_| port.clone()),
            None => events,
        })
        .await
    }

    /// Installs the case's handover ports on the running message system.
    pub async fn start_with_events(
        &self,
        link: DialAddress,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
        recipients: Arc<dyn RecipientSessionDirectory>,
        configure: impl FnOnce(MessageSystemEvents) -> MessageSystemEvents,
    ) -> RunningFixtureMac {
        let machine = self.address.machine_id.clone();
        let store = open_fixture_store(&self.root, machine.clone(), clock.clone()).await;
        let (events, observed) = mpsc::unbounded_channel();
        let events = configure(crate::test_support::events_without_reads(Arc::new(
            RecordCustody(events),
        )));
        let (discovery, _discoveries) = mpsc::unbounded_channel();
        let (acquisitions, lease_acquisitions) = watch::channel(LeaseAcquisitions::default());
        let (driver_wait, driver_waits) = watch::channel(DriverWait::Busy);
        let system = start_with_link_fixture(
            MessageRoots::new(self.root.clone(), self.root.join("secrets")),
            machine.clone(),
            store,
            clock,
            recipients,
            events,
            LinkFixture {
                discovery: FixtureDiscovery(discovery),
                refresh: self.refresh.clone(),
                run_driver: move |mut driver: LinkDriver<_, _>| {
                    let link = link.clone();
                    let acquisitions = acquisitions.clone();
                    let driver_wait = driver_wait.clone();
                    async move {
                        let loopback_settings = {
                            let published = driver
                                .settings
                                .wait_for(|found| found.address.is_ok())
                                .await
                                .expect("published link settings");
                            DriverSettings {
                                binding: published.binding.clone(),
                                address: Ok(link),
                            }
                        };
                        let (_settings, updates) = watch::channel(loopback_settings);
                        let loopback_driver = LinkDriver {
                            machine_id: driver.machine_id,
                            clock: driver.clock,
                            lease_source: Arc::new(CountedLeases {
                                inner: driver.lease_source,
                                acquisitions,
                            }),
                            settings: updates,
                            shutdown: driver.shutdown,
                            status: driver.status,
                            lane: driver.lane,
                        };
                        Box::pin(observe_driver_waits(driver_wait, loopback_driver.run())).await;
                    }
                },
            },
        );
        let mut status = system.status();
        drop(
            status
                .wait_for(|found| found.status == MessageSystemStatus::Connected)
                .await
                .expect("the fixture Mac connects"),
        );
        let front = system.front();
        assert_eq!(front.available_machine(), Ok(machine));
        RunningFixtureMac {
            system,
            front,
            events: observed,
            refresh: self.refresh.clone(),
            lease_acquisitions,
            driver_waits,
        }
    }
}
