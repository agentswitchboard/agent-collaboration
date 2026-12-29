//! Drive the actual hub future explicitly so writes cannot race the observation.
use super::*;
use std::{
    collections::BTreeMap,
    future::{Future, poll_fn},
    pin::Pin,
    task::Poll,
};
use switchboard_session_store::write_fixture::{
    WriteCase, WriteKind, finish_prompt, prompt_admission,
};

struct Feed<'a> {
    fixture: &'a BindingRuntime,
    run: Pin<Box<dyn Future<Output = ()> + 'a>>,
}

impl BindingRuntime {
    pub(super) async fn assert_fresh(&self) {
        let rows = self
            .directory
            .registered_workspaces(&self.hub.machine, ORG)
            .await
            .unwrap();
        let expected = table(rows).unwrap();
        assert_eq!(
            self.hub.state.lock().unwrap().rows.as_ref(),
            Some(&expected)
        );
    }

    async fn drive_feed(&self) -> Feed<'_> {
        let mut feed = Feed {
            fixture: self,
            run: Box::pin(self.hub.run(self.directory.clone(), self.shutdown.clone())),
        };
        feed.publish().await;
        assert_eq!(feed.refreshes(), 1);
        feed
    }

    async fn add_credential(&self, index: u32) -> (SessionRef, ProviderSessionBinding) {
        let mut target = self.target.clone();
        let name = format!("other-{index}");
        target.session_id = name.clone().try_into().unwrap();
        let binding = ProviderSessionBinding::new(
            format!("019abcde-f001-7a23-8b45-0002{index:08x}")
                .parse()
                .unwrap(),
        );
        let write = SessionCredentialWrite::new(
            binding.central_session_id.clone(),
            self.attachment.machine_id.clone(),
            ORG.into(),
            ENROLLMENT.into(),
            self.attachment.workspace_id.clone(),
            StoredCredentialHarness::parse("claude").unwrap(),
            SERVICE.into(),
            ENDPOINT.into(),
            name.parse().unwrap(),
            vec![1, 2, 3],
        )
        .unwrap();
        self.credentials
            .lock()
            .await
            .save_session_credential(&write, 40)
            .await
            .unwrap();
        (target, binding)
    }

    pub(super) async fn launch_other(&self, index: u32) -> (SessionRef, ProviderSessionBinding) {
        let (target, binding) = self.add_credential(index).await;
        record_launch(&mut *self.sessions.lock().await, &target, &self.attachment).await;
        (target, binding)
    }
}

impl Feed<'_> {
    fn refreshes(&self) -> usize {
        self.fixture.hub.refreshes.load(Ordering::Relaxed)
    }

    fn builds(&self) -> usize {
        self.fixture.hub.builds.load(Ordering::Relaxed)
    }

    async fn publish(&mut self) {
        tokio::select! {
            biased;
            () = &mut self.run => panic!("hub exited before publication"),
            () = self.fixture.await_publication() => {}
        }
    }

    // One full poll consumes any ready watches. The hub counts at the entry
    // to the read, even when it immediately blocks on the writer's lock.
    async fn poll_once(&mut self) {
        tokio::task::unconstrained(poll_fn(|cx| {
            assert!(self.run.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        }))
        .await;
    }

    async fn settle_batch(&mut self) {
        let before = self.refreshes();
        // All writers have finished. With no other task using these stores,
        // only a pending directory read can hold the session lock. Poll through
        // every ready watch without a cooperative yield between reads.
        tokio::task::unconstrained(poll_fn(|cx| {
            assert!(self.run.as_mut().poll(cx).is_pending());
            if self.fixture.sessions.try_lock().is_ok() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }))
        .await;
        if self.refreshes() != before {
            // notify_one retains a single permit even for several publications.
            self.fixture.await_publication().await;
        }
    }

    async fn scope_barrier(&mut self) {
        let before = self.refreshes();
        self.fixture.notifier.notify();
        self.publish().await;
        self.poll_once().await;
        assert_eq!(self.refreshes(), before + 1);
    }

    async fn stop(self) {
        self.fixture.shutdown.cancel();
        self.run.await;
    }
}

enum BatchChange {
    Register(SessionRef, ProviderSessionBinding),
    Admit(u32),
    AddCredential(u32),
    FlipScope,
}

#[derive(Default)]
pub(super) struct WriteReach {
    writes: BTreeMap<WriteKind, usize>,
    all_three_ready: usize,
    operation_after_session: usize,
}

impl WriteReach {
    pub(super) fn assert_coverage(&self) {
        eprintln!("binding history writes: {:?}", self.writes);
        eprintln!(
            "batches with session, credential and scope ready together: {}, operation after session: {}",
            self.all_three_ready, self.operation_after_session
        );
        for kind in WriteKind::ALL {
            assert!(self.writes.contains_key(kind), "never exercised {kind:?}");
        }
        assert!(
            self.all_three_ready > 0,
            "never had all three watches ready"
        );
        assert!(
            self.operation_after_session > 0,
            "no operation followed a session write in a batch"
        );
    }

    async fn exercise_batch(&mut self, case: &hegel::TestCase, feed: &mut Feed<'_>, first: u32) {
        let fixture = feed.fixture;
        let mut changes = Vec::new();
        for offset in 0..case.draw(gs::integers::<u32>().min_value(1).max_value(3)) {
            let index = first + offset;
            changes.push(match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => {
                    let (target, binding) = fixture.launch_other(index).await;
                    BatchChange::Register(target, binding)
                }
                1 => BatchChange::Admit(index),
                2 => BatchChange::AddCredential(index),
                _ => BatchChange::FlipScope,
            });
        }
        // Drain prerequisites before observing the batch. Only the test drives
        // the feed future, so no publication can interleave with these commits.
        feed.settle_batch().await;
        fixture.assert_fresh().await;
        let watches = fixture.directory.subscribe_commits().await;
        let before = feed.refreshes();
        let operations_only = changes
            .iter()
            .all(|change| matches!(change, BatchChange::Admit(_)));
        let mut registered = false;
        let mut later_operation = false;
        for change in changes {
            match change {
                BatchChange::Register(target, binding) => {
                    fixture
                        .sessions
                        .lock()
                        .await
                        .save_provider_registration(&target, &fixture.attachment, &binding, 30)
                        .await
                        .unwrap();
                    registered = true;
                }
                BatchChange::Admit(index) => {
                    let mut store = fixture.sessions.lock().await;
                    let commits = store.subscribe_commits();
                    store
                        .admit(prompt_admission(&fixture.target, index))
                        .await
                        .unwrap();
                    assert!(commits.has_changed().unwrap());
                    later_operation |= registered;
                }
                BatchChange::AddCredential(index) => {
                    fixture.add_credential(index).await;
                }
                BatchChange::FlipScope => {
                    fixture.allowed.fetch_xor(true, Ordering::SeqCst);
                    fixture.notifier.notify();
                }
            }
        }
        let all_ready = registered
            && watches.sessions.has_changed().unwrap()
            && watches.credentials.has_changed().unwrap()
            && watches.read_scope.has_changed().unwrap();
        feed.settle_batch().await;
        if operations_only {
            assert_eq!(
                feed.refreshes(),
                before,
                "operation-only batch rebuilt the list"
            );
        }
        // The barrier's own refresh could otherwise hide a missed wake.
        fixture.assert_fresh().await;
        feed.scope_barrier().await;
        fixture.assert_fresh().await;
        self.all_three_ready += usize::from(all_ready);
        self.operation_after_session += usize::from(later_operation);
    }

    // A fresh suffix after the original history (which can park its hub
    // permanently). Credentials make registration and withdrawal observable.
    pub(super) async fn exercise_history(&mut self, case: hegel::TestCase) {
        let fixture = BindingRuntime::prepare(true).await;
        let mut feed = fixture.drive_feed().await;
        for step in 0..case.draw(gs::integers::<u32>().min_value(8).max_value(16)) {
            // Reserve a distinct identity for the single write and each batch slot.
            let index = step * 4;
            if case.draw(gs::booleans()) {
                Box::pin(self.exercise_batch(&case, &mut feed, index + 1)).await;
            }
            if case.draw(gs::booleans()) {
                fixture.allowed.fetch_xor(true, Ordering::SeqCst);
                feed.scope_barrier().await;
                fixture.assert_fresh().await;
            }
            let kind = case.draw(gs::sampled_from(WriteKind::ALL));
            let (target, binding) = fixture.add_credential(index).await;
            feed.publish().await;
            fixture.assert_fresh().await;
            let write = Box::pin(WriteCase::prepare(
                &mut *fixture.sessions.lock().await,
                kind,
                index,
                target,
                fixture.attachment.clone(),
                binding,
            ))
            .await;
            // Poll setup separately so it cannot supply the tested wake.
            let setup = feed.refreshes();
            feed.poll_once().await;
            if feed.refreshes() != setup {
                feed.publish().await;
            }
            fixture.assert_fresh().await;
            let full = feed.builds();
            let before = feed.refreshes();
            let commits = fixture.sessions.lock().await.subscribe_commits();

            Box::pin(write.apply(&mut *fixture.sessions.lock().await)).await;

            assert!(commits.has_changed().unwrap(), "{kind:?}");
            feed.poll_once().await;
            assert_eq!(
                feed.refreshes() - before,
                usize::from(kind.writes_session()),
                "{kind:?}"
            );
            if kind.writes_session() {
                feed.publish().await;
            }
            fixture.assert_fresh().await;
            assert_eq!(feed.builds(), full, "{kind:?} rebuilt the entire feed");
            *self.writes.entry(kind).or_default() += 1;
        }
        feed.stop().await;
    }
}

#[tokio::test]
async fn a_hundred_operations_do_not_rebuild_a_thousand_session_feed() {
    let fixture = BindingRuntime::prepare(true).await;
    fixture.write_credential(1).await;
    for index in 0..1_000 {
        let (target, binding) = fixture.launch_other(index).await;
        fixture
            .sessions
            .lock()
            .await
            .save_provider_registration(&target, &fixture.attachment, &binding, 30)
            .await
            .unwrap();
    }
    let mut feed = fixture.drive_feed().await;
    assert_eq!(
        fixture
            .hub
            .state
            .lock()
            .unwrap()
            .rows
            .as_ref()
            .unwrap()
            .len(),
        1_000
    );

    for index in 0..100 {
        let mut store = fixture.sessions.lock().await;
        let admission = prompt_admission(&fixture.target, index);
        let id = admission.operation_id.clone();
        store
            .admit_with_target(admission, Some(&fixture.target), None, None, || true)
            .await
            .unwrap()
            .unwrap();
        feed.poll_once().await;
        store.mark_may_have_dispatched(&id, 2).await.unwrap();
        feed.poll_once().await;
        finish_prompt(&mut store, &id).await;
        feed.poll_once().await;
        assert_eq!(feed.refreshes(), 1, "operation {index}");
    }
    feed.scope_barrier().await;
    assert_eq!(feed.refreshes(), 2);

    fixture.register_session().await;
    feed.publish().await;
    feed.poll_once().await;
    assert_eq!(feed.refreshes(), 3);
    assert_eq!(feed.builds(), 2);
    assert_eq!(
        fixture
            .hub
            .state
            .lock()
            .unwrap()
            .rows
            .as_ref()
            .unwrap()
            .len(),
        1_001
    );
    fixture.assert_fresh().await;
    feed.stop().await;
}

#[tokio::test]
async fn operation_during_a_failed_read_backoff_preserves_the_retry_deadline() {
    let fixture = BindingRuntime::prepare(true).await;
    fixture.write_credential(1).await;
    fixture.register_session().await;
    let mut feed = fixture.drive_feed().await;
    let mut original = fixture.connect(1, Some(1));

    fixture.overwrite_stored_generation(0).await;
    fixture.notifier.notify();
    feed.settle_batch().await;
    fixture.assert_fenced(&mut original).await;
    fixture.assert_retry_deadline(Duration::from_secs(1));
    let refreshes = feed.refreshes();

    // Repair without signalling. A retry restarted by this operation would
    // now fall half a second later than the original deadline.
    let half = Duration::from_millis(500);
    fixture.clock.advance(half).unwrap();
    let commits = fixture.directory.subscribe_commits().await;
    fixture.overwrite_stored_generation(2).await;
    assert_no_store_commits(&commits);
    fixture
        .sessions
        .lock()
        .await
        .admit(prompt_admission(&fixture.target, 1))
        .await
        .unwrap();
    assert!(commits.sessions.has_changed().unwrap());
    feed.poll_once().await;
    assert_eq!(feed.refreshes(), refreshes);
    fixture.assert_retry_deadline(half);
    fixture.assert_fenced(&mut original).await;

    fixture.clock.advance(half).unwrap();
    feed.settle_batch().await;
    assert_eq!(feed.refreshes(), refreshes + 1);
    fixture.connect(2, Some(2));
    fixture.assert_fresh().await;
    assert!(fixture.clock.active_waits().is_empty());
    feed.stop().await;
}

#[tokio::test]
async fn cancelled_registration_after_commit_still_publishes() {
    let fixture = BindingRuntime::prepare(true).await;
    fixture.write_credential(1).await;
    let mut feed = fixture.drive_feed().await;
    let mut pause = fixture
        .sessions
        .lock()
        .await
        .pause_next_admission_after_commit_for_test();
    tokio::select! {
        () = fixture.register_session() => panic!("registration escaped the pause"),
        () = pause.reached() => {}
    }
    // select dropped the caller with its commit signal still armed.
    feed.publish().await;
    fixture.connect(2, Some(1));
    fixture.assert_fresh().await;
    feed.stop().await;
}

#[tokio::test]
async fn refused_registration_never_wakes_and_costs_at_most_one_later_read() {
    let fixture = BindingRuntime::prepare(true).await;
    fixture.write_credential(1).await;
    let mut feed = fixture.drive_feed().await;
    let (commits, writes, mut pause) = {
        let mut store = fixture.sessions.lock().await;
        store.refuse_next_statement_commit_for_test();
        (
            store.subscribe_commits(),
            store.session_row_writes(),
            store.pause_next_write_before_commit_for_test(),
        )
    };
    let before = writes.load(Ordering::Relaxed);
    let save = async {
        fixture
            .sessions
            .lock()
            .await
            .save_provider_registration(&fixture.target, &fixture.attachment, &fixture.binding, 30)
            .await
    };
    let observe = async {
        pause.reached().await;
        assert_eq!(writes.load(Ordering::Relaxed), before + 1);
        assert!(!commits.has_changed().unwrap());
        pause.release();
    };
    let (result, ()) = tokio::join!(save, observe);
    assert!(result.is_err());
    assert!(!commits.has_changed().unwrap());
    feed.poll_once().await;
    assert_eq!(feed.refreshes(), 1);
    fixture.connect(1, None);
    fixture.assert_fresh().await;

    for index in 0..2 {
        fixture
            .sessions
            .lock()
            .await
            .admit(prompt_admission(&fixture.target, index))
            .await
            .unwrap();
        feed.poll_once().await;
        if index == 0 && feed.refreshes() == 2 {
            feed.publish().await;
        }
        assert!(feed.refreshes() <= 2);
        fixture.assert_fresh().await;
    }
    feed.scope_barrier().await;
    feed.stop().await;
}

#[tokio::test]
async fn first_wake_reads_both_registrations_when_second_write_is_uncommitted() {
    let fixture = BindingRuntime::prepare(true).await;
    fixture.write_credential(1).await;
    let (target, binding) = fixture.launch_other(1).await;
    let mut feed = fixture.drive_feed().await;
    fixture.register_session().await;
    let mut pause = fixture
        .sessions
        .lock()
        .await
        .pause_next_write_before_commit_for_test();
    let register_second = async {
        fixture
            .sessions
            .lock()
            .await
            .save_provider_registration(&target, &fixture.attachment, &binding, 30)
            .await
            .unwrap();
    };
    let observe = async {
        pause.reached().await;
        feed.poll_once().await;
        assert_eq!(feed.refreshes(), 2);
        fixture.connect(1, None);
        pause.release();
    };
    tokio::join!(register_second, observe);
    feed.publish().await;
    feed.poll_once().await;
    assert_eq!(feed.refreshes(), 2);
    assert_eq!(
        fixture
            .hub
            .state
            .lock()
            .unwrap()
            .rows
            .as_ref()
            .unwrap()
            .len(),
        2
    );
    fixture.assert_fresh().await;
    feed.stop().await;
}
