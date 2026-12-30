use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::*;
use crate::CliCommand;

fn create_fake_executable(path: &Path) {
    fs::write(path, "#!/bin/sh\nexit 0\n").expect("write fake executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .expect("mark fake executable runnable");
    }
}

#[test]
fn doctor_command_parses_optional_router_root_json_and_help() {
    assert_eq!(
        CliCommand::parse(["codex-router", "doctor"].map(OsString::from)).unwrap(),
        CliCommand::Doctor(DoctorCommand {
            router_root: None,
            json: false,
        })
    );
    assert_eq!(
        CliCommand::parse(
            [
                "codex-router",
                "doctor",
                "--router-root",
                "/tmp/custom-doctor",
                "--json",
            ]
            .map(OsString::from),
        )
        .unwrap(),
        CliCommand::Doctor(DoctorCommand {
            router_root: Some(PathBuf::from("/tmp/custom-doctor")),
            json: true,
        })
    );
    assert!(matches!(
        CliCommand::parse(["codex-router", "doctor", "--help"].map(OsString::from)),
        Ok(CliCommand::Help(DOCTOR_HELP))
    ));
    assert!(matches!(
        CliCommand::parse(["codex-router", "doctor", "--json", "--help"].map(OsString::from)),
        Ok(CliCommand::Help(DOCTOR_HELP))
    ));
    assert!(matches!(
        CliCommand::parse(
            [
                "codex-router",
                "doctor",
                "--router-root",
                "/tmp/custom-doctor",
                "-h"
            ]
            .map(OsString::from),
        ),
        Ok(CliCommand::Help(DOCTOR_HELP))
    ));
    assert!(
        CliCommand::parse(["codex-router", "doctor", "--unknown-flag"].map(OsString::from))
            .is_err()
    );
}

#[tokio::test]
async fn doctor_reports_invalid_ports_and_provider_settings_as_invalid() {
    for (case, settings_jsonc) in [
        ("zero router port", r#"{"ports":{"router":0}}"#),
        (
            "duplicate router and mcp ports",
            r#"{"ports":{"router":28741,"mcp":28741}}"#,
        ),
        ("unknown ports field", r#"{"ports":{"unknown":1}}"#),
        (
            "unsupported providers version",
            r#"{"providers":{"version":99,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"]}}}}"#,
        ),
        (
            "zero-minute cacheWarm on cursor",
            r#"{"providers":{"version":1,"providers":{"claude":{"enabled":true,"executable":null,"arguments":[]},"cursor":{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":true,"everyMinutes":0,"forHours":2}}}}}"#,
        ),
    ] {
        let temp = tempfile::tempdir().expect("temp dir");
        fs::write(temp.path().join("settings.jsonc"), settings_jsonc).expect("write settings");
        let report = collect_doctor_report(temp.path(), &CliContext::new(Vec::new())).await;
        assert!(
            matches!(report.settings.status, SettingsStatus::Invalid { .. }),
            "case `{case}` must be reported as invalid, got: {:?}",
            report.settings.status
        );
    }
}

#[tokio::test]
async fn doctor_reports_missing_root_without_creating_state_or_leaking_secrets() {
    let temp = tempfile::tempdir().expect("temp dir");
    let absent_root = temp.path().join("absent-router-root");
    let bin_dir = temp.path().join("bin");
    fs::create_dir(&bin_dir).expect("create bin dir");
    let fake_claude = bin_dir.join("claude-agent-acp");
    create_fake_executable(&fake_claude);

    let context = CliContext::new(vec![
        ("PATH".to_owned(), bin_dir.display().to_string()),
        (
            "CODEX_ROUTER_TOKEN".to_owned(),
            "doctor-secret-canary".to_owned(),
        ),
    ]);

    let mut text_stdout = Vec::new();
    let mut stderr = Vec::new();
    crate::run_with_io_async(
        vec![
            OsString::from("codex-router"),
            OsString::from("doctor"),
            OsString::from("--router-root"),
            absent_root.clone().into_os_string(),
        ],
        &context,
        &mut text_stdout,
        &mut stderr,
    )
    .await
    .expect("doctor text run succeeds");
    assert!(!absent_root.exists(), "doctor must stay read-only");
    assert!(stderr.is_empty());

    let text = String::from_utf8(text_stdout).expect("utf-8 doctor text");
    assert!(
        text.contains(&format!("version: {}\n", env!("CARGO_PKG_VERSION"))),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "router_root: {} (missing)\n",
            absent_root.display()
        )),
        "{text}"
    );
    assert!(text.contains("host: not running\n"), "{text}");
    assert!(
        text.contains("rex: unknown (the Host does not run)\n"),
        "{text}"
    );
    assert!(text.contains("enrollment: not enrolled\n"), "{text}");
    assert!(text.contains("(absent; using defaults)\n"), "{text}");
    assert!(
        text.contains(&format!(
            "claude: enabled, executable=claude-agent-acp, found ({})\n",
            fake_claude.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("cursor: enabled, executable=agent, missing\n"),
        "{text}"
    );
    assert!(
        text.contains("antigravity: not configured, executable=agy, missing\n"),
        "{text}"
    );
    assert!(
        text.contains("agent skills: cannot look: HOME is not set\n"),
        "{text}"
    );
    assert!(!text.contains("doctor-secret-canary"));

    let mut json_stdout = Vec::new();
    crate::run_with_io_async(
        vec![
            OsString::from("codex-router"),
            OsString::from("doctor"),
            OsString::from("--router-root"),
            absent_root.into_os_string(),
            OsString::from("--json"),
        ],
        &context,
        &mut json_stdout,
        &mut stderr,
    )
    .await
    .expect("doctor json run succeeds");
    let payload: Value = serde_json::from_slice(&json_stdout).expect("valid doctor json");
    assert_eq!(payload["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(payload["router_root"]["exists"], false);
    assert_eq!(payload["host"]["status"], "not_running");
    assert_eq!(payload["harness_accounts"]["status"], "host_not_running");
    assert!(text.contains("Harness accounts — Host not running"));
    assert_eq!(payload["enrollment"]["status"], "not_enrolled");
    assert_eq!(payload["settings"]["status"]["state"], "absent");
    assert_eq!(payload["providers"][0]["provider"], "claude");
    assert_eq!(payload["providers"][0]["found"], true);
    assert_eq!(payload["providers"][1]["provider"], "cursor");
    assert_eq!(payload["providers"][1]["found"], false);
    assert_eq!(payload["providers"][2]["provider"], "antigravity");
    assert_eq!(payload["providers"][2]["configured"], false);
    assert_eq!(
        payload["agent_skills"],
        serde_json::json!({"problem": "cannot look: HOME is not set"})
    );
}

#[tokio::test]
async fn doctor_tells_for_each_program_how_its_skill_stands() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path().join("home");
    fs::create_dir_all(home.join(".codex")).expect("a program was used");
    let context = CliContext::new(vec![("HOME".to_owned(), home.display().to_string())]);

    let report = collect_doctor_report(&temp.path().join("absent"), &context).await;

    let report = serde_json::to_value(report).expect("doctor JSON");
    let skill = |program: &str, skills: &str, state: &str| {
        let path = home.join(skills).join("agent-collaboration");
        serde_json::json!({"program": program, "skill": "agent-collaboration", "path": path,
            "state": state})
    };
    assert_eq!(
        report["agent_skills"],
        serde_json::json!({"enabled": true, "skills": [
            skill("claude", ".claude/skills", "notUsed"),
            skill("codex", ".codex/skills", "missing"),
            skill("antigravity", ".gemini/config/skills", "notUsed"),
            skill("cursor", ".cursor/skills", "notUsed"),
        ]})
    );
}

/// A pnpm-style global install of `claude-agent-acp` at `version`: the package
/// under a store folder and a `claude-agent-acp` shim in `bin` naming its entry.
fn install_fake_claude_acp_package(root: &Path, version: &str) -> PathBuf {
    let package = root.join("store/node_modules/@agentclientprotocol/claude-agent-acp");
    fs::create_dir_all(package.join("dist")).expect("create package dist");
    fs::write(
        package.join("package.json"),
        format!(
            r#"{{"name":"@agentclientprotocol/claude-agent-acp","version":"{version}","bin":{{"claude-agent-acp":"dist/index.js"}}}}"#
        ),
    )
    .expect("write package manifest");
    let entry = package.join("dist/index.js");
    fs::write(&entry, "#!/usr/bin/env node\n").expect("write package entry");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).expect("create bin dir");
    let shim = bin.join("claude-agent-acp");
    fs::write(
        &shim,
        format!("#!/bin/sh\n# cmd-shim-target={}\nexit 0\n", entry.display()),
    )
    .expect("write pnpm shim");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("shim runnable");
    }
    bin
}

#[tokio::test]
async fn doctor_compares_the_installed_claude_acp_release_with_the_qualified_one() {
    const PIN: &str = "pnpm add -g @agentclientprotocol/claude-agent-acp@0.117.0";
    for (version, status, warned) in [
        ("0.70.0", "outdated", true),
        ("0.117.0", "qualified", false),
        ("0.118.0", "unqualified_newer", true),
    ] {
        let temp = tempfile::tempdir().expect("temp dir");
        let bin = install_fake_claude_acp_package(temp.path(), version);
        let context = CliContext::new(vec![("PATH".to_owned(), bin.display().to_string())]);
        let absent_root = temp.path().join("absent-router-root");

        let mut json_stdout = Vec::new();
        let mut stderr = Vec::new();
        crate::run_with_io_async(
            vec![
                OsString::from("codex-router"),
                OsString::from("doctor"),
                OsString::from("--router-root"),
                absent_root.clone().into_os_string(),
                OsString::from("--json"),
            ],
            &context,
            &mut json_stdout,
            &mut stderr,
        )
        .await
        .expect("doctor json run succeeds");
        let payload: Value = serde_json::from_slice(&json_stdout).expect("valid doctor json");
        let claude = &payload["providers"][0];
        assert_eq!(claude["provider"], "claude", "{version}");
        assert_eq!(claude["found"], true, "{version}");
        assert_eq!(claude["installed_version"], version, "{version}");
        assert_eq!(claude["qualified_version"], "0.117.0", "{version}");
        assert_eq!(claude["version_status"], status, "{version}");
        let warning = claude["version_warning"].as_str();
        if warned {
            assert!(
                warning.is_some_and(|warning| warning.contains(PIN) && warning.contains(version)),
                "{version}: {warning:?}"
            );
        } else {
            assert_eq!(claude.get("version_warning"), None, "{version}");
        }
        // Cursor and Antigravity carry no adapter version fields.
        assert_eq!(payload["providers"][1].get("version_status"), None);

        let mut text_stdout = Vec::new();
        crate::run_with_io_async(
            vec![
                OsString::from("codex-router"),
                OsString::from("doctor"),
                OsString::from("--router-root"),
                absent_root.into_os_string(),
            ],
            &context,
            &mut text_stdout,
            &mut stderr,
        )
        .await
        .expect("doctor text run succeeds");
        let text = String::from_utf8(text_stdout).expect("utf-8 doctor text");
        assert!(
            text.contains(&format!(
                "claude: enabled, executable=claude-agent-acp, found ({})\n",
                bin.join("claude-agent-acp").display()
            )),
            "{text}"
        );
        let shown_status = status.replace('_', " ");
        assert!(
            text.contains(&format!(
                "    version: {version} ({shown_status}; Router qualifies 0.117.0)\n"
            )),
            "{text}"
        );
        assert_eq!(text.contains("    warning: "), warned, "{text}");
        assert_eq!(text.contains(PIN), warned, "{text}");
        assert!(stderr.is_empty());
    }
}

#[tokio::test]
async fn doctor_reports_unknown_for_a_claude_executable_that_is_no_adapter_package() {
    let temp = tempfile::tempdir().expect("temp dir");
    let bin = temp.path().join("bin");
    fs::create_dir(&bin).expect("create bin dir");
    create_fake_executable(&bin.join("claude-agent-acp"));
    let context = CliContext::new(vec![("PATH".to_owned(), bin.display().to_string())]);
    let report = collect_doctor_report(&temp.path().join("absent"), &context).await;
    let claude = &report.providers[0];
    assert!(claude.found);
    assert_eq!(claude.installed_version, None);
    assert_eq!(claude.qualified_version, Some("0.117.0"));
    assert_eq!(claude.version_status, Some(ProviderVersionStatus::Unknown));
    assert!(claude.version_warning.as_deref().is_some_and(|warning| {
        warning.contains("pnpm add -g @agentclientprotocol/claude-agent-acp@0.117.0")
    }));
    // A missing adapter says only that it is missing.
    let missing = collect_doctor_report(
        &temp.path().join("absent"),
        &CliContext::new(vec![(
            "PATH".to_owned(),
            temp.path().join("empty").display().to_string(),
        )]),
    )
    .await;
    assert!(!missing.providers[0].found);
    assert_eq!(missing.providers[0].version_status, None);
}

/// A project-local `pnpm add` of `claude-agent-acp` at `version`: the package
/// in `node_modules/.pnpm` and a `node_modules/.bin` shim whose
/// `cmd-shim-target` is `shim_target`; returns the `.bin` folder.
fn install_local_pnpm_claude_acp(root: &Path, version: &str, shim_target: &str) -> PathBuf {
    let package = root.join(format!(
        "node_modules/.pnpm/@agentclientprotocol+claude-agent-acp@{version}/node_modules/@agentclientprotocol/claude-agent-acp"
    ));
    fs::create_dir_all(package.join("dist")).expect("create package dist");
    fs::write(
        package.join("package.json"),
        format!(r#"{{"name":"@agentclientprotocol/claude-agent-acp","version":"{version}"}}"#),
    )
    .expect("write package manifest");
    fs::write(package.join("dist/index.js"), "#!/usr/bin/env node\n").expect("write entry");
    let bin = root.join("node_modules/.bin");
    fs::create_dir_all(&bin).expect("create .bin");
    let shim = bin.join("claude-agent-acp");
    fs::write(
        &shim,
        format!("#!/bin/sh\n# cmd-shim-target={shim_target}\nexit 0\n"),
    )
    .expect("write pnpm shim");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("shim runnable");
    }
    bin
}

/// LUNA-656: a project-local shim names its entry relative to its own folder.
/// A newer release must trigger the pin warning. An empty target stays unknown.
#[tokio::test]
async fn doctor_reads_a_project_local_pnpm_shim_with_a_relative_target() {
    let relative_target = "../.pnpm/@agentclientprotocol+claude-agent-acp@0.118.0/node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js";
    for (target, installed, status) in [
        (
            relative_target,
            Some("0.118.0"),
            ProviderVersionStatus::UnqualifiedNewer,
        ),
        ("", None, ProviderVersionStatus::Unknown),
    ] {
        // Arrange
        let temp = tempfile::tempdir().expect("temp dir");
        let bin = install_local_pnpm_claude_acp(temp.path(), "0.118.0", target);
        let context = CliContext::new(vec![("PATH".to_owned(), bin.display().to_string())]);

        // Act
        let report = collect_doctor_report(&temp.path().join("absent"), &context).await;

        // Assert
        let claude = &report.providers[0];
        assert!(claude.found, "{target:?}");
        assert_eq!(claude.installed_version.as_deref(), installed, "{target:?}");
        assert_eq!(claude.version_status, Some(status), "{target:?}");
        let warning = claude.version_warning.as_deref().unwrap_or_default();
        assert!(
            warning.contains("pnpm add -g @agentclientprotocol/claude-agent-acp@0.117.0"),
            "{target:?}: {warning}"
        );
        if installed.is_some() {
            assert!(
                warning.contains("0.118.0 is newer") && warning.contains("acpProtocolRouter"),
                "{warning}"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn doctor_reports_permissions_settings_enrollment_and_running_host() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    use codex_router_host::{
        AppServerCondition, ExecutableRelation, HostPhase, HostPortSelection, HostPortSource,
        HostSnapshot, HostSnapshotDimensions, HostTerminalResponse, RecoveryBudget,
        RemoteControlCondition, RexChatReport, RexPaneReport, RexPanesReport, RexTryReport,
        RouterCondition, RouterExecutableRelation, SelectedHostPort, TerminalClassification,
        decode_operator_request, encode_operator_frame,
    };
    use switchboard_credentials_store::{
        CREDENTIALS_DATABASE, CredentialsStore, EnrollmentRowChange, EnrollmentRowWrite,
        StoredEnrollmentRow, load_or_create_machine_id,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    const ORG_ID: &str = "019a0000-0000-7000-8000-000000000001";
    const ENROLLMENT_ID: &str = "019a0000-0000-7000-8000-000000000002";
    const SIGN_IN: &str = "https://signin.example/";
    const NOW_MS: i64 = 1_790_000_000_000;

    let temp = tempfile::tempdir().expect("temp dir");
    let router_root = temp.path().join("doctor-router");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&router_root)
        .expect("private router root");

    let custom_agy = temp.path().join("custom-agy");
    create_fake_executable(&custom_agy);
    fs::write(
        router_root.join("settings.jsonc"),
        format!(
            r#"{{
  "providers": {{
    "version": 1,
    "providers": {{
      "claude": {{"enabled": true, "executable": null, "arguments": []}},
      "cursor": {{"enabled": false, "executable": null, "arguments": ["acp"]}},
      "antigravity": {{"enabled": true, "executable": "{}", "arguments": ["acp"]}}
    }}
  }}
}}"#,
            custom_agy.display()
        ),
    )
    .expect("write settings.jsonc");

    // Seed active enrollment row.
    let machine_id = load_or_create_machine_id(&router_root, NOW_MS)
        .await
        .expect("seed machine id");
    let database = router_root.join(CREDENTIALS_DATABASE);
    let mut store = CredentialsStore::open(&database)
        .await
        .expect("open fixture store");
    let mut sealed = vec![1];
    sealed.resize(30, 0);
    let applied = store
        .write_enrollment_row(&machine_id, 0, NOW_MS, |_| {
            EnrollmentRowChange::<()>::Write(StoredEnrollmentRow::Active {
                generation: 1,
                organization_id: ORG_ID.into(),
                deployment: SIGN_IN.into(),
                enrollment_id: ENROLLMENT_ID.into(),
                sealed,
                owner_person_id: None,
            })
        })
        .await
        .expect("seed active enrollment");
    assert_eq!(applied, EnrollmentRowWrite::Applied);
    store.close().await.expect("close store");

    // Answer Status and then RexPanes on the Host operator socket.
    let paths = HostCoordinationPaths::for_router_root(&router_root);
    let listener = UnixListener::bind(paths.operator_socket()).expect("bind operator socket");
    let snapshot = HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::OwnedReachable,
        app_server: AppServerCondition::NativeReady {
            running_version: "0.165.0".to_owned(),
        },
        remote_control: RemoteControlCondition::Connected,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Match,
        router_executable_relation: RouterExecutableRelation::Match,
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
    .with_port_selection(Some(HostPortSelection {
        router: SelectedHostPort {
            port: 18787,
            source: HostPortSource::Default,
        },
        mcp: SelectedHostPort {
            port: 18788,
            source: HostPortSource::Default,
        },
        tailscale_https: SelectedHostPort {
            port: 18789,
            source: HostPortSource::Default,
        },
    }));
    let reply = OperatorFrame::terminal(HostTerminalResponse::new(
        OperatorRequest::Status,
        TerminalClassification::Ready,
        snapshot.clone(),
        "ready".to_owned(),
    ));
    let panes = RexPanesReport {
        enabled: false,
        chats: vec![
            RexChatReport {
                session_id: "chat-1".into(),
                pane: RexPaneReport::Bound,
                last_try: Some(RexTryReport {
                    at: "1970-01-01T00:00:01+00:00".into(),
                    outcome: "the line was sent".into(),
                }),
            },
            RexChatReport {
                session_id: "chat-2".into(),
                pane: RexPaneReport::NotBound {
                    reason: "Rex was restarted".into(),
                },
                last_try: None,
            },
        ],
        omitted: 3,
    };
    let accounts_request = OperatorRequest::HarnessAccountsStatus {
        harness: None,
        profile_id: None,
    };
    let disabled = OperatorFrame::terminal(
        HostTerminalResponse::new(
            accounts_request.clone(),
            TerminalClassification::Succeeded,
            snapshot.clone(),
            "accounts".into(),
        )
        .with_harness_accounts_status(Default::default()),
    );
    let listed = OperatorFrame::terminal(
        HostTerminalResponse::new(
            OperatorRequest::RexPanes,
            TerminalClassification::Succeeded,
            snapshot,
            "chats in Rex".to_owned(),
        )
        .with_rex_panes(panes.clone()),
    );
    let server = tokio::spawn(async move {
        for (expected, reply) in [
            (OperatorRequest::Status, reply),
            (OperatorRequest::RexPanes, listed),
            (accounts_request, disabled),
        ] {
            let (mut stream, _) = listener.accept().await.expect("accept request");
            let mut request = Vec::new();
            stream
                .read_to_end(&mut request)
                .await
                .expect("read request");
            assert_eq!(decode_operator_request(&request).expect("decode"), expected);
            let encoded = encode_operator_frame(&reply).expect("encode reply");
            stream.write_all(&encoded).await.expect("write reply");
        }
    });

    let report = collect_doctor_report(&router_root, &CliContext::new(Vec::new())).await;
    server.await.expect("fixture host task");

    assert!(report.router_root.exists);
    assert!(report.router_root.is_directory);
    assert_eq!(
        report.router_root.permissions_octal.as_deref(),
        Some("0700")
    );
    assert_eq!(report.router_root.private_permissions, Some(true));
    assert_eq!(
        report.host,
        HostDoctorReport::Running {
            readiness: "ready".to_owned(),
            router_port: Some(18787),
            mcp_port: Some(18788),
            tailscale_https_port: Some(18789),
            message: "ready".to_owned(),
        }
    );
    assert_eq!(
        report.enrollment,
        EnrollmentDoctorReport::Enrolled {
            machine_id: machine_id.to_string(),
            organization_id: ORG_ID.to_owned(),
            sign_in: SIGN_IN.to_owned(),
        }
    );
    assert_eq!(report.rex, RexDoctorReport::Listed(panes));
    assert_eq!(
        serde_json::to_value(&report).unwrap()["harness_accounts"]["status"],
        "disabled"
    );
    let mut text = Vec::new();
    super::render::write_text_report(&mut text, &report).expect("render");
    assert!(String::from_utf8_lossy(&text).contains("harness_accounts_v2 is off"));
    let text = String::from_utf8(text).expect("utf-8 doctor text");
    let expected = "\
rex: messages off (rex_fallback.enabled in settings.jsonc), so no message reaches these chats
  chat-1: bound; last try 1970-01-01T00:00:01+00:00: the line was sent
  chat-2: not bound, Rex was restarted; no message waited yet
  and 3 more
agent skills: cannot look: HOME is not set
";
    assert!(text.ends_with(expected), "{text}");
    assert_eq!(report.settings.status, SettingsStatus::Valid);
    assert_eq!(report.providers[1].provider, "cursor");
    assert!(!report.providers[1].enabled);
    assert_eq!(report.providers[2].provider, "antigravity");
    assert!(report.providers[2].configured);
    assert!(report.providers[2].enabled);
    assert!(report.providers[2].found);
    assert_eq!(
        report.providers[2].resolved_path.as_deref(),
        Some(custom_agy.to_str().unwrap())
    );

    // Non-private permissions (0755) and invalid settings.jsonc are flagged cleanly.
    fs::set_permissions(&router_root, fs::Permissions::from_mode(0o755))
        .expect("set non-private mode");
    fs::write(router_root.join("settings.jsonc"), "{broken-json")
        .expect("write malformed settings");
    let degraded = collect_doctor_report(&router_root, &CliContext::new(Vec::new())).await;
    assert_eq!(
        degraded.router_root.permissions_octal.as_deref(),
        Some("0755")
    );
    assert_eq!(degraded.router_root.private_permissions, Some(false));
    assert!(matches!(
        degraded.settings.status,
        SettingsStatus::Invalid { .. }
    ));
}

/// Everything below `folder`, with its content.
fn everything_in(folder: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.insert(path.clone(), Vec::new());
                folders.push(path);
            } else {
                found.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    found
}

#[cfg(unix)]
#[tokio::test]
async fn doctor_reads_the_programs_of_a_home_that_nobody_may_write() {
    use std::os::unix::fs::PermissionsExt;
    // Arrange
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    for (name, text) in [
        (
            ".claude.json",
            r#"{"mcpServers":{"agent-router-session":{"command":"my-own"}},"private":"secret-canary"}"#,
        ),
        (
            ".claude/settings.json",
            r#"{"permissions":{"deny":["mcp__agent-router-workspace"]}}"#,
        ),
        (".codex/config.toml", "model = [\n"),
    ] {
        fs::create_dir_all(home.join(name).parent().unwrap()).unwrap();
        fs::write(home.join(name), text).unwrap();
    }
    let before = everything_in(&home);
    let set_mode = |folder: u32| {
        for path in before.keys().rev().chain([&home]) {
            let mode = if path.is_dir() { folder } else { 0o400 };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    set_mode(0o500);
    let context = CliContext::new(vec![("HOME".to_owned(), home.display().to_string())]);

    // Act
    let report = collect_doctor_report(&temp.path().join("router"), &context).await;

    // Assert
    let after = everything_in(&home);
    set_mode(0o700);
    assert_eq!(after, before);
    let mut text = Vec::new();
    render::write_text_report(&mut text, &report).unwrap();
    let text = String::from_utf8(text).unwrap();
    for line in [
        "agent-router-session: is a server of your own, so ours are left out",
        "mcp__agent-router-workspace__*: held back by your own settings",
        "Antigravity: not used on this Mac",
        "config.toml",
    ] {
        assert!(text.contains(line), "`{line}` in {text}");
    }
    let json = serde_json::to_string(&report).unwrap();
    assert!(!text.contains("secret-canary") && !json.contains("secret-canary"));
}
