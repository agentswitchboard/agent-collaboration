//! Workspace request reads, directory reads, invalid-write refusals and
//! Workspace bot reads answer while the test holds the organization turn
//! (`LUNA-651`): none of them waits for that turn.
use super::support::*;
use super::workspace_collaboration::person_caller;
use std::future::Future;
use workspace_model as m;
use workspace_model::workspace_bot_wire::{
    WorkspaceBotAnswer, WorkspaceBotCommand, WorkspaceBotOperation, WorkspaceBotResult,
};
use workspace_model::workspace_collaboration_wire::CollaborationPageLimit;

/// No caller waits for the held turn before `read` answers.
async fn answers_without_the_turn<Answer>(
    f: &Fixture,
    read: impl Future<Output = Answer>,
    what: &str,
) -> Answer {
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let execution = runtime.runtime();
    tokio::select! {
        biased;
        answer = read => answer,
        () = execution.until_central_waiting(1) => {
            panic!("{what} waited for the held organization turn")
        }
        () = execution.until_admission_waiting(1) => {
            panic!("{what} waited for the held organization turn as an admission")
        }
    }
}

fn first_page(query: m::ListQuery) -> m::WorkspaceOperation {
    m::WorkspaceOperation::List {
        query,
        cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
        limit: m::PageLimit::try_from(10).unwrap(),
    }
}

#[tokio::test]
async fn invalid_write_refusal_answers_while_the_turn_is_held() {
    let f = Fixture::new().await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let held = runtime.runtime().take_central_turn().await;

    let refused = answers_without_the_turn(
        &f,
        Box::pin(f.host.request(
            &f.caller,
            m::WorkspaceRequest {
                request_id: None,
                workspace_id: None,
                operation: m::WorkspaceOperation::CreateWorkspace {
                    name: name("A write without its request id"),
                },
            },
        )),
        "an invalid write's refusal",
    )
    .await
    .unwrap();
    drop(held);
    assert!(
        matches!(
            &refused.result,
            m::WorkspaceResult::Refused(m::RefusalReason::InvalidInput { field }) if field == "requestId"
        ),
        "{:?}",
        refused.result
    );
}

#[tokio::test]
async fn workspace_read_answers_while_the_turn_is_held() {
    let f = Fixture::new().await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let held = runtime.runtime().take_central_turn().await;

    let page = answers_without_the_turn(
        &f,
        Box::pin(call(
            &f.host,
            &f.caller,
            Some(f.workspace.clone()),
            0,
            first_page(m::ListQuery::Areas {
                include_archived: false,
            }),
        )),
        "a workspace list",
    )
    .await;
    drop(held);
    assert!(
        matches!(
            &page.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Page { items, next_cursor: None })
                if items.is_empty()
        ),
        "{:?}",
        page.result
    );
}

#[tokio::test]
async fn directory_show_and_list_answer_while_the_turn_is_held() {
    let f = Fixture::new().await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let held = runtime.runtime().take_central_turn().await;

    let shown = answers_without_the_turn(
        &f,
        Box::pin(call(
            &f.host,
            &f.caller,
            Some(f.workspace.clone()),
            0,
            m::WorkspaceOperation::Show {
                item: m::ItemRef::Workspace(f.workspace.clone()),
            },
        )),
        "a directory show",
    )
    .await;
    let listed = answers_without_the_turn(
        &f,
        Box::pin(call(
            &f.host,
            &f.caller,
            None,
            0,
            first_page(m::ListQuery::Workspaces {
                include_archived: false,
            }),
        )),
        "a directory list",
    )
    .await;
    drop(held);
    assert!(
        matches!(
            &shown.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Item {
                item: m::ItemView::Workspace(_)
            })
        ),
        "{:?}",
        shown.result
    );
    assert!(
        matches!(&listed.result, m::WorkspaceResult::Done(_)),
        "{:?}",
        listed.result
    );
}

#[tokio::test]
async fn workspace_bot_reads_answer_while_the_turn_is_held() {
    let f = Fixture::new().await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let held = runtime.runtime().take_central_turn().await;

    let listed = answers_without_the_turn(
        &f,
        runtime.execute_workspace_bot(WorkspaceBotCommand {
            caller: person_caller(signed::OWNER),
            operation: WorkspaceBotOperation::ListBots {
                workspace_id: None,
                state: None,
                limit: CollaborationPageLimit::default(),
                after_bot_id: None,
            },
        }),
        "a Workspace bot list",
    )
    .await
    .unwrap();
    let missing: workspace_ids::WorkspaceBotId = id(0x0651_0b07);
    let got = answers_without_the_turn(
        &f,
        runtime.execute_workspace_bot(WorkspaceBotCommand {
            caller: person_caller(signed::OWNER),
            operation: WorkspaceBotOperation::GetBot {
                bot_id: missing.clone(),
            },
        }),
        "a Workspace bot read",
    )
    .await
    .unwrap();
    drop(held);
    assert!(
        matches!(
            &listed,
            WorkspaceBotResult::Done {
                answer: WorkspaceBotAnswer::BotsListed { bots, next_after_bot_id: None, .. }
            } if bots.is_empty()
        ),
        "{listed:?}"
    );
    assert_eq!(
        got,
        WorkspaceBotResult::Refused {
            refusal: workspace_model::workspace_bot_wire::WorkspaceBotRefusal::BotNotFound {
                bot_id: missing
            }
        }
    );
}
