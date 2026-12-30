use super::{Action, Case, Scenario, central_rows, fixture, run};
use collaboration_contracts::SessionEventHub;
use collaboration_protocol::ProviderIdentity;
use switchboard_session_calls::{
    ReadContractVersion,
    session_client::{ClientEnding, ClientReply},
};
use switchboard_session_payloads::side_question::{
    SideQuestionAction as Question, SideQuestionReply as Reply,
};

#[tokio::test]
async fn inline_question_leaves_no_child_session_or_history() {
    for transcript in [None, Some("post-clear")] {
        Box::pin(run(Scenario::SideQuestion { transcript })).await;
    }
}

pub(super) async fn check(case: &Case<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let request = (case.command)(Action::CloseSession);
    let call = |version, action| {
        case.service.side_question(
            case.driver,
            request.address.clone(),
            version,
            request.request_id.clone(),
            action,
        )
    };
    let ask = || Question::Ask("Why?".into());
    let board = ProviderIdentity::session_to_board(case.parent).map_err(|_| "parent session")?;
    let mut events = case
        .adapter
        .hub
        .attach(board)
        .await
        .map_err(|_| "parent hub")?
        .receiver;
    let before = case.writer.head(case.key).await.map_err(|_| "parent log")?;
    for (version, question) in [
        (ReadContractVersion::V1, ask()),
        (ReadContractVersion::V2, Question::Ask(" \t\n".into())),
        (ReadContractVersion::V2, Question::Ask("x".repeat(65537))),
    ] {
        assert_eq!(
            call(version, question).await.reply(),
            &ClientReply::End(ClientEnding::Refused)
        );
    }
    for action in [ask(), ask(), Question::Status] {
        assert_eq!(
            call(ReadContractVersion::V2, action).await.reply(),
            &ClientReply::Answer(Reply::Answered {
                text: "Because.".into()
            })
        );
    }
    let frames = fixture::frames(case.path);
    let mut forks = frames.iter().filter(|frame| {
        frame.get("method").and_then(serde_json::Value::as_str) == Some("session/fork")
    });
    let fork = forks.next().ok_or("missing fork frame")?;
    assert!(fork.pointer("/params/mcpServers").is_none());
    assert!(forks.next().is_none());
    assert!(frames.iter().any(|frame| {
        frame["method"] == "session/set_mode"
            && frame["params"]["sessionId"] == "child-session"
            && frame["params"]["modeId"] == "plan"
    }));
    assert!(frames.last().is_some_and(
        |f| f.get("method").and_then(serde_json::Value::as_str) == Some("session/delete")
    ));
    assert!(
        case.store
            .lock()
            .await
            .pending_ephemeral_forks(&case.parent.endpoint)
            .await?
            .is_empty()
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(
        case.writer
            .head(case.key)
            .await
            .map_err(|_| "parent head")?,
        before
    );
    let child = case.child();
    let key = switchboard_session_events::session_log_key(
        &ProviderIdentity::session_to_board(&child).map_err(|_| "child session")?,
    );
    assert!(matches!(case.writer.head(&key).await, Ok(None)));
    assert!(matches!(
        case.store.lock().await.session_record(&child).await,
        Ok(None)
    ));
    assert!(central_rows(case.central, "child-session").await.is_empty());
    Ok(())
}
