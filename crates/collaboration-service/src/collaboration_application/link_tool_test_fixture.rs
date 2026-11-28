//! What every link family test shares: one admitted caller, scripted port answers and ID draws.
use std::{
    future::{Future, ready},
    pin::Pin,
    str::FromStr,
    sync::Arc,
};

use collaboration_protocol::central_tool_port::{CentralSubmission, ReplyPayload, WorkspaceReply};
use collaboration_protocol::link_tool_result::{LinkRefusal, LinkToolResult, MessageFrontRefusal};
use collaboration_protocol::message_tools::{SessionId, SessionRef};
use collaboration_protocol::workspace_tools::WorkspaceId;
use hegel::generators as gs;
use router_clock::ManualClock;
use serde_json::{Value, json};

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
