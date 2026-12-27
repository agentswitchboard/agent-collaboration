//! T-0140 on workerd: drives the shared `tool_arguments_scenario` over the
//! real Cloudflare Durable Object `/mcp/portal`, real `/ws/web` sockets, and
//! real DO SQLite.
use super::support::{Fixture, ORG, REVISIONS};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use central_storage::SqlValue;
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::mcp_control_plane::tool_arguments_scenario::{
    DEMOTE_OWNER_TO_MEMBER, check_tool_arguments,
};
use serde_json::json;

const SPACE: &str = "019f0000-0000-7000-8000-00000000c7a2";

fn portal_token(now: i64) -> String {
    let claims = json!({
        "iss": signed::ISSUER,
        "aud": "switchboard-mcp-portal",
        "token_profile": "mcp-portal-caller",
        "sub": format!("person:{}", signed::OWNER),
        "jti": "019f0000-0000-7000-8000-00000000c7a4",
        "iat": now,
        "exp": now + 300,
        "organization_id": ORG,
        "workspace_id": SPACE,
        "caller": {"kind": "person", "person_id": signed::OWNER},
    });
    signed::sign(
        &json!({"typ": "at+jwt", "alg": "EdDSA", "kid": "stamp-a"}),
        &claims,
        7,
    )
    .unwrap()
}

async fn seed_write_tool(f: &Fixture) {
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
        f.execute(sql, args).await;
    }
}

#[tokio::test]
async fn person_socket_reads_whole_tool_arguments_before_after_and_across_parts() {
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    assert_eq!(
        f.post(
            REVISIONS,
            &json!({
                "kind": "person",
                "organizationId": ORG,
                "personId": signed::MEMBER,
                "subjectId": signed::MEMBER_SUBJECT,
                "revision": 1,
                "state": "active",
            }),
        )
        .await
        .0,
        200
    );
    seed_write_tool(&f).await;

    let url = format!("{}/v1/organizations/{ORG}/ws/web", f.host.public_origin());
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()
        .unwrap();
    let now = f.clock_time();
    let owner = signed::Person::owner(ORG, now).unwrap();
    let outsider = signed::Person::member(ORG, now).unwrap();
    let owner_bearer = signed::person_link::person_link_bearer(&owner, now, 180, 200).unwrap();
    let outsider_bearer =
        signed::person_link::person_link_bearer(&outsider, now, 180, 200).unwrap();
    let mut owner_socket = signed::person_link::dial(&client, &url, &owner_bearer)
        .await
        .unwrap();
    let mut outsider_socket = signed::person_link::dial(&client, &url, &outsider_bearer)
        .await
        .unwrap();
    let token = portal_token(now);

    check_tool_arguments(
        async |arguments| {
            let (status, reply) = f
                .post(
                    MCP_PORTAL_ROUTE,
                    &json!({
                        "organizationId": ORG,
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
                .await;
            assert_eq!(status, 200);
            reply
        },
        async |body| {
            let correlation = signed::fresh_request_id(f.clock_time()).unwrap();
            let reply = signed::approval_socket::exchange(
                &mut owner_socket,
                &correlation,
                "mcpPerson",
                ORG,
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
                ORG,
                &body,
            )
            .await
            .unwrap();
            serde_json::from_slice(&reply.answer().unwrap()).unwrap()
        },
        async |sql| f.read(sql).await.rows,
        async |operation_id| {
            f.execute(
                "UPDATE mcp_operations SET canonical_invocation_json = NULL WHERE operation_id = ?",
                vec![SqlValue::Text(operation_id)],
            )
            .await;
        },
        async || {
            f.execute(DEMOTE_OWNER_TO_MEMBER, vec![]).await;
        },
    )
    .await;

    drop(owner_socket);
    drop(outsider_socket);
    f.close().await;
}
