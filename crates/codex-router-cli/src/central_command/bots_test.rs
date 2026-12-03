use std::ffi::OsString;

use super::{BotCommand, BotExit, run};
use crate::central_command::{
    arguments::CentralCommand, real_central_fixture_test::RealCentralFixture,
};
use central_person_link_client::{
    bots::{BotHarnessSubmission, RequestId, SwitchboardBotId, SwitchboardBotState, WorkspaceId},
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use router_clock::ManualClock;
use serde_json::Value;

const WS_A: &str = "019f0000-0000-7000-8000-00000000b101";
const WS_B: &str = "019f0000-0000-7000-8000-00000000b102";
const REQ_1: &str = "019f0000-0000-7000-8000-00000000b201";

fn parse(args: &[&str]) -> BotCommand {
    let parsed = CentralCommand::parse(args.iter().map(OsString::from).collect()).unwrap();
    let CentralCommand::Bot(command) = parsed else {
        panic!("expected Bot command, got {parsed:?}");
    };
    command
}

#[test]
fn parses_register_with_zero_one_and_two_workspaces_plus_external_webhook() {
    let zero = parse(&[
        "bot",
        "register",
        "--name",
        "Zero Bot",
        "--harness",
        "pi_durable",
    ]);
    let BotCommand::Register(args) = zero else {
        panic!("expected register");
    };
    assert!(args.workspace_ids.is_empty());

    let two = parse(&[
        "bot",
        "register",
        "--workspace-id",
        WS_A,
        "--workspace-id",
        WS_B,
        "--name",
        "Multi Bot",
        "--harness",
        "external_webhook",
        "--request-id",
        REQ_1,
        "--json",
    ]);
    let BotCommand::Register(args) = two else {
        panic!("expected register");
    };
    assert_eq!(
        args.workspace_ids,
        vec![
            WS_A.parse::<WorkspaceId>().unwrap(),
            WS_B.parse::<WorkspaceId>().unwrap()
        ]
    );
    assert_eq!(args.harness, BotHarnessSubmission::ExternalWebhook);
    assert_eq!(args.request_id, Some(REQ_1.parse::<RequestId>().unwrap()));
    assert!(args.json);
}

#[test]
fn parses_all_bot_subcommands() {
    let bot_id = "019f0000-0000-7000-8000-00000000b301";
    let sess_id = "019f0000-0000-7000-8000-00000000b302";
    let appr_id = "019f0000-0000-7000-8000-00000000b303";

    assert!(matches!(
        parse(&["bot", "get", "--bot-id", bot_id]),
        BotCommand::Get(_)
    ));
    let BotCommand::List(list_args) = parse(&[
        "bot",
        "list",
        "--workspace-id",
        WS_A,
        "--state",
        "active",
        "--limit",
        "10",
        "--after",
        bot_id,
    ]) else {
        panic!("expected list");
    };
    assert_eq!(list_args.state, Some(SwitchboardBotState::Active));
    assert_eq!(list_args.limit.get(), 10);
    assert!(matches!(
        parse(&["bot", "revoke", "--bot-id", bot_id]),
        BotCommand::Revoke(_)
    ));
    assert!(matches!(
        parse(&["bot", "start-session", "--bot-id", bot_id]),
        BotCommand::StartSession(_)
    ));
    assert!(matches!(
        parse(&[
            "bot",
            "end-session",
            "--bot-id",
            bot_id,
            "--bot-session-id",
            sess_id
        ]),
        BotCommand::EndSession(_)
    ));
    assert!(matches!(
        parse(&["bot", "list-sessions", "--bot-id", bot_id]),
        BotCommand::ListSessions(_)
    ));
    assert!(matches!(
        parse(&[
            "bot",
            "raise-approval",
            "--bot-id",
            bot_id,
            "--bot-session-id",
            sess_id,
            "--summary",
            "Deploy release"
        ]),
        BotCommand::RaiseApproval(_)
    ));
    assert!(matches!(
        parse(&[
            "bot",
            "list-approvals",
            "--bot-id",
            bot_id,
            "--workspace-id",
            WS_A,
            "--after",
            appr_id
        ]),
        BotCommand::ListApprovals(_)
    ));
}

#[tokio::test]
async fn cli_bot_lifecycle_over_real_central_person_websocket() {
    let fixture = RealCentralFixture::start(|_| {}).await;
    let clock = ManualClock::new(chrono::DateTime::from_timestamp(1_794_571_200, 0).unwrap());
    let mut client = fixture.client();

    let ws_res = client
        .create_workspace(
            WorkspaceCreateName::try_from("Bot Home".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap();
    let CreateOrganizationWorkspaceResult::Created { workspace } = ws_res else {
        panic!("expected workspace created: {ws_res:?}");
    };
    let ws_id = workspace.workspace_id.to_string();

    // Register with 0 workspaces -> Refused (exit 3)
    let mut out = Vec::new();
    let exit = run(
        parse(&[
            "bot",
            "register",
            "--name",
            "Bad Bot",
            "--harness",
            "pi_durable",
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Refused);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["refusal"]["kind"], "homeWorkspaceRequired");

    // Register with 2 workspaces -> Refused (exit 3)
    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "register",
            "--workspace-id",
            &ws_id,
            "--workspace-id",
            WS_B,
            "--name",
            "Multi Bot",
            "--harness",
            "oss_harness",
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Refused);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["refusal"]["kind"], "multipleHomeWorkspacesNotAllowed");

    // Register with external_webhook -> Refused (exit 3)
    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "register",
            "--workspace-id",
            &ws_id,
            "--name",
            "Webhook Bot",
            "--harness",
            "external_webhook",
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Refused);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["refusal"]["kind"], "externalWebhookBotNotAllowed");

    // Register valid single-home bot -> Done (exit 0)
    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "register",
            "--workspace-id",
            &ws_id,
            "--name",
            "Release Bot",
            "--harness",
            "pi_durable",
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Done);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    let bot_id: SwitchboardBotId = doc["answer"]["bot"]["botId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Start internal session & raise bot approval
    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "start-session",
            "--bot-id",
            bot_id.as_str(),
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Done);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    let session_id = doc["answer"]["session"]["botSessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "raise-approval",
            "--bot-id",
            bot_id.as_str(),
            "--bot-session-id",
            &session_id,
            "--summary",
            "Approve deploy",
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Done);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["answer"]["approval"]["originKind"], "switchboard_bot");
    assert_eq!(doc["answer"]["approval"]["workspaceId"], ws_id);
    assert!(doc["answer"]["approval"]["machineId"].is_null());

    // List approvals & end session & revoke bot
    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "list-approvals",
            "--bot-id",
            bot_id.as_str(),
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Done);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["answer"]["approvals"].as_array().unwrap().len(), 1);

    out.clear();
    let exit = run(
        parse(&[
            "bot",
            "end-session",
            "--bot-id",
            bot_id.as_str(),
            "--bot-session-id",
            &session_id,
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Done);

    out.clear();
    let exit = run(
        parse(&["bot", "revoke", "--bot-id", bot_id.as_str(), "--json"]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Done);

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn unanswered_bot_write_then_replay_not_permitted_prints_request_id_and_recovers_with_flag() {
    use central_person_link_client::test_support::fixture_signin::ApprovalRelayFault;

    let fixture = RealCentralFixture::start(|_| {}).await;
    let mut client = fixture.client();
    let ws_res = client
        .create_workspace(
            WorkspaceCreateName::try_from("Bot Unknown Home".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from("Bot home ws".to_owned()).unwrap(),
        )
        .await
        .unwrap();
    let CreateOrganizationWorkspaceResult::Created { workspace } = ws_res else {
        panic!("expected workspace created: {ws_res:?}");
    };
    let ws_id = workspace.workspace_id.to_string();

    // Socket 1 closes after Central commits RegisterBot; socket 2 refuses the replay with NotPermitted.
    fixture.script_relay_fault(
        ApprovalRelayFault::CloseForReconnectThenRefuseSwitchboardBotNotPermitted {
            close_socket: 1,
            refuse_socket: 2,
        },
    );

    let clock = ManualClock::new(chrono::DateTime::from_timestamp(1_861_920_300, 0).unwrap());
    let mut out = Vec::new();
    let exit = run(
        parse(&[
            "bot",
            "register",
            "--workspace-id",
            &ws_id,
            "--name",
            "Uncertain Bot",
            "--harness",
            "pi_durable",
            "--json",
        ]),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, BotExit::Unknown);
    assert_eq!(exit.code(), 6);
    let report: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(report["kind"], "possiblyApplied");
    let generated_request_id: RequestId = report["requestId"].as_str().unwrap().parse().unwrap();

    // Verify human text mode also returns BotExit::Unknown and surfaces `--request-id <id>`.
    drop(client);
    let mut client2 = fixture.client();
    fixture.script_relay_fault(
        ApprovalRelayFault::CloseForReconnectThenRefuseSwitchboardBotNotPermitted {
            close_socket: 3,
            refuse_socket: 4,
        },
    );
    let mut text_out = Vec::new();
    let text_exit = run(
        parse(&[
            "bot",
            "register",
            "--workspace-id",
            &ws_id,
            "--name",
            "Uncertain Bot",
            "--harness",
            "pi_durable",
            "--request-id",
            generated_request_id.as_str(),
        ]),
        &mut client2,
        &clock,
        &mut text_out,
    )
    .await
    .unwrap();
    assert_eq!(text_exit, BotExit::Unknown);
    let text = String::from_utf8(text_out).unwrap();
    assert!(
        text.contains(generated_request_id.as_str()),
        "human output must include the retained request ID: {text}"
    );
    assert!(
        text.contains(&format!("--request-id {generated_request_id}")),
        "human output must include --request-id retry guidance: {text}"
    );
    assert!(
        text.contains("24 hours"),
        "human output must mention the 24-hour request-ID replay window: {text}"
    );

    // Retrying with the surfaced --request-id recovers the original committed Registered answer!
    let mut retry_out = Vec::new();
    let retry_exit = run(
        parse(&[
            "bot",
            "register",
            "--workspace-id",
            &ws_id,
            "--name",
            "Uncertain Bot",
            "--harness",
            "pi_durable",
            "--request-id",
            generated_request_id.as_str(),
            "--json",
        ]),
        &mut client2,
        &clock,
        &mut retry_out,
    )
    .await
    .unwrap();
    assert_eq!(retry_exit, BotExit::Done);
    let recovered: Value = serde_json::from_slice(&retry_out).unwrap();
    assert_eq!(recovered["kind"], "done");
    assert_eq!(recovered["answer"]["kind"], "registered");
    assert_eq!(recovered["answer"]["bot"]["workspaceId"], ws_id);
    assert_eq!(recovered["answer"]["bot"]["displayName"], "Uncertain Bot");
    assert_eq!(recovered["answer"]["bot"]["harnessKind"], "pi_durable");

    drop(client2);
    fixture.close().await;
}
