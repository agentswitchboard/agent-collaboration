//! Any order of prompts, closes, reopens, Router restarts, refused loads and cancels on two
//! sessions: a prompt is sent once, or refused with a true reason and never sent.
#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "A Host or fixture that does not do its part must fail its test."
)]

use super::lifecycle_host::{
    LifecycleHost, PromptCall, SHORT_WAIT, conversation_failure, cursor_reactive, human,
    private_root, prompt_texts,
};
use super::prompt_loads_session::{cancel, close, reopen};
use collaboration_protocol::{
    ConversationOperationFailureKind, ConversationOperationSettlement,
    ConversationOperationWaitOutput, MessageDelivery, OperationId, ProviderIdentity,
    ProviderOperationEffect, SessionRef,
};
use hegel::generators::{self as gs, Generator as _};
use reach_test_support::ReachTracker;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug)]
enum Step {
    Prompt(usize),
    /// Two prompts, the second sent when the first is on record.
    TwoPrompts(usize),
    PromptThenCancel(usize),
    PromptThenClose(usize),
    Close(usize),
    Reopen(usize),
    Restart,
    RefuseLoads(bool),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Loaded {
    Yes,
    No,
    /// A cancelled prompt left its load running.
    Perhaps,
}

struct Session {
    target: SessionRef,
    open: bool,
    loaded: Loaded,
}

#[derive(Debug, Eq, PartialEq)]
enum End {
    Sent,
    NotSent {
        kind: ConversationOperationFailureKind,
        reason: String,
    },
}

struct Rig {
    folder: tempfile::TempDir,
    host: Option<LifecycleHost>,
    owner: ProviderIdentity,
    receipts: Vec<PathBuf>,
    refuse: bool,
    sessions: Vec<Session>,
    prompts: usize,
}

impl Rig {
    async fn new() -> Self {
        let mut rig = Self {
            folder: tempfile::tempdir().expect("receipt folder"),
            host: None,
            owner: human("history-owner"),
            receipts: Vec::new(),
            refuse: false,
            sessions: Vec::new(),
            prompts: 0,
        };
        rig.start(private_root()).await;
        for _ in 0..2 {
            let target = rig.host().create(&rig.owner).await;
            rig.sessions.push(Session {
                target,
                open: true,
                loaded: Loaded::Yes,
            });
        }
        rig
    }

    async fn start(&mut self, root: tempfile::TempDir) {
        let receipt = self
            .folder
            .path()
            .join(format!("wire-{}.json", self.receipts.len()));
        self.receipts.push(receipt.clone());
        self.write_refusal();
        let behaviours = ["advertise-close", "refuse-load"];
        self.host =
            Some(LifecycleHost::start_in(root, cursor_reactive(&receipt, &behaviours)).await);
    }

    async fn stop(&mut self) -> tempfile::TempDir {
        let (root, stopped) = self.host.take().expect("a running Host").stop().await;
        stopped.expect("Host shutdown");
        root
    }

    fn host(&self) -> &LifecycleHost {
        self.host.as_ref().expect("a running Host")
    }

    fn write_refusal(&self) {
        let receipt = self.receipts.last().expect("a receipt");
        let file = PathBuf::from(format!("{}.refuse-load", receipt.display()));
        if self.refuse {
            std::fs::write(file, b"").expect("loads are refused");
        } else if file.exists() {
            std::fs::remove_file(file).expect("loads work");
        }
    }

    fn sent(&self, text: &str) -> usize {
        self.receipts
            .iter()
            .flat_map(|receipt| prompt_texts(receipt))
            .filter(|sent| sent == text)
            .count()
    }

    fn send(&mut self, session: usize) -> (OperationId, String, PromptCall) {
        self.prompts += 1;
        let text = format!("prompt-{}", self.prompts);
        let operation = OperationId::generate();
        let call = self.host().spawn_prompt_as(
            &self.sessions[session].target,
            (&self.owner, &self.owner),
            operation.clone(),
            &text,
            SHORT_WAIT,
            MessageDelivery::Queue,
        );
        (operation, text, call)
    }

    /// The prompt's end, checked against what reached the program.
    async fn end(&self, operation: &OperationId, text: &str, call: PromptCall) -> End {
        let answer = call.await.expect("prompt task");
        let end = match (self.host().show(operation).await, answer) {
            // Refused before it was admitted: the answer is all there is.
            (Err(_), Err(collaboration_client::ConversationClientError::Client(error))) => {
                not_sent(&error)
            }
            _ => match self.host().wait(operation).await {
                Ok(waited) => match waited.output {
                    ConversationOperationWaitOutput::Available {
                        settlement: ConversationOperationSettlement::PromptCompleted { .. },
                    } => End::Sent,
                    other => panic!("{text} has an end: {other:?}"),
                },
                Err(error) => not_sent(&error),
            },
        };
        assert_eq!(
            self.sent(text),
            usize::from(end == End::Sent),
            "{text}: {end:?}"
        );
        end
    }

    /// The end of a prompt that nothing else disturbed.
    fn check_quiet(&mut self, session: usize, end: &End, reach: &Mutex<ReachTracker>) {
        let refuse = self.refuse;
        let state = &mut self.sessions[session];
        let label = match end {
            End::Sent => {
                assert!(state.open, "nothing is sent to a closed session");
                assert!(
                    !(refuse && state.loaded == Loaded::No),
                    "the load was refused"
                );
                let loaded = std::mem::replace(&mut state.loaded, Loaded::Yes);
                if loaded == Loaded::Yes {
                    "sent live"
                } else {
                    "loaded and sent"
                }
            }
            End::NotSent { kind, .. } if !state.open => {
                assert_eq!(*kind, ConversationOperationFailureKind::SessionClosed);
                "refused closed"
            }
            End::NotSent { reason, .. } => {
                assert!(refuse && state.loaded != Loaded::Yes, "{reason}");
                assert!(
                    reason.starts_with("the provider refused to restore"),
                    "{reason}"
                );
                state.loaded = Loaded::No;
                "load refused"
            }
        };
        reach.lock().expect("reach").mark(label);
    }

    async fn apply(&mut self, step: Step, reach: &Mutex<ReachTracker>) {
        let mark = |label| reach.lock().expect("reach").mark(label);
        match step {
            Step::Prompt(session) => {
                let (operation, text, call) = self.send(session);
                let end = self.end(&operation, &text, call).await;
                self.check_quiet(session, &end, reach);
            }
            Step::TwoPrompts(session) => {
                let (first, first_text, first_call) = self.send(session);
                self.on_record(&first, &first_call).await;
                let (second, second_text, second_call) = self.send(session);
                let first_end = self.end(&first, &first_text, first_call).await;
                self.check_quiet(session, &first_end, reach);
                let second_end = self.end(&second, &second_text, second_call).await;
                self.check_quiet(session, &second_end, reach);
                if (&first_end, &second_end) == (&End::Sent, &End::Sent) {
                    let sent = prompt_texts(self.receipts.last().expect("a receipt"));
                    let place = |text: &str| sent.iter().position(|sent| sent == text);
                    assert!(place(&first_text) < place(&second_text), "{sent:?}");
                    mark("two in order");
                }
            }
            Step::PromptThenCancel(session) => {
                let (operation, text, call) = self.send(session);
                self.on_record(&operation, &call).await;
                let target = self.sessions[session].target.clone();
                let taken = cancel(self.host(), &target, &self.owner, &operation).await;
                let end = self.end(&operation, &text, call).await;
                let state = &mut self.sessions[session];
                if let End::NotSent { kind, reason } = &end {
                    let true_reason = match reason.as_str() {
                        "cancelled before sending" | "not sent: cancelled from the queue" => taken,
                        _ if !state.open => {
                            *kind == ConversationOperationFailureKind::SessionClosed
                        }
                        _ => self.refuse && reason.starts_with("the provider refused to restore"),
                    };
                    assert!(true_reason, "{end:?}, cancel taken: {taken}");
                    if state.open && state.loaded == Loaded::No {
                        state.loaded = Loaded::Perhaps;
                    }
                } else {
                    assert!(state.open, "nothing is sent to a closed session");
                    state.loaded = Loaded::Yes;
                }
                mark("cancel");
            }
            Step::PromptThenClose(session) => {
                if !self.sessions[session].open {
                    return;
                }
                let (operation, text, call) = self.send(session);
                self.on_record(&operation, &call).await;
                let target = self.sessions[session].target.clone();
                close(self.host(), &target, &self.owner).await;
                let _sent_once_or_not_at_all = self.end(&operation, &text, call).await;
                let state = &mut self.sessions[session];
                (state.open, state.loaded) = (false, Loaded::No);
                mark("close");
            }
            Step::Close(session) => {
                if self.sessions[session].open {
                    let target = self.sessions[session].target.clone();
                    close(self.host(), &target, &self.owner).await;
                    let state = &mut self.sessions[session];
                    (state.open, state.loaded) = (false, Loaded::No);
                }
            }
            Step::Reopen(session) => {
                if !self.sessions[session].open {
                    let target = self.sessions[session].target.clone();
                    reopen(self.host(), &target, &self.owner).await;
                    self.sessions[session].open = true;
                }
            }
            Step::Restart => {
                let root = self.stop().await;
                self.start(root).await;
                for session in &mut self.sessions {
                    session.loaded = Loaded::No;
                }
                mark("restart");
            }
            Step::RefuseLoads(refuse) => {
                self.refuse = refuse;
                self.write_refusal();
            }
        }
    }

    /// Until the prompt is on record, or was refused before that.
    async fn on_record(&self, operation: &OperationId, call: &PromptCall) {
        while self.host().show(operation).await.is_err() && !call.is_finished() {
            tokio::task::yield_now().await;
        }
    }
}

fn not_sent(error: &collaboration_client::ClientError) -> End {
    let failure = conversation_failure(error);
    assert_eq!(failure.effect, ProviderOperationEffect::None, "{failure:?}");
    End::NotSent {
        kind: failure.kind,
        reason: String::from(failure.message),
    }
}

/// The steps that reach every label, whatever came before them.
fn every_label(one: usize) -> Vec<Step> {
    let other = 1 - one;
    vec![
        Step::RefuseLoads(false),
        Step::Reopen(one),
        Step::Close(one),
        Step::Prompt(one),
        Step::Reopen(one),
        Step::RefuseLoads(true),
        Step::Prompt(one),
        Step::RefuseLoads(false),
        Step::TwoPrompts(one),
        Step::Prompt(one),
        Step::Reopen(other),
        Step::Restart,
        Step::PromptThenCancel(one),
        Step::PromptThenClose(other),
        Step::Prompt(other),
    ]
}

#[test]
fn every_prompt_is_sent_once_or_refused_with_a_true_reason() {
    let reach = Mutex::new(ReachTracker::new(&[
        "sent live",
        "loaded and sent",
        "refused closed",
        "load refused",
        "two in order",
        "cancel",
        "close",
        "restart",
    ]));
    hegel::Hegel::new(|tc| {
        let session = || gs::integers::<usize>().min_value(0).max_value(1);
        let step = hegel::one_of!(
            session().map(Step::Prompt),
            session().map(Step::TwoPrompts),
            session().map(Step::PromptThenCancel),
            session().map(Step::PromptThenClose),
            session().map(Step::Close),
            session().map(Step::Reopen),
            gs::just(Step::Restart),
            gs::booleans().map(Step::RefuseLoads),
        );
        let mut steps = tc.draw(gs::vecs(step).max_size(16));
        steps.extend(every_label(tc.draw(session())));
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async {
                let mut rig = Rig::new().await;
                for step in steps {
                    rig.apply(step, &reach).await;
                }
                rig.stop().await;
            });
    })
    // Every case starts and restarts real Hosts.
    .settings(
        hegel::Settings::new()
            .test_cases(3)
            .database(None)
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    reach.lock().expect("reach").assert_all_reached();
}
