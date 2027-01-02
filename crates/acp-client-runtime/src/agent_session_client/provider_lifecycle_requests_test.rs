use super::{ForkOpening, ForkReply, HarnessSessionId, fork_error, request_fork};
use crate::owner_wire::WriterReplySignals;
use agent_client_protocol::Error;
use switchboard_harness_contracts::OpenSetup;
use tokio_util::sync::CancellationToken;

#[test]
fn an_unmarked_error_is_a_refusal_only_on_a_live_transport() {
    let error = Error::internal_error();
    for method in ["session/fork", "session/set_mode"] {
        let retirement = CancellationToken::new();
        let ending = CancellationToken::new();
        let signals = WriterReplySignals::new(retirement.clone(), ending.clone());
        assert!(matches!(
            fork_error(&error, method, &signals, false),
            ForkReply::Refused
        ));
        assert!(matches!(
            fork_error(&error, method, &signals, true),
            ForkReply::Lost
        ));

        // Process exit can retire the connection while stdout remains open.
        retirement.cancel();
        assert!(matches!(
            fork_error(&error, method, &signals, false),
            ForkReply::Lost
        ));

        let signals = WriterReplySignals::new(CancellationToken::new(), ending.clone());
        ending.cancel();
        assert!(matches!(
            fork_error(&error, method, &signals, false),
            ForkReply::Lost
        ));
    }
}

#[test]
fn a_transport_marker_alone_makes_the_fork_uncertain() {
    let signals = WriterReplySignals::new(CancellationToken::new(), CancellationToken::new());
    let mut error = Error::internal_error();
    error.data = Some(serde_json::json!({
        "reason": "incoming_transport_closed",
        "method": "session/fork"
    }));
    assert!(matches!(
        fork_error(&error, "session/fork", &signals, false),
        ForkReply::Lost
    ));
}

fn opening() -> ForkOpening {
    ForkOpening {
        cut_message_id: None,
        parent: HarnessSessionId("parent".into()),
        setup: OpenSetup {
            cwd: "/work".into(),
            requested_access: None,
            work_roots: Default::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        },
        mode: "auto".into(),
    }
}

#[tokio::test]
async fn a_closed_connection_does_not_receive_a_fork() {
    let (commands, receiver) = tokio::sync::mpsc::channel(1);
    drop(receiver);
    assert!(matches!(
        request_fork(&commands, opening()).await,
        ForkReply::NotAsked
    ));
}

#[tokio::test]
async fn a_taken_fork_without_a_reply_is_uncertain() {
    let (commands, mut receiver) = tokio::sync::mpsc::channel(1);
    let (reply, ()) = tokio::join!(request_fork(&commands, opening()), async {
        let command = receiver.recv().await.expect("fork delivered");
        assert!(matches!(command, super::ProviderCommand::Fork(..)));
        drop(command);
    });
    assert!(matches!(reply, ForkReply::Lost));
}

const CLAUDE: crate::AutoPermissionMode = crate::AutoPermissionMode {
    realized_by: Some("auto"),
    fallback: Some("acceptEdits"),
    ..crate::AutoPermissionMode::UNREALIZED
};

async fn check_modes(
    offered: Option<&[&str]>,
    requested: &str,
    auto: crate::AutoPermissionMode,
    failures: Vec<ForkReply>,
    expected: &[&str],
    outcome: Result<(), ForkReply>,
) {
    let mut wire = serde_json::json!({"sessionId":"child"});
    if let Some(names) = offered {
        let modes = names
            .iter()
            .map(|name| serde_json::json!({"id":name,"name":name}))
            .collect::<Vec<_>>();
        wire["modes"] =
            serde_json::json!({"currentModeId":"bypassPermissions","availableModes":modes});
    }
    let response = serde_json::from_value(wire).expect("fork response");
    let mut refusals = failures.into_iter();
    let mut sent = Vec::new();
    let actual = super::apply_fork_mode(&response, requested, auto, |request| {
        sent.push(serde_json::to_value(request).expect("set_mode parameters"));
        std::future::ready(refusals.next().map_or(Ok(()), Err))
    })
    .await;
    assert_eq!(
        sent,
        expected
            .iter()
            .map(|mode| serde_json::json!({"sessionId":"child","modeId":mode}))
            .collect::<Vec<_>>()
    );
    assert!(matches!(
        (actual, outcome),
        (Ok(()), Ok(()))
            | (Err(ForkReply::Refused), Err(ForkReply::Refused))
            | (Err(ForkReply::Lost), Err(ForkReply::Lost))
    ));
}

#[tokio::test]
async fn fork_with_only_an_id_defers_the_mode_to_load() {
    check_modes(None, "auto", CLAUDE, vec![], &[], Ok(())).await;
}

#[tokio::test]
async fn fork_uses_the_offered_auto_realization_or_accepted_fallback() {
    check_modes(
        Some(&["acceptEdits"]),
        "auto",
        CLAUDE,
        vec![],
        &["acceptEdits"],
        Ok(()),
    )
    .await;
    let agent = crate::AutoPermissionMode {
        realized_by: Some("agent"),
        ..crate::AutoPermissionMode::UNREALIZED
    };
    check_modes(Some(&["agent"]), "auto", agent, vec![], &["agent"], Ok(())).await;
    check_modes(
        Some(&["auto", "acceptEdits"]),
        "auto",
        CLAUDE,
        vec![ForkReply::Refused],
        &["auto", "acceptEdits"],
        Ok(()),
    )
    .await;
}

#[tokio::test]
async fn fork_refuses_unavailable_modes_and_never_retries_a_lost_set() {
    check_modes(
        Some(&["bypassPermissions"]),
        "auto",
        CLAUDE,
        vec![],
        &[],
        Err(ForkReply::Refused),
    )
    .await;
    check_modes(
        Some(&["auto"]),
        "plan",
        CLAUDE,
        vec![],
        &[],
        Err(ForkReply::Refused),
    )
    .await;
    check_modes(
        Some(&["auto"]),
        "auto",
        CLAUDE,
        vec![ForkReply::Refused],
        &["auto"],
        Err(ForkReply::Refused),
    )
    .await;
    let both = Some(["auto", "acceptEdits"].as_slice());
    check_modes(
        both,
        "auto",
        CLAUDE,
        vec![ForkReply::Refused, ForkReply::Refused],
        &["auto", "acceptEdits"],
        Err(ForkReply::Refused),
    )
    .await;
    check_modes(
        both,
        "auto",
        CLAUDE,
        vec![ForkReply::Lost],
        &["auto"],
        Err(ForkReply::Lost),
    )
    .await;
}

#[test]
fn fork_cut_preserves_folder_information() {
    use agent_client_protocol::JsonRpcMessage as _;
    let opening = ForkOpening {
        cut_message_id: Some("msg_cut_1".into()),
        ..opening()
    };
    let mut request =
        super::ForkSessionRequest::new(super::SessionId::new(opening.parent.0), opening.setup.cwd);
    request.meta = Some(serde_json::Map::from_iter([(
        "folders".into(),
        serde_json::json!(["/work"]),
    )]));
    super::set_cut(&mut request, opening.cut_message_id);
    let value = serde_json::to_value(request.to_untyped_message().unwrap()).unwrap();
    assert_eq!(value["method"], "session/fork");
    assert_eq!(
        value["params"]["_meta"]["folders"],
        serde_json::json!(["/work"])
    );
    assert_eq!(
        value["params"]["_meta"]["jetbrains"]["air"]["fork"],
        serde_json::json!({"version":1,"messageId":"msg_cut_1"})
    );
}
