//! T-0140 on the Tokio host: drives the shared `tool_arguments_scenario` over
//! real HTTP `/mcp/portal`, real `/ws/web` sockets, and real SQLite.
use super::support::{A, Fixture, Result, signed};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use central_storage::SqlValue;
use collaboration_central_core::mcp_control_plane::tool_arguments_scenario::{
    DEMOTE_OWNER_TO_MEMBER, check_tool_arguments,
};
use serde_json::json;

const SPACE: &str = "019f0000-0000-7000-8000-00000000c7a2";

fn portal_token(now: i64) -> Result<String> {
    let claims = json!({
        "iss": signed::ISSUER,
        "aud": "switchboard-mcp-portal",
        "token_profile": "mcp-portal-caller",
        "sub": format!("person:{}", signed::OWNER),
        "jti": "019f0000-0000-7000-8000-00000000c7a4",
        "iat": now,
        "exp": now + 300,
        "organization_id": A,
        "workspace_id": SPACE,
        "caller": {"kind": "person", "person_id": signed::OWNER},
    });
    signed::sign(
        &json!({"typ": "at+jwt", "alg": "EdDSA", "kid": "stamp-a"}),
        &claims,
        7,
    )
}

async fn seed_write_tool(f: &Fixture) -> Result {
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
          '[{"toolName":"write","schemaRevision":1,"inputSchema":{},"requiredScopes":[]}]',
          1,1,'registered',?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')"#, vec![owner()]),
        ("INSERT INTO workspace_mcp_attachments(attachment_id,workspace_id,connector_id,binding_kind,workspace_manager_ceiling,subject_policy,attachment_alias,loading_mode,state,attachment_revision,workspace_policy_revision,attached_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a7',?,'019f0000-0000-7000-8000-00000000c7a6','no_auth','allow','all_members_and_machines','docs','direct','enabled',1,1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
        ("INSERT INTO workspace_tool_rules(rule_id,workspace_id,attachment_id,tool_name,override_source,reviewed_tool_schema_revision,updated_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a9',?,'019f0000-0000-7000-8000-00000000c7a7','write','inherit',1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
    ] {
        f.apply(A, sql, args).await?;
    }
    Ok(())
}

#[tokio::test]
async fn person_socket_reads_whole_tool_arguments_before_after_and_across_parts() {
    let f = Fixture::new().await.unwrap();
    f.ready().await.unwrap();
    seed_write_tool(&f).await.unwrap();
    let public = super::support::PublicLink::start(&f.host).await.unwrap();
    let url = public.person_url(A);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let now = f.clock_time();
    let owner = signed::Person::owner(A, now).unwrap();
    let outsider = signed::Person::member(A, now).unwrap();
    let owner_bearer = signed::person_link::person_link_bearer(&owner, now, 180, 200).unwrap();
    let outsider_bearer =
        signed::person_link::person_link_bearer(&outsider, now, 180, 200).unwrap();
    let mut owner_socket = signed::person_link::dial(&client, &url, &owner_bearer)
        .await
        .unwrap();
    let mut outsider_socket = signed::person_link::dial(&client, &url, &outsider_bearer)
        .await
        .unwrap();
    let token = portal_token(now).unwrap();

    check_tool_arguments(
        async |arguments| {
            let reply = f
                .post(
                    MCP_PORTAL_ROUTE,
                    &json!({
                        "organizationId": A,
                        "call": {
                            "operation": "evaluateAndStart",
                            "workspaceId": SPACE,
                            "callerToken": token,
                            "exposedToolName": "docs__write",
                            "arguments": arguments,
                            "operationKey": null,
                        }
                    }),
                )
                .await
                .unwrap();
            assert_eq!(reply.status, 200);
            reply.value().unwrap()
        },
        async |body| {
            let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
            let reply = signed::approval_socket::exchange(
                &mut owner_socket,
                &correlation,
                "mcpPerson",
                A,
                &body,
            )
            .await
            .unwrap();
            serde_json::from_slice(&reply.answer().unwrap()).unwrap()
        },
        async |body| {
            let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
            let reply = signed::approval_socket::exchange(
                &mut outsider_socket,
                &correlation,
                "mcpPerson",
                A,
                &body,
            )
            .await
            .unwrap();
            serde_json::from_slice(&reply.answer().unwrap()).unwrap()
        },
        async |sql| f.rows(A, sql, vec![]).await.unwrap(),
        async |operation_id| {
            f.apply(
                A,
                "UPDATE mcp_operations SET canonical_invocation_json = NULL WHERE operation_id = ?",
                vec![SqlValue::Text(operation_id)],
            )
            .await
            .unwrap();
        },
        async || {
            f.apply(A, DEMOTE_OWNER_TO_MEMBER, vec![]).await.unwrap();
        },
    )
    .await;

    drop(owner_socket);
    drop(outsider_socket);
    public.close().await.unwrap();
    f.close().await.unwrap();
}
