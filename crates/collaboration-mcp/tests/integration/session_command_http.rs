//! The session command tools' catalog and caller admission on the real `/mcp/session` listener
//! (`mac-cutover/DEL-16`), and the local owner driving a session bound to no workspace through
//! all seven tools.

use collaboration_protocol::{
    EndpointId, EndpointRef, McpEndpoint, OperationId, SessionId, SessionRef, UuidIdentity,
};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, CancelStageRequest,
    CommandRequest, FinalizeStageRequest, ReadContractVersion, RequestStatusRequest,
};
use workspace_capability_ticket::WorkspacePermissions;

use crate::command_requests::{
    COMMAND_TOOLS, STAGED_TEXT, append_piece, begin_stage, body_range, cancel_stage,
    every_tool_call, finalize_stage, local_owner, refusal_of, rename, status, ticket,
    unavailable_of, unknown_blob,
};
use crate::read_ticket_fixture::{OWNER, ReadTicketFixture, v7};
use crate::session_command_rig::CommandRig;

/// An agent session's `Bearer` token, bound to a session the Router holds.
fn agent_bearer(registry: &SessionMcpTokenRegistry) -> (&'static str, String) {
    let endpoint = EndpointRef {
        service_id: UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())
            .expect("service uuid"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
    };
    let pending = registry
        .mint_pending(endpoint.clone(), OperationId::generate(), None)
        .expect("mint pending");
    let session = SessionRef {
        endpoint,
        session_id: SessionId::try_from("agent-session".to_owned()).expect("session id"),
    };
    let token = pending.bearer_token().to_owned();
    assert!(registry.bind_pending(&pending.handle(), session));
    (AUTHORIZATION.as_str(), format!("Bearer {token}"))
}

#[path = "account_switch_http.rs"]
mod account_switch_http;

#[tokio::test]
async fn the_session_endpoint_lists_the_command_tools_and_no_other_endpoint_does() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let session = rig.listed_tools(McpEndpoint::Session).await;
    let coordination = rig.listed_tools(McpEndpoint::Coordination).await;
    let workspace = rig.listed_tools(McpEndpoint::Workspace).await;
    let listed =
        |tools: &[Value], name: &str| tools.iter().find(|tool| tool["name"] == name).cloned();
    let contract = |schema: schemars::Schema| serde_json::to_value(schema).expect("schema");
    let inputs = [
        contract(schemars::schema_for!(CommandRequest)),
        contract(schemars::schema_for!(BeginStageRequest)),
        contract(schemars::schema_for!(AppendStagePieceRequest)),
        contract(schemars::schema_for!(FinalizeStageRequest)),
        contract(schemars::schema_for!(CancelStageRequest)),
        contract(schemars::schema_for!(RequestStatusRequest)),
        contract(schemars::schema_for!(BodyRangeRequest)),
    ];
    use switchboard_session_calls::session_account::{
        SessionAccountOptionsRequest, SessionAccountSwitchRequest,
    };
    use switchboard_session_calls::session_client::{
        CapabilitiesRequest, SettingsChangeRequest, StartOptionsRequest,
    };
    let client = [
        (
            "session_account_options",
            contract(schemars::schema_for!(SessionAccountOptionsRequest)),
        ),
        (
            "session_account_switch",
            contract(schemars::schema_for!(SessionAccountSwitchRequest)),
        ),
        (
            "session_files_find",
            contract(schemars::schema_for!(
                switchboard_session_calls::session_client::FilesFindRequest
            )),
        ),
        (
            "session_capabilities",
            contract(schemars::schema_for!(CapabilitiesRequest)),
        ),
        (
            "session_start_options",
            contract(schemars::schema_for!(StartOptionsRequest)),
        ),
        (
            "session_settings_change",
            contract(schemars::schema_for!(SettingsChangeRequest)),
        ),
    ];
    for (tool, input) in COMMAND_TOOLS.into_iter().zip(inputs).chain(client) {
        let definition = listed(&session, tool).unwrap_or_else(|| panic!("{tool} not listed"));
        assert_eq!(definition["inputSchema"], input, "{tool}");
        assert_eq!(definition["outputSchema"]["type"], "object", "{tool}");
        jsonschema::validator_for(&definition["outputSchema"])
            .unwrap_or_else(|error| panic!("{tool} output schema: {error}"));
        assert!(listed(&coordination, tool).is_none(), "{tool}");
        assert!(listed(&workspace, tool).is_none(), "{tool}");
    }
}

/// No credential, an agent's verified `Bearer` session and a refused ticket are each answered
/// every command tool's one refusal, and the command owner never acts for them.
#[tokio::test]
async fn an_agent_session_no_credential_or_a_refused_ticket_is_refused_by_every_command_tool() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let over_cap = "A".repeat(workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES + 1);
    let callers = [
        ("no credential", vec![]),
        ("agent session", vec![agent_bearer(&rig.agent_tokens)]),
        ("refused ticket", vec![ticket(&over_cap)]),
    ];
    for (caller, headers) in callers {
        for (tool, arguments) in every_tool_call(&rig) {
            let (status, content_type, reply) = rig.call(tool, &arguments, &headers).await;
            assert_eq!(
                (status, content_type.as_str()),
                (200, "application/json"),
                "{caller} {tool}"
            );
            assert_eq!(reply, refusal_of(tool), "{caller} {tool}");
        }
    }
    assert_eq!(rig.central.published(), Vec::<String>::new());
}

#[tokio::test]
async fn a_ticket_the_authority_cannot_check_now_is_unavailable_on_every_command_tool() {
    let rig = CommandRig::open(ReadTicketFixture::unsynced(), Some(1)).await;
    let token = ReadTicketFixture::ticket(OWNER, 1);
    for (tool, arguments) in every_tool_call(&rig) {
        let (_, _, reply) = rig.call(tool, &arguments, &[ticket(&token)]).await;
        assert_eq!(reply, unavailable_of(tool), "{tool}");
    }
    assert_eq!(rig.central.published(), Vec::<String>::new());
}

/// A workspace ticket whose grant is read only reads the session and never drives it: the
/// command owner refuses its command and answers its body range read.
#[tokio::test]
async fn a_read_only_ticket_is_refused_a_command_and_reads_a_body_range() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), Some(2)).await;
    let token = ReadTicketFixture::ticket_granting(OWNER, 2, WorkspacePermissions::Read);
    let rename = rename(&rig, 0x5101, "not yours to rename");
    let (_, _, reply) = rig
        .call("session_command_submit", &rename, &[ticket(&token)])
        .await;
    assert_eq!(reply, json!({"kind": "refused"}));
    assert_eq!(rig.central.published(), Vec::<String>::new());
    let range = body_range(&rig, &unknown_blob());
    let (_, _, reply) = rig
        .call("session_command_body_range", &range, &[ticket(&token)])
        .await;
    assert_eq!(reply["kind"], "ok", "{reply}");
    assert_eq!(reply["body"], json!({"kind": "notFound"}), "{reply}");
}

/// The local owner drives a session bound to no workspace through every command tool, end to
/// end through the Router's command owner and its session log.
#[tokio::test]
async fn the_local_owner_drives_an_unbound_session_through_every_command_tool() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    exercise_commands(&rig, ReadContractVersion::SERVED).await;
}

async fn exercise_commands(rig: &CommandRig, version: ReadContractVersion) {
    let owner = [local_owner(rig)];
    let call = async |tool: &str, mut arguments: Value| -> Value {
        assert_eq!(arguments["readVersion"], 2);
        arguments["readVersion"] = json!(version);
        let (status, content_type, reply) = rig.call(tool, &arguments, &owner).await;
        assert_eq!(
            (status, content_type.as_str()),
            (200, "application/json"),
            "{tool}: {reply}"
        );
        reply
    };

    let renamed = call(
        "session_command_submit",
        rename(rig, 0x5201, "dunlin notes"),
    )
    .await;
    assert_eq!(renamed["kind"], "answered", "{renamed}");
    assert_eq!(renamed["ending"]["kind"], "renamed", "{renamed}");
    assert_eq!(renamed["ending"]["title"], "dunlin notes", "{renamed}");
    assert_eq!(rig.central.published(), vec!["dunlin notes".to_owned()]);
    let tools = rig.listed_tools(McpEndpoint::Session).await;
    let submit_output = tools
        .iter()
        .find(|tool| tool["name"] == "session_command_submit")
        .map(|tool| tool["outputSchema"].clone())
        .expect("submit listed");
    let validator = jsonschema::validator_for(&submit_output).expect("output schema");
    assert!(validator.is_valid(&renamed), "{renamed}");

    let asked = call("session_command_status", status(rig, 0x5201)).await;
    assert_eq!(asked["kind"], "answered", "{asked}");
    assert_eq!(asked["outcome"]["kind"], "onRecord", "{asked}");
    assert_eq!(asked["outcome"]["standing"], "ended", "{asked}");

    let staging = call("session_command_stage_begin", begin_stage(rig, 0x5202)).await;
    assert_eq!(staging["kind"], "staging", "{staging}");
    assert_eq!(staging["receivedBytes"], 0, "{staging}");
    let stage_id = staging["stageId"].as_str().expect("stage id").to_owned();
    let appended = call("session_command_stage_append", append_piece(rig, &stage_id)).await;
    assert_eq!(appended["kind"], "staging", "{appended}");
    assert_eq!(appended["receivedBytes"], STAGED_TEXT.len(), "{appended}");
    let finalized = call(
        "session_command_stage_finalize",
        finalize_stage(rig, &stage_id),
    )
    .await;
    assert_eq!(finalized["kind"], "answered", "{finalized}");
    assert_eq!(finalized["ending"]["kind"], "queued", "{finalized}");
    let queued = call("session_command_status", status(rig, 0x5202)).await;
    assert_eq!(queued["outcome"]["standing"], "queued", "{queued}");

    let abandoned = call("session_command_stage_begin", begin_stage(rig, 0x5203)).await;
    let abandoned_id = abandoned["stageId"].as_str().expect("stage id").to_owned();
    let cancelled = call(
        "session_command_stage_cancel",
        cancel_stage(rig, &abandoned_id),
    )
    .await;
    assert_eq!(cancelled["kind"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["stageId"], abandoned_id.as_str(), "{cancelled}");

    let range = call(
        "session_command_body_range",
        body_range(rig, &unknown_blob()),
    )
    .await;
    assert_eq!(range["kind"], "ok", "{range}");
}

// Load and load_query carry no readVersion. These five reads and all seven
// command tools pass through the version check on the same listener.
fn versioned_reads(rig: &CommandRig) -> [(&'static str, Value); 5] {
    let address = rig.session.address();
    [
        ("session_read_inspect", json!({"address":address})),
        (
            "session_read_page",
            json!({"address":address,"selector":{"kind":"newest"},"limit":5,"maxBytes":524288}),
        ),
        (
            "session_read_waiting_approvals",
            json!({"address":address,"pinId":crate::read_ticket_fixture::v7(0x5501)}),
        ),
        (
            "session_read_search",
            json!({"machineId":address.machine_id,"selector":{"kind":"words","words":"dunlin"},"limit":5}),
        ),
        (
            "session_read_follow",
            json!({"address":address,"start":{"kind":"baselineAsOf"},"maxBytes":1048576}),
        ),
    ]
}

async fn assert_rejected_before_lookup(rig: &CommandRig) {
    let owner = [local_owner(rig)];
    let before = rig.session.directory_lookups();
    let mut calls = every_tool_call(rig);
    calls.extend(versioned_reads(rig));
    for (tool, mut body) in calls {
        for version in [
            json!(0),
            json!(4),
            json!(99),
            json!("1"),
            json!(4294967296_u64),
        ] {
            body["readVersion"] = version;
            let mut missing = body.clone();
            if tool == "session_read_search" {
                missing["machineId"] = json!(crate::read_ticket_fixture::v7(0x5502));
            } else {
                missing["address"]["sessionId"] = json!("missing");
            }
            for args in [&body, &missing] {
                let response = rig
                    .tool_request(tool, args, &owner)
                    .send()
                    .await
                    .expect("POST");
                assert_eq!(
                    response.headers()[reqwest::header::CONTENT_TYPE],
                    "application/json",
                    "{tool}"
                );
                let wire: Value = response.json().await.expect("RPC");
                assert_eq!(
                    wire,
                    json!({"jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"send readVersion 2"}}),
                    "{tool} version {}",
                    body["readVersion"]
                );
                assert_eq!(rig.session.directory_lookups(), before, "{tool}");
            }
        }
    }
    assert!(rig.central.published().is_empty());
}

async fn exercise_reads(rig: &CommandRig, version: ReadContractVersion) {
    let owner = [local_owner(rig)];
    let mut pin = Value::Null;
    for (tool, mut body) in versioned_reads(rig) {
        body["readVersion"] = json!(version);
        if tool == "session_read_waiting_approvals" {
            body["pinId"] = pin.clone();
        }
        if tool == "session_read_follow" {
            let mut response = rig
                .tool_request(tool, &body, &owner)
                .send()
                .await
                .expect("follow");
            assert_eq!(
                response.headers()[reqwest::header::CONTENT_TYPE],
                "text/event-stream"
            );
            let mut bytes = Vec::new();
            while !bytes.windows(2).any(|pair| pair == b"\n\n") {
                bytes.extend_from_slice(&response.chunk().await.expect("stream").expect("frame"));
            }
            let data = std::str::from_utf8(&bytes)
                .expect("UTF-8")
                .split_once("\n\n")
                .expect("SSE event")
                .0
                .strip_prefix("data: ")
                .expect("data");
            let notification: Value = serde_json::from_str(data).expect("notification");
            assert_eq!(notification["params"]["frame"]["kind"], "baseline");
            continue;
        }
        let (_, _, answer) = rig.call(tool, &body, &owner).await;
        assert_eq!(answer["kind"], "ok", "{tool} {version:?}: {answer}");
        if tool == "session_read_page" {
            pin = answer["body"]["pinId"].clone();
            assert!(pin.is_string());
        }
    }
}

#[tokio::test]
async fn session_tools_require_the_served_read_version_before_lookup() {
    assert_eq!(ReadContractVersion::V1.get(), 1);
    assert_eq!(ReadContractVersion::V2.get(), 2);
    assert_eq!(ReadContractVersion::SERVED, ReadContractVersion::V2);
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    assert_rejected_before_lookup(&rig).await;
    drop(rig);
    for version in [
        ReadContractVersion::V1,
        ReadContractVersion::V2,
        ReadContractVersion::V3,
    ] {
        let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
        let before = rig.session.directory_lookups();
        exercise_reads(&rig, version).await;
        assert!(rig.session.directory_lookups() > before);
        let before = rig.session.directory_lookups();
        exercise_commands(&rig, version).await;
        assert!(rig.session.directory_lookups() > before);
    }
}

#[tokio::test]
async fn session_client_tools_enforce_version_and_ticket_scope_before_effects() {
    use crate::read_ticket_fixture::{OTHER_PERSON, workspace};
    let rig = CommandRig::open(ReadTicketFixture::synced(1), Some(1)).await;
    let address = rig.session.address();
    let capabilities = json!({"address":address,"readVersion":2});
    let files = json!({"address":address,"readVersion":2,"kind":"any","limit":50,"query":"a"});
    let options = json!({"workspaceId":workspace(1),"readVersion":2});
    let change =
        json!({"address":address,"readVersion":2,"model":"second","effort":"old","mode":"plan"});
    let owner = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    let before = rig.session.directory_lookups();
    for (tool, mut arguments) in [
        ("session_capabilities", capabilities.clone()),
        ("session_files_find", files.clone()),
        ("session_start_options", options.clone()),
        ("session_settings_change", change.clone()),
    ] {
        arguments["readVersion"] = json!(1);
        let response: Value = rig
            .tool_request(tool, &arguments, &owner)
            .send()
            .await
            .expect("response")
            .json()
            .await
            .expect("RPC");
        assert_eq!(response["error"]["code"], -32602, "{tool}");
    }
    assert_eq!(
        rig.call("session_settings_change", &capabilities, &owner)
            .await
            .2,
        json!({"kind":"refused"}),
        "an empty change must be rejected even for the owner"
    );
    assert_eq!(rig.session.directory_lookups(), before);
    for (person, rights, reason) in [
        (OWNER, WorkspacePermissions::Read, "notDriver"),
        (OTHER_PERSON, WorkspacePermissions::ReadWrite, "notOwner"),
    ] {
        let caller = [ticket(&ReadTicketFixture::ticket_granting(
            person, 1, rights,
        ))];
        let view = rig
            .call("session_capabilities", &capabilities, &caller)
            .await
            .2;
        assert_eq!(view["workingDirectory"], "/work", "{view}");
        assert_eq!(view["can"]["changeSettings"]["no"], reason);
        for (tool, args) in [
            ("session_files_find", &files),
            ("session_start_options", &options),
            ("session_settings_change", &change),
        ] {
            assert_eq!(
                rig.call(tool, args, &caller).await.2,
                json!({"kind":"refused"})
            );
        }
    }
    let view = rig
        .call("session_capabilities", &capabilities, &owner)
        .await
        .2;
    assert_eq!(view["can"]["changeSettings"], json!({"yes":true}));
    assert!(view.get("currentAccountLabel").is_none());
    assert!(view.get("accountSwitchSupported").is_none());
    let v3 = json!({"address":address,"readVersion":3});
    let view = rig.call("session_capabilities", &v3, &owner).await.2;
    assert_eq!(view["accountSwitchSupported"], false);
    assert_eq!(view["can"]["changeSettings"], json!({"yes":true}));
    let found = rig.call("session_files_find", &files, &owner).await.2;
    assert_eq!(found["entries"][0]["path"], "a.txt");
    for limit in [0, 101] {
        let mut invalid = files.clone();
        invalid["limit"] = json!(limit);
        assert_eq!(
            rig.call("session_files_find", &invalid, &owner).await.2,
            json!({"kind":"refused"})
        );
    }
    let start = rig.call("session_start_options", &options, &owner).await.2;
    assert_eq!(start["folders"], json!(["/work"]), "{start}");
    let denied = json!({"readVersion":2,"address":address,"model":"must-never-send","effort":"high","mode":"bypassPermissions"});
    let refusal = rig.call("session_settings_change", &denied, &owner).await.2;
    assert_eq!(refusal["refused"]["reason"], "needsApproval");
    assert_eq!(refusal["applied"], json!({}));
    let partial = rig.call("session_settings_change", &change, &owner).await.2;
    assert_eq!(partial["applied"], json!({"model":"second"}));
    assert_eq!(partial["refused"]["reason"], "notOffered");
    assert_eq!(partial["refused"]["setting"], "effort");
}

#[tokio::test]
async fn settings_load_saved_sessions_and_codex_accepts_its_advertised_choices_and_images() {
    use switchboard_session_calls::session_client::AgentProgram;
    for program in [AgentProgram::Claude, AgentProgram::Codex] {
        let rig =
            CommandRig::open_with_saved_agent(ReadTicketFixture::synced(1), Some(1), Some(program))
                .await;
        let owner = [ticket(&ReadTicketFixture::ticket_granting(
            OWNER,
            1,
            WorkspacePermissions::ReadWrite,
        ))];
        let address = rig.session.address();
        let view = json!({"readVersion":2,"address":address});
        let before = rig.call("session_capabilities", &view, &owner).await.2;
        assert_eq!(before["state"], "notLoaded");
        let call = async |tool: &str, args: &Value| rig.call(tool, args, &owner).await.2;
        let mut change = json!({"readVersion":2,"address":address,"model":"second"});
        if program == AgentProgram::Codex {
            assert_eq!(before["workingDirectory"], "/work");
            assert_eq!(before["can"]["changeSettings"], json!({"yes":true}));
            for action in ["fork", "compact", "attach"] {
                assert_eq!(before["can"][action]["no"], "notLoaded", "{before}");
            }
            change["effort"] = json!("high");
            change["mode"] = json!("plan");
        }
        let outcome = call("session_settings_change", &change).await;
        let after = call("session_capabilities", &view).await;
        assert_eq!(after["state"], "loaded", "{after}");
        assert!(outcome.get("refused").is_none(), "{outcome}");
        if program == AgentProgram::Claude {
            assert_eq!(outcome["applied"], json!({"model":"second"}));
            continue;
        }
        assert_eq!(
            outcome["applied"],
            json!({"model":"second","effort":"high","mode":"plan"})
        );
        assert_eq!(outcome["current"], outcome["applied"]);
        assert_eq!(after["current"], outcome["current"]);
        assert_eq!(after["models"][0]["efforts"], json!(["low"]));
        assert_eq!(after["models"][1]["efforts"], json!(["high"]));
        assert_eq!(after["attachments"]["measured"], true);
        assert_eq!(
            after["attachments"]["mediaTypes"],
            json!(["image/png", "image/jpeg", "image/gif", "image/webp"])
        );
        for action in ["changeSettings", "findFiles", "fork", "compact", "attach"] {
            assert_eq!(after["can"][action], json!({"yes":true}), "{after}");
        }
        let found = call(
            "session_files_find",
            &json!({"address":address,"query":"a","limit":50,"kind":"any","readVersion":2}),
        )
        .await;
        assert_eq!(found["entries"][0]["path"], "a.txt");

        for (setting, offered) in [
            ("model", "first, second"),
            ("effort", "high"),
            ("mode", "default, plan"),
        ] {
            let mut request = view.clone();
            request[setting] = json!("not-in-catalogue");
            let refused = call("session_settings_change", &request).await;
            assert_eq!(refused["applied"], json!({}));
            assert_eq!(refused["current"], after["current"]);
            assert_eq!(refused["refused"]["setting"], setting);
            assert_eq!(refused["refused"]["reason"], "notOffered");
            assert!(
                refused["refused"]["detail"]
                    .as_str()
                    .expect("explanation")
                    .contains(offered),
                "{refused}"
            );
        }
        for (request, media) in [
            (0xa120, "application/pdf"),
            (0xa121, "audio/mpeg"),
            (0xa122, "image/tiff"),
        ] {
            let mut unsupported = image_upload(&rig);
            unsupported["requestId"] = json!(crate::read_ticket_fixture::v7(request));
            unsupported["mediaType"] = json!(media);
            let upload = call("session_command_stage_begin", &unsupported).await;
            assert_eq!(
                upload["response"]["ending"]["reason"], "contentUnsupported",
                "{upload}"
            );
            assert_eq!(upload["response"]["ending"]["next"], "nothing", "{upload}");
        }
        let stage = call("session_command_stage_begin", &image_upload(&rig)).await;
        let id = stage["stageId"].as_str().expect("Codex image stage");
        let mut append = append_piece(&rig, id);
        append["piece"] = json!("iVBORw0KGgo=");
        assert_eq!(
            call("session_command_stage_append", &append).await["receivedBytes"],
            12
        );
        let stored = call("session_command_stage_finalize", &finalize_stage(&rig, id)).await;
        assert_eq!(stored["kind"], "attachmentStored", "{stored}");
    }
}

#[tokio::test]
async fn a_folder_store_error_is_not_an_absent_folder() {
    use crate::read_ticket_fixture::workspace;
    use switchboard_session_payloads::{CommandRefusalCode, session_client::AgentProgram};
    let rig = CommandRig::with_saved_state(
        ReadTicketFixture::synced(1),
        Some(1),
        Some(AgentProgram::Claude),
        Some(CommandRefusalCode::RecordingBehind),
    )
    .await;
    let owner = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    for (tool, args) in [
        (
            "session_files_find",
            json!({"address":rig.session.address(),"readVersion":2,"kind":"any","limit":50,"query":"a"}),
        ),
        (
            "session_start_options",
            json!({"workspaceId":workspace(1),"readVersion":2}),
        ),
    ] {
        assert_eq!(
            rig.call(tool, &args, &owner).await.2,
            json!({"kind":"unavailable","reason":"storeUnavailable"}),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn successful_mode_uses_the_reported_value_or_the_request_if_silent() {
    let rig = CommandRig::open(ReadTicketFixture::synced(1), Some(1)).await;
    let owner = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    let change = async |mode: &str| {
        rig.call(
            "session_settings_change",
            &json!({"address":rig.session.address(),"readVersion":2,"mode":mode}),
            &owner,
        )
        .await
        .2
    };
    assert_eq!(
        change("silent").await,
        json!({"applied":{"mode":"silent"},"current":{}})
    );
    let other = change("other").await;
    assert_eq!(other["applied"], json!({"mode":"reported"}));
    assert_eq!(other["current"]["mode"], "reported");
    assert!(other.get("refused").is_none(), "{other}");
    assert_eq!(change("unknown").await["refused"]["reason"], "notKnown");
}

#[tokio::test]
async fn an_attachment_through_the_ticket_listener_is_private_and_reusable_until_claimed() {
    let rig = CommandRig::open(ReadTicketFixture::synced(1), Some(1)).await;
    let owner = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    let call = async |tool: &str, args: &Value| rig.call(tool, args, &owner).await.2;
    let piece = "iVBORw0KGgo=";
    let begin = image_upload(&rig);
    let mut invalid = begin.clone();
    invalid["readVersion"] = json!(1);
    assert_ne!(
        call("session_command_stage_begin", &invalid).await["kind"],
        "staging"
    );
    invalid = begin.clone();
    invalid["name"] = json!("../shot.png");
    assert_ne!(
        call("session_command_stage_begin", &invalid).await["kind"],
        "staging"
    );
    let staging = call("session_command_stage_begin", &begin).await;
    let stage = staging["stageId"].as_str().expect("stage");
    let mut append = append_piece(&rig, stage);
    append["piece"] = json!("iV");
    assert_ne!(
        call("session_command_stage_append", &append).await["kind"],
        "staging"
    );
    append["piece"] = json!(piece);
    for (tool, mut old) in [
        ("session_command_stage_append", append.clone()),
        (
            "session_command_stage_finalize",
            finalize_stage(&rig, stage),
        ),
        ("session_command_stage_cancel", cancel_stage(&rig, stage)),
    ] {
        old["readVersion"] = json!(1);
        let answer = call(tool, &old).await;
        assert!(
            answer == json!({"kind":"refused"})
                || answer == json!({"kind":"command","response":{"kind":"refused"}}),
            "{tool} {answer}"
        );
    }
    assert_eq!(
        call("session_command_stage_append", &append).await["receivedBytes"],
        piece.len()
    );
    let stored = call(
        "session_command_stage_finalize",
        &finalize_stage(&rig, stage),
    )
    .await;
    assert_eq!(stored["kind"], "attachmentStored", "{stored}");
    assert_eq!(stored, call("session_command_stage_begin", &begin).await);
    let id = stored["attachmentId"].as_str().expect("attachment");
    let range = call("session_command_body_range", &body_range(&rig, id)).await;
    assert_eq!(range["body"]["kind"], "notFound");
    let mut staged = begin_stage(&rig, 0xa115);
    staged["attachments"] = json!([id]);
    let text = call("session_command_stage_begin", &staged).await;
    let text_stage = text["stageId"].as_str().expect("text stage");
    call(
        "session_command_stage_append",
        &append_piece(&rig, text_stage),
    )
    .await;
    let queued = call(
        "session_command_stage_finalize",
        &finalize_stage(&rig, text_stage),
    )
    .await;
    assert_eq!(queued["ending"]["kind"], "queued", "{queued}");
    let mut old_status = status(&rig, 0xa115);
    old_status["readVersion"] = json!(1);
    let result = call("session_command_status", &old_status).await;
    assert_eq!(result["outcome"]["standing"], "queued", "{result}");
    assert!(result["outcome"].get("waitingReason").is_none());
    assert!(!result.to_string().contains(id));
    let mut reuse = rename(&rig, 0xa116, "unused");
    reuse["action"] = json!({"kind":"queuePrompt","parts":[{"kind":"attachment","attachmentId":id}],"settings":{}});
    assert_eq!(
        call("session_command_submit", &reuse).await["ending"]["reason"],
        "contentUnsupported"
    );
}

fn image_upload(rig: &CommandRig) -> Value {
    let piece = "iVBORw0KGgo=";
    let mut begin = begin_stage(rig, 0xa114);
    begin["verb"] = json!({"kind":"attachment"});
    begin["mediaType"] = json!("image/png");
    begin["isText"] = json!(false);
    begin["name"] = json!("shot.png");
    begin["encodedLen"] = json!(piece.len());
    begin["sha256Hex"] = json!(switchboard_session_command_service::sha256_hex(
        piece.as_bytes()
    ));
    begin
}

#[tokio::test]
async fn revoked_tickets_release_no_client_reply() {
    use crate::read_ticket_fixture::workspace;
    for tool in [
        "session_account_options",
        "session_account_switch",
        "session_capabilities",
        "session_start_options",
        "session_settings_change",
        "session_files_find",
    ] {
        let rig = CommandRig::open(ReadTicketFixture::synced(1), Some(1)).await;
        let owner = [ticket(&ReadTicketFixture::ticket_granting(
            OWNER,
            1,
            WorkspacePermissions::ReadWrite,
        ))];
        let address = rig.session.address();
        let args = match tool {
            "session_account_options" => json!({"address":address,"readVersion":3}),
            "session_account_switch" => {
                json!({"address":address,"readVersion":3,"requestId":v7(0x7401),"targetProfileId":"b","timing":"atTurnEnd"})
            }
            "session_start_options" => json!({"workspaceId":workspace(1),"readVersion":2}),
            "session_files_find" => {
                json!({"address":address,"kind":"any","query":"a","limit":50,"readVersion":2})
            }
            "session_settings_change" => {
                json!({"address":address,"model":"second","readVersion":2})
            }
            _ => json!({"address":address,"readVersion":2}),
        };
        let gate = rig.feed.gate.gate().clone();
        let held = gate.release_hold().hold().await;
        let request = rig.tool_request(tool, &args, &owner);
        let mut result =
            tokio::spawn(
                async move { crate::session_command_rig::answer(request.send().await).await },
            );
        tokio::select! {
            ()=gate.release_hold().until_waiting(1)=>{},
            _=&mut result=>panic!("{tool} bypassed the release gate"),
        }
        gate.advance_allowance_generation(&workspace(1).parse().expect("workspace"), 2);
        drop(held);
        assert_eq!(
            result.await.expect("join").2,
            json!({"kind":"refused"}),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn revocation_between_model_and_effort_stops_the_next_effect() {
    let rig = CommandRig::open(ReadTicketFixture::synced(1), Some(1)).await;
    let owner = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    let args = json!({"address":rig.session.address(),"model":"revoke","effort":"must-never-send","readVersion":2});
    let reply = rig.call("session_settings_change", &args, &owner).await.2;
    assert_eq!(reply, json!({"kind":"refused"}));
}

#[tokio::test]
async fn revocation_between_begin_and_finalize_never_stores_the_file() {
    use crate::read_ticket_fixture::workspace;
    let rig = CommandRig::open(ReadTicketFixture::synced(1), Some(1)).await;
    let owner = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        1,
        WorkspacePermissions::ReadWrite,
    ))];
    let stage = rig
        .call("session_command_stage_begin", &image_upload(&rig), &owner)
        .await
        .2;
    let id = stage["stageId"].as_str().expect("stage");
    let mut append = append_piece(&rig, id);
    append["piece"] = json!("iVBORw0KGgo=");
    assert_eq!(
        rig.call("session_command_stage_append", &append, &owner)
            .await
            .2["receivedBytes"],
        12
    );
    rig.feed
        .gate
        .gate()
        .advance_allowance_generation(&workspace(1).parse().expect("workspace"), 2);
    assert_eq!(
        rig.call(
            "session_command_stage_finalize",
            &finalize_stage(&rig, id),
            &owner
        )
        .await
        .2,
        json!({"kind":"refused"})
    );
    use sqlx::Connection as _;
    let mut db = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.log_path().display()))
        .await
        .expect("reader");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM session_attachments")
        .fetch_one(&mut db)
        .await
        .expect("read");
    assert_eq!(n, 0);
}

#[tokio::test]
async fn saved_state_refusal_prevents_settings_and_uploads_from_restoring_sessions() {
    use switchboard_session_payloads::{CommandRefusalCode as Code, session_client::AgentProgram};
    for refusal in [
        Code::SessionClosed,
        Code::SessionArchived,
        Code::SessionEnded,
    ] {
        let rig = CommandRig::with_saved_state(
            ReadTicketFixture::synced(1),
            Some(1),
            Some(AgentProgram::Claude),
            Some(refusal),
        )
        .await;
        let owner = [ticket(&ReadTicketFixture::ticket_granting(
            OWNER,
            1,
            WorkspacePermissions::ReadWrite,
        ))];
        let call = async |name: &str, args: Value| rig.call(name, &args, &owner).await.2;
        let address = rig.session.address();
        let answer = call(
            "session_settings_change",
            json!({"address":address,"readVersion":2,"model":"never"}),
        )
        .await;
        assert_eq!(answer["refused"]["reason"], "notOpen");
        let upload = call("session_command_stage_begin", image_upload(&rig)).await;
        assert_eq!(upload["response"]["ending"]["reason"], json!(refusal));
        let view = call(
            "session_capabilities",
            json!({"address":address,"readVersion":2}),
        )
        .await;
        assert_eq!(view["state"], "notLoaded");
        for op in ["changeSettings", "attach", "compact"] {
            assert_eq!(view["can"][op]["no"], "notOpen");
        }
        assert_eq!(view["can"]["findFiles"]["yes"], true);
        assert_eq!(view["can"]["fork"]["yes"], true);
    }
}

#[tokio::test]
async fn settings_explain_why_the_saved_session_could_not_load() {
    use switchboard_session_calls::session_client::AgentProgram;
    use switchboard_session_command_service::RestoreOutcome;
    for (lost, reason) in [
        (
            false,
            "Antigravity didn't answer for this chat. Other chats keep working. The chat isn't damaged; it opens again when Antigravity is started fresh on this Mac.",
        ),
        (
            true,
            "the provider did not answer the restore in time, so retry this session",
        ),
        (
            false,
            "the provider no longer knows this session, so start a new session with the same setup",
        ),
        (
            true,
            "the provider failed while restoring this session, so retry it",
        ),
        (
            false,
            "This session is open in another window or terminal. Close it there and try again.",
        ),
        (
            true,
            "The Router could not prepare the local session. Try again.",
        ),
    ] {
        let detail = Some(reason.to_owned());
        let outcome = if lost {
            RestoreOutcome::Lost { detail }
        } else {
            RestoreOutcome::NotExact { detail }
        };
        let rig = CommandRig::with_restore(
            ReadTicketFixture::synced(1),
            Some(1),
            Some(AgentProgram::Claude),
            None,
            Some(outcome),
        )
        .await;
        let owner = [ticket(&ReadTicketFixture::ticket_granting(
            OWNER,
            1,
            WorkspacePermissions::ReadWrite,
        ))];
        let change = json!({"readVersion":2,"address":rig.session.address(),"model":"second"});
        let result = rig.call("session_settings_change", &change, &owner).await.2;
        assert_eq!(result["refused"]["detail"], reason, "{result}");
        assert_eq!(result["applied"], json!({}));
    }
}
