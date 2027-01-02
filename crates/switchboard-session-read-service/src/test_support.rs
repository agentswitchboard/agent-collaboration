//! One session's reads over a real session log, for other crates' joined tests that drive the
//! release barrier from a real ticket authority feed (`sessions/DEL-23`). Enabled only by the
//! `test-support` feature, which appears only in dev-dependencies.

use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use router_clock::RuntimeClock;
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
use tokio_util::sync::CancellationToken;
use workspace_ids::{
    ApprovalRequestId, AttachmentGeneration, CentralSessionId, MachineId, RouterRunId, SessionId,
    SessionReadAddress, WorkspaceId,
};

use crate::{
    ApprovalWaitDisclosure, DirectoryLookup, ReadConnection, ReadFollow, ReadLimits,
    ReadServiceParts, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
    SessionReadService,
};

/// A setup step or an expectation that failed.
pub type ReaderError = Box<dyn std::error::Error + Send + Sync>;

/// Scheduler turns per round when checking for silence or a gate change.
pub const PROMPT_TURNS: usize = 2_000;

const RUN: &str = "019f0000-0000-7000-8000-00000000f9a1";
const SESSION: &str = "in-workspace";

struct OneSession {
    lookups: AtomicUsize,
    session_id: SessionId,
    entry: SessionDirectoryEntry,
}

impl ReadSessionDirectory for OneSession {
    fn archived<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> crate::DirectoryLookup<'a, crate::SessionDirectoryEntry> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        Box::pin(async { None })
    }
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move { (*session_id == self.session_id).then(|| self.entry.clone()) })
    }

    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            (*log_key == self.entry.log_key)
                .then(|| (self.session_id.clone(), self.entry.attachment_generation))
        })
    }
}

struct NoApprovals;

impl ApprovalWaitDisclosure for NoApprovals {
    fn destination_request(
        &self,
        _principal: &VerifiedReadPrincipal,
        _private_ref: &str,
    ) -> Option<ApprovalRequestId> {
        None
    }
}

fn saved_reply(text: &str) -> Result<Item, ReaderError> {
    reply_at("i1", 1, text)
}

fn reply_at(id: &str, place: u64, text: &str) -> Result<Item, ReaderError> {
    Ok(Item {
        id: id.parse()?,
        turn: Some("turn-1".parse()?),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000)?,
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse()?,
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    })
}

/// One running session, bound to a workspace or to none, with one saved reply, and the read
/// service over its log, released through `gate`.
pub struct OneSessionReader {
    service: SessionReadService,
    writer: Arc<SessionLogWriter>,
    directory: Arc<OneSession>,
    key: SessionLogKey,
    gate: Arc<RevocationGate>,
    address: SessionReadAddress,
    stop: CancellationToken,
}

impl OneSessionReader {
    /// Opens the log under `folder` and the read service over it.
    ///
    /// # Errors
    ///
    /// The log could not be opened or written.
    pub async fn open(
        folder: &Path,
        machine_id: MachineId,
        workspace: &WorkspaceId,
        gate: Arc<RevocationGate>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Self, ReaderError> {
        Self::open_with_limits(
            folder,
            machine_id,
            workspace,
            gate,
            clock,
            ReadLimits::default(),
        )
        .await
    }

    /// [`Self::open`] with the read service held to `limits`.
    ///
    /// # Errors
    ///
    /// The log could not be opened or written.
    pub async fn open_with_limits(
        folder: &Path,
        machine_id: MachineId,
        workspace: &WorkspaceId,
        gate: Arc<RevocationGate>,
        clock: Arc<dyn RuntimeClock>,
        limits: ReadLimits,
    ) -> Result<Self, ReaderError> {
        Self::open_bound_to(folder, machine_id, Some(workspace), gate, clock, limits).await
    }

    /// [`Self::open_with_limits`] with the session bound to `workspace`, or to no workspace,
    /// which only the verified local owner reaches (D43).
    ///
    /// # Errors
    ///
    /// The log could not be opened or written.
    pub async fn open_bound_to(
        folder: &Path,
        machine_id: MachineId,
        workspace: Option<&WorkspaceId>,
        gate: Arc<RevocationGate>,
        clock: Arc<dyn RuntimeClock>,
        limits: ReadLimits,
    ) -> Result<Self, ReaderError> {
        Self::open_for_log_key(
            folder,
            machine_id,
            workspace,
            gate,
            clock,
            limits,
            SessionLogKey::new(format!("service/endpoint/{SESSION}")),
        )
        .await
    }

    pub async fn open_for_log_key(
        folder: &Path,
        machine_id: MachineId,
        workspace: Option<&WorkspaceId>,
        gate: Arc<RevocationGate>,
        clock: Arc<dyn RuntimeClock>,
        limits: ReadLimits,
        key: SessionLogKey,
    ) -> Result<Self, ReaderError> {
        let (writer, task) = SessionLogWriter::open(
            &folder.join("session-log.sqlite"),
            Arc::clone(&clock),
            RecordingBudget::default(),
        )
        .await?;
        writer.run_startup_recovery().await?;
        let stop = CancellationToken::new();
        tokio::spawn(task.run(stop.clone()));
        writer
            .ensure_session(&SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            })
            .await?;
        let central: CentralSessionId = writer.mint_event_id().as_str().parse()?;
        writer.bind_registration(&key, &central, workspace).await?;
        writer
            .commit_events(
                key.clone(),
                None,
                vec![writer.new_event(SessionLogEventPayload::ItemFinished {
                    item: saved_reply("dunlin")?,
                })],
            )
            .await?;
        let session_id: SessionId = SESSION.parse()?;
        let router_run_id: RouterRunId = RUN.parse()?;
        let directory = Arc::new(OneSession {
            lookups: AtomicUsize::new(0),
            session_id: session_id.clone(),
            entry: SessionDirectoryEntry {
                workspace_id: workspace.cloned(),
                log_key: key.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
                running: true,
            },
        });
        let service = SessionReadService::new(ReadServiceParts {
            writer: Arc::clone(&writer),
            directory: Arc::clone(&directory) as _,
            disclosure: Arc::new(NoApprovals),
            gate: Arc::clone(&gate),
            clock,
            machine_id: machine_id.clone(),
            router_run_id,
            limits,
        });
        Ok(Self {
            service,
            writer,
            directory,
            key,
            gate,
            address: SessionReadAddress {
                machine_id,
                session_id,
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            stop,
        })
    }

    /// A reader connection over the session, for a server that serves its reads.
    #[must_use]
    pub fn connect(&self) -> ReadConnection {
        self.service.connect()
    }

    /// The read service itself, for a server that opens a connection per reader.
    #[must_use]
    pub fn service(&self) -> SessionReadService {
        self.service.clone()
    }

    /// The session's read address.
    #[must_use]
    pub fn address(&self) -> &SessionReadAddress {
        &self.address
    }

    /// The log's one writer, for a command owner over the same session.
    #[must_use]
    pub fn writer(&self) -> Arc<SessionLogWriter> {
        Arc::clone(&self.writer)
    }

    /// Directory calls from the read and command services, including misses.
    #[must_use]
    pub fn directory_lookups(&self) -> usize {
        self.directory.lookups.load(Ordering::Relaxed)
    }

    /// The directory that holds this one session, for a command owner over the same session.
    #[must_use]
    pub fn directory(&self) -> Arc<dyn ReadSessionDirectory> {
        Arc::clone(&self.directory) as _
    }

    /// Saves one more finished reply, item `id` at `place`.
    ///
    /// # Errors
    ///
    /// The log could not be written.
    pub async fn save_reply(&self, id: &str, place: u64, text: &str) -> Result<(), ReaderError> {
        self.writer
            .commit_events(
                self.key.clone(),
                None,
                vec![self.writer.new_event(SessionLogEventPayload::ItemFinished {
                    item: reply_at(id, place, text)?,
                })],
            )
            .await?;
        Ok(())
    }

    fn page_request(&self) -> Result<PageRequest, ReaderError> {
        Ok(PageRequest {
            side_lease_id: None,
            address: self.address.clone(),
            selector: PageSelector::Newest,
            limit: 5.try_into()?,
            max_bytes: (1_u32 << 20).try_into()?,
            read_version: ReadContractVersion::SERVED,
        })
    }

    /// Whether `principal`'s newest page is answered now.
    ///
    /// # Errors
    ///
    /// Never in practice: the request is well formed.
    pub async fn reads(&self, principal: &VerifiedReadPrincipal) -> Result<bool, ReaderError> {
        let page = self
            .service
            .connect()
            .page(principal, self.page_request()?)
            .await;
        Ok(matches!(page, SessionCallResponse::Ok { .. }))
    }

    /// A follow joined after the newest page, shown to have nothing to send.
    async fn idle_follow(
        &self,
        connection: &ReadConnection,
        principal: &VerifiedReadPrincipal,
    ) -> Result<ReadFollow, ReaderError> {
        let SessionCallResponse::Ok { body, .. } =
            connection.page(principal, self.page_request()?).await
        else {
            return Err("the follow's opening page was refused".into());
        };
        let mut follow = connection
            .follow(
                principal,
                FollowRequest {
                    side_lease_id: None,
                    address: self.address.clone(),
                    start: FollowStart::AfterPage {
                        history_id: body.history_id,
                        as_of: body.as_of,
                    },
                    max_bytes: (1_u32 << 22).try_into()?,
                    read_version: ReadContractVersion::SERVED,
                },
            )
            .await;
        if let Some(frame) = next_within_turns(&mut follow).await {
            return Err(format!("the follow was not idle: {frame:?}").into());
        }
        Ok(follow)
    }

    /// Opens an idle follow and holds one page at the release barrier for `principal`, runs
    /// `cut`, then releases the page. Both must be refused: the page at its hand-over and the
    /// follow without a new event.
    ///
    /// # Errors
    ///
    /// `cut` failed, the page was released, or the follow did not return a refusal.
    pub async fn expect_cut(
        &self,
        principal: &VerifiedReadPrincipal,
        cut: impl AsyncFnOnce() -> Result<(), ReaderError>,
        what: &str,
    ) -> Result<(), ReaderError> {
        let connection = Arc::new(self.service.connect());
        let mut idle = self.idle_follow(&connection, principal).await?;
        let held = self.gate.release_hold().hold().await;
        let page = {
            let (connection, principal, request) = (
                Arc::clone(&connection),
                principal.clone(),
                self.page_request()?,
            );
            tokio::spawn(async move { connection.page(&principal, request).await })
        };
        self.gate.release_hold().until_waiting(1).await;
        cut().await?;
        drop(held);
        let page = page.await?;
        if !refused(&page) {
            return Err(format!("{what}: the held page was released: {page:?}").into());
        }
        let end = idle.next_frame().await;
        if !matches!(
            end,
            Some(FollowFrame::End {
                end: FollowEnd::Refused,
                ..
            })
        ) {
            return Err(format!("{what}: expected an idle follow refusal, got {end:?}").into());
        }
        Ok(())
    }
}

impl Drop for OneSessionReader {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// Whether `gate` refuses, right now and without yielding, to release a read admitted under
/// `principal`.
#[must_use]
pub fn is_cut(gate: &RevocationGate, principal: &VerifiedReadPrincipal) -> bool {
    let admitted = principal.revocation_fence();
    !gate.holds(&crate::ReleaseFence {
        session: None,
        person_id: admitted.person_id,
        ticket: admitted.ticket,
        workspaces: admitted.workspaces,
    })
}

/// Waits up to `rounds` rounds of [`PROMPT_TURNS`] scheduler turns until `gate` no longer
/// releases a read admitted under `principal`: a change a live feed delivers on its own.
///
/// # Errors
///
/// The gate still released it after every round.
pub async fn until_cut(
    gate: &RevocationGate,
    principal: &VerifiedReadPrincipal,
    rounds: usize,
) -> Result<(), ReaderError> {
    for _ in 0..rounds {
        if is_cut(gate, principal) {
            return Ok(());
        }
        for _ in 0..PROMPT_TURNS {
            tokio::task::yield_now().await;
        }
    }
    Err("the change never reached the release barrier".into())
}

/// The next frame if it arrives within [`PROMPT_TURNS`] scheduler turns.
pub async fn next_within_turns(follow: &mut ReadFollow) -> Option<FollowFrame> {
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

fn refused(page: &PageResponse) -> bool {
    matches!(
        page,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    )
}
