//! Follow an idle registered session through the public reader and actual store watches.
use super::*;
use switchboard_session_calls::{
    FollowEnd, FollowFrame, FollowRequest, FollowStart, ReadContractVersion, SessionPosition,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::SessionLogSessionInput;
use switchboard_session_ports::{
    FollowFrames, SessionReadPort, TicketAuthorityFloors, VerifiedReadPrincipal,
    test_support::{fixture_feed_epoch, read_grant, workspace_ticket_reader},
};
use switchboard_session_read_service::{
    ApprovalWaitDisclosure, BindingChanges, BindingLease, DirectoryLookup, ReadServiceParts,
    ReadSessionDirectory, RevocationGate, SessionDirectoryEntry, SessionLogKey, SessionReadService,
};
use switchboard_session_store::write_fixture::{finish_prompt, prompt_admission};
use switchboard_session_store_contracts::ProviderSessionEnding;
use tokio::sync::watch;
use workspace_ids::{
    ApprovalRequestId, AttachmentGeneration, RouterRunId, SessionId, SessionReadAddress,
};

struct CountingDirectory {
    inner: Arc<StoredSessionReadDirectory>,
    holds: watch::Sender<usize>,
}

impl ReadSessionDirectory for CountingDirectory {
    fn archived<'a>(&'a self, id: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry> {
        self.inner.archived(id)
    }

    fn locate<'a>(&'a self, id: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry> {
        self.inner.locate(id)
    }

    fn binding_changes(&self) -> DirectoryLookup<'_, BindingChanges> {
        self.inner.binding_changes()
    }

    fn hold_entry<'a>(
        &'a self,
        id: &'a SessionId,
        expected: &'a SessionDirectoryEntry,
    ) -> DirectoryLookup<'a, BindingLease<'a>> {
        self.holds.send_modify(|count| *count += 1);
        self.inner.hold_entry(id, expected)
    }

    fn address_of<'a>(
        &'a self,
        key: &'a SessionLogKey,
    ) -> DirectoryLookup<'a, (SessionId, AttachmentGeneration)> {
        self.inner.address_of(key)
    }
}

struct NoApprovals;

impl ApprovalWaitDisclosure for NoApprovals {
    fn destination_request(&self, _: &VerifiedReadPrincipal, _: &str) -> Option<ApprovalRequestId> {
        None
    }
}

#[tokio::test]
async fn idle_follow_skips_another_sessions_operation_and_ends_on_settlement() {
    let fixture = BindingRuntime::prepare(true).await;
    fixture.write_credential(1).await;
    fixture.register_session().await;
    let (other, other_binding) = fixture.launch_other(1).await;
    fixture
        .sessions
        .lock()
        .await
        .save_provider_registration(&other, &fixture.attachment, &other_binding, 30)
        .await
        .unwrap();

    let (writer, task) = SessionLogWriter::open(
        &fixture.root.path().join("session-log.sqlite"),
        fixture.clock.clone(),
        RecordingBudget::default(),
    )
    .await
    .unwrap();
    writer.run_startup_recovery().await.unwrap();
    let writer_task = tokio::spawn(task.run(fixture.shutdown.clone()));
    let key = SessionLogKey::for_hub_session(SERVICE, ENDPOINT, SESSION);
    writer
        .ensure_session(&SessionLogSessionInput {
            session_key: key.clone(),
            agent_kind: None,
            agent_session_id: None,
        })
        .await
        .unwrap();
    writer
        .bind_registration(
            &key,
            &fixture.binding.central_session_id,
            Some(&fixture.attachment.workspace_id),
        )
        .await
        .unwrap();
    let gate = Arc::new(RevocationGate::new(fixture.clock.clone()));
    gate.authority_ready(fixture_feed_epoch());
    let (holds, mut calls) = watch::channel(0);
    let run: RouterRunId = "019abcde-f001-7a23-8b45-6789abcdef27".parse().unwrap();
    let service = SessionReadService::new(ReadServiceParts {
        writer,
        directory: Arc::new(CountingDirectory {
            inner: fixture.directory.clone(),
            holds,
        }),
        disclosure: Arc::new(NoApprovals),
        gate,
        clock: fixture.clock.clone(),
        machine_id: fixture.attachment.machine_id.clone(),
        router_run_id: run.clone(),
        limits: Default::default(),
    });
    let principal = workspace_ticket_reader(
        "019abcde-f001-7a23-8b45-6789abcdef28".parse().unwrap(),
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        vec![read_grant(fixture.attachment.workspace_id.clone(), 1, 1)],
    )
    .unwrap();
    let connection = service.connect();
    let mut idle = connection
        .follow(
            &principal,
            FollowRequest {
                side_lease_id: None,
                address: SessionReadAddress {
                    machine_id: fixture.attachment.machine_id.clone(),
                    session_id: SESSION.parse().unwrap(),
                    attachment_generation: AttachmentGeneration::INITIAL,
                },
                start: FollowStart::AfterPosition {
                    position: SessionPosition::InMemoryRun {
                        router_run_id: run,
                        event: 0_u64.into(),
                    },
                },
                max_bytes: (1_u32 << 20).try_into().unwrap(),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    tokio::select! {
        frame = idle.next_frame() => panic!("expected an idle stream, got {frame:?}"),
        result = calls.changed() => result.unwrap(),
    }
    assert_eq!(*calls.borrow(), 1);

    {
        // The first hold keeps the lock through the head check. Each subsequent
        // write yields to the pump while SQLx works on the next transaction.
        let mut store = fixture.sessions.lock().await;
        let admission = prompt_admission(&other, 1);
        let id = admission.operation_id.clone();
        store
            .admit_with_target(admission, Some(&other), None, None, || true)
            .await
            .unwrap()
            .unwrap();
        store.mark_may_have_dispatched(&id, 2).await.unwrap();
        finish_prompt(&mut store, &id).await;
        assert_eq!(*calls.borrow(), 1);
    }
    fixture.notifier.notify();
    calls.changed().await.unwrap();
    assert_eq!(*calls.borrow(), 2, "only the scope barrier should recheck");

    assert!(
        fixture
            .sessions
            .lock()
            .await
            .settle_provider_registration(
                &fixture.target,
                &fixture.attachment,
                &ProviderSessionEnding::EnrollmentEnded {
                    central_session_id: fixture.binding.central_session_id.clone(),
                },
                50,
            )
            .await
            .unwrap()
    );
    assert!(matches!(
        idle.next_frame().await,
        Some(FollowFrame::End {
            end: FollowEnd::Refused,
            ..
        })
    ));
    assert_eq!(*calls.borrow(), 3);
    assert_eq!(idle.next_frame().await, None);
    fixture.shutdown.cancel();
    writer_task.await.unwrap();
}
