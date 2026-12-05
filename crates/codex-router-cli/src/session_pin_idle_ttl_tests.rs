use super::*;
use std::ffi::OsString;

fn isolate_command(
    mut command: cli_argument_parsing::ServeCommand,
) -> (tempfile::TempDir, cli_argument_parsing::ServeCommand) {
    let root = tempfile::tempdir().expect("root");
    command.state_db = codex_router_state::provider_proxy_database_path(root.path());
    command.secret_root = root.path().join("secrets");
    (root, command)
}

#[test]
fn serve_flag_reaches_runtime_configuration() {
    let command = match CliCommand::parse([
        OsString::from("serve"),
        OsString::from("--session-pin-idle-ttl-seconds"),
        OsString::from("1800"),
    ]) {
        Ok(CliCommand::Serve(command)) => command,
        Ok(_) => panic!("serve arguments should parse as a serve command"),
        Err(error) => panic!("serve arguments should parse: {error}"),
    };
    let (_root, command) = isolate_command(command);
    let runtime_config = base_serve_runtime_config(&command)
        .unwrap_or_else(|error| panic!("serve runtime config should build: {error}"));
    let expected_config = LoopbackRouterRuntimeConfig::new_tokenless(
        LoopbackBindAddress::new(&command.listen_host, 19741)
            .expect("serve bind address should be valid"),
        UpstreamEndpoint::new(command.upstream_base_url.clone())
            .expect("serve upstream endpoint should be valid"),
        command.state_db,
        command.secret_root,
    )
    .with_session_pin_idle_ttl(Duration::from_secs(1_800))
    .with_claude_five_hour_reserve_percent(command.claude_five_hour_reserve_percent);

    assert_eq!(runtime_config, expected_config);
}

#[test]
fn serve_quota_refresh_interval_reaches_runtime_configuration() {
    let command = match CliCommand::parse([
        OsString::from("serve"),
        OsString::from("--quota-refresh-interval-seconds"),
        OsString::from("400"),
    ]) {
        Ok(CliCommand::Serve(command)) => command,
        Ok(_) => panic!("serve arguments should parse as a serve command"),
        Err(error) => panic!("serve arguments should parse: {error}"),
    };
    let (_root, command) = isolate_command(command);
    let base_config = base_serve_runtime_config(&command)
        .unwrap_or_else(|error| panic!("serve runtime config should build: {error}"));
    let local_token = LocalRouterTokenRecord::new(
        codex_router_core::redaction::SecretString::new("serve-test-token"),
        codex_router_core::ids::TokenGeneration::new(1),
    );
    let (runtime_config, quota_refresh_interval) =
        configure_serve_claude_edge_runtime(base_config, &command, local_token.clone());
    assert_eq!(quota_refresh_interval, Duration::from_secs(400));
    let expected_config = LoopbackRouterRuntimeConfig::new_tokenless(
        LoopbackBindAddress::new(&command.listen_host, 19741)
            .expect("serve bind address should be valid"),
        UpstreamEndpoint::new(command.upstream_base_url.clone())
            .expect("serve upstream endpoint should be valid"),
        command.state_db,
        command.secret_root,
    )
    .with_session_pin_idle_ttl(Duration::from_secs(command.session_pin_idle_ttl_seconds))
    .with_claude_edge_local_token(local_token, quota_refresh_interval)
    .with_claude_five_hour_reserve_percent(command.claude_five_hour_reserve_percent);

    assert_eq!(runtime_config, expected_config);
}

#[test]
fn claude_five_hour_reserve_percent_reaches_route_profile_configuration() {
    let command = match CliCommand::parse([
        OsString::from("serve"),
        OsString::from("--claude-five-hour-reserve-percent"),
        OsString::from("90"),
    ]) {
        Ok(CliCommand::Serve(command)) => command,
        Ok(_) => panic!("serve arguments should parse as a serve command"),
        Err(error) => panic!("serve arguments should parse: {error}"),
    };
    let (_root, command) = isolate_command(command);

    let runtime_config = base_serve_runtime_config(&command)
        .unwrap_or_else(|error| panic!("serve runtime config should build: {error}"));
    let expected_config = LoopbackRouterRuntimeConfig::new_tokenless(
        LoopbackBindAddress::new(&command.listen_host, 19741)
            .expect("serve bind address should be valid"),
        UpstreamEndpoint::new(command.upstream_base_url.clone())
            .expect("serve upstream endpoint should be valid"),
        command.state_db,
        command.secret_root,
    )
    .with_session_pin_idle_ttl(Duration::from_secs(command.session_pin_idle_ttl_seconds))
    .with_claude_five_hour_reserve_percent(command.claude_five_hour_reserve_percent);

    assert_eq!(runtime_config, expected_config);
}

#[cfg(debug_assertions)]
#[test]
fn isolated_debug_claude_override_reaches_runtime_without_changing_codex_upstream() {
    let command = match CliCommand::parse([
        OsString::from("serve"),
        OsString::from("--upstream-base-url"),
        OsString::from("https://codex.example/v1"),
        OsString::from("--require-debug-isolation"),
        OsString::from("--debug-claude-upstream-base-url"),
        OsString::from("http://127.0.0.1:19888"),
    ]) {
        Ok(CliCommand::Serve(command)) => command,
        Ok(_) => panic!("serve arguments should parse as a serve command"),
        Err(error) => panic!("serve arguments should parse: {error}"),
    };
    let (_root, command) = isolate_command(command);
    let runtime_config = base_serve_runtime_config(&command)
        .unwrap_or_else(|error| panic!("debug serve runtime config should build: {error}"));
    let expected_config = LoopbackRouterRuntimeConfig::new_tokenless(
        LoopbackBindAddress::new(&command.listen_host, 18787)
            .expect("serve bind address should be valid"),
        UpstreamEndpoint::new("https://codex.example/v1")
            .expect("Codex upstream should remain independently configured"),
        command.state_db,
        command.secret_root,
    )
    .with_session_pin_idle_ttl(Duration::from_secs(command.session_pin_idle_ttl_seconds))
    .with_claude_five_hour_reserve_percent(command.claude_five_hour_reserve_percent)
    .with_debug_claude_upstream_endpoint(
        ClaudeUpstreamEndpoint::isolated_debug_override("http://127.0.0.1:19888", true)
            .expect("debug endpoint should be isolated and valid"),
    );

    assert_eq!(runtime_config, expected_config);
}

#[cfg(debug_assertions)]
#[test]
fn invalid_debug_claude_url_is_reported_without_echoing_the_value() {
    let supplied_url = "http://user:token@127.0.0.1:19888?secret=value";
    let command = match CliCommand::parse([
        OsString::from("serve"),
        OsString::from("--require-debug-isolation"),
        OsString::from("--debug-claude-upstream-base-url"),
        OsString::from(supplied_url),
    ]) {
        Ok(CliCommand::Serve(command)) => command,
        Ok(_) => panic!("serve arguments should parse as a serve command"),
        Err(error) => panic!("serve arguments should parse: {error}"),
    };
    let (_root, command) = isolate_command(command);
    let error = base_serve_runtime_config(&command)
        .expect_err("query string must not be accepted in a debug Claude base URL");
    let message = error.to_string();

    assert!(message.contains("--debug-claude-upstream-base-url"));
    assert!(message.contains("CODEX_ROUTER_DEBUG_CLAUDE_UPSTREAM_BASE_URL"));
    assert!(message.contains("absolute HTTP(S) base URL"));
    assert!(!message.contains(supplied_url));
}
