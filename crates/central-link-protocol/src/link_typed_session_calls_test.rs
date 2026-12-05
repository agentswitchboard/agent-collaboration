//! The session lifecycle calls on the typed link (D57): their closed frames,
//! a register's optional workspace, and ended-session pages within one frame.
use super::{CORRELATION, MACHINE, assert_closed_specimen};
use crate::{
    CentralCall, CentralLinkRpc, DataFrame, FrameDirection, LINK_MAX_EGRESS_TEXT_BYTES, LinkFrame,
    MacLinkRpc, TypedCallResult,
    approval_rpc::{DeliverEndingRpc, RaiseApprovalRpc, RegisterRunRpc, StopApprovalRpc},
    decode_text, encode_text,
    session_lifecycle_rpc::{
        ENDED_SESSIONS_PAGE_BYTES, EndFleetSessionRpc, EndedSessionsSinceRpc,
        RegisterFleetSessionRpc,
    },
};
use fleet_identity_protocol::{
    EndedSession, EndedSessionCause, EndedSessionsCursor, EndedSessionsPage, SessionSettlement,
};
use fleet_rpc::Envelope;
use serde_json::json;
use workspace_ids::CentralSessionId;

#[test]
fn session_call_and_reply_frames_keep_closed_concrete_schemas() {
    let schema = serde_json::to_value(schemars::schema_for!(DataFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let organization = json!(CORRELATION);
    let specimens = [
        (
            "registerFleetSession",
            json!({"agentSessionId":"agent-session","workspaceId":null,
                   "creator":{"kind":"routerOperator"},"agentProgram":"codex",
                   "sessionKind":{"kind":"ordinary"},"mode":{"kind":"initial"}}),
            json!({"result":"refused","reason":{"kind":"workspaceRequired"}}),
        ),
        (
            "registerFleetSession",
            json!({"agentSessionId":"agent-session","workspaceId":null,
                   "creator":{"kind":"routerOperator"},"agentProgram":"codex",
                   "sessionKind":{"kind":"ordinary"},"mode":{"kind":"initial"}}),
            json!({"result":"addressEnded"}),
        ),
        (
            "endFleetSession",
            json!({"target":{"kind":"centralId","sessionId":MACHINE,"attachmentGeneration":1},"cause":{"kind":"givenUp"}}),
            json!({"result":"noSuchSession"}),
        ),
        (
            "endedSessionsSince",
            json!({"since":"2030-03-17T17:46:40.000Z","after":MACHINE,"limit":100}),
            json!({"sessions":[],"next":null}),
        ),
    ];
    for (call, request, reply) in specimens {
        assert_closed_specimen(
            &validator,
            (
                FrameDirection::ToCentral,
                "callCentral",
                call,
                &organization,
            ),
            request,
            reply,
        );
    }
}

#[test]
fn a_register_frame_reads_an_omitted_or_null_workspace_as_none() {
    let mut body = json!({"agentSessionId":"agent-session","workspaceId":null,
        "creator":{"kind":"routerOperator"},"agentProgram":"codex",
        "sessionKind":{"kind":"ordinary"},"mode":{"kind":"initial"}});
    let null = body.clone();
    body.as_object_mut().unwrap().remove("workspaceId");
    for body in [null, body] {
        let wire = json!({"kind":"callCentral","correlationId":CORRELATION,
            "request":{"call":"registerFleetSession","envelope":{"target":CORRELATION,"body":body}}});
        let Ok(LinkFrame::Data(DataFrame::CallCentral { request, .. })) =
            decode_text(&wire.to_string(), FrameDirection::ToCentral)
        else {
            panic!("the register frame must decode: {wire}");
        };
        let CentralCall::RegisterFleetSession(request) = *request else {
            panic!("the frame must carry registerFleetSession");
        };
        assert_eq!(request.body.workspace_id, None);
    }
}

#[test]
fn the_link_registers_session_and_approval_calls_in_their_respective_directions() {
    fn to_central<Call: CentralLinkRpc>() {}
    fn to_mac<Call: MacLinkRpc>() {}

    to_central::<RegisterFleetSessionRpc>();
    to_central::<EndFleetSessionRpc>();
    to_central::<EndedSessionsSinceRpc>();
    to_central::<RegisterRunRpc>();
    to_central::<RaiseApprovalRpc>();
    to_central::<StopApprovalRpc>();
    to_mac::<DeliverEndingRpc>();
}

/// An ending whose agent id is 4,096 bytes that JSON escapes to six bytes
/// each: about 24.6 KB on the wire.
fn widest_ending(ordinal: u16) -> EndedSession {
    let mut agent = "\u{1}".repeat(4_092);
    agent.push_str(&format!("{ordinal:04}"));
    EndedSession {
        central_session_id: format!("019f0000-0000-7000-8000-{ordinal:012x}")
            .parse()
            .unwrap(),
        agent_session_id: agent.parse().unwrap(),
        settlement: SessionSettlement::Ended {
            cause: EndedSessionCause::GivenUp {},
            time: "2030-03-17T17:46:40.000Z".to_owned().try_into().unwrap(),
        },
    }
}

/// Sixty-four of the widest endings take about 1.6 MB: more than one link
/// frame. Every page still fits one frame, and following `next` walks each
/// ending once, in order.
#[test]
fn ended_session_pages_fit_one_link_frame_and_walk_every_ending() {
    // Arrange
    let endings: Vec<EndedSession> = (0..64).map(widest_ending).collect();
    let organization = CORRELATION.to_owned().try_into().unwrap();

    // Act: each question offers the asked limit and says whether more remain.
    let mut position = 0;
    let mut walked: Vec<CentralSessionId> = Vec::new();
    let mut frames = Vec::new();
    loop {
        let remaining = &endings[position..];
        let candidates = remaining.iter().take(100).cloned().collect();
        let page = EndedSessionsPage::within_budget(
            candidates,
            remaining.len() > 100,
            ENDED_SESSIONS_PAGE_BYTES,
        );
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: CORRELATION.parse().unwrap(),
            result: Box::new(TypedCallResult::Answered {
                reply: EndedSessionsSinceRpc::reply(Envelope {
                    target: Clone::clone(&organization),
                    body: page.clone(),
                }),
            }),
        });
        frames.push(encode_text(&frame, FrameDirection::ToRouter).unwrap().len());
        assert!(!page.sessions.is_empty(), "every page makes progress");
        position += page.sessions.len();
        walked.extend(
            page.sessions
                .iter()
                .map(|ended| ended.central_session_id.clone()),
        );
        let Some(EndedSessionsCursor { since, after }) = page.next else {
            break;
        };
        let last = page.sessions.last().unwrap();
        let SessionSettlement::Ended { time, .. } = &last.settlement;
        assert_eq!((&since, &after), (time, &last.central_session_id));
    }

    // Assert
    assert!(frames.len() >= 2, "the endings need more than one frame");
    assert!(
        frames
            .iter()
            .all(|bytes| *bytes <= LINK_MAX_EGRESS_TEXT_BYTES),
        "{frames:?}"
    );
    let every: Vec<_> = endings
        .iter()
        .map(|ended| ended.central_session_id.clone())
        .collect();
    assert_eq!(walked, every);
}
