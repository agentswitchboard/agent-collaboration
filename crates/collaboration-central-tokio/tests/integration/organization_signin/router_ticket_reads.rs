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
use switchboard_central_link::link_lane::link_lane_channel;
use switchboard_central_link::link_policy::{LeaseVersion, LeaseWindow, LinkStatus};
use switchboard_session_calls::{
    FollowEnd, FollowFrame, FollowRequest, FollowStart, PageRequest, PageResponse, PageSelector,
    ReadContractVersion, SessionCallResponse, SessionReadEnding,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, SessionLogSessionInput};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{
    ApprovalWaitDisclosure, ReadConnection, ReadFollow, ReadLimits, ReadServiceParts,
    ReadSessionDirectory, SessionDirectoryEntry, SessionReadService,
};
use switchboard_ticket_authority::{MacMlDsa65Verifier, TicketAuthorityGate};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use workspace_ids::{
    AttachmentGeneration, CentralSessionId, SessionId, SessionReadAddress, TicketAuthoritySyncId,
};

/// Scheduler turns a cut follow may take to end; it never needs a new event.
const PROMPT_TURNS: usize = 2_000;
const RUN: &str = "019f0000-0000-7000-8000-00000000f9a1";
/// Quarter-second steps of the Router's clock a link may take to become ready.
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
    _lane: switchboard_central_link::link_lane::LinkLaneHandle,
}

impl RouterLink {
    fn start(
        scene: &RouterTicketScene,
        gate: &Arc<TicketAuthorityGate>,
        clock: &Arc<ManualClock>,
    ) -> Result<Self> {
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
        Ok(Self {
            shutdown,
            driver,
            status: status_rx,
            _settings: settings,
            _lane: handle,
        })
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

/// The one session the Router holds, bound to the scene's workspace.
struct OneSession {
    session_id: SessionId,
    entry: SessionDirectoryEntry,
}

impl ReadSessionDirectory for OneSession {
    fn locate(&self, session_id: &SessionId) -> Option<SessionDirectoryEntry> {
        (*session_id == self.session_id).then(|| self.entry.clone())
    }

    fn address_of(&self, log_key: &SessionLogKey) -> Option<(SessionId, AttachmentGeneration)> {
        (*log_key == self.entry.log_key)
            .then(|| (self.session_id.clone(), self.entry.attachment_generation))
    }
}

struct NoApprovals;

impl ApprovalWaitDisclosure for NoApprovals {
    fn destination_request(
        &self,
        _principal: &VerifiedReadPrincipal,
        _private_ref: &str,
    ) -> Option<workspace_ids::ApprovalRequestId> {
        None
    }
}

fn reply(id: &str, place: u64, text: &str) -> Result<Item> {
    Ok(Item {
        id: id.parse()?,
        turn: Some("turn-1".parse()?),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000)?,
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse()?,
                order: ItemOrder::from(place),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    })
}

/// A real session log with one session in the scene's workspace, and the read service over it.
struct Reader {
    service: SessionReadService,
    address: SessionReadAddress,
    stop: CancellationToken,
    _folder: tempfile::TempDir,
}

impl Reader {
    async fn open(
        scene: &RouterTicketScene,
        gate: &TicketAuthorityGate,
        clock: &Arc<ManualClock>,
    ) -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let runtime_clock = Arc::clone(clock) as Arc<dyn RuntimeClock>;
        let (writer, task) = SessionLogWriter::open(
            &folder.path().join("session-log.sqlite"),
            Arc::clone(&runtime_clock),
            RecordingBudget::default(),
        )
        .await?;
        writer.run_startup_recovery().await?;
        let stop = CancellationToken::new();
        tokio::spawn(task.run(stop.clone()));
        let key = SessionLogKey::new("service/endpoint/in-workspace");
        writer
            .ensure_session(&SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            })
            .await?;
        let central: CentralSessionId = writer.mint_event_id().as_str().parse()?;
        writer
            .bind_registration(&key, &central, Some(&scene.workspace))
            .await?;
        writer
            .commit_events(
                key.clone(),
                None,
                vec![writer.new_event(SessionLogEventPayload::ItemFinished {
                    item: reply("i1", 1, "dunlin")?,
                })],
            )
            .await?;
        let session_id: SessionId = "in-workspace".parse()?;
        let entry = SessionDirectoryEntry {
            log_key: key,
            attachment_generation: AttachmentGeneration::INITIAL,
            running: true,
        };
        let service = SessionReadService::new(ReadServiceParts {
            writer,
            directory: Arc::new(OneSession {
                session_id: session_id.clone(),
                entry,
            }),
            disclosure: Arc::new(NoApprovals),
            gate: Arc::clone(gate.gate()),
            clock: runtime_clock,
            machine_id: scene.machine_id.clone(),
            router_run_id: RUN.parse()?,
            limits: ReadLimits::default(),
        });
        Ok(Self {
            service,
            address: SessionReadAddress {
                machine_id: scene.machine_id.clone(),
                session_id,
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            stop,
            _folder: folder,
        })
    }

    fn page_request(&self) -> Result<PageRequest> {
        Ok(PageRequest {
            address: self.address.clone(),
            selector: PageSelector::Newest,
            limit: 5.try_into()?,
            max_bytes: (1_u32 << 20).try_into()?,
            read_version: ReadContractVersion::FIRST,
        })
    }

    /// A follow joined after the newest page, with nothing to send until a new event.
    async fn idle_follow(
        &self,
        connection: &ReadConnection,
        principal: &VerifiedReadPrincipal,
    ) -> Result<ReadFollow> {
        let SessionCallResponse::Ok { body, .. } =
            connection.page(principal, self.page_request()?).await
        else {
            return Err("the follow's opening page was refused".into());
        };
        let mut follow = connection
            .follow(
                principal,
                FollowRequest {
                    address: self.address.clone(),
                    start: FollowStart::AfterPage {
                        history_id: body.history_id,
                        as_of: body.as_of,
                    },
                    max_bytes: (1_u32 << 22).try_into()?,
                    read_version: ReadContractVersion::FIRST,
                },
            )
            .await;
        if let Some(frame) = next_within_turns(&mut follow).await {
            return Err(format!("the follow was not idle: {frame:?}").into());
        }
        Ok(follow)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn next_within_turns(follow: &mut ReadFollow) -> Option<FollowFrame> {
    let mut next = std::pin::pin!(follow.next_frame());
    for _ in 0..PROMPT_TURNS {
        tokio::select! {
            biased;
            frame = &mut next => return frame,
            () = tokio::task::yield_now() => {}
        }
    }
    None
}

fn refused_end(frame: Option<&FollowFrame>) -> bool {
    matches!(
        frame,
        Some(FollowFrame::End {
            end: FollowEnd::Refused,
            ..
        })
    )
}

fn refused(page: &PageResponse) -> bool {
    matches!(
        page,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    )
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

/// Holds one page at the release barrier, changes authority with `cut`, then releases it.
/// The idle follow must end on the same change with no new event.
async fn cut_held_page_and_idle_follow(
    reader: &Reader,
    gate: &TicketAuthorityGate,
    principal: &VerifiedReadPrincipal,
    cut: impl AsyncFnOnce() -> Result<()>,
    what: &str,
) -> Result<()> {
    let connection = Arc::new(reader.service.connect());
    let mut idle = reader.idle_follow(&connection, principal).await?;
    let held = gate.gate().release_hold().hold().await;
    let page = {
        let (connection, principal, request) = (
            Arc::clone(&connection),
            principal.clone(),
            reader.page_request()?,
        );
        tokio::spawn(async move { connection.page(&principal, request).await })
    };
    gate.gate().release_hold().until_waiting(1).await;
    cut().await?;
    drop(held);
    let page = page.await?;
    if !refused(&page) {
        return Err(format!("{what}: the held page was released: {page:?}").into());
    }
    let end = next_within_turns(&mut idle).await;
    if !refused_end(end.as_ref()) {
        return Err(format!("{what}: the idle follow did not end at once: {end:?}").into());
    }
    Ok(())
}

async fn reads(reader: &Reader, principal: &VerifiedReadPrincipal) -> Result<bool> {
    let page = reader
        .service
        .connect()
        .page(principal, reader.page_request()?)
        .await;
    Ok(matches!(page, SessionCallResponse::Ok { .. }))
}

async fn router_ticket_reads(mut scene: RouterTicketScene) -> Result<()> {
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(NOW_SECONDS, 0).ok_or("scene time")?,
    ));
    let gate = Arc::new(TicketAuthorityGate::new(
        Arc::new(switchboard_session_read_service::RevocationGate::new(
            Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        )),
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
    ));
    let reader = Reader::open(&scene, &gate, &clock).await?;

    // Ready, then admitted and read.
    let mut link = RouterLink::start(&scene, &gate, &clock)?;
    let first_epoch = link.ready_after(&gate, None, &clock).await?;
    let principal = admit(&scene, &gate).await?;
    if !reads(&reader, &principal).await? {
        return Err("a ticket admitted against the ready feed did not read".into());
    }

    // Losing the link cuts a held reply and an idle follow at once.
    let mut link = Some(link);
    cut_held_page_and_idle_follow(
        &reader,
        &gate,
        &principal,
        async || match link.take() {
            Some(link) => link.stop().await,
            None => Err("no link to lose".into()),
        },
        "link loss",
    )
    .await?;
    if gate.ready_epoch().is_some() || reads(&reader, &principal).await? {
        return Err("reads continued with no link".into());
    }

    // A fresh authenticated link resyncs; only a ticket admitted in the new session reads.
    let mut link = RouterLink::start(&scene, &gate, &clock)?;
    let second_epoch = link.ready_after(&gate, Some(&first_epoch), &clock).await?;
    if reads(&reader, &principal).await? {
        return Err(
            format!("a read admitted in {first_epoch} was released in {second_epoch}").into(),
        );
    }
    let readmitted = admit(&scene, &gate).await?;
    if !reads(&reader, &readmitted).await? {
        return Err("the ticket re-admitted after the resync did not read".into());
    }

    // Central removes the Member: the live push cuts a held reply and an idle follow.
    cut_held_page_and_idle_follow(
        &reader,
        &gate,
        &readmitted,
        async || {
            scene.remove_member().await?;
            // The push reaches the gate on its own, over the live link: wait a bounded number
            // of scheduler turns for the cut it makes.
            let fence = readmitted.revocation_fence();
            let fence = switchboard_session_read_service::ReleaseFence {
                person_id: fence.person_id,
                ticket: fence.ticket,
                workspaces: fence.workspaces,
            };
            for _ in 0..READY_STEPS {
                if !gate.gate().holds(&fence) {
                    return Ok(());
                }
                for _ in 0..PROMPT_TURNS {
                    tokio::task::yield_now().await;
                }
            }
            Err("the removal's push never reached the gate".into())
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
