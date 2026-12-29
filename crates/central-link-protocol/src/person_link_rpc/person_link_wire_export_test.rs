//! Compile the web client's Person Link contract against Central's actual wire frames.

mod compiler;
mod machine_wire_fixtures;
mod mcp_person_wire_fixtures;
use compiler::compile_specimens;

use super::closed_wire_test_support::{OPERATION, PERSON, WORKSPACE};
use super::{
    CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult, DecidePersonApproval,
    FetchPersonInbox, ListApprovalLeases, ListOrganizationMachines, ListOrganizationWorkspaces,
    ListPersonApprovals, ListThreadPosts, ListWorkspaceThreads, LookupOrganizationWorkspace,
    LookupOrganizationWorkspaceResult, OrganizationMachinePage, OrganizationTicketSigningKeysReply,
    OrganizationTicketSigningKeysRequest, OrganizationWorkspacePage, PersonBoardPostPage,
    PersonBoardThreadPage, PersonDirectNudgeReply, PersonInboxPage, PersonPostToThreadReply,
    PersonSessionApprovalOp, PersonSessionApprovalReply, PostToThread,
    ReadOrganizationChangeRecords, ReadOrganizationChangeRecordsResult, ReadPersonApproval,
    RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentResult,
    SendPersonDirectNudge, SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceResult,
    WorkspaceJoinRequestOp, WorkspaceJoinRequestReply, WorkspaceMembershipReply,
    WorkspaceMembershipRequest,
};
use crate::mcp_control_plane_rpc::{McpPersonOp, McpPersonReply};
use crate::{FrameDirection, LinkCallRefusal, PersonLinkCloseCode, TypedCallResult};
use approval_request_protocol::{
    ApprovalDecideReply, ApprovalListReply, ApprovalReadReply, GrantApprovalLeaseReply,
    GrantApprovalLeaseRequest, ListApprovalLeasesReply, RevokeApprovalLeaseReply,
    RevokeApprovalLeaseRequest,
};
use fleet_identity_protocol::OrganizationId;
use serde::Serialize;
use serde_json::{Value, json};
use specta::{
    Type, Types,
    datatype::{DataType, Fields, Primitive},
};
use std::{collections::BTreeSet, fmt::Write as _, fs, path::Path};

// Only the web calls belong in this projection. The shared CentralCall registry
// also carries machine-only calls. The fixtures below use the real registry.
#[derive(Serialize)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
struct PersonLinkBody<Body> {
    target: OrganizationId,
    body: Body,
}

macro_rules! person_link_calls {
    ($($call:ident => ($request:ident, $reply:ident)),+ $(,)?) => {
        #[derive(Serialize)]
        #[serde(tag = "call", content = "envelope", rename_all = "camelCase")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        #[expect(dead_code, reason = "export-only projection of CentralCall")]
        enum PersonLinkRequest {
            $($call(PersonLinkBody<$request>)),+
        }

        #[derive(Serialize)]
        #[serde(tag = "call", content = "envelope", rename_all = "camelCase")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        #[expect(dead_code, reason = "export-only projection of CentralCallReply")]
        enum PersonLinkReply {
            $($call(PersonLinkBody<Box<$reply>>)),+
        }

        const RPC_ROOTS: [(&str, &str); 23] = [
            $((stringify!($request), stringify!($reply))),+
        ];
    };
}

person_link_calls! {
    ListOrganizationWorkspaces => (ListOrganizationWorkspaces, OrganizationWorkspacePage),
    CreateOrganizationWorkspace => (CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult),
    LookupOrganizationWorkspace => (LookupOrganizationWorkspace, LookupOrganizationWorkspaceResult),
    OrganizationTicketSigningKeys => (OrganizationTicketSigningKeysRequest, OrganizationTicketSigningKeysReply),
    ReadOrganizationChangeRecords => (ReadOrganizationChangeRecords, ReadOrganizationChangeRecordsResult),
    ListOrganizationMachines => (ListOrganizationMachines, OrganizationMachinePage),
    SetMachineWorkspaceAllowance => (SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceResult),
    RevokeOrganizationMachineEnrollment => (RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentResult),
    PersonSessionApproval => (PersonSessionApprovalOp, PersonSessionApprovalReply),
    GrantApprovalLease => (GrantApprovalLeaseRequest, GrantApprovalLeaseReply),
    RevokeApprovalLease => (RevokeApprovalLeaseRequest, RevokeApprovalLeaseReply),
    ListApprovalLeases => (ListApprovalLeases, ListApprovalLeasesReply),
    ListPersonApprovals => (ListPersonApprovals, ApprovalListReply),
    ReadPersonApproval => (ReadPersonApproval, ApprovalReadReply),
    DecidePersonApproval => (DecidePersonApproval, ApprovalDecideReply),
    WorkspaceMembership => (WorkspaceMembershipRequest, WorkspaceMembershipReply),
    WorkspaceJoinRequest => (WorkspaceJoinRequestOp, WorkspaceJoinRequestReply),
    ListWorkspaceThreads => (ListWorkspaceThreads, PersonBoardThreadPage),
    ListThreadPosts => (ListThreadPosts, PersonBoardPostPage),
    PostToThread => (PostToThread, PersonPostToThreadReply),
    FetchPersonInbox => (FetchPersonInbox, PersonInboxPage),
    SendPersonDirectNudge => (SendPersonDirectNudge, PersonDirectNudgeReply),
    McpPerson => (McpPersonOp, McpPersonReply),
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[expect(dead_code, reason = "export-only projection of DataFrame::CallCentral")]
enum PersonLinkCallEnvelope {
    CallCentral {
        correlation_id: String,
        request: PersonLinkRequest,
    },
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[expect(
    dead_code,
    reason = "export-only projection of DataFrame::CentralCallReply"
)]
enum PersonLinkReplyEnvelope {
    CentralCallReply {
        correlation_id: String,
        result: TypedCallResult<PersonLinkReply>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[expect(dead_code, reason = "web projection of DataFrame")]
enum SubscribeChangesEnvelope {
    SubscribeChanges { topics: Vec<crate::LiveTopic> },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[expect(dead_code, reason = "web projection of DataFrame")]
enum ChangesSubscribedEnvelope {
    ChangesSubscribed { topics: Vec<crate::LiveTopic> },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[expect(dead_code, reason = "web projection of DataFrame")]
enum CentralChangedEnvelope {
    CentralChanged { topics: Vec<crate::LiveTopic> },
}

fn exported_typescript() -> String {
    let mut types = Types::default()
        .register::<crate::LiveTopic>()
        .register::<SubscribeChangesEnvelope>()
        .register::<ChangesSubscribedEnvelope>()
        .register::<CentralChangedEnvelope>()
        .register::<PersonLinkCallEnvelope>()
        .register::<PersonLinkReplyEnvelope>();
    // The web client reads board timestamps and enrollment generations as JSON
    // numbers. Leave other wide integers subject to Specta's precision check.
    let number = specta_typescript::Number::<i64>::definition(&mut types);
    types.iter_mut(|definition| {
        if definition
            .module_path
            .starts_with("approval_request_protocol::")
            && definition.name == "Description"
        {
            definition.name = "ApprovalDescription".into();
        }
        mcp_person_wire_fixtures::rewrite_mcp_i64_fields(definition, &number);
        let Some(DataType::Struct(record)) = &mut definition.ty else {
            return;
        };
        let Fields::Named(fields) = &mut record.fields else {
            return;
        };
        for (name, field) in &mut fields.fields {
            match (definition.name.as_ref(), name.as_ref(), &mut field.ty) {
                ("TicketSigningKeySummary", "lifecycle_generation", Some(ty))
                | ("OrganizationMachine", "enrollment_generation", Some(ty)) => {
                    *ty = number.clone();
                }
                ("PersonBoardPost" | "PersonInboxItem", "created_at_ms", Some(ty))
                | (
                    "BoardThreadCursor" | "PersonBoardThreadSummary",
                    "last_activity_at_ms",
                    Some(ty),
                ) if *ty == DataType::Primitive(Primitive::i64) => {
                    *ty = number.clone();
                }
                ("PersonBoardThreadSummary", "last_post_at_ms", Some(DataType::Nullable(ty)))
                    if **ty == DataType::Primitive(Primitive::i64) =>
                {
                    **ty = number.clone();
                }
                _ => {}
            }
        }
    });
    let exported = specta_typescript::Typescript::default()
        .header(concat!(
            "// Generated by central-link-protocol's Person Link export test.\n",
            "// Use _Deserialize for requests Central reads, _Serialize for replies Central produces.\n",
            "// Use the unsuffixed type when both phases agree.\n",
        ))
        .export(&types, specta_serde::PhasesFormat)
        .expect("export Person Link wire types");
    let mut generated = String::with_capacity(exported.len());
    for line in exported.lines() {
        writeln!(generated, "{}", line.trim_end()).unwrap();
    }
    writeln!(
        generated,
        "\nexport const PERSON_LINK_RECONNECT_CLOSE_CODE = {} as const;",
        PersonLinkCloseCode::Reconnect.code()
    )
    .unwrap();
    generated
}

#[test]
fn central_person_link_types_match_generated_serde_wire() {
    let artifact = Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/central-person-link.ts");
    let generated = exported_typescript();
    for (request, reply) in RPC_ROOTS {
        for root in [request, reply] {
            assert!(
                generated.contains(&format!("export type {root} =")),
                "missing {root}"
            );
        }
    }
    for required in [
        "export type LinkCallRefusal =",
        "export type MachineLinkCloseCode =",
        "export type TypedCallResult<",
        "export type PersonLinkCallEnvelope =",
        "export type PersonLinkReplyEnvelope =",
        "export const PERSON_LINK_RECONNECT_CLOSE_CODE = 4104 as const;",
    ] {
        assert!(generated.contains(required), "missing {required}");
    }
    for line in generated.lines().map(str::trim) {
        if !line.starts_with(['/', '*']) {
            for word in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                assert!(
                    !(word.starts_with(char::is_lowercase) && word.contains('_'))
                        && word != "membershipGeneration",
                    "internal identifier in {line}"
                );
            }
        }
    }
    if std::env::var("UPDATE_CENTRAL_PERSON_LINK_TYPES").as_deref() == Ok("1") {
        fs::write(&artifact, &generated).expect("write Person Link contract");
    }
    assert!(
        fs::read(&artifact).is_ok_and(|current| current == generated.as_bytes()),
        "Person Link types drifted. Run UPDATE_CENTRAL_PERSON_LINK_TYPES=1 cargo test -p central-link-protocol --features wire-export --lib person_link_wire_export"
    );
}

const CORRELATION: &str = "019f0000-0000-7000-8000-00000000d203";
const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000d201";
const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f5";
const THREAD: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f1";
const POST: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f2";
const APPROVAL: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f3";

fn rpc_fixtures() -> [(&'static str, Value, Value); RPC_ROOTS.len()] {
    let workspace = json!({
        "workspaceId":WORKSPACE, "name":"Design", "description":"Design team", "state":"active"
    });
    let post = json!({
        "workspaceId":WORKSPACE, "threadId":THREAD, "postId":POST, "authorActorId":PERSON,
        "authorIdentity":{"kind":"person","personId":PERSON}, "body":"Ready", "createdAtMs":1700000000000_i64
    });
    let mut board_post = post.clone();
    board_post["addressees"] = json!([]);
    let mut inbox_item = post;
    inbox_item["read"] = json!(false);
    [
        (
            "listOrganizationWorkspaces",
            json!({"operationId":OPERATION, "after":null, "limit":5}),
            json!({"workspaces":[{"workspace":workspace, "callerMembership":"activeManager"}], "next":null}),
        ),
        (
            "createOrganizationWorkspace",
            json!({"operationId":OPERATION, "name":"Design", "description":"Design team"}),
            json!({"result":"created","workspace":workspace}),
        ),
        (
            "lookupOrganizationWorkspace",
            json!({"workspaceId":WORKSPACE}),
            json!({"result":"found", "workspace":workspace}),
        ),
        (
            "readOrganizationChangeRecords",
            json!({"after":null,"limit":10}),
            json!({"result":"records", "next":null, "records":[
                {"kind":"machineAllowanceChanged", "id":POST, "requestId":OPERATION,
                 "origin":{"kind":"automatic"}, "machineId":MACHINE, "workspaceId":WORKSPACE,
                 "state":"active", "createdAtMillis":1700000000000_i64},
                {"kind":"workspaceCreated", "id":THREAD, "requestId":OPERATION,
                 "origin":{"kind":"person","personId":PERSON,"permissionChecked":"createWorkspace"},
                 "targetId":WORKSPACE, "createdAtMillis":1700000000001_i64}
            ]}),
        ),
        (
            "organizationTicketSigningKeys",
            json!({"operation":"activate","operationId":OPERATION,"kid":MACHINE}),
            json!({"result":"refused","reason":{"kind":"stageIntervalNotElapsed","kid":MACHINE,"earliestActivateAtMs":600000}}),
        ),
        (
            "grantApprovalLease",
            json!({"operationId":OPERATION,"target":{"kind":"workspaceRoot","workspaceId":WORKSPACE},"durationPreset":"8h"}),
            json!({"kind":"activeLeaseExists","existingLeaseId":APPROVAL}),
        ),
        (
            "revokeApprovalLease",
            json!({"operationId":OPERATION,"approvalGrantLeaseId":APPROVAL}),
            json!({"kind":"notVisible"}),
        ),
        (
            "listApprovalLeases",
            json!({"workspaceId":WORKSPACE,"limit":10,"includeEnded":false,"cursor":null}),
            json!({"kind":"page","next":null,"items":[{
                "approvalGrantLeaseId":APPROVAL,"workspaceId":WORKSPACE,
                "target":{"kind":"workspaceRoot","workspaceId":WORKSPACE},
                "issuerPersonId":PERSON,"durationPreset":"8h","state":"active",
                "grantedAt":"2026-12-20T00:00:00Z","hardExpiresAt":"2026-12-20T08:00:00Z",
                "endedAt":null,"endedReason":null,"armedRunCount":1
            }]}),
        ),
        machine_wire_fixtures::list_machines(),
        machine_wire_fixtures::withdraw_allowance(),
        (
            "revokeOrganizationMachineEnrollment",
            json!({"operationId":OPERATION, "enrollmentId":MACHINE}),
            json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":900}}),
        ),
        (
            "personSessionApproval",
            json!({"operation":"listMyMachineSessionApprovals","workspaceId":null,
                   "kind":null,"after":null,"limit":2}),
            json!({"result":"page","approvals":[],"next":null}),
        ),
        (
            "listPersonApprovals",
            json!({"filter":"waiting","sessionId":PERSON,"cursor":APPROVAL,"limit":50}),
            json!({"kind":"page","items":[],"next":null}),
        ),
        (
            "readPersonApproval",
            json!({"requestId":APPROVAL}),
            json!({"kind":"notVisible"}),
        ),
        (
            "decidePersonApproval",
            json!({"requestId":APPROVAL,"operationId":OPERATION,"answer":{"kind":"approval","optionId":1}}),
            json!({"kind":"tooLate"}),
        ),
        (
            "workspaceMembership",
            json!({"operation":"listMembers","workspaceId":WORKSPACE,"after":null,"limit":3}),
            json!({"result":"membersPage","members":[],"next":null}),
        ),
        (
            "workspaceJoinRequest",
            json!({"operation":"listMyJoinRequests","after":null,"limit":3}),
            json!({"result":"myRequestsPage","requests":[],"next":null}),
        ),
        (
            "listWorkspaceThreads",
            json!({"operationId":OPERATION,"workspaceId":WORKSPACE,"after":{"threadId":THREAD,"lastActivityAtMs":1700000000001_i64},"limit":5}),
            json!({"threads":[{"workspaceId":WORKSPACE,"threadId":THREAD,"title":"Release",
                "state":"active","postCount":1,"lastPostAtMs":1700000000000_i64,
                "lastActivityAtMs":1700000000000_i64,"lastPostPreview":"Ready","seatedActors":[{
                 "actorId":POST,"identity":{"kind":"unknown"},"displayName":"Unknown actor",
                 "machineId":null,"sessionId":null,"sessionLiveness":"offline"
                }]}],"next":{"threadId":THREAD,"lastActivityAtMs":1700000000000_i64}}),
        ),
        (
            "listThreadPosts",
            json!({"operationId":OPERATION,"workspaceId":WORKSPACE,"threadId":THREAD,
                   "order":"descending","cursor":null,"limit":5}),
            json!({"posts":[board_post],"actors":[],"nextCursor":null}),
        ),
        (
            "postToThread",
            json!({"operationId":OPERATION,"workspaceId":WORKSPACE,"threadId":THREAD,
                   "body":"Ready","addressees":[]}),
            json!({"result":"posted","postId":POST}),
        ),
        (
            "fetchPersonInbox",
            json!({"operationId":OPERATION,"workspaceId":null,"after":null,"limit":5}),
            json!({"items":[inbox_item],"next":null}),
        ),
        (
            "sendPersonDirectNudge",
            json!({"operationId":OPERATION,"workspaceId":WORKSPACE,"targetMachineId":MACHINE,
                   "targetSessionId":"design-session","body":"Ready"}),
            json!({"result":"delivered","messageId":POST}),
        ),
        mcp_person_wire_fixtures::mcp_person(),
    ]
}

fn round_trip(frame: &Value, direction: FrameDirection) -> Value {
    let decoded = crate::decode_text(&frame.to_string(), direction)
        .unwrap_or_else(|error| panic!("invalid Person Link fixture {frame}: {error}"));
    let encoded = crate::encode_text(&decoded, direction).unwrap();
    let wire: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(&wire, frame);
    wire
}

const IMPORT: &str = "import type * as Wire from './central-person-link.js';\n";

#[test]
fn canonical_person_link_fixtures_typecheck_in_typescript() {
    let declarations = exported_typescript();
    let mut assignments = String::from(IMPORT);
    let mut covered = BTreeSet::new();
    for (call, request, reply) in rpc_fixtures() {
        assert!(covered.insert(call), "duplicate fixture for {call}");
        let request_frame = round_trip(
            &json!({"kind":"callCentral","correlationId":CORRELATION,
                    "request":{"call":call,"envelope":{"target":ORGANIZATION,"body":request}}}),
            FrameDirection::ToCentral,
        );
        let reply_frame = round_trip(
            &json!({"kind":"centralCallReply","correlationId":CORRELATION,
                    "result":{"kind":"answered","reply":{"call":call,
                    "envelope":{"target":ORGANIZATION,"body":reply}}}}),
            FrameDirection::ToRouter,
        );
        writeln!(
            assignments,
            "({request_frame} satisfies Wire.PersonLinkCallEnvelope_Deserialize);"
        )
        .unwrap();
        writeln!(
            assignments,
            "({reply_frame} satisfies Wire.PersonLinkReplyEnvelope_Serialize);"
        )
        .unwrap();
    }
    machine_wire_fixtures::append_machine_variants(&mut assignments);
    mcp_person_wire_fixtures::append_mcp_person_variants(&mut assignments);
    // The reader also accepts null where the writer omits an unset value.
    let unscoped = json!({"filter":"all","cursor":null,"sessionId":null});
    let request: ListPersonApprovals = serde_json::from_value(unscoped.clone()).unwrap();
    assert_eq!(request.limit, super::PersonApprovalPageLimit::default());
    assert_eq!(u16::from(request.limit), 50);
    writeln!(
        assignments,
        "({unscoped} satisfies Wire.ListPersonApprovals_Deserialize);"
    )
    .unwrap();
    writeln!(
        assignments,
        "({} satisfies Wire.ListPersonApprovals_Serialize);",
        serde_json::to_string(&request).unwrap()
    )
    .unwrap();
    let refusal = LinkCallRefusal::AuthorityLapsed {
        cause: crate::MachineLinkCloseCode::Expired,
    };
    let tool_request_read = round_trip(
        &json!({"kind":"centralCallReply","correlationId":CORRELATION,
        "result":{"kind":"answered","reply":{"call":"readPersonApproval",
        "envelope":{"target":ORGANIZATION,"body":{"kind":"request","view":{
            "kind":"providerToolRequest",
            "requestId":APPROVAL,
            "sessionId":PERSON,
            "offer":{
                "title":"Run command",
                "tool":"run_command",
                "kind":"execute",
                "input":{"kind":"reported","json":"{\"CommandLine\":\"echo hi\",\"scale\":0.5}"},
                "changes":[{"path":"/tmp/a.txt","oldText":"two","newText":"TWO"}],
                "texts":["details"],
                "locations":[{"path":"/tmp/a.txt","line":2}],
                "attachments":[{"kind":"terminal","name":null,"size":null}],
                "options":[{"id":1,"label":"Allow","effect":"allow","lasts":{"kind":"thisRequest"}}]
            },
            "state":{"kind":"waiting","status":"pending"},
            "window":{"raisedAt":"2026-11-22T10:00:00Z","deadline":"2026-11-22T11:00:00Z"}
        }}}}}}),
        FrameDirection::ToRouter,
    );
    writeln!(
        assignments,
        "({tool_request_read} satisfies Wire.PersonLinkReplyEnvelope_Serialize);"
    )
    .unwrap();
    let refused = round_trip(
        &json!({"kind":"centralCallReply","correlationId":CORRELATION,
                "result":{"kind":"refused","reason":refusal}}),
        FrameDirection::ToRouter,
    );
    writeln!(
        assignments,
        "({refused} satisfies Wire.PersonLinkReplyEnvelope_Serialize);"
    )
    .unwrap();
    for (kind, root, direction) in [
        (
            "subscribeChanges",
            "SubscribeChangesEnvelope",
            FrameDirection::ToCentral,
        ),
        (
            "changesSubscribed",
            "ChangesSubscribedEnvelope",
            FrameDirection::ToRouter,
        ),
        (
            "centralChanged",
            "CentralChangedEnvelope",
            FrameDirection::ToRouter,
        ),
    ] {
        let frame = round_trip(
            &json!({"kind":kind,"topics":["approvals","machines"]}),
            direction,
        );
        writeln!(assignments, "({frame} satisfies Wire.{root});").unwrap();
    }
    let output = compile_specimens("positive.ts", &declarations, &assignments);
    assert!(
        output.status.success(),
        "canonical Person Link specimens: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn invalid_person_link_fixtures_fail_at_marked_specimens() {
    let declarations = exported_typescript();
    let mut assignments = String::from(IMPORT);
    let mut expected_lines = Vec::new();
    for (root, value) in [
        (
            "OrganizationTicketSigningKeysRequest",
            json!({"operation":"activate","operationId":OPERATION}),
        ),
        (
            "OrganizationTicketSigningKeysReply",
            json!({"result":"refused","reason":{"kind":"freshPasskeyRequired","withinSeconds":"60"}}),
        ),
        ("OrganizationMachinePresence", json!({"kind":"offline"})),
        ("OrganizationMachinePresence", json!({"kind":"idle"})),
        ("OrganizationMachinePage", json!({"machines":[]})),
        (
            "ListOrganizationMachines_Serialize",
            json!({"operationId":OPERATION,"limit":100,"stateFilter":"all"}),
        ),
        (
            "ListOrganizationMachines_Serialize",
            json!({"operationId":OPERATION,"after":null,"stateFilter":"all"}),
        ),
        (
            "ListOrganizationMachines_Serialize",
            json!({"operationId":OPERATION,"after":null,"limit":100}),
        ),
        (
            "SetMachineWorkspaceAllowance",
            json!({"operationId":OPERATION,"machineId":MACHINE,"workspaceId":WORKSPACE,"state":"revoked"}),
        ),
        (
            "SetMachineWorkspaceAllowance",
            json!({"operationId":OPERATION,"machineId":MACHINE,"workspaceId":WORKSPACE,"state":"active","extra":true}),
        ),
        (
            "PersonBoardIdentity",
            json!({"kind":"unknown","personId":PERSON}),
        ),
        ("BoardThreadCursor", json!({"threadId":THREAD})),
        (
            "ListWorkspaceThreads_Deserialize",
            json!({"operationId":OPERATION,"workspaceId":WORKSPACE,"after":THREAD,"limit":5}),
        ),
        (
            "PersonBoardThreadSummary_Serialize",
            json!({"workspaceId":WORKSPACE,"threadId":THREAD,"title":"Release",
            "state":"active","postCount":0,"lastPostAtMs":null,"lastPostPreview":null,"seatedActors":[]}),
        ),
        (
            "PersonBoardThreadPage_Serialize",
            json!({"threads":[],"next":THREAD}),
        ),
        (
            "LookupOrganizationWorkspace",
            json!({"workspace_id":WORKSPACE}),
        ),
        (
            "ListPersonApprovals_Deserialize",
            json!({"filter":"waiting","sessionId":42}),
        ),
        (
            "OrganizationWorkspacePage_Serialize",
            json!({"workspaces":[],"next":null,"membershipGeneration":1}),
        ),
        (
            "AuditRecord",
            json!({"kind":"workspaceCreated","id":POST,"origin":{"kind":"automatic"},
            "requestId":OPERATION,"createdAtMillis":0,"target_id":WORKSPACE}),
        ),
        (
            "LinkCallRefusal",
            json!({"kind":"authorityLapsed","cause":"unknown"}),
        ),
        (
            "PersonLinkCallEnvelope_Deserialize",
            json!({"kind":"callCentral","correlationId":CORRELATION,
            "request":{"call":"lookupOrganizationWorkspace","envelope":{"target":ORGANIZATION,
            "body":{"requestId":APPROVAL}}}}),
        ),
        (
            "PersonLinkReplyEnvelope_Serialize",
            json!({"kind":"centralCallReply","correlationId":CORRELATION,
            "result":{"kind":"answered","reply":{"call":"readPersonApproval","envelope":{
            "target":ORGANIZATION,"body":{"result":"posted","postId":POST}}}}}),
        ),
        ("McpToolArguments", json!({"kind":"expired","extra":1})),
        (
            "McpPersonOp",
            json!({"operation":"readMcpToolArguments","approvalId":APPROVAL,"fromByte":"0"}),
        ),
        (
            "McpPersonOp",
            json!({"operation":"listMcpToolApprovals","workspaceId":null,"cursor":null,"limit":50}),
        ),
        (
            "McpPersonOp",
            json!({"operation":"listMcpToolApprovals","workspaceId":null,"filter":"waiting","after":APPROVAL,"limit":50}),
        ),
    ] {
        assert!(declarations.contains(&format!("export type {root} =")));
        expected_lines.push(assignments.lines().count() + 1);
        writeln!(assignments, "({value} satisfies Wire.{root});").unwrap();
    }
    let output = compile_specimens("negative.ts", &declarations, &assignments);
    let diagnostics = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.code().is_some_and(|code| code != 0),
        "negative fixture compiler exit: {diagnostics}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut actual_lines = Vec::new();
    for diagnostic in diagnostics
        .lines()
        .filter(|line| line.contains(": error TS"))
    {
        let (location, _) = diagnostic.split_once("): error TS").unwrap();
        let (_, location) = location
            .rsplit_once("negative.ts(")
            .unwrap_or_else(|| panic!("error outside marked specimens: {diagnostic}"));
        let (line, _) = location.split_once(',').unwrap();
        actual_lines.push(line.parse::<usize>().unwrap());
    }
    actual_lines.dedup();
    assert_eq!(
        actual_lines,
        expected_lines,
        "{diagnostics}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
