use super::*;
pub(super) fn source_sdk_binding(
    root: &Path,
    log: &Path,
) -> TestResult<ExternalProviderLaunchBinding> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../providers/claude-sdk/fake-sdk.ts")
        .canonicalize()?;
    let package = root.join("claude-sdk");
    std::fs::create_dir(&package)?;
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@anthropic-ai/claude-agent-sdk","version":"0.3.341"}"#,
    )?;
    // Record only the SDK calls and fields under test. Session options also carry credentials.
    let module = format!(
        r#"
        import assert from "node:assert/strict";
        import {{ appendFileSync }} from "node:fs";
        import * as sdk from {fixture};
        export * from {fixture};
        function record(call) {{
            appendFileSync({log}, JSON.stringify(call) + "\n", {{mode: 0o600}});
        }}
        async function* observe(prompt) {{
            for await (const message of prompt) {{
                record({{method: "prompt"}});
                yield message;
            }}
        }}
        export function query(input) {{
            assert.equal(process.env.CLAUDE_CODE_EXECUTABLE, {native});
            assert.equal(input.options.pathToClaudeCodeExecutable, {native});
            const {{cwd, resume, sessionId}} = input.options;
            record({{method: "query", cwd, resume, sessionId}});
            return sdk.query({{...input, prompt: observe(input.prompt)}});
        }}
        export function getSessionMessages(id, options) {{
            record({{method: "getSessionMessages", id, dir: options.dir}});
            return sdk.getSessionMessages(id, options);
        }}
        "#,
        fixture = json!(fixture),
        log = json!(log),
        native = json!(root.join("global-claude-fixture/claude")),
    );
    let path = package.join("sdk.mjs");
    std::fs::write(&path, module)?;
    let mut binding =
        ExternalProviderLaunchBinding::claude(node_test_fixture::node_executable()?, Vec::new())?;
    binding.launch.environment.push((
        "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
        path.display().to_string(),
    ));
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root,
        &mut binding.launch.environment,
    )?;
    // The Host must replace a stale binding with the executable from the launch PATH.
    binding
        .launch
        .environment
        .push(("CLAUDE_CODE_EXECUTABLE".into(), String::new()));
    Ok(binding)
}

pub(super) fn provider_calls(log: &Path) -> TestResult<Vec<Value>> {
    Ok(std::fs::read_to_string(log)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?)
}
