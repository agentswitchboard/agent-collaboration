use super::*;

#[test]
fn catalog_exposes_one_conversation_surface_with_its_composite_tools() {
    // The whole tool set is pinned by the success-schema snapshot; this pins the shape of the
    // conversation surface within it.
    let server = CollaborationMcpServer::catalog_only();
    let actual = server
        .surface
        .router
        .list_all()
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect::<BTreeSet<_>>();
    for composite in [
        "conversation_create",
        "conversation_create_and_prompt",
        "conversation_prompt",
        "events_observe",
    ] {
        assert!(actual.contains(composite), "missing {composite}");
    }
    assert!(
        actual
            .iter()
            .all(|name| !name.starts_with("provider_conversation_")),
        "the MCP catalog must expose one conversation surface"
    );
}

#[test]
fn conversation_catalog_defers_operation_id_requirement_until_route_selection() {
    let server = CollaborationMcpServer::catalog_only();
    let tools = server.surface.router.list_all();
    for name in ["conversation_load", "conversation_prompt"] {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .expect("common tool");
        let required = tool.input_schema["required"]
            .as_array()
            .expect("required fields");
        assert!(
            !required.contains(&serde_json::json!("operationId")),
            "{name} selects its client before requiring an operation ID"
        );
    }
    let create = tools
        .iter()
        .find(|tool| tool.name == "conversation_create")
        .expect("create tool");
    assert!(
        create.input_schema["required"]
            .as_array()
            .expect("create required fields")
            .contains(&serde_json::json!("operationId"))
    );
    let convenience = tools
        .iter()
        .find(|tool| tool.name == "conversation_create_and_prompt")
        .expect("create and prompt tool");
    assert!(
        !convenience.input_schema["required"]
            .as_array()
            .expect("convenience required fields")
            .contains(&serde_json::json!("promptOperationId"))
    );
}

#[test]
fn tool_schemas_match_known_runtime_defaults_and_conditional_requirements() {
    let tools = CollaborationMcpServer::every_endpoint_tools();
    let schema_for = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("missing tool {name}"))
            .input_schema
            .as_ref()
            .clone()
            .into()
    };
    fn required_for(schema: &Value) -> &[Value] {
        schema["required"]
            .as_array()
            .unwrap_or_else(|| panic!("schema has no required list: {schema}"))
    }

    let create_schema = schema_for("conversation_create");
    assert!(!required_for(&create_schema).contains(&serde_json::json!("approver")));
    // D1 V20: no top-level combinator, which would hide the tool from Claude;
    // the endpoint-specific rules are enforced server-side instead.
    assert!(create_schema.get("allOf").is_none(), "{create_schema}");
    let create_and_prompt_schema = schema_for("conversation_create_and_prompt");
    assert!(
        create_and_prompt_schema.get("allOf").is_none(),
        "{create_and_prompt_schema}"
    );
    let service_id = "00000000-0000-4000-8000-000000000001";
    let caller = serde_json::json!({
        "endpoint":{"serviceId":service_id,"endpointId":"codex-local"},"sessionId":"schema-caller"
    });
    let provider_create = serde_json::json!({
        "operationId":"019f0000-0000-7000-8000-000000000201",
        "endpoint":{"serviceId":service_id,"endpointId":"cursor-local"},
        "workingDirectory":"/tmp/project","access":"workspace-write","createdBy":caller
    });
    let create_validator = jsonschema::validator_for(&create_schema).expect("create schema");
    assert!(create_validator.is_valid(&provider_create));
    let human = serde_json::json!({"kind":"human","humanId":"fixture-owner"});
    let mut provider_with_human = provider_create.clone();
    provider_with_human["createdBy"] = human.clone();
    provider_with_human["approver"] = human;
    assert!(create_validator.is_valid(&provider_with_human));
    let _: ConversationCreateToolRequest =
        serde_json::from_value(provider_with_human).expect("typed Human MCP create input");
    let mut provider_with_model = provider_create.clone();
    provider_with_model["model"] = serde_json::json!("gpt-5.6-sol");
    assert!(create_validator.is_valid(&provider_with_model));
    let mut provider_with_effort = provider_create.clone();
    provider_with_effort["effort"] = serde_json::json!("medium");
    assert!(create_validator.is_valid(&provider_with_effort));
    for (field, value) in [
        ("fork", serde_json::json!("source-thread")),
        (
            "rootMessageId",
            serde_json::json!("019f0000-0000-7000-8000-000000000301"),
        ),
    ] {
        let mut provider_with_codex_only_field = provider_create.clone();
        provider_with_codex_only_field[field] = value;
        // The schema leaves this to the server refuses it (collaboration-client provider_create_rejects_codex_only_inputs_before_mutation, new_codex_conversation_without_model_or_effort_is_refused).
        assert!(
            create_validator.is_valid(&provider_with_codex_only_field),
            "provider create schema leaves {field} to the server"
        );
    }
    let mut empty_codex_create = provider_create.clone();
    empty_codex_create["endpoint"]["endpointId"] = serde_json::json!("codex-local");
    // The schema leaves model and effort to the server refuses it (collaboration-client provider_create_rejects_codex_only_inputs_before_mutation, new_codex_conversation_without_model_or_effort_is_refused).
    assert!(create_validator.is_valid(&empty_codex_create));
    empty_codex_create["model"] = serde_json::json!("gpt-5.6-sol");
    empty_codex_create["effort"] = serde_json::json!("medium");
    assert!(create_validator.is_valid(&empty_codex_create));

    let create_and_prompt_validator =
        jsonschema::validator_for(&create_and_prompt_schema).expect("create-and-prompt schema");
    let provider_create_and_prompt = serde_json::json!({
        "create":provider_create,
        "message":{"kind":"humanUser","text":"hello"}
    });
    assert!(create_and_prompt_validator.is_valid(&provider_create_and_prompt));
    let mut provider_create_and_prompt_with_effort = provider_create_and_prompt;
    provider_create_and_prompt_with_effort["create"]["effort"] = serde_json::json!("medium");
    assert!(create_and_prompt_validator.is_valid(&provider_create_and_prompt_with_effort));
    for (field, value) in [
        ("fork", serde_json::json!("source-thread")),
        (
            "rootMessageId",
            serde_json::json!("019f0000-0000-7000-8000-000000000302"),
        ),
    ] {
        let mut provider_create_and_prompt = serde_json::json!({
            "create":provider_create,
            "message":{"kind":"humanUser","text":"hello"}
        });
        provider_create_and_prompt["create"][field] = value;
        // The schema leaves this to the server refuses it (collaboration-client provider_create_rejects_codex_only_inputs_before_mutation, new_codex_conversation_without_model_or_effort_is_refused).
        assert!(
            create_and_prompt_validator.is_valid(&provider_create_and_prompt),
            "provider create-and-prompt schema leaves {field} to the server"
        );
    }

    let descriptions = tools
        .iter()
        .map(|tool| {
            (
                tool.name.as_ref(),
                tool.description.as_deref().unwrap_or_default(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    for tool in ["conversation_create", "conversation_create_and_prompt"] {
        let description = descriptions
            .get(tool)
            .expect("conversation create description");
        assert!(
            description.contains("required for Codex endpoints"),
            "{description}"
        );
        assert!(
            description.contains("rejected for provider endpoints"),
            "{description}"
        );
        assert!(description.contains("rootMessageId"), "{description}");
        assert!(description.contains("fork"), "{description}");
    }
}

/// D119 P1: `conversation_create` publishes an optional `fullAccessApprovalId`,
/// decodes it into the create the Router forwards to its provider create, and
/// the client publishes it again exactly when it was given.
#[test]
fn conversation_create_carries_an_optional_full_access_approval_id() {
    // Arrange
    let approval = "019f0000-0000-7000-8000-000000000a51";
    let tool = CollaborationMcpServer::every_endpoint_tools()
        .into_iter()
        .find(|tool| tool.name == "conversation_create")
        .expect("create tool");
    let schema = Value::Object(tool.input_schema.as_ref().clone());
    let validator = jsonschema::validator_for(&schema).expect("advertised input schema");
    let plain = serde_json::json!({
        "operationId":"019f0000-0000-7000-8000-000000000a50",
        "endpoint":{"serviceId":FIXTURE_SERVICE_ID,"endpointId":"claude-local"},
        "workingDirectory":"/tmp/project","access":"workspace-write",
        "createdBy":{"kind":"human","humanId":"fixture-owner"},"mode":"bypassPermissions"
    });
    let mut approved = plain.clone();
    approved["fullAccessApprovalId"] = serde_json::json!(approval);

    // Act
    let decoded: ConversationCreateToolRequest =
        serde_json::from_value(approved.clone()).expect("typed approved create");
    let without: ConversationCreateToolRequest =
        serde_json::from_value(plain.clone()).expect("typed plain create");
    let republished = serde_json::to_value(&decoded.create).expect("published create");
    let republished_plain = serde_json::to_value(&without.create).expect("published create");

    // Assert
    assert!(
        schema["properties"]["fullAccessApprovalId"].is_object(),
        "{schema}"
    );
    assert!(
        !schema["required"]
            .as_array()
            .expect("required fields")
            .contains(&serde_json::json!("fullAccessApprovalId"))
    );
    assert!(validator.is_valid(&approved) && validator.is_valid(&plain));
    assert_eq!(
        decoded
            .create
            .full_access_approval_id
            .as_ref()
            .map(|id| id.as_str()),
        Some(approval)
    );
    assert_eq!(without.create.full_access_approval_id, None);
    assert_eq!(
        republished["fullAccessApprovalId"],
        serde_json::json!(approval)
    );
    assert!(republished_plain.get("fullAccessApprovalId").is_none());
    let mut not_an_id = plain;
    not_an_id["fullAccessApprovalId"] = serde_json::json!("not-an-approval");
    assert!(serde_json::from_value::<ConversationCreateToolRequest>(not_an_id).is_err());
}

/// D119 P1: a cross-Mac `conversation_create` naming `fullAccessApprovalId` is
/// refused at validation, with no effect, before authentication or dispatch;
/// the same create without it, or a local create with it, passes this check.
#[test]
fn cross_mac_create_refuses_a_full_access_approval_before_dispatch() {
    // Arrange
    let operation = "019f0000-0000-7000-8000-000000000a60";
    let local = serde_json::json!({
        "operationId":operation,
        "endpoint":{"serviceId":FIXTURE_SERVICE_ID,"endpointId":"claude-local"},
        "workingDirectory":"/tmp/project","access":"workspace-write",
        "createdBy":{"kind":"human","humanId":"fixture-owner"},"mode":"bypassPermissions",
        "fullAccessApprovalId":"019f0000-0000-7000-8000-000000000a61"
    });
    let mut remote = local.clone();
    remote["targetMachineId"] = serde_json::json!("019f0000-0000-7000-8000-000000000a62");
    let mut remote_plain = remote.clone();
    remote_plain
        .as_object_mut()
        .expect("create object")
        .remove("fullAccessApprovalId");
    let decode = |value: Value| -> ConversationCreateToolRequest {
        serde_json::from_value(value).expect("typed create")
    };

    // Act
    let refused = decode(remote).remote_input_refusal();
    let remote_plain = decode(remote_plain).remote_input_refusal();
    let local = decode(local).remote_input_refusal();

    // Assert
    assert!(remote_plain.is_ok() && local.is_ok());
    let response = conversation_create_tool_result(
        Err(refused.expect_err("cross-Mac approval refused")),
        OperationId::try_from(operation.to_owned()).expect("operation id"),
    );
    assert_eq!(response.is_error, Some(true));
    let content = response.structured_content.expect("structured error");
    assert_eq!(
        (&content["kind"], &content["stage"], &content["effect"]),
        (
            &serde_json::json!("invalidRequest"),
            &serde_json::json!("validation"),
            &serde_json::json!("none")
        )
    );
    assert_eq!(content["operationId"], serde_json::json!(operation));
    assert_eq!(
        content["message"],
        "fullAccessApprovalId is not supported on cross-Mac remote session creation"
    );
}

#[test]
fn provider_create_schemas_accept_settings_and_keep_endpoint_specific_refusals() {
    for tool_name in ["conversation_create", "conversation_create_and_prompt"] {
        let tool = CollaborationMcpServer::every_endpoint_tools()
            .into_iter()
            .find(|tool| tool.name == tool_name)
            .expect("conversation tool");
        let schema = Value::Object(tool.input_schema.as_ref().clone());
        let validator = jsonschema::validator_for(&schema).expect("advertised input schema");
        let request = |create: Value| {
            if tool_name == "conversation_create" {
                create
            } else {
                serde_json::json!({"create":create,"message":{"kind":"humanUser","text":"hello"}})
            }
        };
        for (endpoint, model) in [("claude-local", "haiku"), ("cursor-local", "grok-4.7")] {
            let create = serde_json::json!({
                "operationId":"019f0000-0000-7000-8000-000000000401",
                "endpoint":{"serviceId":FIXTURE_SERVICE_ID,"endpointId":endpoint},
                "workingDirectory":"/tmp/project","access":"write-restricted",
                "createdBy":{"kind":"human","humanId":"fixture-owner"},
                "model":model,"effort":"low"
            });
            assert!(
                validator.is_valid(&request(create.clone())),
                "{tool_name}: {endpoint} must accept model and effort"
            );
            for omitted in ["model", "effort"] {
                let mut optional = create.clone();
                optional
                    .as_object_mut()
                    .expect("create object")
                    .remove(omitted);
                assert!(
                    validator.is_valid(&request(optional)),
                    "{tool_name}: {endpoint} may omit {omitted}"
                );
            }
            for (field, value) in [
                ("fork", serde_json::json!("source-thread")),
                (
                    "rootMessageId",
                    serde_json::json!("019f0000-0000-7000-8000-000000000402"),
                ),
            ] {
                let mut refused = create.clone();
                refused[field] = value;
                // The schema leaves this to the server refuses it (collaboration-client provider_create_rejects_codex_only_inputs_before_mutation, new_codex_conversation_without_model_or_effort_is_refused).
                assert!(
                    validator.is_valid(&request(refused)),
                    "{tool_name}: {endpoint} leaves {field} to the server"
                );
            }
        }
        let codex = serde_json::json!({
            "operationId":"019f0000-0000-7000-8000-000000000403",
            "endpoint":{"serviceId":FIXTURE_SERVICE_ID,"endpointId":"codex-local"},
            "workingDirectory":"/tmp/project","access":"write-restricted",
            "createdBy":{"kind":"human","humanId":"fixture-owner"},
            "model":"gpt-6-luna","effort":"low"
        });
        assert!(
            validator.is_valid(&request(codex.clone())),
            "{tool_name}: complete Codex declaration"
        );
        for omitted in ["model", "effort"] {
            let mut missing = codex.clone();
            missing
                .as_object_mut()
                .expect("create object")
                .remove(omitted);
            // The schema leaves this to the server refuses it (collaboration-client provider_create_rejects_codex_only_inputs_before_mutation, new_codex_conversation_without_model_or_effort_is_refused).
            assert!(
                validator.is_valid(&request(missing)),
                "{tool_name}: Codex leaves {omitted} to the server"
            );
        }
    }
}

#[test]
fn sdk_only_operations_are_advertised_by_both_cli_and_mcp_catalogs() {
    let help = agent_collaboration::command_help();
    for (tool, cli_command) in [
        ("conversation_create", "conversation create"),
        ("conversation_load", "conversation load"),
        ("conversation_create_and_prompt", "conversation prompt"),
        ("conversation_prompt", "conversation prompt"),
        ("conversation_cancel", "conversation cancel"),
        ("events_observe", "events observe"),
    ] {
        assert!(help.contains(cli_command), "CLI adapter missing for {tool}");
    }
}

#[test]
fn conversation_create_tool_preserves_created_and_pending_operation_identity() {
    let operation_id = OperationId::generate();
    let target = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},
        "sessionId":"created-thread"
    }))
    .expect("target");
    let created = conversation_create_tool_result(
        Ok(ConversationCreateOutcome::Created {
            operation_id: operation_id.clone(),
            target,
            effective_settings: None,
            permission_differences: Vec::new(),
        }),
        operation_id.clone(),
    );
    assert_eq!(created.is_error, Some(false));
    assert_eq!(
        created.structured_content.as_ref().unwrap()["kind"],
        "created"
    );
    assert_eq!(
        created.structured_content.as_ref().unwrap()["operationId"],
        serde_json::json!(operation_id)
    );
    assert_eq!(
        created.structured_content.as_ref().unwrap()["target"]["sessionId"],
        "created-thread"
    );

    let pending = conversation_create_tool_result(
        Ok(ConversationCreateOutcome::Pending {
            operation_id: operation_id.clone(),
        }),
        operation_id.clone(),
    );
    assert_eq!(pending.is_error, Some(false));
    assert_eq!(
        pending.structured_content.as_ref().unwrap()["kind"],
        "pending"
    );
    assert_eq!(
        pending.structured_content.as_ref().unwrap()["operationId"],
        serde_json::json!(operation_id)
    );
    assert!(
        pending
            .structured_content
            .as_ref()
            .unwrap()
            .get("target")
            .is_none()
    );
}

#[test]
fn conversation_create_tool_reports_endpoint_named_unsupported_input() {
    let operation_id = OperationId::generate();
    let endpoint = serde_json::from_value(serde_json::json!({
        "serviceId":"00000000-0000-4000-8000-000000000001", "endpointId":"cursor-local"
    }))
    .expect("endpoint");
    let response = conversation_create_tool_result(
        Err(
            collaboration_client::ConversationClientError::UnsupportedInput {
                endpoint,
                field: "model",
                fix: "omit model for cursor-local".to_owned(),
            },
        ),
        operation_id.clone(),
    );
    assert_eq!(response.is_error, Some(true));
    let content = response.structured_content.expect("structured error");
    assert_eq!(content["kind"], "unsupportedCapability");
    assert_eq!(content["operationId"], serde_json::json!(operation_id));
    assert_eq!(content["endpoint"]["endpointId"], "cursor-local");
    assert_eq!(content["field"], "model");
    assert_eq!(content["fix"], "omit model for cursor-local");
}
