//! Force the real bounded-channel publication to overlap the reader ending, and check what a
//! prompt reports when nobody was left to capture its reply text.

use super::*;
use crate::owner_wire::{
    output_stop_tests::ReplyRecorder,
    turn_quota::{QuotaFuture, TurnQuota, TurnQuotaInspector},
};
use provider_session_machines::{
    SessionGeneration,
    session_owner::{AuthorizationTarget, OwnerIncarnation, ProviderWireFailure},
};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc as blocking,
    },
    thread,
};
use switchboard_harness_contracts::InputId;
use tokio::sync::oneshot;
use tokio_util::task::TaskTracker;
use uuid::Uuid;

fn authorization() -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        run: SessionGeneration::from_number(1),
        input_id: InputId::generate(),
        authorization_seq: 1,
        target: AuthorizationTarget::NewTurn,
    }
}

type WireReply = Option<Result<serde_json::Value, Error>>;

fn terminal(wire: WireReply) -> (PromptTerminal, oneshot::Receiver<WorkReply>) {
    let (reply, receipt) = oneshot::channel();
    let terminal = PromptTerminal::new(
        TurnId(Uuid::now_v7()),
        false,
        authorization(),
        wire,
        Box::new(ReplyRecorder(reply)),
    );
    (terminal, receipt)
}

fn answered(stop_reason: &str) -> WireReply {
    Some(Ok(serde_json::json!({"stopReason": stop_reason})))
}

fn outcome(receipt: &mut oneshot::Receiver<WorkReply>) -> WireOutcome<PromptCompletion> {
    match receipt.try_recv().expect("the terminal settled its reply") {
        WorkReply::Dispatch(DispatchResult::PromptFinished { outcome, .. }) => outcome,
        other => panic!("expected a finished prompt, got {other:?}"),
    }
}

fn not_captured(stop_reason: StopReason) -> WireOutcome<PromptCompletion> {
    WireOutcome::Confirmed(PromptCompletion {
        turn_usage: None,
        stop_reason,
        local_cause: Some(LocalCause::Other("outputNotCaptured".to_owned())),
        response: String::new(),
    })
}

/// How a terminal can end with nobody left to capture its reply text.
#[derive(Clone, Copy, Debug)]
enum NoReader {
    NeverHadOne,
    Closed,
    Full,
    DroppedByReader,
}

const NO_READER: [NoReader; 4] = [
    NoReader::NeverHadOne,
    NoReader::Closed,
    NoReader::Full,
    NoReader::DroppedByReader,
];

/// Ends `terminal` that way. The first terminal in a full channel is this function's own.
fn end_without_reader(terminal: PromptTerminal, way: NoReader) {
    match way {
        NoReader::NeverHadOne => terminal.route(None),
        NoReader::Closed => {
            let (sender, receiver) = prompt_terminal_channel();
            drop(receiver);
            terminal.route(Some(sender));
        }
        NoReader::Full => {
            let (sender, receiver) = prompt_terminal_channel();
            let (first, first_receipt) = self::terminal(answered("end_turn"));
            assert!(sender.sender.try_send(first).is_ok(), "one slot is free");
            terminal.route(Some(sender));
            drop(receiver);
            drop(first_receipt);
        }
        NoReader::DroppedByReader => drop(terminal),
    }
}

#[test]
fn an_answered_prompt_whose_text_nobody_captured_says_so_and_keeps_its_stop_reason() {
    for way in NO_READER {
        for (wire, stop_reason) in [
            ("end_turn", StopReason::EndTurn),
            ("max_tokens", StopReason::MaxTokens),
            ("cancelled", StopReason::Cancelled),
        ] {
            let (terminal, mut receipt) = terminal(answered(wire));

            end_without_reader(terminal, way);

            assert_eq!(
                outcome(&mut receipt),
                not_captured(stop_reason),
                "{way:?} after {wire}"
            );
        }
    }
}

#[test]
fn a_prompt_with_no_readable_answer_stays_unknown_when_nobody_captured_it() {
    for way in NO_READER {
        for wire in [None, Some(Ok(serde_json::json!({"unexpected": true})))] {
            let (terminal, mut receipt) = terminal(wire.clone());

            end_without_reader(terminal, way);

            assert_eq!(
                outcome(&mut receipt),
                WireOutcome::Unknown,
                "{way:?} after {wire:?}"
            );
        }
    }
}

#[test]
fn a_coded_refusal_stays_a_failed_prompt_when_nobody_captured_it() {
    for way in NO_READER {
        let (terminal, mut receipt) = terminal(Some(Err(Error::invalid_params())));

        end_without_reader(terminal, way);

        assert!(
            matches!(
                receipt.try_recv().expect("settled"),
                WorkReply::Dispatch(DispatchResult::PromptFailed { failure, .. })
                    if failure.code == -32602
            ),
            "{way:?}"
        );
    }
}

#[test]
fn a_turn_the_reader_read_whole_may_really_have_no_text() {
    let (terminal, mut receipt) = terminal(answered("end_turn"));

    terminal.finish(String::new(), None);

    assert_eq!(
        outcome(&mut receipt),
        WireOutcome::Confirmed(PromptCompletion {
            turn_usage: None,
            stop_reason: StopReason::EndTurn,
            local_cause: None,
            response: String::new(),
        })
    );
}

/// Reports every text it is asked about as spent quota.
#[derive(Default)]
struct SpentQuota(AtomicUsize);

impl SpentQuota {
    fn failure() -> ProviderWireFailure {
        ProviderWireFailure {
            kind: provider_session_machines::session_owner::ProviderWireFailureKind::QuotaExhausted,
            code: 429,
            correlation_id: uuid::uuid!("01981f2b-d79c-7abc-8000-000000000002"),
        }
    }
}

impl TurnQuotaInspector for SpentQuota {
    fn capture<'a>(&'a self, _session: &'a str) -> QuotaFuture<'a, Option<i64>> {
        Box::pin(async { None })
    }

    fn inspect<'a>(
        &'a self,
        _session: &'a str,
        _cursor: Option<i64>,
        _response: &'a str,
    ) -> QuotaFuture<'a, Option<ProviderWireFailure>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Some(Self::failure()) })
    }

    fn coded_exhaustion(&self, _session: &str) -> ProviderWireFailure {
        Self::failure()
    }
}

#[tokio::test]
async fn quota_is_read_from_captured_text_only() {
    let spent = Arc::new(SpentQuota::default());
    let replies = TaskTracker::new();
    let with_quota = async |terminal: PromptTerminal| {
        let mut quota = TurnQuota::new(
            Arc::clone(&spent) as Arc<dyn TurnQuotaInspector>,
            "session".to_owned(),
        );
        quota.capture(&replies).await;
        terminal.with_quota(Some(Box::new(quota)))
    };

    for way in NO_READER {
        let (uncaptured, mut receipt) = terminal(answered("end_turn"));
        end_without_reader(with_quota(uncaptured).await, way);
        assert_eq!(
            outcome(&mut receipt),
            not_captured(StopReason::EndTurn),
            "{way:?}"
        );
    }
    assert_eq!(
        spent.0.load(Ordering::SeqCst),
        0,
        "missing text is no evidence about the quota"
    );

    let (captured, receipt) = terminal(answered("end_turn"));
    with_quota(captured)
        .await
        .finish("RESOURCE_EXHAUSTED".to_owned(), None);
    assert!(matches!(
        receipt.await.expect("the inspected reply"),
        WorkReply::Dispatch(DispatchResult::PromptFailed { failure, .. })
            if failure == SpentQuota::failure()
    ));
    assert_eq!(spent.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reader_close_collects_publication_from_an_already_granted_terminal_permit() {
    let (sender, mut receiver) = prompt_terminal_channel();
    let surviving_sender = sender.clone();
    let (terminal, mut receipt) = terminal(answered("end_turn"));
    let (permit_taken, permit_held) = oneshot::channel();
    let (publish, allow) = blocking::channel();
    let producer = thread::spawn(move || {
        let _publication = sender.publication.lock().expect("publication gate");
        let permit = sender
            .sender
            .try_reserve()
            .expect("the real queue grants capacity");
        permit_taken.send(()).expect("witness the held permit");
        allow.recv().expect("release the real publication");
        permit.send(terminal);
    });
    permit_held
        .await
        .expect("the producer owns capacity but has not published");

    let (waiting, mut closing) = oneshot::channel();
    receiver.close_waiting = Some(waiting);
    let (ended, mut reader_ended) = oneshot::channel();
    let reader = thread::spawn(move || {
        drop(receiver);
        ended.send(()).expect("witness the reader's completion");
    });
    // With the gate, the real close can prove it is waiting on publication.
    // With no gate, the receiver instead finishes before the permit is used.
    tokio::select! {
        _ = &mut closing => {}
        _ = &mut reader_ended => {}
    }
    publish
        .send(())
        .expect("allow publication at the decided close state");
    producer.join().expect("producer finished");
    reader.join().expect("reader finished");
    let settled_while_sender_lived = outcome(&mut receipt);
    drop(surviving_sender);
    assert_eq!(
        settled_while_sender_lived,
        not_captured(StopReason::EndTurn),
        "the reader must settle a terminal published across close while a sender clone still lives",
    );
}

#[test]
fn a_prompt_that_met_a_lost_session_says_when_the_session_went() {
    use crate::LostSession;
    use provider_session_machines::session_owner::ProviderWireFailureKind as Kind;
    for (lost_session, kind) in [
        (Some(LostSession::BeforeThePrompt), Kind::SessionNotFound),
        (
            Some(LostSession::DuringTheTurn),
            Kind::SessionLostDuringTurn,
        ),
        // A file of the prompt that the agent cannot find ends no session.
        (None, Kind::ResourceNotFound),
    ] {
        let (terminal, mut receipt) = terminal(Some(Err(Error::resource_not_found(None))));

        terminal
            .with_lost_session(lost_session)
            .finish(String::new(), None);

        assert!(
            matches!(
                receipt.try_recv().expect("the terminal settled its reply"),
                WorkReply::Dispatch(DispatchResult::PromptFailed { failure, .. })
                    if failure.kind == kind
            ),
            "{lost_session:?}"
        );
    }
}

#[test]
fn captured_agy_prompt_results_keep_each_turn_usage_separate() {
    let capture: serde_json::Value =
        serde_json::from_str(include_str!("agy_acp_usage_fixture.json")).unwrap();
    let turns = capture["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 3);
    for turn in turns {
        let (terminal, mut receipt) = terminal(Some(Ok(turn["acpPromptResult"].clone())));
        terminal.finish(String::new(), None);
        let WireOutcome::Confirmed(reply) = outcome(&mut receipt) else {
            panic!("captured prompt did not complete");
        };
        let usage = reply.turn_usage.expect("usage on completion");
        let transcript = &turn["transcriptRow"];
        assert_eq!(usage.input_tokens, transcript["input_tokens"].as_u64());
        assert_eq!(
            usage.cached_read_tokens,
            transcript["cache_read_tokens"].as_u64()
        );
        assert_eq!(usage.cache_write_tokens, Some(0));
        assert_eq!(usage.output_tokens, transcript["output_tokens"].as_u64());
    }
}
