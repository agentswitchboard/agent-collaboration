//! The first request of a session while its account's program is slow to answer.
use super::{ReachTracker, drain};
use codex_router_host::session_owner_calls::InputAcceptance;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationPromptRequest,
    ConversationResumeRequest, MessageDelivery, OperationId, ProviderIdentity,
    ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use hegel::generators as gs;
use std::{path::Path, sync::Arc, time::Duration};

/// The time the Router gives its own bookkeeping, which the program's start is no part of.
const BOOKKEEPING_LIMIT_MS: u64 = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FirstRequest {
    Load,
    Resume,
    Prompt,
    Create,
    /// A create on programs that already run, which first checks every account.
    CreateAccountCheck,
    /// A delivery on a session's planned run. It is sent only to a program that already runs,
    /// so what it waits for is that program's account check.
    QueuedDelivery,
}

impl FirstRequest {
    const ALL: [Self; 6] = [
        Self::Load,
        Self::Resume,
        Self::Prompt,
        Self::Create,
        Self::CreateAccountCheck,
        Self::QueuedDelivery,
    ];

    const fn longest_wait_ms(self) -> u64 {
        match self {
            Self::Load | Self::Resume | Self::Prompt | Self::Create => 60_000,
            // The account check itself ends at twelve seconds.
            Self::CreateAccountCheck | Self::QueuedDelivery => 11_999,
        }
    }

    const fn reach_label(self, over_the_limit: bool) -> &'static str {
        match (self, over_the_limit) {
            (Self::Load, false) => "load within ten seconds",
            (Self::Load, true) => "load over ten seconds",
            (Self::Resume, false) => "resume within ten seconds",
            (Self::Resume, true) => "resume over ten seconds",
            (Self::Prompt, false) => "prompt within ten seconds",
            (Self::Prompt, true) => "prompt over ten seconds",
            (Self::Create, false) => "create within ten seconds",
            (Self::Create, true) => "create over ten seconds",
            (Self::CreateAccountCheck, false) => "create account check within ten seconds",
            (Self::CreateAccountCheck, true) => "create account check over ten seconds",
            (Self::QueuedDelivery, false) => "delivery within ten seconds",
            (Self::QueuedDelivery, true) => "delivery over ten seconds",
        }
    }

    /// Every request the agent must read for this one, in order. A created session is counted
    /// apart, because the agent names it.
    const fn agent_requests(self) -> &'static [&'static str] {
        match self {
            Self::Load => &["session/load"],
            Self::Resume => &["session/resume"],
            Self::Prompt | Self::QueuedDelivery => &["session/load", "session/prompt"],
            Self::Create | Self::CreateAccountCheck => &[],
        }
    }

    fn settled_by(self, settlement: &ConversationOperationSettlement) -> bool {
        match self {
            Self::Load => matches!(settlement, ConversationOperationSettlement::Loaded { .. }),
            Self::Resume => matches!(settlement, ConversationOperationSettlement::Resumed { .. }),
            Self::Prompt | Self::QueuedDelivery => matches!(
                settlement,
                ConversationOperationSettlement::PromptCompleted { .. }
            ),
            Self::Create | Self::CreateAccountCheck => {
                matches!(settlement, ConversationOperationSettlement::Created { .. })
            }
        }
    }
}

fn actor() -> ProviderIdentity {
    serde_json::from_value(serde_json::json!({"humanId":"mock-owner"})).expect("fixture owner")
}

fn load_request(
    operation_id: OperationId,
    target: SessionRef,
    root: &Path,
) -> ConversationLoadRequest {
    ConversationLoadRequest {
        operation_id,
        target,
        generation: None,
        working_directory: root.display().to_string().try_into().expect("cwd"),
        requested_by: actor(),
        approver: actor(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
    }
}

fn resume_request(
    operation_id: OperationId,
    target: SessionRef,
    root: &Path,
) -> ConversationResumeRequest {
    let load = load_request(operation_id, target, root);
    ConversationResumeRequest {
        operation_id: load.operation_id,
        target: load.target,
        generation: load.generation,
        working_directory: load.working_directory,
        requested_by: load.requested_by,
        approver: load.approver,
        requested_policy: load.requested_policy,
    }
}

fn prompt_request(operation_id: OperationId, target: SessionRef) -> ConversationPromptRequest {
    ConversationPromptRequest {
        operation_id,
        input_id: None,
        target,
        generation: None,
        requested_by: actor(),
        approver: actor(),
        prompt: serde_json::from_value(
            serde_json::json!({"kind":"humanUser","text":"first prompt"}),
        )
        .expect("prompt"),
        delivery: MessageDelivery::Auto,
    }
}

async fn request_reaches_the_agent_once_after(request: FirstRequest, wait: Duration) {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    if request == FirstRequest::Prompt {
        history.load(&target).await;
        drain(&history.host.supervisor).await;
    }
    // A changed sign-in leaves an account with no program its next request can use.
    let accounts_to_start = match request {
        FirstRequest::Load | FirstRequest::Resume | FirstRequest::Prompt => 1,
        FirstRequest::Create => history.accounts.len(),
        FirstRequest::CreateAccountCheck | FirstRequest::QueuedDelivery => 0,
    };
    for account in history.accounts.iter().take(accounts_to_start) {
        history.reauth(*account).await;
    }
    if request == FirstRequest::QueuedDelivery {
        // Opening the session reads which account it is pinned to, without checking the account.
        history.host.inspected_mode(&target).await;
    }
    while history.host.provider_frames.try_recv().is_ok() {}
    let starts = history.host.spawn_count();
    let created = history.host.created_session_count();

    let operation = OperationId::generate();
    let slow_program = if accounts_to_start == 0 {
        history.pause_next_account_check()
    } else {
        let started = history.host.pause_next_child_start();
        let (reached, arrived) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Ok(child) = started.await {
                let _test_ended = reached.send(child.release);
            }
        });
        arrived
    };
    let mut sent = Box::pin(async {
        let supervisor = &history.host.supervisor;
        let (id, session) = (operation.clone(), target.clone());
        match request {
            FirstRequest::Load => supervisor
                .load(load_request(id, session, &history.root))
                .await
                .map(drop),
            FirstRequest::Resume => supervisor
                .resume(resume_request(id, session, &history.root))
                .await
                .map(drop),
            FirstRequest::Prompt => supervisor
                .prompt(prompt_request(id, session))
                .await
                .map(drop),
            FirstRequest::Create | FirstRequest::CreateAccountCheck => {
                let mut create = history.create_request();
                create.operation_id = id;
                supervisor.create(create).await.map(drop)
            }
            FirstRequest::QueuedDelivery => history
                .host
                .queue_prompt(id, &session, "first prompt")
                .await
                .map(|accepted| assert_eq!(accepted, InputAcceptance::Queued)),
        }
    });
    let release = tokio::select! {
        release = slow_program => release.expect("the request waits for the program"),
        answer = &mut sent => panic!("{request:?} did not wait for the program: {answer:?}"),
    };
    history.clock.advance(wait).expect("the program is slow");
    release.send(()).expect("the program answers");
    let answer = sent.await;
    assert!(
        answer.is_ok(),
        "{request:?} after {wait:?} was refused: {answer:?}"
    );

    let settlement = history.settled(operation).await;
    assert!(
        request.settled_by(&settlement),
        "{request:?}: {settlement:?}"
    );
    drain(&history.host.supervisor).await;
    let mut agent_requests = Vec::new();
    while let Ok(frame) = history.host.provider_frames.try_recv() {
        agent_requests.push(frame.method);
    }
    assert_eq!(
        agent_requests,
        request.agent_requests(),
        "{request:?} after {wait:?}"
    );
    assert_eq!(
        history.host.created_session_count() - created,
        usize::from(matches!(
            request,
            FirstRequest::Create | FirstRequest::CreateAccountCheck
        ))
    );
    assert_eq!(
        history.host.spawn_count() - starts,
        usize::from(accounts_to_start > 0),
        "{request:?} starts its account's program once"
    );
    history.host.shutdown().await;
}

#[test]
fn a_slow_program_start_never_refuses_the_first_request_as_busy() {
    let labels =
        FirstRequest::ALL.map(|request| [request.reach_label(false), request.reach_label(true)]);
    let mut reach = ReachTracker::new(labels.as_flattened());
    hegel::Hegel::new(|case| {
        for request in FirstRequest::ALL {
            // Every case draws both sides: over the limit is where the start used to use the
            // time up.
            let within = case.draw(gs::integers::<u64>().max_value(BOOKKEEPING_LIMIT_MS));
            let over = case.draw(
                gs::integers::<u64>()
                    .min_value(BOOKKEEPING_LIMIT_MS + 1)
                    .max_value(request.longest_wait_ms()),
            );
            for millis in [within, over] {
                let wait = Duration::from_millis(millis);
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("request runtime")
                    .block_on(request_reaches_the_agent_once_after(request, wait));
                reach.mark(request.reach_label(millis > BOOKKEEPING_LIMIT_MS));
            }
        }
    })
    .settings(
        hegel::Settings::new()
            .test_cases(16)
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
