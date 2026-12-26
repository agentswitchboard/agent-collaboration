//! Read-scope notifications across the registered call lane and session directory.

#[path = "provider_registration_read_scope_history_test.rs"]
mod history;

#[path = "unreadable_registration_test.rs"]
mod unreadable_registration;

use std::{
    future::{Future, poll_fn, ready},
    pin::pin,
    task::Poll,
};

use switchboard_message_system::{
    MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
};
use switchboard_session_read_service::BindingChanges;
use tokio::sync::watch;
use tokio_util::{
    sync::{CancellationToken, DropGuard},
    task::TaskTracker,
};

use crate::{
    ProviderSessionRegistration, RegistrationFailure, StoredSessionReadDirectory,
    registration_fixture::{RegistrationFixture, WORKSPACE_ID, parent},
};

#[tokio::test]
async fn closing_status_stream_stops_link_forwarder_without_cancelling_parent() {
    use router_clock::RuntimeClock as _;

    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let reconciliation = ReconciliationRun::new();
    reconciliation.start(&registrar).await.unwrap();
    // Let the initial database scan finish before closing the status stream.
    let sweep = fixture
        .clock
        .monotonic_now()
        .after(super::super::RECONCILE_INTERVAL);
    fixture
        .drive(
            async {
                while !fixture.clock.has_not_due_check_now(sweep) {
                    tokio::task::yield_now().await;
                }
            },
            |call| {
                let central_link_protocol::CentralCall::ListClosedMachineSessions(request) = call
                else {
                    panic!("only the connection's closed session walk should run")
                };
                central_link_protocol::CentralCallReply::ListClosedMachineSessions(
                    fleet_rpc::Envelope {
                        target: request.target.clone(),
                        body: fleet_identity_protocol::ClosedMachineSessionsPage {
                            sessions: vec![],
                            next: None,
                        },
                    },
                )
            },
        )
        .await;

    drop(reconciliation.observation);
    reconciliation.tasks.close();
    reconciliation.tasks.wait().await;
    assert!(!reconciliation.stopped.is_cancelled());
    assert_eq!(registrar.registered_link().unwrap(), fixture.link());
}

#[tokio::test]
async fn link_transition_after_scope_install_is_forwarded_before_snapshot_load() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    fixture.disconnect();
    let directory = registrar.saved_read_directory_for_test();
    assert_parent_binding(&directory, &fixture, true).await;
    let mut changes = ObservedBindingChanges::subscribe(&registrar, &directory).await;
    let (scope_installed, release_startup) = registrar.after_scope_install.hold();
    let reconciliation = ReconciliationRun::new();

    let (startup, ()) = tokio::join!(reconciliation.start(&registrar), async {
        scope_installed.await.unwrap();
        changes
            .expect(Wake::ReadScope, "predicate installation")
            .await;
        assert_parent_binding(&directory, &fixture, false).await;

        // Only the forwarder can notify while the snapshot scan waits for this lock.
        let snapshot_lock = registrar.store.lock().await;
        fixture.connect();
        assert!(registrar.calls.registered_link().is_ok());
        release_startup.send(()).unwrap();
        changes
            .expect(Wake::ReadScope, "link transition during startup")
            .await;
        drop(snapshot_lock);
    });

    startup.unwrap();
    reconciliation.stop().await;
}

#[tokio::test]
async fn coalesced_link_aba_withdraws_the_binding_seen_on_a_credential_commit() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture.disconnect();
    let directory = registrar.saved_read_directory_for_test();
    let (forwarder_parked, release_forwarder) = registrar.before_forwarder_loop.hold();
    let reconciliation = ReconciliationRun::new();
    reconciliation.start(&registrar).await.unwrap();
    forwarder_parked.await.unwrap();
    registrar.read_custody.checked(&parent());
    let mut changes = ObservedBindingChanges::subscribe(&registrar, &directory).await;
    assert_parent_binding(&directory, &fixture, false).await;

    fixture.connect();
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    changes
        .expect(Wake::Credentials, "credential commit while connected")
        .await;
    assert_parent_binding(&directory, &fixture, true).await;

    fixture.disconnect();
    assert!(registrar.calls.registered_link().is_err());
    release_forwarder.send(()).unwrap();
    changes
        .expect(Wake::ReadScope, "coalesced connect/disconnect")
        .await;
    assert_parent_binding(&directory, &fixture, false).await;
    reconciliation.stop().await;
}

#[tokio::test]
async fn retirement_and_reconnect_wake_callers_without_a_status_publication() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let first = fixture.link();
    let mut watcher = registrar.calls.subscribe_registered_link();
    let mut next = pin!(registrar.calls.next_registered_link(Some(&first)));
    assert!(
        poll_fn(|cx| Poll::Ready(next.as_mut().poll(cx)))
            .await
            .is_pending()
    );

    fixture.request_retirement(&first);
    watcher.changed().await.unwrap();
    assert!(registrar.calls.registered_link().is_err());
    assert!(
        poll_fn(|cx| Poll::Ready(next.as_mut().poll(cx)))
            .await
            .is_pending()
    );

    fixture.disconnect();
    fixture.connect();
    let second = next.await.unwrap().unwrap();
    assert_ne!(second, first);
    assert_eq!(second.enrollment(), first.enrollment());
    watcher.changed().await.unwrap();
    fixture.request_retirement(&first);
    assert_eq!(registrar.calls.registered_link().unwrap(), second);
}

async fn assert_parent_binding(
    directory: &StoredSessionReadDirectory,
    fixture: &RegistrationFixture,
    visible: bool,
) {
    let rows = directory
        .registered_workspaces(
            &fixture.attachment.machine_id,
            fixture.attachment.organization_id.as_str(),
        )
        .await
        .expect("binding directory unavailable");
    if visible {
        let [binding] = rows.as_slice() else {
            panic!("expected one readable workspace, found {}", rows.len());
        };
        assert_eq!(
            binding.service_id,
            String::from(parent().endpoint.service_id)
        );
        assert_eq!(binding.endpoint_id, "claude-local");
        assert_eq!(binding.session_id, "lead");
        assert_eq!(binding.workspace_id.as_str(), WORKSPACE_ID);
        assert_eq!(binding.attachment_generation, 1);
    } else {
        assert!(
            rows.is_empty(),
            "the directory still serves a withheld binding"
        );
    }
}

struct ReconciliationRun {
    tasks: TaskTracker,
    stopped: CancellationToken,
    _stop_on_drop: DropGuard,
    observation: watch::Sender<MessageSystemObservation>,
}

impl ReconciliationRun {
    fn new() -> Self {
        let stopped = CancellationToken::new();
        Self {
            tasks: TaskTracker::new(),
            _stop_on_drop: stopped.clone().drop_guard(),
            stopped,
            observation: watch::channel(MessageSystemObservation {
                status: MessageSystemStatus::Connecting,
                reason: MessageSystemReason::NoReason,
            })
            .0,
        }
    }

    async fn start(
        &self,
        registrar: &ProviderSessionRegistration,
    ) -> Result<(), RegistrationFailure> {
        registrar
            .start_reconciliation(
                self.observation.subscribe(),
                self.stopped.clone(),
                &self.tasks,
                |error| panic!("unexpected startup retry: {error:?}"),
                |target| {
                    assert_eq!(target, parent(), "unexpected session closure");
                    ready(())
                },
            )
            .await
    }

    async fn stop(self) {
        self.stopped.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wake {
    Quiet,
    ReadScope,
    Sessions,
    Credentials,
}

struct ObservedBindingChanges {
    changes: BindingChanges,
    session_commits: watch::Receiver<u64>,
    credential_commits: watch::Receiver<u64>,
    read_scope: u64,
}

impl ObservedBindingChanges {
    async fn subscribe(
        registrar: &ProviderSessionRegistration,
        directory: &StoredSessionReadDirectory,
    ) -> Self {
        let changes = directory.subscribe_commits().await;
        let read_scope = *changes.read_scope.borrow();
        Self {
            changes,
            session_commits: registrar.store.lock().await.subscribe_commits(),
            credential_commits: registrar.credentials.lock().await.subscribe_commits(),
            read_scope,
        }
    }

    async fn expect(&mut self, expected: Wake, cause: &str) {
        if expected != Wake::Quiet {
            self.changes
                .changed()
                .await
                .expect("binding watch unexpectedly closed");
        }
        assert_eq!(
            self.session_commits.has_changed().unwrap(),
            expected == Wake::Sessions,
            "{cause}: provider store commits"
        );
        self.session_commits.borrow_and_update();
        assert_eq!(
            self.credential_commits.has_changed().unwrap(),
            expected == Wake::Credentials,
            "{cause}: credential store commits"
        );
        self.credential_commits.borrow_and_update();
        self.read_scope += u64::from(expected == Wake::ReadScope);
        assert_eq!(
            *self.changes.read_scope.borrow(),
            self.read_scope,
            "{cause}"
        );
        assert!(!self.changes.sessions.has_changed().unwrap(), "{cause}");
        assert!(!self.changes.credentials.has_changed().unwrap(), "{cause}");
        assert!(!self.changes.read_scope.has_changed().unwrap(), "{cause}");
    }
}
