//! A provider's HTTP MCP preload while its `session/new` is still in flight.

use collaboration_protocol::{
    EndpointId, EndpointRef, McpEndpoint, OperationId, ProviderIdentity, SessionId, SessionRef,
    UuidIdentity,
};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde_json::{Value, json};
use std::future::Future;

use crate::command_requests::rename;
use crate::read_ticket_fixture::ReadTicketFixture;
use crate::session_command_rig::{CommandRig, answer};

fn initialize() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "clientInfo": {"name": "provider-preload", "version": "1"},
            "capabilities": {}
        }
    })
}

fn list_tools() -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
}

async fn response_json(request: reqwest::RequestBuilder) -> Value {
    serde_json::from_str(&response_text(request).await).expect("JSON-RPC result")
}

async fn response_text(request: reqwest::RequestBuilder) -> String {
    let response = request.send().await.expect("MCP response");
    assert_eq!(response.status(), StatusCode::OK);
    response.text().await.expect("MCP response body")
}

// A scheduling budget, independent of wall-clock time. The caller never releases a bind
// merely to let an initialize, list, or refused intercepted call complete.
async fn run_while_pending<TOutput>(
    operation: impl Future<Output = TOutput>,
    stalled: &str,
) -> TOutput {
    tokio::select! {
        output = operation => output,
        () = async {
            for _ in 0..100_000 {
                tokio::task::yield_now().await;
            }
        } => panic!("{stalled}"),
    }
}

#[tokio::test]
async fn pending_http_preload_finishes_while_tool_calls_wait_for_the_bound_actor() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let endpoint = EndpointRef {
        service_id: UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())
            .expect("service"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint"),
    };
    let pending = rig
        .agent_tokens
        .mint_pending(endpoint.clone(), OperationId::generate(), None)
        .expect("pending session token");
    let handle = pending.handle();
    let auth = [(
        AUTHORIZATION.as_str(),
        format!("Bearer {}", pending.bearer_token()),
    )];
    let target = SessionRef {
        endpoint,
        session_id: SessionId::try_from("bound-provider-session".to_owned()).expect("session"),
    };
    let impostor = SessionRef {
        session_id: SessionId::try_from("other-provider-session".to_owned()).expect("session"),
        ..target.clone()
    };
    let settings = |actor| json!({"target": target, "actor": ProviderIdentity::Session(actor), "setting": "mode", "value": "plan"});
    let endpoints = rig.tool_request("endpoints_list", &json!({}), &auth);
    let own = rig.tool_request(
        "conversation_settings_set",
        &settings(target.clone()),
        &auth,
    );
    let spoof = rig.tool_request("conversation_settings_set", &settings(impostor), &auth);
    let allowed = tokio::spawn(async move { answer(endpoints.send().await).await });
    let matching = tokio::spawn(async move { answer(own.send().await).await });
    let mismatching = tokio::spawn(async move { answer(spoof.send().await).await });

    run_while_pending(
        async {
            while rig.agent_tokens.pending_bind_waiters(&handle) != 3 {
                tokio::task::yield_now().await;
            }
        },
        "tools/call did not reach the pending bind",
    )
    .await;
    let initialize_request = initialize();
    let list_request = list_tools();
    let read = json!({"address": rig.session.address(), "readVersion": 1});
    let command = rename(&rig, 0x5102, "must stay private");
    let close = reqwest::Client::new()
        .delete(rig.url(McpEndpoint::Session))
        .header(auth[0].0, &auth[0].1)
        .header("mcp-session-id", "reader-close-attempt");
    let (initialized, catalog, read, command, close) = run_while_pending(
        async {
            tokio::join!(
                response_json(rig.post(McpEndpoint::Session, &initialize_request, &auth)),
                response_json(rig.post(McpEndpoint::Session, &list_request, &auth)),
                rig.call("session_read_inspect", &read, &auth),
                rig.call("session_command_submit", &command, &auth),
                close.send(),
            )
        },
        "pending credential blocked preload or an intercepted refusal before binding",
    )
    .await;
    assert!(
        initialized["result"]["capabilities"]["tools"].is_object(),
        "{initialized}"
    );
    let tools = catalog["result"]["tools"].as_array().expect("tool catalog");
    assert!(tools.iter().any(|tool| tool["name"] == "endpoints_list"));
    assert_eq!(
        read.2,
        json!({"kind": "ending", "ending": {"kind": "refused"}})
    );
    assert_eq!(command.2, json!({"kind": "refused"}));
    assert_eq!(
        close.expect("non-reader DELETE response").status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert!(rig.central.published().is_empty());
    assert_eq!(rig.agent_tokens.pending_bind_waiters(&handle), 3);
    assert!(!allowed.is_finished() && !matching.is_finished() && !mismatching.is_finished());

    let _lease = rig
        .agent_tokens
        .bind_pending_lease(&handle, target.clone())
        .expect("bound lease");
    let (status, _, result) = allowed.await.expect("endpoints list");
    assert_eq!(status, 200);
    assert!(result["endpoints"].is_array(), "{result}");
    let (status, _, result) = matching.await.expect("matching actor");
    assert_eq!(status, 200);
    assert_eq!(
        result["kind"], "unavailable",
        "matching actor must reach the settings application: {result}"
    );
    assert_eq!(result["target"], json!(target));
    let (status, _, result) = mismatching.await.expect("mismatching actor");
    assert_eq!(status, 200);
    assert_eq!(result["kind"], "callerMismatch", "{result}");
    assert_eq!(result["effect"], "none", "{result}");
}

#[tokio::test]
async fn all_http_tool_catalogs_serve_re2_schemas_only_for_the_exact_query() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let list = list_tools();
    let http = reqwest::Client::new();
    for endpoint in McpEndpoint::WITH_ROUTER_TOOLS {
        let post = || rig.post(endpoint, &list, &[]);
        let standard_body = response_text(post()).await;
        for query in ["schemaPatterns=re2x", "other=schemaPatterns=re2"] {
            let mut near_match = post().build().expect("MCP request");
            near_match.url_mut().set_query(Some(query));
            assert_eq!(near_match.url().query(), Some(query));
            let near_match = reqwest::RequestBuilder::from_parts(http.clone(), near_match);
            assert_eq!(standard_body, response_text(near_match).await);
        }
        let re2 =
            response_json(post().query(&[("other", "value"), ("schemaPatterns", "re2")])).await;
        assert_eq!(standard_body, response_text(post()).await);
        let standard: Value = serde_json::from_str(&standard_body).expect("standard JSON-RPC");
        let standard_tools = standard["result"]["tools"]
            .as_array()
            .expect("standard tools");
        let re2_tools = re2["result"]["tools"].as_array().expect("RE2 tools");
        assert_eq!(standard_tools.len(), re2_tools.len());
        for schema in ["inputSchema", "outputSchema"] {
            let inspected = standard_tools
                .iter()
                .zip(re2_tools)
                .map(|(standard_tool, re2_tool)| {
                    assert_eq!(standard_tool["name"], re2_tool["name"]);
                    let mut standard_data = Vec::new();
                    let mut re2_data = Vec::new();
                    collect_schema_data(&standard_tool[schema], &mut standard_data);
                    collect_schema_data(&re2_tool[schema], &mut re2_data);
                    assert_eq!(
                        standard_data, re2_data,
                        "{} {schema}",
                        standard_tool["name"]
                    );
                    assert_re2_patterns(&re2_tool[schema])
                })
                .sum::<usize>();
            assert!(
                inspected > 0,
                "{endpoint:?} {schema} must have validated patterns"
            );
            assert!(
                standard_tools
                    .iter()
                    .zip(re2_tools)
                    .any(|(standard, re2)| standard[schema] != re2[schema]),
                "{endpoint:?} {schema} must exercise rewriting"
            );
        }
    }

    let get = http
        .get(rig.url(McpEndpoint::Session))
        .query(&[("schemaPatterns", "re2")])
        .header(ACCEPT, "text/event-stream")
        .send()
        .await
        .expect("stateless MCP GET");
    assert_eq!(get.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn antigravity_gets_schemas_it_can_read_without_asking_and_other_clients_the_usual_form() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), None).await;
    let list = list_tools();
    for endpoint in McpEndpoint::WITH_ROUTER_TOOLS {
        let agent = |name: &str| [("user-agent", name.to_owned())];
        let antigravity =
            response_json(rig.post(endpoint, &list, &agent("antigravity-client/1.6.4"))).await;
        let inspected = antigravity["result"]["tools"]
            .as_array()
            .expect("Antigravity tools")
            .iter()
            .map(|tool| {
                assert_re2_patterns(&tool["inputSchema"])
                    + assert_re2_patterns(&tool["outputSchema"])
            })
            .sum::<usize>();
        assert!(inspected > 0, "{endpoint:?} must have validated patterns");

        let usual = response_text(rig.post(endpoint, &list, &[])).await;
        assert!(usual.contains(r"\\u"), "{endpoint:?} usual form");
        for other in ["claude-code/2.1.358", "my-antigravity-client/1"] {
            assert_eq!(
                usual,
                response_text(rig.post(endpoint, &list, &agent(other))).await,
                "{endpoint:?} {other}"
            );
        }
    }
}

const DATA_KEYWORDS: [&str; 4] = ["const", "default", "enum", "examples"];

#[test]
fn typed_catalog_rewrite_preserves_pattern_like_instance_data() {
    let ecma = r"^[^\u0000]+$";
    let schema = json!({
        "type": "object",
        "const": {"pattern": ecma},
        "default": {"pattern": ecma},
        "enum": [{"pattern": ecma}],
        "examples": [{"pattern": ecma}],
        "properties": {"pattern": {"type": "string", "pattern": ecma}}
    });
    let standard = json!({"name": "test_schema", "inputSchema": schema, "outputSchema": schema});
    let mut catalog =
        [serde_json::from_value::<rmcp::model::Tool>(standard.clone()).expect("typed tool")];
    collaboration_client::re2_schema_patterns::rewrite_tools_for_re2(&mut catalog);
    let rewritten = serde_json::to_value(&catalog[0]).expect("rewritten tool");
    for key in ["inputSchema", "outputSchema"] {
        for keyword in DATA_KEYWORDS {
            assert_eq!(rewritten[key][keyword], standard[key][keyword]);
        }
        assert_eq!(
            rewritten[key]["properties"]["pattern"]["pattern"],
            r"^[^\x00]+$"
        );
    }
}

fn collect_schema_data<'schema>(
    schema: &'schema Value,
    values: &mut Vec<(&'schema str, &'schema Value)>,
) {
    match schema {
        Value::Object(fields) => {
            for (keyword, value) in fields {
                if DATA_KEYWORDS.contains(&keyword.as_str()) {
                    values.push((keyword, value));
                } else {
                    collect_schema_data(value, values);
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| collect_schema_data(item, values)),
        _ => {}
    }
}

fn assert_re2_patterns(schema: &Value) -> usize {
    match schema {
        Value::Object(fields) => {
            let pattern_count =
                fields
                    .get("pattern")
                    .and_then(Value::as_str)
                    .map_or(0, |pattern| {
                        for unsupported in ["(?=", "(?!", "(?<=", "(?<!", "\\u"] {
                            assert!(!pattern.contains(unsupported), "RE2 rejects {pattern}");
                        }
                        jsonschema::options()
                            .with_pattern_options(jsonschema::PatternOptions::regex())
                            .build(&json!({"pattern": pattern}))
                            .unwrap_or_else(|error| panic!("cannot compile {pattern}: {error}"));
                        1
                    });
            pattern_count
                + fields
                    .iter()
                    .filter(|(keyword, _)| !DATA_KEYWORDS.contains(&keyword.as_str()))
                    .map(|(_, schema)| assert_re2_patterns(schema))
                    .sum::<usize>()
        }
        Value::Array(children) => children.iter().map(assert_re2_patterns).sum(),
        _ => 0,
    }
}
