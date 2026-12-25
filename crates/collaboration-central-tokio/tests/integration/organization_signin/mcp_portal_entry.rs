//! DEL-MP-1a M2 on the Tokio host: the MCP portal route is served only on the
//! owner-only private listener, with the same typed answers workerd gives,
//! and only verified callers reach the tool policy.
use super::support::{A, ENROLLMENT, Fixture, INSTALLATION as MACHINE, Result, signed};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use central_storage::SqlValue;
use serde_json::{Value, json};

const UNKNOWN_OPERATION: &str = "019f0000-0000-7000-8000-00000000c7a1";

fn poll(organization: &str) -> serde_json::Value {
    json!({"organizationId": organization, "call": {"operation": "pollDecision",
        "operationId": UNKNOWN_OPERATION, "centralPollToken": "not-a-token"}})
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Route assertions state the portal contract while fixture errors propagate."
)]
#[tokio::test]
async fn the_private_listener_answers_portal_calls_like_workerd() -> Result {
    let f = Fixture::new().await?;
    assert_eq!(
        f.provision(A, &signed::stamp(A, signed::NOW_SECONDS)?)
            .await?
            .status,
        200
    );
    let polled = f.post(MCP_PORTAL_ROUTE, &poll(A)).await?;
    assert_eq!(polled.status, 200);
    assert_eq!(
        polled.value()?,
        json!({"result": "refused", "reason": {"kind": "operationNotFound"}})
    );
    // A poll token in place of a caller token is not one portal call.
    let mixed = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": A, "call": {"operation": "evaluateAndStart",
                "centralPollToken": "a poll token is not a caller token"}}),
        )
        .await?;
    assert_eq!((mixed.status, mixed.body.is_empty()), (400, true));
    // A raw string provides no caller proof.
    let listed = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": A, "call": {"operation": "listTools",
                "callerToken": "unverifiable", "workspaceId": "019f0000-0000-7000-8000-00000000c7a2"}}),
        )
        .await?;
    assert_eq!(listed.status, 200);
    assert_eq!(
        listed.value()?,
        json!({"result": "refused", "reason": {"kind": "unauthenticated"}})
    );
    Ok(())
}

const SPACE: &str = "019f0000-0000-7000-8000-00000000c7a2";
const OTHER: &str = "019f0000-0000-7000-8000-00000000c7a3";

fn claims(person: &str, now: i64) -> Value {
    json!({"iss":signed::ISSUER, "aud":"switchboard-mcp-portal",
        "token_profile":"mcp-portal-caller", "sub":format!("person:{person}"),
        "jti":"019f0000-0000-7000-8000-00000000c7a4", "iat":now, "exp":now+300,
        "organization_id":A, "workspace_id":SPACE, "caller":{"kind":"person","person_id":person}})
}

fn bearer(payload: &Value) -> Result<String> {
    signed::sign(
        &json!({"typ":"at+jwt","alg":"EdDSA","kid":"stamp-a"}),
        payload,
        7,
    )
}

fn list(token: &str) -> Value {
    json!({"organizationId":A,"call":{"operation":"listTools","workspaceId":SPACE,"callerToken":token}})
}

fn evaluate(token: &str, tool: &str) -> Value {
    json!({"organizationId":A,"call":{"operation":"evaluateAndStart","workspaceId":SPACE,
        "callerToken":token,"exposedToolName":tool,"arguments":{"page":2},"operationKey":null}})
}

async fn portal(f: &Fixture, body: Value) -> Result<(u16, Value)> {
    let reply = f.post(MCP_PORTAL_ROUTE, &body).await?;
    Ok((
        reply.status,
        if reply.body.is_empty() {
            Value::Null
        } else {
            reply.value()?
        },
    ))
}

// One live member and two reviewed no-auth tools, one allowed and one requiring approval.
async fn seed_tools(f: &Fixture) -> Result {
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
        f.apply(A, sql, args).await?;
    }
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate while replies are asserted."
)]
#[tokio::test]
async fn signed_caller_reaches_live_membership_and_tool_policy() -> Result {
    let f = Fixture::new().await?;
    f.ready().await?;
    seed_tools(&f).await?;
    let token = bearer(&claims(signed::OWNER, f.clock_time()))?;
    let forged = signed::tamper_signature(&token)?;
    for request in [list(&forged), evaluate(&forged, "docs__read")] {
        assert_eq!(
            portal(&f, request).await?,
            (
                200,
                json!({"result":"refused","reason":{"kind":"unauthenticated"}})
            )
        );
    }
    let (status, tools) = portal(&f, list(&token)).await?;
    assert_eq!(status, 200);
    assert_eq!(tools["result"], "tools", "{tools}");
    assert_eq!(tools["tools"][0]["exposedName"], "docs__read");
    assert_eq!(tools["tools"][1]["exposedName"], "docs__write");
    assert_eq!(portal(&f, list(&token)).await?, (200, tools));
    let (status, armed) = portal(&f, evaluate(&token, "docs__read")).await?;
    assert_eq!(status, 200);
    assert_eq!(armed["result"], "armed");
    assert_eq!(armed["dispatch"]["workspaceId"], SPACE);
    assert_eq!(armed["dispatch"]["toolName"], "read");
    assert_eq!(armed["dispatch"]["canonicalArguments"], json!({"page":2}));
    let (status, pending) = portal(&f, evaluate(&token, "docs__write")).await?;
    assert_eq!(status, 200);
    assert_eq!(pending["result"], "pending");
    let before = f.keys.fetches();
    let (status, polled) = portal(
        &f,
        json!({"organizationId":A,"call":{
        "operation":"pollDecision","operationId":pending["operationId"],
        "centralPollToken":pending["centralPollToken"]}}),
    )
    .await?;
    assert_eq!(status, 200);
    assert_eq!(polled["result"], "pending");
    assert_eq!(polled["approvalId"], pending["approvalId"]);
    assert_eq!(f.keys.fetches(), before);
    let outsider = bearer(&claims(signed::MEMBER, f.clock_time()))?;
    for request in [list(&outsider), evaluate(&outsider, "docs__read")] {
        assert_eq!(
            portal(&f, request).await?,
            (
                200,
                json!({"result":"refused","reason":{"kind":"notPermitted"}})
            )
        );
    }
    f.close().await?;
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate while replies are asserted."
)]
#[tokio::test]
async fn invalid_callers_are_refused_before_key_io_and_an_outage_is_distinct() -> Result {
    let f = Fixture::new().await?;
    let now = f.clock_time();
    let valid = claims(signed::OWNER, now);
    let mut tokens = vec![
        "pcv1.sealed.capability".to_owned(),
        bearer(&json!({
            "iss":signed::ISSUER,"aud":"switchboard-mcp-connect",
            "token_profile":"mcp-connect-grant","sub":signed::OWNER,
            "jti":OTHER,"sid":signed::SESSION,"iat":now,"exp":now+60,
            "organization_id":A,"workspace_id":SPACE,
        }))?,
        signed::sign(
            &json!({"typ":"at+jwt","alg":"RS256","kid":"stamp-a"}),
            &valid,
            7,
        )?,
        bearer(&claims(signed::OWNER, now - 300))?,
    ];
    for (name, value) in [
        ("aud", "another"),
        ("token_profile", "mcp-connect-grant"),
        ("organization_id", OTHER),
        ("workspace_id", OTHER),
    ] {
        let mut invalid = valid.clone();
        invalid[name] = json!(value);
        tokens.push(bearer(&invalid)?);
    }
    let refused = (
        200,
        json!({"result":"refused","reason":{"kind":"unauthenticated"}}),
    );
    let before = f.keys.fetches();
    for token in tokens {
        for request in [list(&token), evaluate(&token, "docs__read")] {
            assert_eq!(portal(&f, request).await?, refused);
        }
    }
    assert_eq!(f.keys.fetches(), before);
    f.keys.fail_fetches();
    assert_eq!(portal(&f, list(&bearer(&valid)?)).await?.0, 503);
    assert!(f.keys.fetches() > before);
    f.close().await?;
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate while replies are asserted."
)]
#[tokio::test]
async fn expiry_while_queued_for_the_central_turn_refuses_a_verified_token() -> Result {
    let f = Fixture::new().await?;
    let runtime = f.runtime(A).await?;
    let turn = runtime.runtime().take_central_turn().await;
    let mut fetch = f.keys.hold_next_fetch();
    let body = list(&bearer(&claims(signed::OWNER, f.clock_time()))?);
    let mut request = std::pin::pin!(portal(&f, body));
    tokio::select! {
        result = fetch.until_requested() => result?,
        _ = runtime.runtime().until_central_waiting(1) => panic!("turn taken before key fetch"),
        reply = &mut request => panic!("answered before key fetch: {reply:?}"),
    }
    fetch.send_issuer_reply(signed::IssuerReply::Document(signed::published_keys()?))?;
    tokio::select! {
        () = runtime.runtime().until_central_waiting(1) => (),
        reply = &mut request => panic!("answered outside the turn: {reply:?}"),
    }
    f.clock.advance(std::time::Duration::from_secs(300)).await?;
    drop(turn);
    assert_eq!(
        request.await?,
        (
            200,
            json!({"result":"refused","reason":{"kind":"unauthenticated"}})
        )
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate while replies are asserted."
)]
#[tokio::test]
async fn unconfigured_sign_in_refuses_even_a_signed_caller() -> Result {
    use central_link_protocol::mcp_control_plane_rpc::{McpPortalRefusal, McpPortalReply};
    use collaboration_central_core::McpPortalEntryAnswer;
    use collaboration_central_tokio::TokioWorkspaceHost;
    let root = tempfile::tempdir()?;
    let clock = std::sync::Arc::new(router_clock::GatedClock::starting_at(
        runtime_primitives::SyncTime::from_unix_millis(signed::NOW_SECONDS * 1000),
    )?);
    let host = TokioWorkspaceHost::open(root.path(), clock).await?;
    let org = super::support::org(A)?;
    let runtime = host.central(&org).await?;
    let token = bearer(&claims(signed::OWNER, signed::NOW_SECONDS))?;
    for body in [list(&token), evaluate(&token, "docs__read")] {
        let answer = runtime
            .handle_mcp_portal_body(&org, &serde_json::to_vec(&body)?)
            .await
            .answer;
        assert_eq!(
            answer,
            McpPortalEntryAnswer::Answered(Box::new(McpPortalReply::Refused {
                reason: McpPortalRefusal::Unauthenticated
            }))
        );
    }
    host.close().await;
    Ok(())
}

const CENTRAL_SESSION: &str = "019f0000-0000-7000-8000-00000000c7aa";
const ROUTER_RUN: &str = "019f0000-0000-7000-8000-00000000c7ab";

async fn seed_portal_session(f: &Fixture) -> Result {
    f.seed_machine().await?;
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
            vec![text(ROUTER_RUN), text(A), text(MACHINE), text(ENROLLMENT)],
        ),
    ] {
        f.apply(A, sql, args).await?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum SessionChange {
    None,
    Reattached,
    RunRetired,
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The signed calls propagate fixture failures and assert portal replies."
)]
#[tokio::test]
async fn signed_session_dispatch_requires_the_original_attachment_and_run() -> Result {
    for change in [
        SessionChange::None,
        SessionChange::Reattached,
        SessionChange::RunRetired,
    ] {
        let f = Fixture::new().await?;
        f.ready().await?;
        seed_tools(&f).await?;
        seed_portal_session(&f).await?;
        let mut payload = claims(signed::OWNER, f.clock_time());
        payload["sub"] = json!(format!("machine_session:{CENTRAL_SESSION}"));
        payload["caller"] = json!({
            "kind": "machine_session",
            "machine_id": MACHINE,
            "central_session_id": CENTRAL_SESSION,
            "router_run_id": ROUTER_RUN
        });
        let token = bearer(&payload)?;
        let (status, direct) = portal(&f, evaluate(&token, "docs__read")).await?;
        assert_eq!(status, 200);
        assert_eq!(direct["result"], "armed", "{direct}");
        let (status, pending) = portal(&f, evaluate(&token, "docs__write")).await?;
        assert_eq!(status, 200);
        assert_eq!(pending["result"], "pending", "{pending}");

        let owner = signed::Person::owner(A, f.clock_time())?;
        let approval = json!({
            "operation": "decideMcpToolApproval",
            "operationId": "019f0000-0000-7000-8000-00000000c7ae",
            "approvalId": pending["approvalId"],
            "decision": "approve"
        });
        let decided = f.person_answer(&owner, "mcpPerson", approval).await?;
        assert_eq!(decided["approval"]["state"], "approved", "{decided}");
        assert_eq!(decided["approval"]["operationId"], pending["operationId"]);
        match change {
            SessionChange::None => {}
            SessionChange::Reattached => {
                f.apply(
                    A,
                    "UPDATE actor_machine_sessions
                     SET attachment_generation = attachment_generation + 1
                     WHERE central_session_id = ?",
                    vec![SqlValue::Text(CENTRAL_SESSION.into())],
                )
                .await?;
            }
            SessionChange::RunRetired => {
                f.apply(
                    A,
                    "UPDATE approval_router_runs SET retired_at = registered_at
                     WHERE router_run_id = ?",
                    vec![SqlValue::Text(ROUTER_RUN.into())],
                )
                .await?;
            }
        }
        let poll = json!({"organizationId": A, "call": {
            "operation": "pollDecision",
            "operationId": pending["operationId"],
            "centralPollToken": pending["centralPollToken"]
        }});
        let (status, reply) = portal(&f, poll).await?;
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
                portal(&f, evaluate(&token, "docs__read")).await?,
                (
                    200,
                    json!({"result":"refused","reason":{"kind":"notPermitted"}})
                )
            );
        }
        let sql = "SELECT o.operation_id, o.state_kind, d.consumed_at IS NOT NULL
                   FROM mcp_operations o JOIN mcp_tool_approval_details d
                     ON d.operation_id = o.operation_id";
        let rows = f.rows(A, sql, vec![]).await?;
        let armed = matches!(change, SessionChange::None);
        assert_eq!(
            rows,
            vec![vec![
                SqlValue::Text(
                    pending["operationId"]
                        .as_str()
                        .ok_or("missing operation id")?
                        .into()
                ),
                SqlValue::Text(if armed { "armed" } else { "pending" }.into()),
                super::support::number(i64::from(armed))?
            ]],
            "{change:?}"
        );
        f.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn person_socket_redeems_one_grant_and_replays_only_with_standing() {
    use collaboration_central_core::mcp_control_plane::connect_grant_scenario::{
        REMOVE_MEMBER, check_connect_grant,
    };
    use std::time::Duration;
    let (f, public, mut socket) = connect_socket().await.unwrap();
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
            let reply =
                signed::approval_socket::exchange(&mut socket, &correlation, "mcpPerson", A, &body)
                    .await
                    .unwrap();
            serde_json::from_slice(&reply.answer().unwrap()).unwrap()
        },
        || f.keys.fetches(),
        async |sql| f.rows(A, sql, vec![]).await.unwrap(),
        async |seconds| {
            f.clock.advance(Duration::from_secs(seconds)).await.unwrap();
        },
        async || f.apply(A, REMOVE_MEMBER, vec![]).await.unwrap(),
    )
    .await;
    drop(socket);
    public.close().await.unwrap();
    f.close().await.unwrap();
}

async fn connect_socket() -> Result<(
    Fixture,
    super::support::PublicLink,
    reqwest_websocket::WebSocket,
)> {
    use collaboration_central_core::mcp_control_plane::connect_grant_scenario::PRIVATE_CONNECTOR;
    use std::time::Duration;
    let f = Fixture::new().await?;
    f.ready().await?;
    seed_tools(&f).await?;
    f.apply(A, PRIVATE_CONNECTOR, vec![]).await?;
    let public = super::support::PublicLink::start(&f.host).await?;
    let url = public.person_url(A);
    let client = reqwest::Client::builder().no_proxy().build()?;
    let owner = signed::Person::owner(A, f.clock_time())?;
    let bearer = signed::person_link::person_link_bearer(&owner, f.clock_time(), 180, 200)?;
    let socket = signed::person_link::dial(&client, &url, &bearer).await?;
    // Move past the upgrade key refresh cooldown before presenting a new kid.
    f.clock.advance(Duration::from_secs(31)).await?;
    Ok((f, public, socket))
}

#[tokio::test]
async fn grant_key_fetch_precedes_the_turn_and_expiry_is_checked_inside_it() {
    use std::time::Duration;
    let (f, public, mut socket) = connect_socket().await.unwrap();
    let now = f.clock_time();
    let grant=signed::sign(&json!({"typ":"at+jwt","alg":"EdDSA","kid":"rotated-grant"}),
        &json!({"iss":signed::ISSUER,"aud":"switchboard-mcp-connect","token_profile":"mcp-connect-grant",
            "sub":signed::OWNER,"sid":signed::SESSION,"organization_id":A,"workspace_id":SPACE,
            "jti":OTHER,"iat":now,"exp":now+60}),8).unwrap();
    let body = json!({"operation":"startAccountConnect","operationId":UNKNOWN_OPERATION,
        "connectorId":"019f0000-0000-7000-8000-00000000c7a6",
        "ownership":{"kind":"personalOwnerOnly","ownerPersonId":signed::OWNER},"connectGrantToken":grant});
    let runtime = f.runtime(A).await.unwrap();
    let turn = runtime.runtime().take_central_turn().await;
    let mut fetch = f.keys.hold_next_fetch();
    let correlation = signed::fresh_request_id(now).unwrap();
    {
        let mut request = std::pin::pin!(signed::approval_socket::exchange(
            &mut socket,
            &correlation,
            "mcpPerson",
            A,
            &body
        ));
        tokio::select! {
            result=fetch.until_requested()=>result.unwrap(),
            _=runtime.runtime().until_central_waiting(1)=>panic!("grant took the turn before fetching"),
            result=&mut request=>panic!("grant answered before fetching {result:?}"),
        }
        let mut keys = signed::published_keys().unwrap();
        keys["keys"][1]["kid"] = json!("rotated-grant");
        fetch
            .send_issuer_reply(signed::IssuerReply::Document(keys))
            .unwrap();
        tokio::select! {
            ()=runtime.runtime().until_central_waiting(1)=>(),
            result=&mut request=>panic!("grant answered outside the turn {result:?}"),
        }
        f.clock.advance(Duration::from_secs(60)).await.unwrap();
        drop(turn);
        let reply: Value =
            serde_json::from_slice(&request.await.unwrap().answer().unwrap()).unwrap();
        assert_eq!(
            reply,
            json!({"result":"refused","reason":{"kind":"invalidConnectGrant"}})
        );
        assert!(
            f.rows(A, "SELECT jti FROM mcp_connect_grant_redemptions", vec![])
                .await
                .unwrap()
                .is_empty()
        );
    }
    drop(socket);
    public.close().await.unwrap();
    f.close().await.unwrap();
}

/// Reads the socket until central closes it, returning the close code and reason.
async fn close_after_raw(
    socket: &mut reqwest_websocket::WebSocket,
    frame: String,
) -> Result<(u16, String)> {
    use futures_util::{SinkExt, StreamExt};
    use reqwest_websocket::Message;
    socket.send(Message::Text(frame)).await?;
    loop {
        match socket.next().await {
            Some(Ok(Message::Close { code, reason })) => return Ok((code.into(), reason)),
            Some(Ok(_)) => {}
            other => return Err(format!("socket ended without a close frame: {other:?}").into()),
        }
    }
}

#[tokio::test]
async fn an_old_connect_without_its_grant_closes_naming_the_field() {
    use collaboration_central_core::mcp_control_plane::connect_grant_scenario::{
        check_old_connect_is_refused_naming_the_grant, old_start_account_connect,
    };
    let (f, public, mut socket) = connect_socket().await.unwrap();
    let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
    check_old_connect_is_refused_naming_the_grant(
        old_start_account_connect(&correlation, A),
        async |frame| close_after_raw(&mut socket, frame).await.unwrap(),
        || f.keys.fetches(),
        async |sql| f.rows(A, sql, vec![]).await.unwrap(),
    )
    .await;
    drop(socket);
    public.close().await.unwrap();
    f.close().await.unwrap();
}

/// What the issuer or the clock does while the stamp's key fetch is held open.
#[derive(Clone, Copy, Debug)]
enum HeldStampOutcome {
    Verified,
    GrantExpired,
    IssuerUnavailable,
}

fn connect_with_grant(kid: &str, now: i64) -> Result<Value> {
    let grant = signed::sign(
        &json!({"typ":"at+jwt","alg":"EdDSA","kid":kid}),
        &json!({"iss":signed::ISSUER,"aud":"switchboard-mcp-connect",
            "token_profile":"mcp-connect-grant","sub":signed::OWNER,"sid":signed::SESSION,
            "organization_id":A,"workspace_id":SPACE,"jti":OTHER,"iat":now,"exp":now+60}),
        8,
    )?;
    Ok(
        json!({"operation":"startAccountConnect","operationId":UNKNOWN_OPERATION,
        "connectorId":"019f0000-0000-7000-8000-00000000c7a6",
        "ownership":{"kind":"personalOwnerOnly","ownerPersonId":signed::OWNER},
        "connectGrantToken":grant}),
    )
}

async fn connect_writes(f: &Fixture) -> Result<Vec<Vec<SqlValue>>> {
    f.rows(
        A,
        "SELECT (SELECT count(*) FROM mcp_connect_grant_redemptions),
                (SELECT count(*) FROM mcp_connected_accounts),
                (SELECT count(*) FROM runtime_request_log)",
        vec![],
    )
    .await
}

/// A stamp whose standing is unchecked may need issuer keys. That fetch runs
/// before the central turn, so another writer is served while it is open.
#[tokio::test]
async fn a_cold_stamp_key_fetch_never_holds_the_central_turn() {
    use futures_util::FutureExt;
    use signed::approval_socket::SocketApprovalReply;
    use std::time::Duration;
    for outcome in [
        HeldStampOutcome::Verified,
        HeldStampOutcome::GrantExpired,
        HeldStampOutcome::IssuerUnavailable,
    ] {
        let (f, public, mut socket) = connect_socket().await.unwrap();
        // Replaying the stored statement invalidates the cached standing.
        let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
        assert_eq!(f.provision(A, &stamp).await.unwrap().status, 200);
        let before = connect_writes(&f).await.unwrap();
        let now = f.clock_time();
        let body = connect_with_grant("rotated-grant", now).unwrap();
        let correlation = signed::fresh_request_id(now).unwrap();
        let mut keys = signed::published_keys().unwrap();
        keys["keys"][1]["kid"] = json!("rotated-grant");
        let grant_key_only = json!({"keys":[keys["keys"][1]]});
        let mut grant_fetch = f.keys.hold_next_fetch();
        let mut stamp_fetch = f.keys.hold_next_fetch();
        let runtime = f.runtime(A).await.unwrap();
        let mut request = Box::pin(signed::approval_socket::exchange(
            &mut socket,
            &correlation,
            "mcpPerson",
            A,
            &body,
        ));
        tokio::select! {
            result = grant_fetch.until_requested() => result.unwrap(),
            result = &mut request => panic!("answered before the grant fetch {result:?}"),
        }
        // Past the refresh cooldown, so the missing stamp key is fetched again.
        f.clock.advance(Duration::from_secs(31)).await.unwrap();
        grant_fetch
            .send_issuer_reply(signed::IssuerReply::Document(grant_key_only))
            .unwrap();
        tokio::select! {
            result = stamp_fetch.until_requested() => result.unwrap(),
            result = &mut request => panic!("answered before the stamp fetch {result:?}"),
        }

        // With the stamp fetch open, a second writer takes and finishes a turn.
        let turn = runtime
            .runtime()
            .take_central_turn()
            .now_or_never()
            .expect("the stamp key fetch held the central turn");
        f.apply(
            A,
            "UPDATE mcp_connector_catalog SET updated_at=updated_at",
            vec![],
        )
        .await
        .unwrap();
        drop(turn);
        assert_eq!(connect_writes(&f).await.unwrap(), before, "{outcome:?}");

        let reply = match outcome {
            HeldStampOutcome::IssuerUnavailable => signed::IssuerReply::Unavailable,
            HeldStampOutcome::GrantExpired => {
                f.clock.advance(Duration::from_secs(29)).await.unwrap();
                signed::IssuerReply::Document(keys)
            }
            HeldStampOutcome::Verified => signed::IssuerReply::Document(keys),
        };
        stamp_fetch.send_issuer_reply(reply).unwrap();
        let answer = request.await.unwrap();
        match outcome {
            HeldStampOutcome::Verified => {
                let reply: Value = serde_json::from_slice(&answer.answer().unwrap()).unwrap();
                assert_eq!(reply["result"], "ceremonyPrepared", "{reply}");
                assert_ne!(connect_writes(&f).await.unwrap(), before);
            }
            HeldStampOutcome::GrantExpired => {
                let reply: Value = serde_json::from_slice(&answer.answer().unwrap()).unwrap();
                assert_eq!(
                    reply,
                    json!({"result":"refused","reason":{"kind":"invalidConnectGrant"}})
                );
                assert_eq!(connect_writes(&f).await.unwrap(), before);
            }
            HeldStampOutcome::IssuerUnavailable => {
                assert_eq!(
                    answer,
                    SocketApprovalReply::Closed {
                        code: central_link_protocol::PersonLinkCloseCode::Reconnect.code()
                    }
                );
                assert_eq!(connect_writes(&f).await.unwrap(), before);
            }
        }
        drop(socket);
        public.close().await.unwrap();
        f.close().await.unwrap();
    }
}

/// A stamp write queued ahead of the connect invalidates the standing while the
/// connect waits. The connect settles it outside the turn and then proceeds.
#[tokio::test]
async fn standing_invalidated_while_waiting_is_settled_again_outside_the_turn() {
    let (f, public, mut socket) = connect_socket().await.unwrap();
    let now = f.clock_time();
    let body = connect_with_grant("stamp-b", now).unwrap();
    let correlation = signed::fresh_request_id(now).unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    let runtime = f.runtime(A).await.unwrap();
    let turn = runtime.runtime().take_central_turn().await;
    let mut provision = Box::pin(f.provision(A, &stamp));
    tokio::select! {
        () = runtime.runtime().until_central_waiting(1) => (),
        _ = &mut provision => panic!("provisioned outside the turn"),
    }
    let mut request = Box::pin(signed::approval_socket::exchange(
        &mut socket,
        &correlation,
        "mcpPerson",
        A,
        &body,
    ));
    tokio::select! {
        () = runtime.runtime().until_central_waiting(2) => (),
        result = &mut request => panic!("connected outside the turn {result:?}"),
    }
    drop(turn);
    let (provisioned, answer) = tokio::join!(provision, request);
    assert_eq!(provisioned.unwrap().status, 200);
    let reply: Value = serde_json::from_slice(&answer.unwrap().answer().unwrap()).unwrap();
    assert_eq!(reply["result"], "ceremonyPrepared", "{reply}");
    drop(socket);
    public.close().await.unwrap();
    f.close().await.unwrap();
}

/// An admitted socket whose organization's standing is unchecked and whose
/// issuer key cache holds no stamp key, with the next key fetch failing.
async fn socket_with_cold_standing() -> Result<(
    Fixture,
    super::support::PublicLink,
    reqwest_websocket::WebSocket,
)> {
    use std::time::Duration;
    let (f, public, socket) = connect_socket().await?;
    // Replaying the stored statement invalidates the cached standing.
    let stamp = signed::stamp(A, signed::NOW_SECONDS)?;
    if f.provision(A, &stamp).await?.status != 200 {
        return Err("fixture stamp replay refused".into());
    }
    // A portal token under an unpublished key refreshes the cache to a key set
    // without the stamp's key, and is refused before standing is read.
    let keys = signed::published_keys_except(&["stamp-a".to_owned()])?;
    f.keys
        .hold_next_fetch()
        .send_issuer_reply(signed::IssuerReply::Document(keys))?;
    let unknown_key = signed::sign(
        &json!({"typ":"at+jwt","alg":"EdDSA","kid":"unpublished"}),
        &claims(signed::OWNER, f.clock_time()),
        8,
    )?;
    let fetched = f.keys.fetches();
    portal(&f, list(&unknown_key)).await?;
    if f.keys.fetches() != fetched + 1 {
        return Err("the key cache was not replaced".into());
    }
    // Past the refresh cooldown, so settling the standing would fetch again.
    f.clock.advance(Duration::from_secs(31)).await?;
    f.keys
        .hold_next_fetch()
        .send_issuer_reply(signed::IssuerReply::Unavailable)?;
    Ok((f, public, socket))
}

#[tokio::test]
async fn an_old_connect_without_its_grant_skips_stamp_key_io_when_standing_is_unchecked() {
    use collaboration_central_core::mcp_control_plane::connect_grant_scenario::{
        check_old_connect_is_refused_naming_the_grant, old_start_account_connect,
    };
    use signed::approval_socket::SocketApprovalReply;
    // Control: in this state an ordinary call does fetch, and must reconnect.
    let (f, public, mut socket) = socket_with_cold_standing().await.unwrap();
    let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
    let fetched = f.keys.fetches();
    let answer = signed::approval_socket::exchange(
        &mut socket,
        &correlation,
        "mcpPerson",
        A,
        &json!({"operation":"listAccounts"}),
    )
    .await
    .unwrap();
    assert_eq!(
        answer,
        SocketApprovalReply::Closed {
            code: central_link_protocol::PersonLinkCloseCode::Reconnect.code()
        }
    );
    assert_eq!(f.keys.fetches(), fetched + 1);
    drop(socket);
    public.close().await.unwrap();
    f.close().await.unwrap();

    let (f, public, mut socket) = socket_with_cold_standing().await.unwrap();
    let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
    check_old_connect_is_refused_naming_the_grant(
        old_start_account_connect(&correlation, A),
        async |frame| close_after_raw(&mut socket, frame).await.unwrap(),
        || f.keys.fetches(),
        async |sql| f.rows(A, sql, vec![]).await.unwrap(),
    )
    .await;
    drop(socket);
    public.close().await.unwrap();
    f.close().await.unwrap();
}
