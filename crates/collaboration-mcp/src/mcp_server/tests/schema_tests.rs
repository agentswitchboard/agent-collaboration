use super::{CollaborationMcpServer, OperationId};

#[test]
fn native_schema_refs_bind_when_advertised_and_remain_honestly_opaque_otherwise() {
    let source = serde_json::json!({"properties":{"thread":{"$ref":"urn:codex-native:Thread"}}});
    let mut unavailable = source.clone();
    super::super::bind_native_schema_refs(&mut unavailable, None);
    assert_eq!(
        unavailable.pointer("/properties/thread"),
        Some(&serde_json::json!({}))
    );

    let definitions = serde_json::Map::from_iter([(
        "Thread".to_owned(),
        serde_json::json!({"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}),
    )]);
    let mut available = source;
    super::super::bind_native_schema_refs(&mut available, Some(&definitions));
    assert_eq!(
        available.pointer("/properties/thread/$ref"),
        Some(&serde_json::json!("#/$defs/codexNativeThread"))
    );
    jsonschema::validator_for(&available).expect("bound native schema compiles");
}

#[test]
fn advertised_native_bundle_is_loaded_into_discovered_tool_schema() {
    let document = serde_json::json!({
        "definitions": {"v2": {
            "AbsolutePathBuf":{"type":"string","minLength":1},
            "ThreadEnvironment":{"type":"object","required":["cwd"],"properties":{
                "cwd":{"$ref":"#/definitions/v2/AbsolutePathBuf"}
            }},
            "ThreadExtra":{"type":"object","properties":{
                "parent":{"$ref":"#/definitions/v2/Thread"}
            }},
            "Unrelated":{"type":"object","properties":{"ignored":{"type":"boolean"}}},
            "Thread": {
                "type":"object","required":["id","environment"],
                "properties":{
                    "id":{"type":"string"},
                    "environment":{"$ref":"#/definitions/v2/ThreadEnvironment"},
                    "extra":{"$ref":"#/definitions/v2/ThreadExtra"}
                }
            }
        }}
    });
    let bundle = codex_native_integration::NativeSchemaBundle::from_documents(
        std::collections::BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&document).expect("native schema JSON"),
        )]),
    )
    .expect("native schema bundle");
    let definitions =
        crate::NativeSchemaDefinitions::from_bundle(&bundle).expect("bundle v2 definitions");
    assert_eq!(
        definitions.digest(),
        codex_native_integration::NativeSchemaDigest::from(&bundle)
    );
    let surface = super::super::ToolSurface::new(
        collaboration_protocol::McpEndpoint::Session,
        Some(&definitions),
    );
    let inspect = surface
        .tools()
        .iter()
        .find(|tool| tool.name == "session_inspect")
        .cloned()
        .expect("session inspect tool");
    let schema = serde_json::Value::Object(
        (**inspect
            .output_schema
            .as_ref()
            .expect("inspect output schema"))
        .clone(),
    );
    let encoded = serde_json::to_string(&schema).expect("schema encoding");
    assert!(encoded.contains("codexNativeThreadEnvironment"));
    assert!(encoded.contains("#/$defs/codexNativeAbsolutePathBuf"));
    assert!(encoded.contains("codexNativeThreadExtra"));
    assert!(!encoded.contains("codexNativeUnrelated"));
    let validator = jsonschema::validator_for(&schema).expect("advertised native schema compiles");
    let result = serde_json::json!({
        "target":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"thread"},
        "generation":{"serviceEpoch":"00000000-0000-4000-8000-000000000002","generation":1},
        "effectiveAccess":null,
        "settingsObservation":{"kind":"unavailable","reason":"threadReadOmitsSettings"},
        "thread":{"id":"thread","environment":{"cwd":"/tmp/project"}}
    });
    assert!(validator.is_valid(&result));

    let endpoint = surface
        .tools()
        .iter()
        .find(|tool| tool.name == "endpoints_list")
        .expect("board list tool");
    let endpoint_schema =
        serde_json::to_string(&endpoint.input_schema).expect("endpoint schema encoding");
    assert!(!endpoint_schema.contains("codexNative"));
}

#[test]
fn advertised_tool_output_schemas_have_object_roots() {
    let invalid = CollaborationMcpServer::every_endpoint_tools()
        .into_iter()
        .filter_map(|tool| {
            let schema = tool.output_schema.as_ref()?;
            let root_type = schema.get("type").and_then(serde_json::Value::as_str);
            let contains_boolean_subschema =
                schema_contains_boolean_subschema(&serde_json::Value::Object((**schema).clone()));
            (root_type != Some("object") || contains_boolean_subschema).then_some((
                tool.name,
                root_type.map(str::to_owned),
                contains_boolean_subschema,
            ))
        })
        .collect::<Vec<_>>();
    assert!(
        invalid.is_empty(),
        "MCP clients require object-root output schemas: {invalid:?}"
    );
}

fn schema_contains_boolean_subschema(schema: &serde_json::Value) -> bool {
    match schema {
        serde_json::Value::Bool(_) => true,
        serde_json::Value::Object(fields) => {
            [
                "additionalItems",
                "additionalProperties",
                "contains",
                "contentSchema",
                "else",
                "if",
                "items",
                "not",
                "propertyNames",
                "then",
                "unevaluatedItems",
                "unevaluatedProperties",
            ]
            .into_iter()
            .filter_map(|keyword| fields.get(keyword))
            .any(schema_or_array_contains_boolean)
                || ["allOf", "anyOf", "oneOf", "prefixItems"]
                    .into_iter()
                    .filter_map(|keyword| fields.get(keyword).and_then(serde_json::Value::as_array))
                    .flatten()
                    .any(schema_contains_boolean_subschema)
                || [
                    "$defs",
                    "definitions",
                    "dependentSchemas",
                    "patternProperties",
                    "properties",
                ]
                .into_iter()
                .filter_map(|keyword| fields.get(keyword).and_then(serde_json::Value::as_object))
                .flat_map(|subschemas| subschemas.values())
                .any(schema_contains_boolean_subschema)
        }
        _ => false,
    }
}

fn schema_or_array_contains_boolean(schema: &serde_json::Value) -> bool {
    match schema {
        serde_json::Value::Array(items) => items.iter().any(schema_contains_boolean_subschema),
        _ => schema_contains_boolean_subschema(schema),
    }
}

#[test]
fn boolean_schema_normalization_preserves_instance_and_annotation_booleans() {
    let original = serde_json::json!({
        "type":"object",
        "properties":{
            "anything":true,
            "never":false,
            "flag":{
                "type":"boolean",
                "const":true,
                "enum":[true,false],
                "default":true,
                "examples":[false],
                "readOnly":true,
                "deprecated":false
            }
        },
        "required":["anything","flag"],
        "additionalProperties":false
    });
    let mut normalized = original.clone();
    super::super::normalize_boolean_json_schemas(&mut normalized);
    assert_eq!(normalized["properties"]["anything"], serde_json::json!({}));
    assert_eq!(
        normalized["properties"]["never"],
        serde_json::json!({"not":{}})
    );
    assert_eq!(
        normalized["additionalProperties"],
        serde_json::json!({"not":{}})
    );
    assert_eq!(
        normalized["properties"]["flag"],
        original["properties"]["flag"]
    );

    let original_validator = jsonschema::validator_for(&original).expect("original validator");
    let normalized_validator =
        jsonschema::validator_for(&normalized).expect("normalized validator");
    for instance in [
        serde_json::json!({"anything":"value","flag":true}),
        serde_json::json!({"anything":false,"flag":true}),
        serde_json::json!({"anything":null,"flag":false}),
        serde_json::json!({"anything":1,"flag":true,"extra":true}),
        serde_json::json!({"anything":1,"never":null,"flag":true}),
    ] {
        assert_eq!(
            original_validator.is_valid(&instance),
            normalized_validator.is_valid(&instance),
            "validator meaning changed for {instance}"
        );
    }
    assert!(normalized_validator.is_valid(&serde_json::json!({"anything":0,"flag":true})));
    assert!(!normalized_validator.is_valid(&serde_json::json!({"anything":0,"flag":false})));
    assert!(
        !normalized_validator
            .is_valid(&serde_json::json!({"anything":0,"flag":true,"extra":false}))
    );
}

#[test]
fn advertised_tool_schemas_validate_available_success_and_every_error_sample() {
    let advertised = CollaborationMcpServer::every_endpoint_tools()
        .into_iter()
        .filter_map(|tool| tool.output_schema.map(|schema| (tool.name, schema)))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(advertised.len(), 122);

    let provider_endpoint = serde_json::json!({
        "serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"claude-local"
    });
    let provider_target =
        serde_json::json!({"endpoint":provider_endpoint,"sessionId":"provider-session"});
    let provider_settings = serde_json::json!({
        "target":provider_target,
        "effectiveSettings":{"requestedPolicy":{"access":"workspace-write"},
            "mappingStatus":"verified","authentication":"authenticated","mode":"ask"}
    });
    let provider_operation = serde_json::json!({
        "operationId":OperationId::generate(), "operation":"conversationResume",
        "binding":{"kind":"externalProvider","binding":{
            "endpoint":provider_endpoint,"bindingId":"binding-1",
            "runtime":{"provider":"claudeCode","runtimeName":"claude-agent-acp"},
            "transport":"stdioAcp",
            "generation":{"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1},
            "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}]
        }},
        "target":provider_target,"stage":"mayHaveDispatched","effect":"unknown",
        "reconciliation":"unresolved","admittedAt":"2026-09-27T00:00:00Z"
    });
    let mut reopen_operation = provider_operation.clone();
    reopen_operation.as_object_mut().unwrap().insert(
        "operation".to_owned(),
        serde_json::json!("conversationReopen"),
    );
    let mut close_operation = provider_operation.clone();
    close_operation.as_object_mut().unwrap().insert(
        "operation".to_owned(),
        serde_json::json!("conversationClose"),
    );
    let mut valid_instances = std::collections::BTreeMap::from([
        (
            "workspace_sessions_list",
            serde_json::json!({"result":"listed","sessions":[],"nextCursor":null,"skippedRows":0}),
        ),
        (
            "message_inbox",
            serde_json::json!({"kind":"returned","value":{"messages":[]}}),
        ),
        (
            "message_send",
            serde_json::json!({"kind":"returned","value":{"kind":"inOutbox",
                "requestId":"019a0000-0000-7000-8000-000000000001","flushAt":"2026-11-23T02:00:00Z"}}),
        ),
        (
            "message_address",
            serde_json::json!({"kind":"returned","value":{"address":{
                "machineId":"019a0000-0000-7000-8000-000000000001","sessionId":"fixture"}}}),
        ),
        (
            "message_status",
            serde_json::json!({"kind":"returned","value":{"kind":"refused",
                "reason":{"kind":"centralMail","value":{"kind":"notSession"}}}}),
        ),
        (
            "thread_show",
            serde_json::json!({"result":{"state":"answered","reply":{"kind":"workspace","reply":{
                "result":{"kind":"notFound","answer":{
                    "workspaceId":"019a0000-0000-7000-8000-000000000011",
                    "item":{"kind":"thread","id":"019a0000-0000-7000-8000-000000000012"}
                }},"actors":[]
            }}},"text":"Not found: Central has no such item in workspace 019a0000-0000-7000-8000-000000000011. Check the workspaceId and the item's ID, then try again."}),
        ),
        (
            "notice_cadence_set",
            serde_json::json!({"result":{"state":"answered","reply":{"kind":"mail","reply":{
                "kind":"done","value":{"kind":"noticeCadenceSet","cadence":"m25"}
            }}},"text":"Notice cadence set: m25. Central writes your board notices every 25 minutes."}),
        ),
        (
            "conversation_create",
            serde_json::json!({"kind":"pending","operationId":OperationId::generate()}),
        ),
        (
            "conversation_create_and_prompt",
            serde_json::json!({"kind":"createPending","operationId":OperationId::generate()}),
        ),
        (
            "conversation_load",
            serde_json::json!({"kind":"pending","operationId":OperationId::generate(),
                "target":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"fixture"}}),
        ),
        (
            "conversation_reopen",
            serde_json::json!({"admission":"admitted","operation":reopen_operation}),
        ),
        (
            "conversation_close",
            serde_json::json!({"admission":"admitted","operation":close_operation}),
        ),
        (
            "conversation_resume",
            serde_json::json!({"admission":"admitted","operation":provider_operation}),
        ),
        ("conversation_settings_set", provider_settings.clone()),
        ("conversation_settings_accept", provider_settings),
        (
            "conversation_prompt",
            serde_json::json!({"kind":"pending","operationId":OperationId::generate(),
                "target":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"fixture"}}),
        ),
        (
            "provider_sessions_list",
            serde_json::json!({
                "endpoint":provider_endpoint,"observedAt":"2026-09-27T00:00:00Z",
                "sessions":[
                    {
                        "origin":"hostedProvider","target":provider_target,
                        "workingDirectory":"/tmp/project","updatedAt":1790162500,
                        "state":"idle","requestedPolicy":{"access":"write-restricted"},"approver":{"kind":"human","humanId":"owner"},
                        "createdBy":{"kind":"human","humanId":"owner"}
                    },
                    {
                        "origin":"claudeCodeInteractive",
                        "target":{"endpoint":provider_endpoint,"sessionId":"interactive-session"},
                        "name":"Claude terminal","workingDirectory":"/tmp/project",
                        "status":"busy","startedAt":1790162400,"updatedAt":1790162494,
                        "statusUpdatedAt":1790162494,"kind":"claudeCode","entrypoint":"cli"
                    }
                ],"skippedRecords":0
            }),
        ),
        (
            "provider_session_inspect",
            serde_json::json!({
                "target":provider_target,"state":"idle","history":"available",
                "capabilities":{"load":true,"resume":true,"close":true,"list":true,"steer":false,
                    "queue":null,"modes":false,"configOptions":false,"elicitation":false,
                    "usage":false,"promptContent":{"image":false,"audio":false,"embeddedContext":false},
                    "authStatus":{"kind":"apiKey","label":"API key"}}
            }),
        ),
        (
            "events_observe",
            serde_json::json!({
                "target":provider_target,
                "generation":{"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1},
                "attached":true,"events":[],"endReason":"deadlineReached","continuationGap":false,"epoch":1
            }),
        ),
    ]);
    valid_instances.extend(super::wake_tool_schema_samples::valid_wake_outputs());
    valid_instances.extend(super::schedule_tool_schema_samples::valid_schedule_outputs());
    valid_instances.extend(super::keep_warm_tool_schema_samples::valid_keep_warm_outputs());
    valid_instances.extend(super::approval_tool_schema_samples::valid_approval_outputs());
    let non_objects = [
        serde_json::Value::Null,
        serde_json::json!(false),
        serde_json::json!(0),
        serde_json::json!("value"),
        serde_json::json!([]),
    ];
    for (name, advertised_schema) in advertised {
        assert_eq!(
            advertised_schema.get("type"),
            Some(&serde_json::json!("object"))
        );
        let advertised_value = serde_json::Value::Object((*advertised_schema).clone());
        let advertised_validator =
            jsonschema::validator_for(&advertised_value).expect("advertised catalog validator");
        assert_eq!(
            advertised_value.get("$schema"),
            Some(&serde_json::json!(
                "https://json-schema.org/draft/2020-12/schema"
            )),
            "{name} schema draft"
        );
        if let Some(valid) = valid_instances.get(name.as_ref()) {
            advertised_validator
                .validate(valid)
                .unwrap_or_else(|error| {
                    panic!("success result narrowed for {name}: {error}; {valid}")
                });
        }
        // The session read and command tools never answer an MCP tool error: every refusal or
        // ending is a reply of the call's own contract (`mac-cutover/DEL-15`, Lead decision G2;
        // `mac-cutover/DEL-16`).
        if matches!(
            name.as_ref(),
            "session_files_find"
                | "session_capabilities"
                | "session_side_question"
                | "session_side_question_cancel"
                | "session_side_question_status"
                | "session_start_options"
                | "session_settings_change"
        ) {
            assert!(advertised_validator.is_valid(&serde_json::json!({"kind":"refused"})));
        } else if !name.starts_with("session_read_") && !name.starts_with("session_command_") {
            let error = super::super::structured_tool_error(serde_json::json!({
                "kind":"protocolViolation", "stage":"validation", "effect":"none",
                "message":"fixture validation failure", "code":null, "data":null
            }));
            let structured = error.structured_content.expect("structured error sample");
            advertised_validator
                .validate(&structured)
                .unwrap_or_else(|failure| {
                    panic!(
                        "{name} error result violates advertised schema: {failure}; {structured}"
                    )
                });
        }
        for instance in &non_objects {
            assert!(
                !advertised_validator.is_valid(instance),
                "{name} unexpectedly admits non-object {instance}"
            );
        }
    }
}

#[test]
fn advertised_load_input_accepts_established_human_or_session_identity_shapes() {
    let surface =
        super::super::ToolSurface::new(collaboration_protocol::McpEndpoint::Session, None);
    let tool = surface
        .tools()
        .iter()
        .find(|tool| tool.name == "conversation_load")
        .expect("public Load tool");
    let schema = serde_json::to_value(&tool.input_schema).expect("Load input schema");
    let validator = jsonschema::validator_for(&schema).expect("Load schema compiles");
    let endpoint = serde_json::json!({"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"cursor-local"});
    let target = serde_json::json!({"endpoint":endpoint,"sessionId":"stored-session"});
    for requester in [
        serde_json::json!({"humanId":"source-human"}),
        target.clone(),
    ] {
        let input = serde_json::json!({"operationId":collaboration_protocol::OperationId::generate(),
            "target":target,"workingDirectory":"/saved/project","requestedBy":requester,
            "approver":{"humanId":"saved-approver"},"access":"write-restricted"});
        assert!(
            validator.is_valid(&input),
            "public schema must expose both typed requester variants: {input}"
        );
        let decoded: collaboration_client::ConversationLoadInput =
            serde_json::from_value(input).expect("schema and actual client Load shape agree");
        assert_eq!(
            serde_json::to_value(decoded.requested_by).expect("requester JSON"),
            requester
        );
    }
    let invalid = serde_json::json!({"target":target,"workingDirectory":"/saved/project",
        "requestedBy":"source-human","access":"write-restricted"});
    assert!(
        !validator.is_valid(&invalid),
        "a bare string is not a provider identity"
    );
}

/// Oracle: D1 V20, spec R1, R7 and R11 — the served create input takes fast
/// off or auto and nothing else, the settings setter takes the fast setting,
/// and the create descriptions say Claude and Cursor require a mode.
#[test]
fn advertised_create_and_settings_inputs_carry_fast_and_the_mode_rule() {
    let surface =
        super::super::ToolSurface::new(collaboration_protocol::McpEndpoint::Session, None);
    let tool = |name: &str| {
        surface
            .tools()
            .iter()
            .find(|tool| tool.name == name)
            .cloned()
            .expect("public tool")
    };
    let endpoint = serde_json::json!({"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"cursor-local"});
    let human = serde_json::json!({"kind":"human","humanId":"schema-owner"});

    let create = tool("conversation_create");
    let validator = jsonschema::validator_for(
        &serde_json::to_value(&create.input_schema).expect("create input schema"),
    )
    .expect("create schema compiles");
    let create_input = |fast: &str| {
        serde_json::json!({"operationId":collaboration_protocol::OperationId::generate(),
            "endpoint":endpoint,"workingDirectory":"/project","access":"workspace-write",
            "createdBy":human,"mode":"auto","fast":fast})
    };
    for fast in ["off", "auto", "on", "true", "turbo"] {
        assert!(
            validator.is_valid(&create_input(fast)),
            "harness-defined fast text {fast} is accepted by the schema"
        );
    }
    assert!(
        !validator.is_valid(
            &serde_json::json!({"operationId":collaboration_protocol::OperationId::generate(),
            "endpoint":endpoint,"workingDirectory":"/project","access":"workspace-write",
            "createdBy":human,"mode":"auto","fast":true})
        ),
        "non-string fast is refused by the schema"
    );
    for name in ["conversation_create", "conversation_create_and_prompt"] {
        let description = tool(name).description.unwrap_or_default();
        assert!(
            description.contains("Claude, Cursor, and Antigravity require mode"),
            "{name}: {description}"
        );
    }

    let settings = tool("conversation_settings_set");
    let validator = jsonschema::validator_for(
        &serde_json::to_value(&settings.input_schema).expect("settings input schema"),
    )
    .expect("settings schema compiles");
    let target = serde_json::json!({"endpoint":endpoint,"sessionId":"stored-session"});
    let settings_input = |setting: &str| serde_json::json!({"target":target,"actor":human,"setting":setting,"value":"off"});
    assert!(
        validator.is_valid(&settings_input("fast")),
        "the fast setting is accepted"
    );
    assert!(
        !validator.is_valid(&settings_input("turbo")),
        "unknown settings are refused"
    );
}

/// Oracle: D1 V20 — no advertised tool's input schema has a top-level allOf,
/// anyOf or oneOf; such schemas hide tools from Claude.
#[test]
fn no_advertised_tool_input_schema_has_a_top_level_combinator() {
    for tool in &CollaborationMcpServer::every_endpoint_tools() {
        let schema = serde_json::to_value(&tool.input_schema).expect("input schema");
        for combinator in ["allOf", "anyOf", "oneOf"] {
            assert!(
                schema.get(combinator).is_none(),
                "{} has a top-level {combinator}",
                tool.name
            );
        }
    }
}

#[tokio::test]
async fn real_tools_list_reports_input_and_output_bytes_separately() {
    use crate::api_test_harness::{ServedApi, api_config, test_identity};

    let directory = tempfile::tempdir().unwrap();
    let config = api_config((test_identity()).build(), directory.path());
    let api = ServedApi::tcp(&config).await;
    let mut tools = Vec::new();
    for endpoint in collaboration_protocol::McpEndpoint::WITH_ROUTER_TOOLS {
        let (status, response) = api
            .post_to(
                endpoint,
                &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            )
            .await;
        assert!(status.is_success());
        tools.extend(
            response
                .pointer("/result/tools")
                .unwrap()
                .as_array()
                .unwrap()
                .clone(),
        );
    }
    let mut input_bytes = 0;
    let mut output_bytes = 0;
    for tool in &tools {
        let input_size = serde_json::to_vec(&tool["inputSchema"]).unwrap().len();
        input_bytes += input_size;
        output_bytes += serde_json::to_vec(&tool["outputSchema"]).unwrap().len();
        jsonschema::validator_for(&tool["inputSchema"]).expect("all local references resolve");
    }
    // 99 MCP library tools, the seven session read tools (mac-cutover/DEL-15) and the seven
    // session command tools (mac-cutover/DEL-16).
    assert_eq!(tools.len(), 114);
    println!(
        "tools={} input_bytes={input_bytes} output_bytes={output_bytes}",
        tools.len()
    );
    api.stop().await;
}
