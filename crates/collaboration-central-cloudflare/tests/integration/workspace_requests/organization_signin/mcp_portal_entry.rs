//! DEL-MP-1a M2 on workerd: the MCP portal route on an organization's object
//! answers only a request the private link entry built, marked
//! `x-central-entry: private-mcp-portal`. A caller-supplied marker on the
//! public Worker reaches no object, and only verified callers reach the tool policy.
use super::support::{FIXTURE_ENROLLMENT as ENROLLMENT, FIXTURE_MACHINE as MACHINE, Fixture, ORG};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use central_storage::SqlValue;
use collaboration_central_conformance::signin_fixtures as signed;
use serde_json::{Value, json};

const UNKNOWN_OPERATION: &str = "019f0000-0000-7000-8000-00000000c7a1";

fn poll(organization: &str) -> serde_json::Value {
    json!({"organizationId": organization, "call": {"operation": "pollDecision",
        "operationId": UNKNOWN_OPERATION, "centralPollToken": "not-a-token"}})
}

async fn object_calls(client: &reqwest::Client, origin: &str, organization: &str) -> u64 {
    client
        .get(format!(
            "{origin}/test-support/front-door/object-calls/{organization}"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_portal_route_answers_only_the_private_entry() {
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let origin = f.host.public_origin().to_owned();

    // Built outside every entry: an empty 403, before any body is read.
    let unmarked = client
        .post(format!(
            "{origin}/test-support/front-door/unmarked/{ORG}{MCP_PORTAL_ROUTE}"
        ))
        .json(&poll(ORG))
        .send()
        .await
        .unwrap();
    assert_eq!(unmarked.status().as_u16(), 403);
    assert!(unmarked.bytes().await.unwrap().is_empty());

    // A caller-supplied marker on the public Worker reaches no object.
    let before = object_calls(&client, &origin, ORG).await;
    let forged = client
        .post(format!("{origin}{MCP_PORTAL_ROUTE}"))
        .header("x-central-entry", "private-mcp-portal")
        .json(&poll(ORG))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status().as_u16(), 404);
    drop(forged);
    assert_eq!(object_calls(&client, &origin, ORG).await, before);

    // Through the private entry the object answers with a typed reply.
    let (status, reply) = f.post(MCP_PORTAL_ROUTE, &poll(ORG)).await;
    assert_eq!(status, 200);
    assert_eq!(
        reply,
        json!({"result": "refused", "reason": {"kind": "operationNotFound"}})
    );

    // A body that is not one portal call is refused whole.
    let (status, reply) = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": ORG, "call": {"operation": "evaluateAndStart",
                "centralPollToken": "a poll token is not a caller token"}}),
        )
        .await;
    assert_eq!((status, reply), (400, serde_json::Value::Null));

    // A raw string provides no caller proof.
    let (status, reply) = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": ORG, "call": {"operation": "listTools",
                "callerToken": "unverifiable", "workspaceId": "019f0000-0000-7000-8000-00000000c7a2"}}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        reply,
        json!({"result": "refused", "reason": {"kind": "unauthenticated"}})
    );
    f.close().await;
}

const SPACE: &str = "019f0000-0000-7000-8000-00000000c7a2";
const OTHER: &str = "019f0000-0000-7000-8000-00000000c7a3";

fn claims(person: &str, now: i64) -> Value {
    json!({"iss":signed::ISSUER, "aud":"switchboard-mcp-portal",
        "token_profile":"mcp-portal-caller", "sub":format!("person:{person}"),
        "jti":"019f0000-0000-7000-8000-00000000c7a4", "iat":now, "exp":now+300,
        "organization_id":ORG, "workspace_id":SPACE, "caller":{"kind":"person","person_id":person}})
}

fn bearer(payload: &Value) -> String {
    signed::sign(
        &json!({"typ":"at+jwt","alg":"EdDSA","kid":"stamp-a"}),
        payload,
        7,
    )
    .unwrap()
}

fn list(token: &str) -> Value {
    json!({"organizationId":ORG,"call":{"operation":"listTools","workspaceId":SPACE,"callerToken":token}})
}

fn evaluate(token: &str, tool: &str) -> Value {
    json!({"organizationId":ORG,"call":{"operation":"evaluateAndStart","workspaceId":SPACE,
        "callerToken":token,"exposedToolName":tool,"arguments":{"page":2},"operationKey":null}})
}

async fn portal(f: &Fixture, body: Value) -> (u16, Value) {
    f.post(MCP_PORTAL_ROUTE, &body).await
}

// One live member and two reviewed no-auth tools, one allowed and one requiring approval.
async fn seed_tools(f: &Fixture) {
    let owner = || SqlValue::Text(signed::OWNER.into());
    let workspace = || SqlValue::Text(SPACE.into());
    for (sql, args) in [
        ("INSERT INTO directory_workspaces(workspace_id,name,description,state,created_at,updated_at)
          VALUES (?,'Portal','','active','2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')",
          vec![workspace()]),
        ("INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a5',?,?,'workspace_manager','active',1,'creator',?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')",
          vec![workspace(), owner(), owner()]),
        (r#"INSERT INTO mcp_connector_catalog(connector_id,scope_kind,display_name,endpoint_url,backend_kind,auth_mode,default_tool_rules_json,tool_descriptors_json,tool_schema_revision,catalog_revision,state,registered_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a6','org','Docs','https://docs.example.invalid/mcp','remote_mcp','no_auth','{"defaultMode":"ask","perTool":{}}',
          '[{"toolName":"read","schemaRevision":1,"inputSchema":{},"requiredScopes":[]},{"toolName":"write","schemaRevision":1,"inputSchema":{},"requiredScopes":[]}]',
          1,1,'registered',?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')"#, vec![owner()]),
        ("INSERT INTO workspace_mcp_attachments(attachment_id,workspace_id,connector_id,binding_kind,workspace_manager_ceiling,subject_policy,attachment_alias,loading_mode,state,attachment_revision,workspace_policy_revision,attached_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a7',?,'019f0000-0000-7000-8000-00000000c7a6','no_auth','allow','all_members_and_machines','docs','direct','enabled',1,1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
        ("INSERT INTO workspace_tool_rules(rule_id,workspace_id,attachment_id,tool_name,override_source,explicit_mode,reviewed_tool_schema_revision,updated_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a8',?,'019f0000-0000-7000-8000-00000000c7a7','read','explicit','allow',1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
        ("INSERT INTO workspace_tool_rules(rule_id,workspace_id,attachment_id,tool_name,override_source,reviewed_tool_schema_revision,updated_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a9',?,'019f0000-0000-7000-8000-00000000c7a7','write','inherit',1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
    ] {
        f.execute(sql, args).await;
    }
}

#[tokio::test]
async fn signed_caller_reaches_live_membership_and_tool_policy() {
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    seed_tools(&f).await;
    let token = bearer(&claims(signed::OWNER, f.clock_time()));
    let forged = signed::tamper_signature(&token).unwrap();
    for request in [list(&forged), evaluate(&forged, "docs__read")] {
        assert_eq!(
            portal(&f, request).await,
            (
                200,
                json!({"result":"refused","reason":{"kind":"unauthenticated"}})
            )
        );
    }
    let (status, tools) = portal(&f, list(&token)).await;
    assert_eq!(status, 200);
    assert_eq!(tools["result"], "tools", "{tools}");
    assert_eq!(tools["tools"][0]["exposedName"], "docs__read");
    assert_eq!(tools["tools"][1]["exposedName"], "docs__write");
    assert_eq!(portal(&f, list(&token)).await, (200, tools));
    let (status, armed) = portal(&f, evaluate(&token, "docs__read")).await;
    assert_eq!(status, 200);
    assert_eq!(armed["result"], "armed");
    assert_eq!(armed["dispatch"]["workspaceId"], SPACE);
    assert_eq!(armed["dispatch"]["toolName"], "read");
    assert_eq!(armed["dispatch"]["canonicalArguments"], json!({"page":2}));
    let (status, pending) = portal(&f, evaluate(&token, "docs__write")).await;
    assert_eq!(status, 200);
    assert_eq!(pending["result"], "pending");
    let before = f.keys.fetches();
    let (status, polled) = portal(
        &f,
        json!({"organizationId":ORG,"call":{
        "operation":"pollDecision","operationId":pending["operationId"],
        "centralPollToken":pending["centralPollToken"]}}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(polled["result"], "pending");
    assert_eq!(polled["approvalId"], pending["approvalId"]);
    assert_eq!(f.keys.fetches(), before);
    let outsider = bearer(&claims(signed::MEMBER, f.clock_time()));
    for request in [list(&outsider), evaluate(&outsider, "docs__read")] {
        assert_eq!(
            portal(&f, request).await,
            (
                200,
                json!({"result":"refused","reason":{"kind":"notPermitted"}})
            )
        );
    }
    f.close().await;
}

#[tokio::test]
async fn invalid_callers_are_refused_before_key_io_and_an_outage_is_distinct() {
    let f = Fixture::new().await;
    let now = f.clock_time();
    let valid = claims(signed::OWNER, now);
    let mut tokens = vec![
        "pcv1.sealed.capability".to_owned(),
        bearer(&json!({
            "iss":signed::ISSUER,"aud":"switchboard-mcp-connect",
            "token_profile":"mcp-connect-grant","sub":signed::OWNER,
            "jti":OTHER,"sid":signed::SESSION,"iat":now,"exp":now+60,
            "organization_id":ORG,"workspace_id":SPACE,
        })),
        signed::sign(
            &json!({"typ":"at+jwt","alg":"RS256","kid":"stamp-a"}),
            &valid,
            7,
        )
        .unwrap(),
        bearer(&claims(signed::OWNER, now - 300)),
    ];
    for (name, value) in [
        ("aud", "another"),
        ("token_profile", "mcp-connect-grant"),
        ("organization_id", OTHER),
        ("workspace_id", OTHER),
    ] {
        let mut invalid = valid.clone();
        invalid[name] = json!(value);
        tokens.push(bearer(&invalid));
    }
    let refused = (
        200,
        json!({"result":"refused","reason":{"kind":"unauthenticated"}}),
    );
    let before = f.keys.fetches();
    for token in tokens {
        for request in [list(&token), evaluate(&token, "docs__read")] {
            assert_eq!(portal(&f, request).await, refused);
        }
    }
    assert_eq!(f.keys.fetches(), before);
    f.keys.fail_fetches();
    assert_eq!(portal(&f, list(&bearer(&valid))).await.0, 503);
    assert!(f.keys.fetches() > before);
    f.close().await;
}

const CENTRAL_SESSION: &str = "019f0000-0000-7000-8000-00000000c7aa";
const ROUTER_RUN: &str = "019f0000-0000-7000-8000-00000000c7ab";

async fn seed_portal_session(f: &Fixture) {
    f.seed_machine("Portal").await;
    let text = |s: &str| SqlValue::Text(s.to_owned());
    const ALLOWANCE: &str = "INSERT INTO login_machine_allowances(
        allowance_id, machine_id, workspace_id, state, change_request_id, change_origin,
        created_at, updated_at, allowance_generation)
        VALUES ('019f0000-0000-7000-8000-00000000c7ac', ?, ?, 'active',
                '019f0000-0000-7000-8000-00000000c7ad', 'person',
                '2030-03-17T17:46:40.000Z', '2030-03-17T17:46:40.000Z', 1)";
    const ACTOR: &str = "INSERT INTO actor_identities(
        actor_id, actor_kind, created_at, updated_at)
        VALUES (?, 'session', '2030-03-17T17:46:40.000Z', '2030-03-17T17:46:40.000Z')";
    const SESSION: &str = "INSERT INTO actor_machine_sessions(
        central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id,
        workspace_id, agent_program, session_kind, creator_kind, secret_hash,
        secret_binding_state, session_state, registered_at, created_at, updated_at,
        current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation)
        VALUES (?1, ?2, ?3, 'portal-session', ?4, 'claude', 'ordinary', 'operator',
                'hash', 'confirmed', 'active', '2030-03-17T17:46:40.000Z',
                '2030-03-17T17:46:40.000Z', '2030-03-17T17:46:40.000Z',
                ?2, ?3, 'portal-session', 1)";
    const RUN: &str = "INSERT INTO approval_router_runs(
        router_run_id, organization_id, machine_id, enrollment_id, registration_order,
        registered_at, created_at, updated_at)
        VALUES (?, ?, ?, ?, 1, '2030-03-17T17:46:40.000Z', '2030-03-17T17:46:40.000Z',
                '2030-03-17T17:46:40.000Z')";
    for (sql, args) in [
        (ALLOWANCE, vec![text(MACHINE), text(SPACE)]),
        (ACTOR, vec![text(CENTRAL_SESSION)]),
        (
            SESSION,
            vec![
                text(CENTRAL_SESSION),
                text(MACHINE),
                text(ENROLLMENT),
                text(SPACE),
            ],
        ),
        (
            RUN,
            vec![text(ROUTER_RUN), text(ORG), text(MACHINE), text(ENROLLMENT)],
        ),
    ] {
        f.execute(sql, args).await;
    }
}

#[derive(Clone, Copy, Debug)]
enum SessionChange {
    None,
    Reattached,
    RunRetired,
}

#[tokio::test]
async fn signed_session_dispatch_requires_the_original_attachment_and_run() {
    for change in [
        SessionChange::None,
        SessionChange::Reattached,
        SessionChange::RunRetired,
    ] {
        let f = Fixture::new().await;
        assert_eq!(f.provision().await.0, 200);
        f.floors().await;
        seed_tools(&f).await;
        seed_portal_session(&f).await;
        let mut payload = claims(signed::OWNER, f.clock_time());
        payload["sub"] = json!(format!("machine_session:{CENTRAL_SESSION}"));
        payload["caller"] = json!({
            "kind": "machine_session",
            "machine_id": MACHINE,
            "central_session_id": CENTRAL_SESSION,
            "router_run_id": ROUTER_RUN
        });
        let token = bearer(&payload);
        let (status, direct) = portal(&f, evaluate(&token, "docs__read")).await;
        assert_eq!(status, 200);
        assert_eq!(direct["result"], "armed", "{direct}");
        let (status, pending) = portal(&f, evaluate(&token, "docs__write")).await;
        assert_eq!(status, 200);
        assert_eq!(pending["result"], "pending", "{pending}");

        let owner = signed::Person::owner(ORG, f.clock_time()).unwrap();
        let approval = json!({
            "operation": "decideMcpToolApproval",
            "operationId": "019f0000-0000-7000-8000-00000000c7ae",
            "approvalId": pending["approvalId"],
            "decision": "approve"
        });
        let decided = f
            .person_answer(&owner, "mcpPerson", approval)
            .await
            .unwrap();
        assert_eq!(decided["approval"]["state"], "approved", "{decided}");
        assert_eq!(decided["approval"]["operationId"], pending["operationId"]);
        match change {
            SessionChange::None => {}
            SessionChange::Reattached => {
                f.execute(
                    "UPDATE actor_machine_sessions
                     SET attachment_generation = attachment_generation + 1
                     WHERE central_session_id = ?",
                    vec![SqlValue::Text(CENTRAL_SESSION.into())],
                )
                .await;
            }
            SessionChange::RunRetired => {
                f.execute(
                    "UPDATE approval_router_runs SET retired_at = registered_at
                     WHERE router_run_id = ?",
                    vec![SqlValue::Text(ROUTER_RUN.into())],
                )
                .await;
            }
        }
        let poll = json!({"organizationId": ORG, "call": {
            "operation": "pollDecision",
            "operationId": pending["operationId"],
            "centralPollToken": pending["centralPollToken"]
        }});
        let (status, reply) = portal(&f, poll).await;
        assert_eq!(status, 200);
        if matches!(change, SessionChange::None) {
            assert_eq!(reply["result"], "armed", "{reply}");
            assert_eq!(reply["dispatch"]["operationId"], pending["operationId"]);
        } else {
            assert_eq!(
                reply,
                json!({"result":"refused","reason":{"kind":"staleAdmission"}}),
                "{change:?}"
            );
        }
        if matches!(change, SessionChange::RunRetired) {
            assert_eq!(
                portal(&f, evaluate(&token, "docs__read")).await,
                (
                    200,
                    json!({"result":"refused","reason":{"kind":"notPermitted"}})
                )
            );
        }
        let sql = "SELECT o.operation_id, o.state_kind, d.consumed_at IS NOT NULL
                   FROM mcp_operations o JOIN mcp_tool_approval_details d
                     ON d.operation_id = o.operation_id";
        let rows = f.read(sql).await.rows;
        let armed = matches!(change, SessionChange::None);
        assert_eq!(
            rows,
            vec![vec![
                SqlValue::Text(pending["operationId"].as_str().unwrap().into()),
                SqlValue::Text(if armed { "armed" } else { "pending" }.into()),
                SqlValue::Integer(i64::from(armed).try_into().unwrap())
            ]],
            "{change:?}"
        );
        f.close().await;
    }
}

#[tokio::test]
async fn person_socket_redeems_one_grant_and_replays_only_with_standing() {
    use collaboration_central_core::mcp_control_plane::connect_grant_scenario::{
        PRIVATE_CONNECTOR, REMOVE_MEMBER, check_connect_grant,
    };
    use std::time::Duration;
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    seed_tools(&f).await;
    f.execute(PRIVATE_CONNECTOR, vec![]).await;
    let url = format!("{}/v1/organizations/{ORG}/ws/web", f.host.public_origin());
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()
        .unwrap();
    let owner = signed::Person::owner(ORG, f.clock_time()).unwrap();
    let bearer = signed::person_link::person_link_bearer(&owner, f.clock_time(), 180, 200).unwrap();
    let mut socket = signed::person_link::dial(&client, &url, &bearer)
        .await
        .unwrap();
    // Move past the upgrade key refresh cooldown before presenting a new kid.
    f.clock.advance(Duration::from_secs(31)).unwrap();
    f.runtime().await;
    f.keys
        .hold_next_fetch()
        .send_issuer_reply(signed::IssuerReply::Unavailable)
        .unwrap();
    let mut keys = signed::published_keys().unwrap();
    keys["keys"][1]["kid"] = json!("rotated-grant");
    f.keys
        .hold_next_fetch()
        .send_issuer_reply(signed::IssuerReply::Document(keys))
        .unwrap();

    check_connect_grant(
        f.clock_time(),
        |header, payload| signed::sign(header, payload, 8).unwrap(),
        async |body| {
            let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
            let reply = signed::approval_socket::exchange(
                &mut socket,
                &correlation,
                "mcpPerson",
                ORG,
                &body,
            )
            .await
            .unwrap();
            serde_json::from_slice(&reply.answer().unwrap()).unwrap()
        },
        || f.keys.fetches(),
        async |sql| f.read(sql).await.rows,
        async |seconds| {
            f.clock.advance(Duration::from_secs(seconds)).unwrap();
            f.runtime().await;
        },
        async || f.execute(REMOVE_MEMBER, vec![]).await,
    )
    .await;
    drop(socket);
    f.close().await;
}

#[tokio::test]
async fn an_old_connect_without_its_grant_closes_naming_the_field() {
    use collaboration_central_core::mcp_control_plane::connect_grant_scenario::{
        PRIVATE_CONNECTOR, check_old_connect_is_refused_naming_the_grant, old_start_account_connect,
    };
    use futures_util::{SinkExt, StreamExt};
    use reqwest_websocket::Message;
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    seed_tools(&f).await;
    f.execute(PRIVATE_CONNECTOR, vec![]).await;
    let url = format!("{}/v1/organizations/{ORG}/ws/web", f.host.public_origin());
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()
        .unwrap();
    let owner = signed::Person::owner(ORG, f.clock_time()).unwrap();
    let bearer = signed::person_link::person_link_bearer(&owner, f.clock_time(), 180, 200).unwrap();
    let mut socket = signed::person_link::dial(&client, &url, &bearer)
        .await
        .unwrap();
    let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
    check_old_connect_is_refused_naming_the_grant(
        old_start_account_connect(&correlation, ORG),
        async |frame| {
            socket.send(Message::Text(frame)).await.unwrap();
            loop {
                match socket.next().await {
                    Some(Ok(Message::Close { code, reason })) => return (code.into(), reason),
                    Some(Ok(_)) => {}
                    other => panic!("socket ended without a close frame: {other:?}"),
                }
            }
        },
        || f.keys.fetches(),
        async |sql| f.read(sql).await.rows,
    )
    .await;
    drop(socket);
    f.close().await;
}
