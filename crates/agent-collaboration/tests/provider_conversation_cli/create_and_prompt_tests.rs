use super::*;

#[tokio::test]
async fn codex_create_missing_model_and_effort_fails_before_start_record() {
    let root = fixture_directory("codex-create-missing-inputs");
    let output = run_cli(
        &root,
        vec![
            "conversation",
            "create",
            "--endpoint",
            "codex-local",
            "--cwd",
            "/tmp/project",
            "--access",
            "workspace-write",
            "--json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    )
    .await;
    assert_eq!(output.status.code(), Some(2));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let rendered = format!("{stdout}{stderr}");
    assert!(
        !rendered.contains("conversationCreateStarted"),
        "{rendered}"
    );
    assert!(rendered.contains("--model"), "{rendered}");
    assert!(rendered.contains("--effort"), "{rendered}");
    assert!(
        rendered.contains("'--endpoint' 'codex-local'"),
        "{rendered}"
    );
    assert!(rendered.contains("'--cwd' '/tmp/project'"), "{rendered}");
    assert!(rendered.contains("<model>"), "{rendered}");
    assert!(rendered.contains("<low|medium|high>"), "{rendered}");
    cleanup_unpublished_fixture(&root);
}

#[tokio::test]
async fn provider_create_accepts_mode_model_and_effort_past_local_preflight() {
    let root = fixture_directory("provider-create-codex-inputs");
    let output = run_cli(
        &root,
        vec![
            "conversation",
            "create",
            "--endpoint",
            "claude-local",
            "--cwd",
            "/tmp/project",
            "--access",
            "workspace-write",
            "--model",
            "gpt-5.6",
            "--mode",
            "ask",
            "--effort",
            "medium",
            "--json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    )
    .await;
    assert_eq!(output.status.code(), Some(3));
    let rendered = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !rendered.contains("conversationCreateStarted"),
        "{rendered}"
    );
    assert!(rendered.contains("manifest-read"), "{rendered}");
    assert!(!rendered.contains("unsupportedCapability"), "{rendered}");
    assert!(!rendered.contains("omit these fields"), "{rendered}");
    cleanup_unpublished_fixture(&root);
}

#[tokio::test]
async fn external_provider_create_then_prompt_preserves_target_and_supplied_operations() {
    let fixture = ProviderFixture::start(
        "create-prompt",
        [
            create_steps(|request| {
                assert_eq!(request["operationId"], CREATE_OPERATION);
                assert_eq!(request["generation"]["generation"], 7);
            }),
            prompt_steps(|request| {
                assert_eq!(request["operationId"], PROMPT_OPERATION);
                assert_eq!(request["target"], target());
            }),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );
    let root = fixture.root().to_owned();

    let create = run_cli(&root, create_arguments(CREATE_OPERATION)).await;
    assert_eq!(
        create.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&create.stderr)
    );
    let create_json = common_result(&create.stdout);
    assert_eq!(create_json["kind"], "created");
    assert_eq!(create_json["operationId"], CREATE_OPERATION);
    assert_eq!(create_json["target"], target());

    let prompt = run_cli(&root, prompt_arguments(PROMPT_OPERATION)).await;
    assert_eq!(
        prompt.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&prompt.stdout),
        String::from_utf8_lossy(&prompt.stderr)
    );
    let prompt_json = common_result(&prompt.stdout);
    assert_eq!(prompt_json["kind"], "completed");
    assert_eq!(prompt_json["operationId"], PROMPT_OPERATION);
    assert_eq!(prompt_json["target"], target());
    assert_eq!(
        prompt_json["settlement"]["detail"]["kind"],
        "providerPrompt"
    );

    fixture.finish().await;
}

#[tokio::test]
async fn wrong_generation_is_no_effect_response_loss_retains_id_and_show_is_read_only() {
    // The CLI read generation 7, but the binding has moved on: the Router refuses the
    // prompt before the provider sees it.
    let wrong_fixture = ProviderFixture::start_with("wrong-generation", Vec::new(), 8);
    let wrong_root = wrong_fixture.root().to_owned();
    let wrong = run_cli(&wrong_root, prompt_arguments(WRONG_GENERATION_OPERATION)).await;
    assert_eq!(
        wrong.status.code(),
        Some(4),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&wrong.stdout),
        String::from_utf8_lossy(&wrong.stderr)
    );
    let wrong_json = common_result(&wrong.stdout);
    assert_eq!(wrong_json["error"]["kind"], "staleGeneration");
    assert_eq!(wrong_json["error"]["effect"], "none");
    assert_eq!(
        wrong_json["error"]["operationId"],
        WRONG_GENERATION_OPERATION
    );
    wrong_fixture.finish().await;

    // The provider never answers the prompt, so the Router's one-second wait ends pending.
    let lost_fixture = ProviderFixture::start(
        "lost-response",
        vec![ScriptedStep::new(
            "prompt",
            |request| assert_eq!(request["operationId"], LOST_RESPONSE_OPERATION),
            ScriptedAnswer::Never,
        )],
    );
    let lost_root = lost_fixture.root().to_owned();
    let lost = run_cli(&lost_root, prompt_arguments(LOST_RESPONSE_OPERATION)).await;
    assert_eq!(lost.status.code(), Some(0));
    let lost_json = common_result(&lost.stdout);
    assert_eq!(lost_json["kind"], "pending");
    assert_eq!(lost_json["operationId"], LOST_RESPONSE_OPERATION);
    assert_eq!(lost_json["target"], target());
    lost_fixture.finish().await;

    let show_fixture = ProviderFixture::start(
        "operation-show",
        vec![ScriptedStep::new(
            "show",
            |request| assert_eq!(request["operationId"], CREATE_OPERATION),
            ScriptedAnswer::Answer(operation_snapshot(
                CREATE_OPERATION,
                "conversationCreate",
                Some(target()),
                "terminal",
                "applied",
            )),
        )],
    );
    let show_root = show_fixture.root().to_owned();
    let show = run_cli(
        &show_root,
        vec![
            "conversation",
            "operation",
            "show",
            "--operation-id",
            CREATE_OPERATION,
            "--json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    )
    .await;
    assert_eq!(show.status.code(), Some(0));
    let show_json: Value = serde_json::from_slice(&show.stdout).expect("show JSON");
    assert_eq!(
        show_json["result"]["record"]["operationId"],
        CREATE_OPERATION
    );
    assert_eq!(show_json["result"]["record"]["effect"], "applied");
    show_fixture.finish().await;

    // The API connection drops after the read was sent.
    for (tool, command) in [
        ("conversation_operation_show", "show"),
        ("conversation_operation_wait", "wait"),
        ("conversation_operation_reconcile", "reconcile"),
    ] {
        let mut read_fixture =
            FakeCollaborationApi::new(SERVICE_ID, SERVICE_EPOCH).expect("stand-in API");
        let read_calls = read_fixture.serve(vec![FakeReply::Disconnect]);
        let read_root = read_fixture.directory().to_owned();
        let mut arguments = vec![
            "conversation".to_owned(),
            "operation".to_owned(),
            command.to_owned(),
            "--operation-id".to_owned(),
            CREATE_OPERATION.to_owned(),
            "--json".to_owned(),
        ];
        if command == "wait" {
            arguments.extend(["--timeout-seconds".to_owned(), "1".to_owned()]);
        }
        let read = run_cli(&read_root, arguments).await;
        assert_eq!(read.status.code(), Some(3), "{command} exit");
        let read_json: Value = serde_json::from_slice(&read.stdout).expect("read failure JSON");
        assert_eq!(read_json["error"]["kind"], "unavailable", "{command}");
        assert_eq!(read_json["error"]["effect"], "none", "{command}");
        assert_eq!(
            read_json["error"]["operationId"], CREATE_OPERATION,
            "{command}"
        );
        let calls = read_calls
            .await
            .expect("read failure fixture")
            .expect("read failure fixture");
        assert_eq!(calls[0]["tool"], tool, "{command}");
        assert_eq!(calls[0]["arguments"]["operationId"], CREATE_OPERATION);
    }
}

#[tokio::test]
async fn unavailable_provider_prompt_prints_catalog_reason_and_fix() {
    let availability = json!({
        "state":"unavailable","observedAt":"2026-09-24T00:00:00Z",
        "reason":"provider executable is missing","fix":"install the provider binary"
    });
    let expected_availability = availability.clone();
    // The catalog still read the endpoint as available; the provider's binding refuses the
    // prompt as unavailable, with the catalog's reason and fix.
    let fixture = ProviderFixture::start(
        "unavailable-provider",
        vec![ScriptedStep::new(
            "prompt",
            |request| assert_eq!(request["operationId"], PROMPT_OPERATION),
            ScriptedAnswer::Failure(json!({
                "kind":"unavailable","stage":"binding","effect":"none",
                "message":"provider conversation endpoint claude-local unavailable: provider executable is missing",
                "operationId":PROMPT_OPERATION,"target":target(),
                "endpoint":endpoint(),"availability":availability
            })),
        )],
    );
    let root = fixture.root().to_owned();
    let output = run_cli(&root, prompt_arguments(PROMPT_OPERATION)).await;
    assert_eq!(
        output.status.code(),
        Some(3),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let result = common_result(&output.stdout);
    assert_eq!(result["error"]["kind"], "unavailable");
    assert_eq!(result["error"]["endpoint"], endpoint());
    assert_eq!(result["error"]["availability"], expected_availability);
    assert!(
        result["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("claude-local"))
    );
    fixture.finish().await;
}
