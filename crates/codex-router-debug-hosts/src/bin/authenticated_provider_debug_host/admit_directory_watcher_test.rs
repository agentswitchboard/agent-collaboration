use super::{AdmitRequest, AdmitResult, AdmitWatcherContext, process_pending_once};
use crate::{
    host_context,
    launch_options::{LaunchMode, LaunchOptions, ProviderCommand},
    launch_provider,
    local_central_stack::LocalCentral,
    start_runtime,
};
use interactive_session_token_file::InteractiveSessionTokenFiles;
use router_clock::RuntimeClock;
use std::{os::unix::fs::DirBuilderExt, sync::Arc};
use tokio_util::sync::CancellationToken;

#[test]
fn admit_request_defaults_approve_to_true() {
    let default_req: AdmitRequest =
        serde_json::from_str(r#"{"harness":"claude","sessionId":"chat-1"}"#).unwrap();
    assert_eq!(default_req.harness, "claude");
    assert_eq!(default_req.session_id, "chat-1");
    assert!(default_req.approve);

    let pending_req: AdmitRequest =
        serde_json::from_str(r#"{"harness":"codex","sessionId":"chat-2","approve":false}"#)
            .unwrap();
    assert!(!pending_req.approve);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admit_directory_approves_leaves_pending_and_records_errors() -> crate::HostResult<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let directory = tempfile::tempdir()?;
    let run = directory.path().canonicalize()?.join("r");
    let admit_dir = run.join("admit");
    let options = LaunchOptions {
        mode: LaunchMode::Fresh,
        admit_directory: None,
        claude: None,
        antigravity: None,
        codex_executable: None,
        cursor: Some(ProviderCommand {
            executable: node_test_fixture::node_executable()?,
            arguments: vec![
                node_test_fixture::fixture_program("permission-mode-agent.ts")
                    .display()
                    .to_string(),
                run.join("cursor-session.json").display().to_string(),
                "cursor".into(),
                "no-directories".into(),
                "advertise-restore".into(),
            ],
        }),
        run: run.clone(),
        proxy: None,
    };
    let clock: Arc<dyn RuntimeClock> = Arc::new(router_clock::ManualClock::new(
        "2030-03-17T17:48:55Z".parse()?,
    ));
    host_context::prepare_directory(&options)?;
    std::fs::DirBuilder::new().mode(0o700).create(&admit_dir)?;
    let central = LocalCentral::start(&options.run, Arc::clone(&clock)).await?;
    let (binding, _) = launch_provider(&options).await?;
    let (runtime, _context) = Box::pin(start_runtime(
        &options,
        &central,
        Arc::clone(&clock),
        binding,
        None,
        None,
    ))
    .await?;
    let enrollment: host_context::Enrollment = serde_json::from_reader(
        host_context::private_file(&run.join("central-enrollment.json"))?,
    )?;
    let service = runtime
        .interactive_session_admission()
        .ok_or("admission unavailable")?;
    let context = AdmitWatcherContext {
        admit_directory: admit_dir.clone(),
        workspace_id: enrollment.workspace_id,
        organization: enrollment.organization_id.try_into()?,
        host: Arc::clone(&central.host),
        service,
        clock: Arc::clone(&clock),
        stop: CancellationToken::new(),
    };

    std::fs::write(
        admit_dir.join("01-claude.json"),
        r#"{"harness":"claude","sessionId":"019f0000-0000-7000-8000-00000000c101"}"#,
    )?;
    std::fs::write(
        admit_dir.join("02-codex-open.json"),
        r#"{"harness":"codex","sessionId":"019f0000-0000-7000-8000-00000000c102","approve":false}"#,
    )?;
    std::fs::write(
        admit_dir.join("03-agy.json"),
        r#"{"harness":"antigravity","sessionId":"019f0000-0000-7000-8000-00000000c103"}"#,
    )?;
    std::fs::write(
        admit_dir.join("04-bad.json"),
        r#"{"harness":"invalid","sessionId":"019f0000-0000-7000-8000-00000000c104"}"#,
    )?;

    let first_count = Box::pin(process_pending_once(&context)).await?;
    if first_count != 4 || Box::pin(process_pending_once(&context)).await? != 0 {
        return Err(format!("unexpected processed counts: first={first_count}").into());
    }

    let claude_res: AdmitResult =
        serde_json::from_slice(&std::fs::read(admit_dir.join("01-claude.result.json"))?)?;
    if !matches!(
        claude_res,
        AdmitResult::Admitted {
            ref harness,
            ref endpoint_id,
            already_admitted: false,
            approval_id: Some(_),
            ..
        } if harness == "claude" && endpoint_id == "claude-local"
    ) {
        return Err(format!("unexpected claude admit result: {claude_res:?}").into());
    }

    let codex_res: AdmitResult =
        serde_json::from_slice(&std::fs::read(admit_dir.join("02-codex-open.result.json"))?)?;
    if !matches!(
        codex_res,
        AdmitResult::PendingApproval {
            ref harness,
            ref endpoint_id,
            ..
        } if harness == "codex" && endpoint_id == "codex-local"
    ) {
        return Err(format!("unexpected codex open result: {codex_res:?}").into());
    }
    let tokens = InteractiveSessionTokenFiles::new(options.router_root());
    if tokens
        .read("019f0000-0000-7000-8000-00000000c102")?
        .is_some()
    {
        return Err("unapproved session unexpectedly received a token".into());
    }

    let agy_res: AdmitResult =
        serde_json::from_slice(&std::fs::read(admit_dir.join("03-agy.result.json"))?)?;
    if !matches!(
        agy_res,
        AdmitResult::Admitted {
            ref harness,
            ref endpoint_id,
            ..
        } if harness == "antigravity" && endpoint_id == "antigravity-local"
    ) {
        return Err(format!("unexpected antigravity admit result: {agy_res:?}").into());
    }

    let bad_res: AdmitResult =
        serde_json::from_slice(&std::fs::read(admit_dir.join("04-bad.result.json"))?)?;
    if !matches!(bad_res, AdmitResult::Error { .. }) {
        return Err(format!("expected error for invalid harness, got {bad_res:?}").into());
    }

    runtime.shutdown().await?;
    central.close().await?;
    Ok(())
}
