//! A session whose proof is unavailable cannot occupy another session's send slot.
#![expect(
    clippy::unwrap_used,
    reason = "Fail at the fixture or custody operation that did not finish."
)]

use central_link_client::{ReadyLinkLane, WriteBatchCommand};
use central_link_protocol::RequestStatusAnswer;
use runtime_primitives::SyncTime;
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_machine_core_store::{
    InboxStore, MachineLocalStore, OutboxCancellation, OutboxRequestKey, OutboxRequestStatus,
    OutboxStorage, PendingWriteState,
};
use switchboard_message_custody::{
    custody_link::{CustodyLink, CustodyLinkError},
    outbox_dispatch::OutboxDispatcher,
    outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
    session_proof::{
        LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
        RequestSessionProofRefusal,
    },
};
use workspace_ids::{MachineId, RequestId, SessionRef};
use workspace_model::Caller;

use super::{
    batch_replay::{
        KnownRecipient, NoFlushJitter, ScriptedBatchLane, ScriptedCommand, new_admission,
        post_created,
    },
    fixture_session_proof::fixture_proof,
    outbox_timing::{manual_clock, open_outbox, thread_post},
    worker_orphans::{flush_event, scoped_query, start_worker},
};

struct SelectiveProof {
    unavailable: SessionRef,
    failure: RequestSessionProofRefusal,
    recovered: AtomicBool,
}

impl SelectiveProof {
    fn check(&self, address: &SessionRef) -> Result<(), RequestSessionProofRefusal> {
        if address == &self.unavailable && !self.recovered.load(Ordering::Acquire) {
            return Err(self.failure);
        }
        Ok(())
    }
}

impl RequestSessionProofProvider for SelectiveProof {
    fn current_local_binding<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call> {
        Box::pin(async move { self.check(address) })
    }

    fn current_proof<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> RequestSessionProofFuture<'call> {
        Box::pin(async move { self.check(address).map(|()| fixture_proof()) })
    }
}

fn fixture_machine() -> MachineId {
    "019f0000-0000-7000-8000-000000000011".parse().unwrap()
}

fn selective_proof(failure: RequestSessionProofRefusal) -> Arc<SelectiveProof> {
    Arc::new(SelectiveProof {
        unavailable: SessionRef {
            machine_id: fixture_machine(),
            session_id: "missing-proof".parse().unwrap(),
        },
        failure,
        recovered: AtomicBool::new(false),
    })
}

fn members(command: &WriteBatchCommand) -> Vec<RequestId> {
    command
        .requests
        .requests()
        .iter()
        .map(|member| member.payload().write_request_id().unwrap().clone())
        .collect()
}

#[tokio::test]
async fn a_missing_proof_keeps_other_batch_members_and_prior_send_evidence() {
    use RequestSessionProofRefusal::{NotRegistered, TemporarilyUnavailable};
    for (failure, unavailable, sent_before) in [
        (NotRegistered, 0, false),
        (NotRegistered, 1, true),
        (TemporarilyUnavailable, 0, true),
        (TemporarilyUnavailable, 1, false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("machine_local.sqlite");
        let mut writes = [thread_post(531), thread_post(532), thread_post(533)];
        let proof = selective_proof(failure);
        writes[unavailable].caller = Caller::Session(proof.unavailable.clone());
        let held = &writes[unavailable];
        let mark_ms = held.flush_at_ms;
        let opened_at = mark_ms - 20_000;
        let clock = manual_clock(opened_at);
        let admitted = new_admission(fixture_machine(), clock.clone());
        let lane = ScriptedBatchLane::new(admitted.clone(), clock.clone(), BTreeSet::new());
        let mut seed = open_outbox(&path).await;
        seed.insert(held, opened_at).await.unwrap();
        if sent_before {
            let claim = seed
                .claim_next_batch(mark_ms, 1, opened_at, opened_at, &BTreeSet::new())
                .await
                .unwrap();
            assert_eq!(claim.healthy.writes[0].request, held.request);
            let returned = seed
                .return_unanswered(std::slice::from_ref(&held.request), opened_at)
                .await
                .unwrap();
            assert!(returned.healthy.is_empty());
            assert!(returned.corrupt_rows.is_empty());
        }
        let ready: Vec<_> = writes
            .iter()
            .filter(|write| write.request != held.request)
            .collect();
        for write in &ready {
            seed.insert(write, opened_at).await.unwrap();
        }
        let mut work =
            OutboxWork::new(Box::new(seed), clock.clone()).with_session_proof(proof.clone());
        let mut dispatcher = OutboxDispatcher::default();
        clock.advance(Duration::from_secs(20)).unwrap();
        let mark = SyncTime::from_unix_millis(mark_ms);
        let prepared = dispatcher
            .prepare_at_mark(
                &mut work,
                admitted.connection.clone(),
                admitted.clock_anchor,
                mark,
            )
            .await
            .unwrap();
        assert!(
            prepared.batch.is_some(),
            "the caller without proof must not prevent the healthy writes from forming a batch: {:?}",
            prepared.report.issues,
        );
        let batch = prepared.batch.unwrap();
        let expected: Vec<_> = ready.iter().map(|write| write.request.clone()).collect();
        assert_eq!(members(&batch.command()), expected);
        let disposition = lane.submit_write_batch(batch.command()).await;
        let completed = dispatcher
            .settle_batch(&mut work, batch, disposition)
            .await
            .unwrap();
        assert_eq!(
            completed
                .answered
                .iter()
                .map(|answer| answer.request.clone())
                .collect::<Vec<_>>(),
            expected
        );
        let mut saved = open_outbox(&path).await;
        let pending = saved.pending_for(&held.caller).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, held.request);
        assert_eq!(pending[0].flush_at_ms, mark_ms);
        assert!(matches!(
            (sent_before, &pending[0].state),
            (true, PendingWriteState::SentAnswerLost { .. })
                | (false, PendingWriteState::Unsent { .. }),
        ));
        for write in ready {
            assert!(matches!(
                saved
                    .scoped_request_status(&write.caller, &request_key(write))
                    .await
                    .unwrap(),
                OutboxRequestStatus::Answered(_)
            ));
        }
        if failure == TemporarilyUnavailable {
            proof.recovered.store(true, Ordering::Release);
            assert!(
                dispatcher
                    .prepare_at_mark(
                        &mut work,
                        admitted.connection.clone(),
                        admitted.clock_anchor,
                        mark
                    )
                    .await
                    .unwrap()
                    .batch
                    .is_none()
            );
            clock.advance(Duration::from_secs(60)).unwrap();
            let retried = dispatcher
                .prepare_at_mark(
                    &mut work,
                    admitted.connection.clone(),
                    admitted.clock_anchor,
                    SyncTime::from_unix_millis(mark_ms + 60_000),
                )
                .await
                .unwrap()
                .batch
                .unwrap();
            assert_eq!(
                members(&retried.command()).as_slice(),
                std::slice::from_ref(&held.request)
            );
        } else {
            clock.advance(Duration::from_secs(900)).unwrap();
            let ended = work.end_due_writes().await.unwrap();
            let expected = if sent_before {
                OutboxCancellation::NotConfirmedWithin15Minutes
            } else {
                OutboxCancellation::NotSentWithin15Minutes
            };
            assert!(
                matches!(ended.as_slice(), [write] if write.request_id == held.request && write.reason == expected)
            );
        }
    }
}

fn request_key(item: &switchboard_machine_core_store::NewOutboxItem) -> OutboxRequestKey {
    OutboxRequestKey {
        request_id: item.request.clone(),
        scope: item.payload.request_scope(),
    }
}

#[tokio::test]
async fn a_missing_proof_on_the_first_orphan_keeps_later_status_probes_live() {
    use RequestSessionProofRefusal::{NotRegistered, TemporarilyUnavailable};
    for failure in [NotRegistered, TemporarilyUnavailable] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("machine_local.sqlite");
        let mut oldest = thread_post(541);
        let healthy = thread_post(542);
        let proof = selective_proof(failure);
        oldest.caller = Caller::Session(proof.unavailable.clone());
        let now = oldest.flush_at_ms - 20_000;
        let clock = manual_clock(now);
        let admitted = new_admission(fixture_machine(), clock.clone());
        let lane = Arc::new(ScriptedBatchLane::new(
            admitted,
            clock.clone(),
            BTreeSet::new(),
        ));
        let mut seed = open_outbox(&path).await;
        seed.insert(&oldest, now - 1).await.unwrap();
        seed.insert(&healthy, now).await.unwrap();
        let claimed = seed
            .claim_next_batch(healthy.flush_at_ms, 2, now, now, &BTreeSet::new())
            .await
            .unwrap();
        assert_eq!(
            claimed
                .healthy
                .writes
                .iter()
                .map(|write| &write.request)
                .collect::<Vec<_>>(),
            [&oldest.request, &healthy.request]
        );
        let answer = post_created(104);
        lane.script_status_answer(
            healthy.caller.clone(),
            scoped_query(&healthy),
            RequestStatusAnswer::Answered(answer.clone()),
        );
        let work = OutboxWork::new(Box::new(seed), clock.clone()).with_session_proof(proof);
        let inbox = RecipientInbox::new(
            InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
            fixture_machine(),
            Arc::new(KnownRecipient),
            clock.clone(),
        );
        let custody = CustodyLink::new(lane.clone(), clock, Arc::new(NoFlushJitter), work, inbox);
        let (calls, group, mut events) = start_worker(custody);
        let report = flush_event(&mut events, "the later orphan's checked status").await;
        assert!(
            matches!(report.answered.as_slice(), [answered] if answered.request == healthy.request && answered.reply == answer)
        );
        assert!(matches!(
            lane.take_calls().as_slice(),
            [ScriptedCommand::RequestStatus(command)] if command.query.request_id == healthy.request
        ));
        assert!(matches!(
            calls.pending_writes(oldest.caller.clone()).await,
            Err(CustodyLinkError::LocalSessionBinding(reason)) if reason == failure
        ));
        let mut saved = open_outbox(&path).await;
        assert_eq!(
            saved
                .scoped_request_status(&oldest.caller, &request_key(&oldest))
                .await
                .unwrap(),
            OutboxRequestStatus::Sent
        );
        assert!(matches!(
            saved
                .scoped_request_status(&healthy.caller, &request_key(&healthy))
                .await
                .unwrap(),
            OutboxRequestStatus::Answered(_)
        ));
        group.request_stop();
        group.join().await.unwrap();
    }
}
