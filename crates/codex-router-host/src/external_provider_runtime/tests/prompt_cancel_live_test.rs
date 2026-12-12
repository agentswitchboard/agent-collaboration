#[tokio::test]
#[ignore = "requires an explicitly selected authenticated external provider runtime"]
async fn live_external_provider_explicit_cancel() {
    let executable = std::env::var_os("CODEX_ROUTER_TEST_EXTERNAL_ACP_EXECUTABLE")
        .map(PathBuf::from)
        .expect("external ACP executable");
    let arguments = std::env::var("CODEX_ROUTER_TEST_EXTERNAL_ACP_ARGUMENTS")
        .ok()
        .map(|encoded| serde_json::from_str::<Vec<String>>(&encoded).expect("JSON argument array"))
        .unwrap_or_default();
    let cwd = std::env::var_os("CODEX_ROUTER_TEST_EXTERNAL_ACP_CWD")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().expect("current directory"));
    let runtime = ExternalProviderRuntime::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
            executable,
            arguments,
            environment: Vec::new(),
        },
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
    )
    .await
    .expect("provider initializes");
    let provider_session_id = runtime
        .create_session(cwd)
        .await
        .expect("provider conversation created");

    {
        let (dispatch, taken) = tokio::sync::oneshot::channel();
        let prompt = runtime.prompt_for_operation(
            provider_session_id.clone(),
            None,
            "Without using tools, write the integers from 1 through 100000, one per line."
                .to_owned(),
            Some(dispatch),
        );
        tokio::pin!(prompt);
        tokio::select! {
            result = &mut prompt => panic!("provider prompt settled before explicit cancel: {result:?}"),
            observed = taken => assert_eq!(observed.expect("prompt dispatch observation"), ProviderPromptDispatchObservation::Submitted),
        }
        runtime
            .cancel_active_prompt(provider_session_id.clone())
            .await
            .expect("provider accepts cancel notification");
        let outcome = prompt.await.expect("cancelled prompt outcome");
        eprintln!(
            "cancelled provider target={provider_session_id} stop={:?}",
            outcome.stop_reason
        );
        assert_eq!(outcome.stop_reason, ProviderPromptStopReason::Cancelled);
    }

    runtime.shutdown().await;
}
