use std::ffi::OsString;

use central_person_link_client::{
    collaborations::{CollaborationPageLimit, WorkspaceCollaborationState},
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use router_clock::ManualClock;
use serde_json::Value;

use super::*;
use crate::central_command::{CentralCommand, real_central_fixture_test::RealCentralFixture};

const WS_A: &str = "019f0000-0000-7000-8000-00000000ca01";
const WS_B: &str = "019f0000-0000-7000-8000-00000000ca02";
const COLLAB: &str = "019f0000-0000-7000-8000-00000000ca10";
const THREAD: &str = "019f0000-0000-7000-8000-00000000ca20";
const REQ: &str = "019f0000-0000-7000-8000-00000000ca30";

fn parse(arguments: &[&str]) -> Result<CentralCommand, CentralCommandError> {
    CentralCommand::parse(arguments.iter().copied().map(OsString::from).collect())
}

#[test]
fn parses_all_seven_collaboration_subcommands() {
    let propose = parse(&[
        "collaboration",
        "propose",
        "--target",
        "fleet.json",
        "--workspace-id",
        WS_A,
        "--peer-workspace-id",
        WS_B,
        "--request-id",
        REQ,
        "--json",
    ])
    .unwrap();
    assert!(matches!(
        propose,
        CentralCommand::Collaboration(CollaborationCommand::Propose(args))
            if args.workspace_id.as_str() == WS_A
                && args.peer_workspace_id.as_str() == WS_B
                && args.request_id.as_ref().map(|r| r.as_str()) == Some(REQ)
                && args.json
    ));

    let accept = parse(&[
        "collaboration",
        "accept",
        "--target",
        "fleet.json",
        "--collaboration-id",
        COLLAB,
        "--workspace-id",
        WS_B,
    ])
    .unwrap();
    assert!(matches!(
        accept,
        CentralCommand::Collaboration(CollaborationCommand::Accept(args))
            if args.collaboration_id.as_str() == COLLAB && args.workspace_id.as_str() == WS_B
    ));

    let revoke = parse(&[
        "collaboration",
        "revoke",
        "--target",
        "fleet.json",
        "--collaboration-id",
        COLLAB,
        "--workspace-id",
        WS_A,
    ])
    .unwrap();
    assert!(matches!(
        revoke,
        CentralCommand::Collaboration(CollaborationCommand::Revoke(args))
            if args.collaboration_id.as_str() == COLLAB && args.workspace_id.as_str() == WS_A
    ));

    let list = parse(&[
        "collaboration",
        "list",
        "--target",
        "fleet.json",
        "--workspace-id",
        WS_A,
        "--state",
        "active",
        "--limit",
        "25",
    ])
    .unwrap();
    assert!(matches!(
        list,
        CentralCommand::Collaboration(CollaborationCommand::List(args))
            if args.workspace_id.as_str() == WS_A
                && args.state == Some(WorkspaceCollaborationState::Active)
                && args.limit == CollaborationPageLimit::new(25).unwrap()
    ));

    let invite = parse(&[
        "collaboration",
        "invite-thread",
        "--target",
        "fleet.json",
        "--host-workspace-id",
        WS_A,
        "--thread-id",
        THREAD,
        "--invited-workspace-id",
        WS_B,
    ])
    .unwrap();
    assert!(matches!(
        invite,
        CentralCommand::Collaboration(CollaborationCommand::InviteThread(args))
            if args.host_workspace_id.as_str() == WS_A
                && args.thread_id.as_str() == THREAD
                && args.invited_workspace_id.as_str() == WS_B
    ));

    let revoke_thread = parse(&[
        "collaboration",
        "revoke-thread",
        "--target",
        "fleet.json",
        "--host-workspace-id",
        WS_A,
        "--thread-id",
        THREAD,
        "--invited-workspace-id",
        WS_B,
    ])
    .unwrap();
    assert!(matches!(
        revoke_thread,
        CentralCommand::Collaboration(CollaborationCommand::RevokeThread(args))
            if args.host_workspace_id.as_str() == WS_A
                && args.thread_id.as_str() == THREAD
                && args.invited_workspace_id.as_str() == WS_B
    ));

    let list_threads = parse(&[
        "collaboration",
        "list-threads",
        "--target",
        "fleet.json",
        "--workspace-id",
        WS_B,
        "--peer-workspace-id",
        WS_A,
        "--after-thread-id",
        THREAD,
        "--after-host-workspace-id",
        WS_A,
        "--after-invited-workspace-id",
        WS_B,
        "--json",
    ])
    .unwrap();
    assert!(matches!(
        list_threads,
        CentralCommand::Collaboration(CollaborationCommand::ListThreads(args))
            if args.workspace_id.as_str() == WS_B
                && args.peer_workspace_id.as_ref().map(|w| w.as_str()) == Some(WS_A)
                && args.after_thread_id.as_ref().map(|t| t.as_str()) == Some(THREAD)
                && args.after_host_workspace_id.as_ref().map(|w| w.as_str()) == Some(WS_A)
                && args.after_invited_workspace_id.as_ref().map(|w| w.as_str()) == Some(WS_B)
                && args.json
    ));

    // Partial cursor flags must be refused.
    for partial in [
        &[
            "collaboration",
            "list-threads",
            "--target",
            "fleet.json",
            "--workspace-id",
            WS_B,
            "--after-thread-id",
            THREAD,
        ][..],
        &[
            "collaboration",
            "list-threads",
            "--target",
            "fleet.json",
            "--workspace-id",
            WS_B,
            "--after-thread-id",
            THREAD,
            "--after-host-workspace-id",
            WS_A,
        ][..],
        &[
            "collaboration",
            "list-threads",
            "--target",
            "fleet.json",
            "--workspace-id",
            WS_B,
            "--after-invited-workspace-id",
            WS_B,
        ][..],
    ] {
        assert!(
            matches!(parse(partial), Err(CentralCommandError::Arguments(_))),
            "partial cursor flags must be refused: {partial:?}"
        );
    }

    let bad_state = parse(&[
        "collaboration",
        "list",
        "--target",
        "fleet.json",
        "--workspace-id",
        WS_A,
        "--state",
        "unknown",
    ]);
    assert!(matches!(bad_state, Err(CentralCommandError::Arguments(_))));
}

#[tokio::test]
async fn real_central_roundtrip_propose_accept_list_revoke_over_person_link() {
    let fixture = RealCentralFixture::start(|_| {}).await;
    let mut client = fixture.client();
    let ws_a = match client
        .create_workspace(
            WorkspaceCreateName::try_from("Alpha".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from("Alpha ws".to_owned()).unwrap(),
        )
        .await
        .unwrap()
    {
        CreateOrganizationWorkspaceResult::Created { workspace } => workspace.workspace_id,
        other @ CreateOrganizationWorkspaceResult::Refused { .. } => {
            panic!("expected workspace created, got {other:?}")
        }
    };
    let ws_b = match client
        .create_workspace(
            WorkspaceCreateName::try_from("Beta".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from("Beta ws".to_owned()).unwrap(),
        )
        .await
        .unwrap()
    {
        CreateOrganizationWorkspaceResult::Created { workspace } => workspace.workspace_id,
        other @ CreateOrganizationWorkspaceResult::Refused { .. } => {
            panic!("expected workspace created, got {other:?}")
        }
    };

    let clock = ManualClock::new(chrono::DateTime::from_timestamp(1_861_920_100, 0).unwrap());

    // Propose Alpha -> Beta
    let mut out = Vec::new();
    let exit = run(
        CollaborationCommand::Propose(ProposeArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            workspace_id: ws_a.clone(),
            peer_workspace_id: ws_b.clone(),
            request_id: Some("019f0000-0000-7000-8000-00000000cb01".parse().unwrap()),
            json: true,
        }),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, CollaborationExit::Done);
    let proposed_json: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(proposed_json["kind"], "done");
    assert_eq!(proposed_json["answer"]["kind"], "proposed");
    let collaboration_id: WorkspaceCollaborationId =
        proposed_json["answer"]["collaboration"]["collaborationId"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();

    // Self-approve by Alpha must be refused!
    let mut out = Vec::new();
    let exit = run(
        CollaborationCommand::Accept(AcceptArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            collaboration_id: collaboration_id.clone(),
            workspace_id: ws_a.clone(),
            request_id: Some("019f0000-0000-7000-8000-00000000cb02".parse().unwrap()),
            json: true,
        }),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, CollaborationExit::Refused);
    let refused_json: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(refused_json["refusal"]["kind"], "proposerCannotSelfApprove");

    // Peer Beta accepts -> Active
    let mut out = Vec::new();
    let exit = run(
        CollaborationCommand::Accept(AcceptArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            collaboration_id: collaboration_id.clone(),
            workspace_id: ws_b.clone(),
            request_id: Some("019f0000-0000-7000-8000-00000000cb03".parse().unwrap()),
            json: true,
        }),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, CollaborationExit::Done);
    let accepted_json: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(accepted_json["answer"]["collaboration"]["state"], "active");

    // List active collaborations for Alpha
    let mut out = Vec::new();
    let exit = run(
        CollaborationCommand::List(ListCollaborationsArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            workspace_id: ws_a.clone(),
            state: Some(WorkspaceCollaborationState::Active),
            limit: CollaborationPageLimit::default(),
            after: None,
            json: true,
        }),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, CollaborationExit::Done);
    let listed_json: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        listed_json["answer"]["collaborations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Revoke by Alpha -> terminal Revoked
    let mut out = Vec::new();
    let exit = run(
        CollaborationCommand::Revoke(RevokeArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            collaboration_id,
            workspace_id: ws_a,
            request_id: Some("019f0000-0000-7000-8000-00000000cb04".parse().unwrap()),
            json: true,
        }),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, CollaborationExit::Done);
    let revoked_json: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(revoked_json["answer"]["collaboration"]["state"], "revoked");

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn unanswered_write_then_replay_not_permitted_prints_generated_request_id_and_exits_unknown()
{
    use central_person_link_client::test_support::fixture_signin::ApprovalRelayFault;

    let fixture = RealCentralFixture::start(|_| {}).await;
    let mut client = fixture.client();
    let ws_a = match client
        .create_workspace(
            WorkspaceCreateName::try_from("AlphaUnknown".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from("Alpha ws".to_owned()).unwrap(),
        )
        .await
        .unwrap()
    {
        CreateOrganizationWorkspaceResult::Created { workspace } => workspace.workspace_id,
        other @ CreateOrganizationWorkspaceResult::Refused { .. } => {
            panic!("expected workspace created, got {other:?}")
        }
    };
    let ws_b = match client
        .create_workspace(
            WorkspaceCreateName::try_from("BetaUnknown".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from("Beta ws".to_owned()).unwrap(),
        )
        .await
        .unwrap()
    {
        CreateOrganizationWorkspaceResult::Created { workspace } => workspace.workspace_id,
        other @ CreateOrganizationWorkspaceResult::Refused { .. } => {
            panic!("expected workspace created, got {other:?}")
        }
    };

    // Socket 1 closes after Central commits the Propose; socket 2 refuses the replay with NotPermitted.
    fixture.script_relay_fault(
        ApprovalRelayFault::CloseForReconnectThenRefuseCollaborationNotPermitted {
            close_socket: 1,
            refuse_socket: 2,
        },
    );

    let clock = ManualClock::new(chrono::DateTime::from_timestamp(1_861_920_200, 0).unwrap());
    let mut out = Vec::new();
    let exit = run(
        CollaborationCommand::Propose(ProposeArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            workspace_id: ws_a.clone(),
            peer_workspace_id: ws_b.clone(),
            request_id: None, // Auto-generated by CLI!
            json: true,
        }),
        &mut client,
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(exit, CollaborationExit::Unknown);
    assert_eq!(exit.code(), 6);
    let report: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(report["kind"], "possiblyApplied");
    let generated_request_id: RequestId = report["requestId"].as_str().unwrap().parse().unwrap();

    // Also verify human text mode surfaces the generated request_id and retry guidance.
    drop(client);
    let mut client2 = fixture.client();
    fixture.script_relay_fault(
        ApprovalRelayFault::CloseForReconnectThenRefuseCollaborationNotPermitted {
            close_socket: 3,
            refuse_socket: 4,
        },
    );
    let mut text_out = Vec::new();
    let text_exit = run(
        CollaborationCommand::Propose(ProposeArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            workspace_id: ws_a.clone(),
            peer_workspace_id: ws_b.clone(),
            request_id: Some(generated_request_id.clone()),
            json: false,
        }),
        &mut client2,
        &clock,
        &mut text_out,
    )
    .await
    .unwrap();
    assert_eq!(text_exit, CollaborationExit::Unknown);
    let text = String::from_utf8(text_out).unwrap();
    assert!(
        text.contains(generated_request_id.as_str()),
        "human output must include the request ID for retry: {text}"
    );
    assert!(
        text.contains(&format!("--request-id {generated_request_id}")),
        "human output must include --request-id retry guidance: {text}"
    );

    // Retrying with the surfaced request_id recovers the original committed Proposed answer!
    let mut retry_out = Vec::new();
    let retry_exit = run(
        CollaborationCommand::Propose(ProposeArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            workspace_id: ws_a,
            peer_workspace_id: ws_b,
            request_id: Some(generated_request_id),
            json: true,
        }),
        &mut client2,
        &clock,
        &mut retry_out,
    )
    .await
    .unwrap();
    assert_eq!(retry_exit, CollaborationExit::Done);
    let recovered: Value = serde_json::from_slice(&retry_out).unwrap();
    assert_eq!(recovered["kind"], "done");
    assert_eq!(recovered["answer"]["kind"], "proposed");

    drop(client2);
    fixture.close().await;
}
