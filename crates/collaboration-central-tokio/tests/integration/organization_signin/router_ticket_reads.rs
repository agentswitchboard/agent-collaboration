//! F1 (`sessions/DEL-23`): the Router's real machine link client drives the session read
//! release barrier against this Central. Nothing here stands in for the Router: the link is
//! `switchboard-central-link`'s `LinkDriver`, the feed receiver and admission are
//! `switchboard-ticket-authority`'s `TicketAuthorityGate`, and reads go through
//! `switchboard-session-read-service` over a real session log.
//!
//! Journey: the feed becomes ready and a Member's Central-issued ticket is admitted and read;
//! losing the link cuts a reply held at the release barrier and an idle follow at once; a fresh
//! authenticated link resyncs, and only a ticket admitted in the new session reads; Central then
//! removes the Member from the workspace and the live push cuts a held reply and an idle follow
//! again.

use super::person_link_edges::with_host;
use super::support::Result;
use collaboration_central_conformance::signin_fixtures::NOW_SECONDS;
use collaboration_central_conformance::signin_fixtures::person_link::{
    RouterTicketScene, open_router_ticket_scene,
};
use fleet_signin::ticket_authority::FeedBinding;
use router_clock::{ManualClock, RuntimeClock};
use std::sync::Arc;
use std::time::Duration;
use switchboard_central_link::DialAddress;
use switchboard_central_link::lease_source::{
    ApprovalServiceTarget, EnrollmentEnd, LeaseFailure, LeaseFuture, LeaseSource, LinkLease,
};
use switchboard_central_link::link_driver::{DriverSettings, LinkDriver};
use switchboard_central_link::link_lane::{LinkLaneHandle, link_lane_channel};
use switchboard_central_link::link_policy::{LeaseVersion, LeaseWindow, LinkStatus};
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_read_service::RevocationGate;
use switchboard_session_read_service::test_support::{OneSessionReader, PROMPT_TURNS, until_cut};
use switchboard_ticket_authority::{MacMlDsa65Verifier, TicketAuthorityGate};
use tokio::sync::watch;
use workspace_ids::TicketAuthoritySyncId;

/// Quarter-second steps of the Router's clock a link may take to become ready, and rounds a
/// live push may take to reach the gate.
const READY_STEPS: usize = 240;

/// The machine's link token, as the Router's enrollment owner would lease it.
struct SceneLease {
    organization: String,
    token: String,
    clock: Arc<ManualClock>,
}

impl LeaseSource<u8> for SceneLease {
    fn registration_target(
        &self,
        _binding: &u8,
    ) -> std::result::Result<ApprovalServiceTarget, LeaseFailure> {
        Ok(ApprovalServiceTarget {
            organization_id: self
                .organization
                .clone()
                .try_into()
                .map_err(|_| LeaseFailure::Fault)?,
        })
    }

    fn acquire<'source>(
        &'source self,
        binding: &'source u8,
        newer_than: Option<LeaseVersion>,
    ) -> LeaseFuture<'source, u8> {
        Box::pin(async move {
            Ok(LinkLease {
                window: LeaseWindow {
                    binding: *binding,
                    version: LeaseVersion(newer_than.map_or(1, |old| old.0 + 1)),
                    usable_until: self.clock.monotonic_now().after(Duration::from_secs(500)),
                },
                token: self
                    .token
                    .clone()
                    .try_into()
                    .map_err(|_| LeaseFailure::Fault)?,
            })
        })
    }

    fn end(&self, _binding: &u8, _cause: EnrollmentEnd) {}
}

/// One running Router machine link with the feed attached.
struct RouterLink {
    shutdown: watch::Sender<bool>,
    driver: tokio::task::JoinHandle<()>,
    status: watch::Receiver<LinkStatus>,
    _settings: watch::Sender<DriverSettings<u8>>,
    /// The Router's side of the lane; the link runs only while someone holds it.
    _lane: LinkLaneHandle,
}

impl RouterLink {
    fn start(
        scene: &RouterTicketScene,
        gate: &Arc<TicketAuthorityGate>,
        clock: &Arc<ManualClock>,
    ) -> Self {
        let address = scene.machine_link_url.replacen("http://", "ws://", 1);
        let (settings, settings_rx) = watch::channel(DriverSettings {
            binding: Some(1),
            address: DialAddress::test_loopback(&address),
        });
        let (shutdown, shutdown_rx) = watch::channel(false);
        let (status, status_rx) = watch::channel(LinkStatus::NotEnrolled);
        let (handle, owner) = link_lane_channel();
        let lane = owner.with_ticket_authority(Arc::clone(gate) as _);
        let driver = tokio::spawn(
            LinkDriver {
                machine_id: scene.machine_id.clone(),
                clock: Arc::clone(clock) as Arc<dyn RuntimeClock>,
                lease_source: Arc::new(SceneLease {
                    organization: scene.organization.clone(),
                    token: scene.machine_token.clone(),
                    clock: Arc::clone(clock),
                }),
                settings: settings_rx,
                shutdown: shutdown_rx,
                status,
                lane,
            }
            .run(),
        );
        Self {
            shutdown,
            driver,
            status: status_rx,
            _settings: settings,
            _lane: handle,
        }
    }

    /// Waits until a feed session other than `previous` is ready. The Router's injected clock
    /// steps while it waits, as a running Router's clock does, so a dial backoff runs out. A
    /// link that faults, ends, or is still not ready after the bounded steps fails with every
    /// status it passed through.
    async fn ready_after(
        &mut self,
        gate: &TicketAuthorityGate,
        previous: Option<&TicketAuthoritySyncId>,
        clock: &ManualClock,
    ) -> Result<TicketAuthoritySyncId> {
        let mut seen = Vec::new();
        for _ in 0..READY_STEPS {
            if let Some(epoch) = gate.ready_epoch().filter(|epoch| Some(epoch) != previous) {
                return Ok(epoch);
            }
            let status = self.status.borrow_and_update().clone();
            if seen.last() != Some(&status) {
                seen.push(status.clone());
            }
            if matches!(
                status,
                LinkStatus::Fault { .. } | LinkStatus::EnrollmentEnded { .. }
            ) {
                break;
            }
            for _ in 0..PROMPT_TURNS {
                tokio::task::yield_now().await;
            }
            clock.advance(Duration::from_millis(250))?;
        }
        Err(format!("the feed never became ready; the link passed through {seen:?}").into())
    }

    /// Stops the link, as a dropped connection or a stopped Router does.
    async fn stop(self) -> Result<()> {
        self.shutdown.send_replace(true);
        self.driver.await?;
        Ok(())
    }
}

async fn admit(
    scene: &RouterTicketScene,
    gate: &TicketAuthorityGate,
) -> Result<VerifiedReadPrincipal> {
    let binding = FeedBinding::router(&scene.organization, &scene.machine_id)?;
    Ok(gate
        .admit(&binding, scene.ticket.as_bytes(), &MacMlDsa65Verifier)
        .await
        .map_err(|refusal| format!("the ticket was not admitted: {refusal:?}"))?
        .principal)
}

async fn router_ticket_reads(mut scene: RouterTicketScene) -> Result<()> {
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(NOW_SECONDS, 0).ok_or("scene time")?,
    ));
    let runtime_clock = Arc::clone(&clock) as Arc<dyn RuntimeClock>;
    let gate = Arc::new(TicketAuthorityGate::new(
        Arc::new(RevocationGate::new(Arc::clone(&runtime_clock))),
        Arc::clone(&runtime_clock),
    ));
    let folder = tempfile::tempdir()?;
    let reader = OneSessionReader::open(
        folder.path(),
        scene.machine_id.clone(),
        &scene.workspace,
        Arc::clone(gate.gate()),
        runtime_clock,
    )
    .await?;

    // Ready, then admitted and read.
    let mut link = RouterLink::start(&scene, &gate, &clock);
    let first_epoch = link.ready_after(&gate, None, &clock).await?;
    let principal = admit(&scene, &gate).await?;
    if !reader.reads(&principal).await? {
        return Err("a ticket admitted against the ready feed did not read".into());
    }

    // Losing the link cuts a held reply and an idle follow at once.
    let mut link = Some(link);
    reader
        .expect_cut(
            &principal,
            async || match link.take() {
                Some(link) => Ok(link.stop().await.map_err(|error| error.to_string())?),
                None => Err("no link to lose".into()),
            },
            "link loss",
        )
        .await?;
    if gate.ready_epoch().is_some() || reader.reads(&principal).await? {
        return Err("reads continued with no link".into());
    }

    // A fresh authenticated link resyncs; only a ticket admitted in the new session reads.
    let mut link = RouterLink::start(&scene, &gate, &clock);
    let second_epoch = link.ready_after(&gate, Some(&first_epoch), &clock).await?;
    if reader.reads(&principal).await? {
        return Err(
            format!("a read admitted in {first_epoch} was released in {second_epoch}").into(),
        );
    }
    let readmitted = admit(&scene, &gate).await?;
    if !reader.reads(&readmitted).await? {
        return Err("the ticket re-admitted after the resync did not read".into());
    }

    // Central removes the Member: the live push cuts a held reply and an idle follow.
    reader
        .expect_cut(
            &readmitted,
            async || {
                scene
                    .remove_member()
                    .await
                    .map_err(|error| error.to_string())?;
                until_cut(gate.gate(), &readmitted, READY_STEPS).await
            },
            "membership removal",
        )
        .await?;
    if admit(&scene, &gate).await.is_ok() {
        return Err("the removed Member's ticket was admitted again".into());
    }
    link.stop().await
}

#[tokio::test]
async fn native_router_machine_link_drives_the_read_release_barrier() -> Result {
    with_host(async |host| {
        let scene = open_router_ticket_scene(host).await?;
        router_ticket_reads(scene).await
    })
    .await
}
