use std::ffi::OsString;

use super::{WorkspaceMembershipCommand, WorkspaceMembershipExit, run};
use crate::central_command::{
    arguments::{CentralCommand, WorkspaceCommand},
    real_central_fixture_test::RealCentralFixture,
};
use central_person_link_client::{
    PersonLinkClient,
    memberships::{
        MembershipAddedVia, MembershipCursor, MembershipState, WorkspaceMemberRecord,
        WorkspaceMembershipRefusal, WorkspaceMembershipReply, WorkspaceRole,
    },
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use collaboration_central_conformance::signin_fixtures::{MEMBER, MEMBER_SUBJECT, OWNER};
use router_clock::ManualClock;
use serde_json::Value;

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000f101";
const ADD_OPERATION: &str = "019f0000-0000-7000-8000-00000000f201";

fn parse(args: &[&str]) -> WorkspaceMembershipCommand {
    let parsed = CentralCommand::parse(args.iter().map(OsString::from).collect()).unwrap();
    let CentralCommand::Workspace(WorkspaceCommand::Membership(command)) = parsed else {
        panic!("expected a workspace membership command, got {parsed:?}");
    };
    command
}

#[test]
fn every_membership_subcommand_parses_and_an_unassignable_role_is_refused() {
    let person = MEMBER;
    for (args, expected) in [
        (
            vec!["add-member", "--person-id", person, "--role", "operator"],
            "add-member",
        ),
        (
            vec![
                "update-member-role",
                "--person-id",
                person,
                "--role",
                "manager",
            ],
            "update-member-role",
        ),
        (
            vec!["remove-member", "--person-id", person],
            "remove-member",
        ),
        (vec!["leave"], "leave"),
        (vec!["join-as-owner"], "join-as-owner"),
        (vec!["members"], "members"),
    ] {
        let mut full = vec!["workspace"];
        full.extend(args);
        full.extend(["--workspace-id", WORKSPACE, "--json"]);
        let command = parse(&full);
        let matched = match (&command, expected) {
            (WorkspaceMembershipCommand::AddMember(args), "add-member") => {
                args.role == WorkspaceRole::WorkspaceOperator
            }
            (WorkspaceMembershipCommand::UpdateMemberRole(args), "update-member-role") => {
                args.role == WorkspaceRole::WorkspaceManager
            }
            (WorkspaceMembershipCommand::RemoveMember(_), "remove-member")
            | (WorkspaceMembershipCommand::Leave(_), "leave")
            | (WorkspaceMembershipCommand::JoinAsOwner(_), "join-as-owner")
            | (WorkspaceMembershipCommand::Members(_), "members") => true,
            _ => false,
        };
        assert!(matched, "{expected} parsed as {command:?}");
        assert!(command.output().json);
    }
    // The reserved member role is not assignable from the CLI (D123).
    let refused = CentralCommand::parse(
        [
            "workspace",
            "add-member",
            "--workspace-id",
            WORKSPACE,
            "--person-id",
            MEMBER,
            "--role",
            "member",
        ]
        .iter()
        .map(OsString::from)
        .collect(),
    );
    assert!(refused.is_err(), "{refused:?}");
}

async fn invoke(
    client: &mut PersonLinkClient,
    clock: &ManualClock,
    args: &[&str],
) -> (WorkspaceMembershipExit, Vec<u8>) {
    let mut out = Vec::new();
    let exit = run(parse(args), client, clock, &mut out).await.unwrap();
    (exit, out)
}

/// `members --json` output read as the closed Person-link reply: it must be a
/// `membersPage` that serializes back to exactly the printed bytes (V5 parity).
fn members_page(out: &[u8]) -> (Vec<WorkspaceMemberRecord>, Option<MembershipCursor>) {
    let printed = out.strip_suffix(b"\n").expect("one JSON line");
    let reply: WorkspaceMembershipReply = serde_json::from_slice(printed).unwrap();
    assert_eq!(
        serde_json::to_vec(&reply).unwrap(),
        printed,
        "not a round trip"
    );
    let doc: Value = serde_json::from_slice(printed).unwrap();
    assert_eq!(doc["result"], "membersPage", "{doc}");
    assert!(doc.get("next").is_some(), "next must be present: {doc}");
    let WorkspaceMembershipReply::MembersPage { members, next } = reply else {
        panic!("expected a membersPage reply: {reply:?}");
    };
    (members, next)
}

fn members_of(out: &[u8]) -> Vec<WorkspaceMemberRecord> {
    let (members, next) = members_page(out);
    assert_eq!(next, None, "a single page was expected");
    members
}

#[tokio::test]
async fn membership_commands_walk_the_whole_lifecycle_over_real_central() {
    // The Owner carries the Owner-only `workspace:joinAny` witness for join-as-owner.
    let fixture = RealCentralFixture::start(|owner| {
        owner.permissions.push("workspace:joinAny".to_owned());
    })
    .await;
    fixture.activate_person(MEMBER, MEMBER_SUBJECT).await;
    let clock = ManualClock::new(chrono::DateTime::from_timestamp(1_794_571_200, 0).unwrap());
    let mut client = fixture.client();
    let created = client
        .create_workspace(
            WorkspaceCreateName::try_from("Members Home".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap();
    let CreateOrganizationWorkspaceResult::Created { workspace } = created else {
        panic!("expected a created workspace: {created:?}");
    };
    let ws = workspace.workspace_id.to_string();
    let ws = ws.as_str();

    // The creator is the only member, as Workspace Manager.
    let (exit, out) = invoke(
        &mut client,
        &clock,
        &["workspace", "members", "--workspace-id", ws, "--json"],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let members = members_of(&out);
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].person_id.as_str(), OWNER);
    assert_eq!(members[0].role, WorkspaceRole::WorkspaceManager);
    assert_eq!(members[0].added_via, MembershipAddedVia::Creator);

    // Add, then the exact retry answers byte-for-byte the same retained reply.
    let add = [
        "workspace",
        "add-member",
        "--workspace-id",
        ws,
        "--person-id",
        MEMBER,
        "--role",
        "operator",
        "--operation-id",
        ADD_OPERATION,
        "--json",
    ];
    let (exit, first) = invoke(&mut client, &clock, &add).await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let reply: WorkspaceMembershipReply = serde_json::from_slice(&first).unwrap();
    let WorkspaceMembershipReply::Member { membership } = &reply else {
        panic!("expected a member reply: {reply:?}");
    };
    assert_eq!(
        (
            membership.person_id.as_str(),
            membership.role,
            membership.state
        ),
        (
            MEMBER,
            WorkspaceRole::WorkspaceOperator,
            MembershipState::Active
        )
    );
    let (exit, retried) = invoke(&mut client, &clock, &add).await;
    assert_eq!((exit, retried), (WorkspaceMembershipExit::Done, first));

    // The same operation ID with another intent is a conflict, exit 3.
    let mut changed = add;
    changed[7] = "manager";
    let (exit, out) = invoke(&mut client, &clock, &changed).await;
    assert_eq!(exit, WorkspaceMembershipExit::Refused);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        (doc["result"].as_str(), doc["reason"]["kind"].as_str()),
        (Some("refused"), Some("operationConflict"))
    );

    let (exit, out) = invoke(
        &mut client,
        &clock,
        &[
            "workspace",
            "update-member-role",
            "--workspace-id",
            ws,
            "--person-id",
            MEMBER,
            "--role",
            "manager",
        ],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    assert!(String::from_utf8(out).unwrap().contains("Role: manager"));

    let (exit, out) = invoke(
        &mut client,
        &clock,
        &[
            "workspace",
            "remove-member",
            "--workspace-id",
            ws,
            "--person-id",
            MEMBER,
        ],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("Removed person {MEMBER} from workspace {ws}.\n")
    );
    let (exit, out) = invoke(
        &mut client,
        &clock,
        &[
            "workspace",
            "remove-member",
            "--workspace-id",
            ws,
            "--person-id",
            MEMBER,
        ],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Refused);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Central refused the membership operation: that person is not a member of this workspace.\n"
    );

    // The sole manager cannot leave.
    let (exit, out) = invoke(
        &mut client,
        &clock,
        &["workspace", "leave", "--workspace-id", ws, "--json"],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Refused);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["reason"]["kind"], "lastWorkspaceManager");

    // With a second manager the Owner leaves, sees nothing, and joins back as Owner.
    let (exit, _) = invoke(
        &mut client,
        &clock,
        &[
            "workspace",
            "add-member",
            "--workspace-id",
            ws,
            "--person-id",
            MEMBER,
            "--role",
            "manager",
        ],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let (exit, out) = invoke(
        &mut client,
        &clock,
        &["workspace", "leave", "--workspace-id", ws],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("Person {OWNER} left workspace {ws}.\n")
    );
    let (exit, out) = invoke(
        &mut client,
        &clock,
        &["workspace", "members", "--workspace-id", ws, "--json"],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Refused);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["reason"]["kind"], "notMember");
    let (exit, out) = invoke(
        &mut client,
        &clock,
        &["workspace", "join-as-owner", "--workspace-id", ws, "--json"],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let reply: WorkspaceMembershipReply = serde_json::from_slice(&out).unwrap();
    assert!(
        matches!(&reply, WorkspaceMembershipReply::Member { membership }
            if membership.added_via == MembershipAddedVia::OwnerSelfJoin
                && membership.role == WorkspaceRole::WorkspaceManager),
        "{reply:?}"
    );

    let (exit, out) = invoke(
        &mut client,
        &clock,
        &["workspace", "members", "--workspace-id", ws, "--json"],
    )
    .await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let mut people: Vec<_> = members_of(&out)
        .into_iter()
        .map(|member| {
            (
                member.person_id.as_str().to_owned(),
                member.role.as_stored(),
            )
        })
        .collect();
    people.sort_unstable();
    let mut expected = vec![
        (OWNER.to_owned(), "workspace_manager"),
        (MEMBER.to_owned(), "workspace_manager"),
    ];
    expected.sort_unstable();
    assert_eq!(people, expected);

    // One member per page: the first page carries Central's `next` cursor, and
    // `--after` with that exact `next` object returns the rest.
    let page = [
        "workspace",
        "members",
        "--workspace-id",
        ws,
        "--limit",
        "1",
        "--json",
    ];
    let (exit, out) = invoke(&mut client, &clock, &page).await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let (first, next) = members_page(&out);
    let next = next.expect("a second page");
    assert_eq!(
        (first.len(), next.workspace_id.as_str(), &next.membership_id),
        (1, ws, &first[0].membership_id)
    );
    // The `next` object exactly as printed, as `jq -c .next` would pass it on.
    let printed: Value = serde_json::from_slice(&out).unwrap();
    let after = printed["next"].to_string();
    let mut rest_args = page.to_vec();
    rest_args.extend(["--after", after.as_str()]);
    let (exit, out) = invoke(&mut client, &clock, &rest_args).await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let (rest, last) = members_page(&out);
    assert_eq!((rest.len(), last), (1, None));
    let mut paged: Vec<_> = first
        .iter()
        .chain(&rest)
        .map(|member| {
            (
                member.person_id.as_str().to_owned(),
                member.role.as_stored(),
            )
        })
        .collect();
    paged.sort_unstable();
    assert_eq!(paged, expected);
    // Text output walks every one-member page.
    let (exit, out) = invoke(&mut client, &clock, &page[..page.len() - 1]).await;
    assert_eq!(exit, WorkspaceMembershipExit::Done);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains(OWNER) && text.contains(MEMBER), "{text}");

    // Workspace A's cursor on Workspace B, where the Owner is a manager: the CLI
    // sends A's workspace ID unchanged, and Central refuses `invalidCursor`.
    let other = client
        .create_workspace(
            WorkspaceCreateName::try_from("Members Elsewhere".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap();
    let CreateOrganizationWorkspaceResult::Created { workspace: other } = other else {
        panic!("expected a second workspace: {other:?}");
    };
    let other = other.workspace_id.to_string();
    let mut elsewhere = rest_args.clone();
    elsewhere[3] = other.as_str();
    let (exit, out) = invoke(&mut client, &clock, &elsewhere).await;
    assert_eq!(
        (exit.code(), exit),
        (3, WorkspaceMembershipExit::Refused),
        "{}",
        String::from_utf8_lossy(&out)
    );
    let reply: WorkspaceMembershipReply = serde_json::from_slice(&out).unwrap();
    assert!(
        matches!(
            &reply,
            WorkspaceMembershipReply::Refused {
                reason: WorkspaceMembershipRefusal::InvalidCursor {}
            }
        ),
        "{reply:?}"
    );
    // The Sign-in relay drains its sockets on close; release ours first.
    drop(client);
    fixture.close().await;
}
