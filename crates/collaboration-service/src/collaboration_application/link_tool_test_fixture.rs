//! What every link family test shares: one admitted caller, scripted port answers and ID draws.
use std::{
    future::{Future, ready},
    pin::Pin,
    str::FromStr,
    sync::Arc,
};

use central_tool_port::{
    CentralMailRefusal, CentralMailResult, CentralSubmission, LinkRefusal, MessageFrontRefusal,
    RefusalReason, ReplyPayload, WorkspaceReply, WorkspaceResult,
};
use hegel::generators::{self as gs, Generator};
use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_coordination_ports::message_tools::{SessionId, SessionRef};
use switchboard_workspace_ports::link_tool_result::LinkToolResult;
use switchboard_workspace_ports::workspace_tools::WorkspaceId;

use super::LinkToolOperations;
use crate::FakeCentralToolPort;
use crate::collaboration_application::message_operations::{
    MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission,
};

pub(super) const MACHINE: &str = "019a0000-0000-7000-8000-000000000051";
pub(super) const CALLER: &str = "link-family-caller";

struct OneKnownSession;

impl MessageSessionDirectory for OneKnownSession {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(if session_id.as_str() == CALLER {
            MessageSessionPresence::KnownOnce
        } else {
            MessageSessionPresence::UnknownSession
        }))
    }
}

pub(super) fn link_tools(port: Arc<FakeCentralToolPort>) -> LinkToolOperations {
    link_tools_at(
        port,
        Arc::new(ManualClock::new("2026-11-28T12:00:00Z".parse().unwrap())),
    )
}

/// The family over `port`, minting write IDs from `clock`.
pub(super) fn link_tools_at(
    port: Arc<FakeCentralToolPort>,
    clock: Arc<ManualClock>,
) -> LinkToolOperations {
    LinkToolOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        port,
        clock,
    )
}

/// The admitted address of [`CALLER`] on [`MACHINE`].
pub(super) fn admitted_caller() -> SessionRef {
    SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: CALLER.parse().unwrap(),
    }
}

pub(super) fn workspace_reply(result: Value) -> ReplyPayload {
    ReplyPayload::Workspace(
        serde_json::from_value::<WorkspaceReply>(json!({"result":result,"actors":[]})).unwrap(),
    )
}

pub(super) type ScriptedAnswer = Result<CentralSubmission, LinkRefusal>;

/// Central's done answer for a read, then every way a read can fail, each paired with whether
/// an agent should see it as a success. `item` is the item reference a not-found answer names.
pub(super) fn read_answers(
    done: Value,
    workspace: &WorkspaceId,
    item: Value,
) -> Vec<(ScriptedAnswer, bool)> {
    let answered = |result| Ok(CentralSubmission::Answered(workspace_reply(result)));
    vec![
        (answered(done), true),
        (
            answered(json!({"kind":"notFound","answer":{"workspaceId":workspace,"item":item}})),
            false,
        ),
        (
            answered(json!({"kind":"refused","answer":{"kind":"workspaceNotAllowed"}})),
            false,
        ),
        (answered(json!({"kind":"centralUnavailable"})), false),
        (answered(json!({"kind":"conflict"})), false),
        (answered(json!({"kind":"outcomeUnknown"})), false),
        (Ok(CentralSubmission::ReadAnswerLost), false),
        (Err(LinkRefusal::CentralUnavailable), false),
        (
            Err(LinkRefusal::RouterNotReady {
                state: MessageFrontRefusal::Restarting,
            }),
            false,
        ),
    ]
}

/// The tool result the family must return for a scripted port answer: the answer, unchanged.
pub(super) fn expected_result(answer: ScriptedAnswer) -> LinkToolResult {
    match answer {
        Ok(CentralSubmission::Answered(reply)) => LinkToolResult::Answered { reply },
        Ok(CentralSubmission::ReadAnswerLost) => LinkToolResult::ReadAnswerLost,
        Ok(CentralSubmission::InOutbox {
            request_id,
            flush_at,
        }) => LinkToolResult::InOutbox {
            request_id,
            flush_at,
        },
        Ok(CentralSubmission::Uncertain { request_id }) => LinkToolResult::Uncertain { request_id },
        Err(code) => LinkToolResult::Refused { code },
    }
}

/// The exact text an agent reads for each non-success answer the link families script: the
/// state, then the next step. Written out literally so a change to any wording fails here.
pub(super) fn non_success_text(answer: &ScriptedAnswer) -> String {
    let unavailable =
        "Central unavailable: it answered without deciding. Try again shortly, or check the link.";
    match answer {
        Ok(CentralSubmission::Answered(ReplyPayload::Workspace(WorkspaceReply {
            result, ..
        }))) => match result {
            WorkspaceResult::NotFound { workspace_id, .. } => format!(
                "Not found: Central has no such item in workspace {workspace_id}. Check the workspaceId and the item's ID, then try again."
            ),
            WorkspaceResult::Refused(RefusalReason::WorkspaceNotAllowed) => {
                "Refused by Central: workspace is not allowed. Check the workspaceId, or ask the workspace's owner to allow this Mac.".into()
            }
            WorkspaceResult::Refused(RefusalReason::NotMember { thread_id }) => format!(
                "Refused by Central: actor is not a current member of {thread_id}. Join the thread, then try again."
            ),
            WorkspaceResult::Refused(RefusalReason::RequestIdReused) => {
                "Refused by Central: request id was reused by another caller or operation. Send this request with a new request ID.".into()
            }
            WorkspaceResult::Conflict => {
                "Conflict: Central found the request at odds with the item's current state. Read the item again, then decide whether to retry.".into()
            }
            WorkspaceResult::OutcomeUnknown => {
                "Outcome unknown: Central could not say whether the request applied. Read the item again before retrying.".into()
            }
            WorkspaceResult::CentralUnavailable => unavailable.into(),
            other => panic!("no scripted non-success wording for workspace result {other:?}"),
        },
        Ok(CentralSubmission::Answered(ReplyPayload::Mail(result))) => match result {
            CentralMailResult::Refused(CentralMailRefusal::NotSession) => {
                "Refused by Central: Central requires a session caller. Call from an agent session.".into()
            }
            CentralMailResult::Conflict => {
                "Conflict: Central found the request at odds with what it holds. Check the request's status before retrying.".into()
            }
            CentralMailResult::OutcomeUnknown => {
                "Outcome unknown: Central could not say whether the request applied. Check its status before retrying.".into()
            }
            CentralMailResult::CentralUnavailable => unavailable.into(),
            other => panic!("no scripted non-success wording for mail result {other:?}"),
        },
        Ok(CentralSubmission::ReadAnswerLost) => {
            "Read failed: the request left this Mac and its answer was lost. Reading again is safe.".into()
        }
        Ok(CentralSubmission::Uncertain { request_id }) => format!(
            "Uncertain: request {request_id} left this Mac and its answer was lost, so it may have applied. Check its status, or resend with the same request ID within 24 hours."
        ),
        Err(LinkRefusal::CentralUnavailable) => {
            "Central unavailable: nothing was sent. Try again, or check the link.".into()
        }
        Err(LinkRefusal::RouterNotReady {
            state: MessageFrontRefusal::Restarting,
        }) => "Router not ready: the link is restarting; nothing was sent. Try again shortly.".into(),
        Err(LinkRefusal::RequestIdConflict) => {
            "Request ID conflict: this ID already names a different write. Use a new request ID for a new write, or resend the original content with this ID.".into()
        }
        other => panic!("no scripted non-success wording for {other:?}"),
    }
}

/// Draws text `Domain` accepts from the whole Unicode range (punctuation, escapes, other
/// scripts, whitespace and any controls it allows), filtered only by `Domain`'s own contract.
pub(super) fn draw_domain_text<Domain>(case: &hegel::TestCase, max_chars: usize) -> Domain
where
    Domain: TryFrom<String>,
    Domain::Error: std::fmt::Debug,
{
    let text = case.draw(
        gs::text()
            .min_size(1)
            .max_size(max_chars)
            .filter(|text: &String| Domain::try_from(text.clone()).is_ok()),
    );
    Domain::try_from(text).unwrap()
}

/// Draws one UUIDv7-shaped ID whose last eight hex digits vary; `stem` keeps kinds apart.
pub(super) fn draw_id<Id: FromStr>(case: &hegel::TestCase, stem: &str) -> Id
where
    Id::Err: std::fmt::Debug,
{
    format!("{stem}-0000{:08x}", case.draw(gs::integers::<u32>()))
        .parse()
        .unwrap()
}

/// Draws one of `answers` and scripts a port that gives it.
pub(super) fn draw_answer(
    case: &hegel::TestCase,
    answers: Vec<(ScriptedAnswer, bool)>,
) -> (ScriptedAnswer, bool, Arc<FakeCentralToolPort>) {
    let pick = case.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(answers.len() - 1),
    );
    let (answer, success) = answers.into_iter().nth(pick).unwrap();
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    (answer, success, port)
}

/// Runs one tool call to completion on a fresh current-thread runtime.
pub(super) fn run<Output>(call: impl Future<Output = Output>) -> Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(call)
}
