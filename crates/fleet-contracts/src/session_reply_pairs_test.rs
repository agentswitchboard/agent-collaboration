use crate::{EndFleetSessionRpc, RegisterFleetSessionRpc};
use fleet_identity_protocol::{
    EndSessionOutcome, EndedSessionCause, OrganizationId, SessionReplyMismatch, SessionSettlement,
};
use fleet_rpc::{
    CallFailure, CorrelatedDispatchError, CorrelatedRpc, Envelope, RpcClient, Transport,
    dispatch_correlated,
};
use serde_json::{Value, json};
use std::{
    pin::pin,
    task::{Context, Poll, Waker},
};

const ORGANIZATION: &str = "019a3dce-2000-7000-8000-000000000010";
const SESSION: &str = "019a3dce-2000-7000-8000-000000000011";
const OTHER_SESSION: &str = "019a3dce-2000-7000-8000-000000000012";
const WORKSPACE: &str = "019a3dce-2000-7000-8000-000000000013";
const MACHINE: &str = "019a3dce-2000-7000-8000-000000000014";
const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const TIME: &str = "2026-11-22T20:01:02.003Z";
const AGENT_SESSION: &str = "harness/thread";

fn refused(reason: &str) -> Value {
    json!({"result":"refused","reason":{"kind":reason}})
}

#[test]
fn register_checks_creator_kind_and_workspace_before_emitting_or_returning_a_reply() {
    let operator = json!({"kind":"routerOperator"});
    let with_secret = json!({
        "kind":"session", "sessionId":SESSION, "presented":{"kind":"secret","secret":SECRET},
    });
    let without_secret = json!({
        "kind":"session", "sessionId":SESSION, "presented":{"kind":"nothing"},
    });
    let ordinary = json!({"kind":"ordinary"});
    let grant = json!({
        "kind":"centralGrant", "grant":SECRET,
        "execution":{"operationId":SESSION,"mode":"auto","access":"workspaceWrite"}
    });
    let delegate = json!({"kind":"delegate","parent":SESSION});
    let named = json!(WORKSPACE);
    let unnamed = Value::Null;
    let no_secret = json!({"result":"noSecret"});
    let already = json!({"result":"alreadyRegistered"});
    use SessionReplyMismatch as Mismatch;

    for creator in [&with_secret, &grant] {
        for (workspace, mismatch) in [
            (&named, None),
            (&unnamed, Some(Mismatch::CrossWorkspaceUnexpected)),
        ] {
            check_pair::<RegisterFleetSessionRpc>(
                register(creator, &ordinary, workspace),
                &refused("crossWorkspaceDelegateDenied"),
                mismatch,
            );
        }
    }

    for (creator, kind, workspace, reply, expected) in [
        (&operator, &ordinary, &named, already.clone(), None),
        (&with_secret, &ordinary, &named, already.clone(), None),
        (&without_secret, &ordinary, &named, no_secret.clone(), None),
        (
            &without_secret,
            &delegate,
            &unnamed,
            no_secret.clone(),
            None,
        ),
        (
            &without_secret,
            &delegate,
            &unnamed,
            refused("parentNotValid"),
            Some(Mismatch::SecretPresentation),
        ),
        (
            &without_secret,
            &ordinary,
            &named,
            already,
            Some(Mismatch::SecretPresentation),
        ),
        (
            &operator,
            &ordinary,
            &named,
            no_secret,
            Some(Mismatch::SecretPresentation),
        ),
        (
            &with_secret,
            &ordinary,
            &named,
            refused("parentNotValid"),
            Some(Mismatch::ParentForOrdinarySession),
        ),
        (
            &with_secret,
            &delegate,
            &unnamed,
            refused("parentNotValid"),
            None,
        ),
        (
            &operator,
            &ordinary,
            &unnamed,
            refused("workspaceRequired"),
            None,
        ),
        (
            &operator,
            &ordinary,
            &named,
            refused("workspaceRequired"),
            Some(Mismatch::WorkspaceRequiredUnexpected),
        ),
        (
            &with_secret,
            &delegate,
            &unnamed,
            refused("workspaceRequired"),
            Some(Mismatch::WorkspaceRequiredUnexpected),
        ),
        (
            &with_secret,
            &delegate,
            &named,
            refused("crossWorkspaceDelegateDenied"),
            None,
        ),
        (
            &with_secret,
            &delegate,
            &unnamed,
            refused("crossWorkspaceDelegateDenied"),
            Some(Mismatch::CrossWorkspaceUnexpected),
        ),
        (
            &operator,
            &ordinary,
            &named,
            refused("crossWorkspaceDelegateDenied"),
            Some(Mismatch::CrossWorkspaceUnexpected),
        ),
    ] {
        check_pair::<RegisterFleetSessionRpc>(register(creator, kind, workspace), &reply, expected);
    }

    for refusal in ["noSuchSession", "sessionEnded", "wrongSecret"] {
        let reply = json!({"result":refusal});
        check_pair::<RegisterFleetSessionRpc>(
            register(&operator, &ordinary, &named),
            &reply,
            Some(Mismatch::CreatorAnswerForOperator),
        );
        check_pair::<RegisterFleetSessionRpc>(
            register(&without_secret, &ordinary, &named),
            &reply,
            Some(Mismatch::SecretPresentation),
        );
        check_pair::<RegisterFleetSessionRpc>(
            register(&with_secret, &ordinary, &named),
            &reply,
            None,
        );
    }

    let registered = json!({"result":"registered","centralSessionId":SESSION,
        "address":{"machineId":MACHINE,"sessionId":AGENT_SESSION},"secret":SECRET});
    check_pair::<RegisterFleetSessionRpc>(
        register(&operator, &ordinary, &named),
        &registered,
        None,
    );
    let mut other_address = registered;
    other_address["address"]["sessionId"] = json!("harness/another-thread");
    check_pair::<RegisterFleetSessionRpc>(
        register(&operator, &ordinary, &named),
        &other_address,
        Some(Mismatch::AgentSessionMismatch),
    );
}

#[test]
fn end_checks_the_named_session_and_the_new_cause_before_emitting_or_returning_a_reply() {
    let central_id = json!({"kind":"centralId","sessionId":SESSION,"attachmentGeneration":1});
    let address = json!({"kind":"address","agentSessionId":AGENT_SESSION});
    let central_done = end(&central_id, "endedForGood");
    let central_give_up = end(&central_id, "givenUp");
    let address_give_up = end(&address, "givenUp");
    let freshly_done = settlement("settled", SESSION, "endedForGood");
    let freshly_given_up = settlement("settled", SESSION, "givenUp");
    let other_given_up = settlement("settled", OTHER_SESSION, "givenUp");
    let already_revoked = settlement("alreadySettled", SESSION, "revoked");
    let other_already = settlement("alreadySettled", OTHER_SESSION, "revoked");
    let absent = json!({"result":"noSuchSession"});

    for (request, reply, expected) in [
        (&central_done, &freshly_done, None),
        (&central_give_up, &freshly_given_up, None),
        (
            &central_done,
            &freshly_given_up,
            Some(SessionReplyMismatch::EndedCause),
        ),
        (
            &central_give_up,
            &freshly_done,
            Some(SessionReplyMismatch::EndedCause),
        ),
        (
            &central_give_up,
            &other_given_up,
            Some(SessionReplyMismatch::EndedOtherSession),
        ),
        (
            &central_done,
            &other_already,
            Some(SessionReplyMismatch::EndedOtherSession),
        ),
        (&central_done, &already_revoked, None),
        (&address_give_up, &other_given_up, None),
        (&address_give_up, &other_already, None),
        (
            &address_give_up,
            &freshly_done,
            Some(SessionReplyMismatch::EndedCause),
        ),
        (&central_done, &absent, None),
        (&address_give_up, &absent, None),
    ] {
        check_pair::<EndFleetSessionRpc>(request.clone(), reply, expected);
    }

    for mut wrong_address in [freshly_given_up, already_revoked] {
        wrong_address["address"]["sessionId"] = json!("harness/another-thread");
        check_pair::<EndFleetSessionRpc>(
            address_give_up.clone(),
            &wrong_address,
            Some(SessionReplyMismatch::AgentSessionMismatch),
        );
    }
}

#[test]
fn the_checked_end_reply_exposes_the_settled_session_and_its_settlement() {
    let central = end(
        &json!({"kind":"centralId","sessionId":SESSION,"attachmentGeneration":1}),
        "endedForGood",
    );
    let address = end(
        &json!({"kind":"address","agentSessionId":AGENT_SESSION}),
        "givenUp",
    );
    let organization = serde_json::from_value(json!(ORGANIZATION)).unwrap();
    let central_client = RpcClient::<EndFleetSessionRpc, _>::new(
        organization,
        WireAnswer(settlement("settled", SESSION, "endedForGood")),
    );
    let Poll::Ready(Ok(EndSessionOutcome::Settled {
        central_session_id,
        address: physical_address,
        settlement:
            SessionSettlement::Ended {
                cause: EndedSessionCause::EndedForGood {},
                time,
            },
    })) = poll_once(central_client.exchange_correlated(serde_json::from_value(central).unwrap()))
    else {
        panic!("expected the central-id settlement and its cause")
    };
    assert_eq!(central_session_id.as_str(), SESSION);
    assert_eq!(physical_address.machine_id.as_str(), MACHINE);
    assert_eq!(physical_address.session_id.as_str(), AGENT_SESSION);
    assert_eq!(time.as_str(), TIME);

    let organization = serde_json::from_value(json!(ORGANIZATION)).unwrap();
    let address_client = RpcClient::<EndFleetSessionRpc, _>::new(
        organization,
        WireAnswer(settlement("alreadySettled", OTHER_SESSION, "revoked")),
    );
    let Poll::Ready(Ok(EndSessionOutcome::AlreadySettled {
        central_session_id,
        address: physical_address,
        settlement:
            SessionSettlement::Ended {
                cause: EndedSessionCause::Revoked {},
                ..
            },
    })) = poll_once(address_client.exchange_correlated(serde_json::from_value(address).unwrap()))
    else {
        panic!("expected the stored settlement on the address path")
    };
    assert_eq!(central_session_id.as_str(), OTHER_SESSION);
    assert_eq!(physical_address.machine_id.as_str(), MACHINE);
    assert_eq!(physical_address.session_id.as_str(), AGENT_SESSION);
}

fn register(creator: &Value, kind: &Value, workspace: &Value) -> Value {
    json!({
        "agentSessionId":AGENT_SESSION, "workspaceId":workspace, "agentProgram":"codex",
        "sessionKind":kind, "creator":creator, "mode":{"kind":"initial"},
    })
}

fn end(target: &Value, cause: &str) -> Value {
    json!({"target":target,"cause":{"kind":cause}})
}

fn settlement(result: &str, session: &str, cause: &str) -> Value {
    json!({"result":result,"centralSessionId":session,
        "address":{"machineId":MACHINE,"sessionId":AGENT_SESSION},
        "settlement":{"state":"ended","cause":{"kind":cause},"time":TIME}})
}

fn poll_once<Output>(future: impl Future<Output = Output>) -> Poll<Output> {
    pin!(future).poll(&mut Context::from_waker(Waker::noop()))
}

struct WireAnswer(Value);

impl<R> Transport<R> for WireAnswer
where
    R: CorrelatedRpc<Target = OrganizationId>,
{
    fn exchange(
        &self,
        request: Envelope<OrganizationId, R::Request>,
    ) -> impl Future<Output = Result<Envelope<OrganizationId, R::Reply>, CallFailure>> + Send {
        std::future::ready(Ok(Envelope {
            target: request.target,
            body: serde_json::from_str(&self.0.to_string()).unwrap(),
        }))
    }
}

fn check_pair<R>(request: Value, reply: &Value, mismatch: Option<SessionReplyMismatch>)
where
    R: CorrelatedRpc<Target = OrganizationId, InvalidReply = SessionReplyMismatch>,
{
    let organization: OrganizationId = serde_json::from_value(json!(ORGANIZATION)).unwrap();
    let incoming: Envelope<OrganizationId, R::Request> =
        serde_json::from_str(&json!({"target":ORGANIZATION,"body":request}).to_string()).unwrap();
    let raw_reply: R::Reply = serde_json::from_str(&reply.to_string()).unwrap();

    let server = poll_once(dispatch_correlated::<R, _, _>(
        &organization,
        incoming,
        |_| std::future::ready(raw_reply),
    ));
    let client = RpcClient::<R, _>::new(organization, WireAnswer(reply.clone()));
    let received = poll_once(client.exchange_correlated(serde_json::from_value(request).unwrap()));

    if let Some(expected) = mismatch {
        assert!(matches!(
            server,
            Poll::Ready(Err(CorrelatedDispatchError::InvalidReply(error))) if error == expected
        ));
        assert!(matches!(
            received,
            Poll::Ready(Err(CallFailure::AnswerLost))
        ));
    } else {
        let Poll::Ready(Ok(sent)) = server else {
            panic!("a legal reply must be emitted")
        };
        let Poll::Ready(Ok(checked)) = received else {
            panic!("a legal reply must reach the client")
        };
        assert_eq!(
            serde_json::to_value(sent).unwrap(),
            json!({"target":ORGANIZATION,"body":reply})
        );
        assert_eq!(serde_json::to_value(R::into_wire(checked)).unwrap(), *reply);
    }
}
