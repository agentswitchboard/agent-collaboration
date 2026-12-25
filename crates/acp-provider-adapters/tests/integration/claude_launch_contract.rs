use acp_client_runtime::{ExternalProviderLaunch, ProviderPersistenceTarget};
use acp_provider_adapters::{ClaudeSkillSource, prepare_claude_launch};
use std::path::{Path, PathBuf};

struct Installation {
    directory: tempfile::TempDir,
    entry: PathBuf,
    library: PathBuf,
    shim: PathBuf,
    /// A project-local `node_modules/.bin` shim, as `pnpm add` writes it: its
    /// target is relative to the shim's own folder.
    relative_shim: PathBuf,
}

fn installation() -> Result<Installation, Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let peer = root.join("store/acp/node_modules");
    let package = peer.join("@agentclientprotocol/claude-agent-acp");
    let sdk = root.join("store/sdk/node_modules/@anthropic-ai/claude-agent-sdk");
    std::fs::create_dir_all(package.join("dist"))?;
    std::fs::create_dir_all(&sdk)?;
    std::fs::create_dir_all(peer.join("@anthropic-ai"))?;
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@agentclientprotocol/claude-agent-acp","version":"0.117.0","type":"module","bin":{"claude-agent-acp":"dist/index.js"},"exports":{".":{"import":"./dist/lib.js"}}}"#,
    )?;
    std::fs::write(
        sdk.join("package.json"),
        r#"{"name":"@anthropic-ai/claude-agent-sdk","version":"0.3.341","type":"module","exports":{".":"./sdk.mjs"}}"#,
    )?;
    std::fs::write(sdk.join("sdk.mjs"), "export function resolveSettings() {}")?;
    std::fs::write(package.join("dist/lib.js"), "export function serveAcp() {}")?;
    std::fs::write(
        package.join("dist/serve.js"),
        "export function acpProtocolRouter() {}",
    )?;
    let protocol = peer.join("@agentclientprotocol/sdk");
    std::fs::create_dir_all(&protocol)?;
    std::fs::write(
        protocol.join("package.json"),
        r#"{"type":"module","exports":{"./experimental/v2":"./v2.js"}}"#,
    )?;
    std::fs::write(protocol.join("v2.js"), "export function ndJsonStream() {}")?;
    std::fs::write(package.join("dist/index.js"), "#!/usr/bin/env node\n")?;
    std::os::unix::fs::symlink(&sdk, peer.join("@anthropic-ai/claude-agent-sdk"))?;
    let logical = root.join("global/node_modules/@agentclientprotocol");
    std::fs::create_dir_all(&logical)?;
    std::os::unix::fs::symlink(&package, logical.join("claude-agent-acp"))?;
    let entry = logical.join("claude-agent-acp/dist/index.js");
    let shim = root.join("claude-agent-acp");
    std::fs::write(
        &shim,
        format!("#!/bin/sh\n# cmd-shim-target={}\n", entry.display()),
    )?;
    let local_bin = root.join("project/node_modules/.bin");
    std::fs::create_dir_all(&local_bin)?;
    let relative_shim = local_bin.join("claude-agent-acp");
    std::fs::write(
        &relative_shim,
        "#!/bin/sh\n# cmd-shim-target=../../../store/acp/node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js\n",
    )?;
    Ok(Installation {
        directory,
        entry,
        library: package.join("dist/lib.js"),
        shim,
        relative_shim,
    })
}

fn launch(executable: &Path) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        executable: executable.into(),
        arguments: vec![],
        environment: vec![("ROUTER_NONSECRET_FIXTURE".into(), "preserve".into())],
        persistence_target: ProviderPersistenceTarget::ClaudeSettingsRule,
    }
}

#[tokio::test]
async fn official_direct_and_pnpm_shim_use_canonical_peer_sdk_and_preserve_environment() {
    let fixture = installation().expect("pnpm installation fixture");
    for executable in [&fixture.entry, &fixture.shim, &fixture.relative_shim] {
        let original = launch(executable);
        let prepared = prepare_claude_launch(original.clone(), |_| std::future::pending()).await;
        let identity = prepared.qualification.expect("qualified public imports");
        assert_eq!(
            identity.library,
            std::fs::canonicalize(&fixture.library).expect("canonical fixture library")
        );
        assert!(matches!(
            prepared.skill_source,
            ClaudeSkillSource::Annotated
        ));
        assert_eq!(prepared.launch.environment, original.environment);
        assert_eq!(
            prepared.launch.persistence_target,
            original.persistence_target
        );
        assert_eq!(prepared.launch.executable, identity.node);
        assert_eq!(
            prepared.launch.arguments.first().map(String::as_str),
            Some("--input-type=module")
        );
        assert!(
            prepared
                .launch
                .arguments
                .iter()
                .any(|argument| argument.contains("sessionUpdate"))
        );
        let modules = &prepared.launch.arguments[4..];
        assert_eq!(modules.len(), 3);
        assert_eq!(
            modules[0],
            url::Url::from_file_path(identity.library.with_file_name("serve.js"))
                .expect("absolute serve URL")
                .as_str()
        );
        assert!(modules[1].ends_with("/@agentclientprotocol/sdk/v2.js"));
        assert!(prepared.launch.arguments.last().is_some_and(|argument| {
            argument.starts_with("file:") && argument.ends_with("/sdk.mjs")
        }));
    }
}

#[tokio::test]
async fn custom_launch_version_and_unsupported_arguments_remain_original_and_unavailable() {
    let fixture = installation().expect("installation");
    let custom = fixture.directory.path().join("custom");
    std::fs::write(&custom, "#!/bin/sh\nexit 0\n").expect("custom executable");
    let mut with_args = launch(&fixture.entry);
    with_args.arguments = vec!["--cli".into()];
    for original in [launch(&custom), with_args] {
        let prepared = prepare_claude_launch(original.clone(), |_| std::future::pending()).await;
        assert!(prepared.qualification.is_err());
        assert_eq!(prepared.launch, original);
        assert!(matches!(
            prepared.skill_source,
            ClaudeSkillSource::Unavailable(_)
        ));
    }
    std::fs::write(
        fixture
            .library
            .parent()
            .expect("dist")
            .parent()
            .expect("package")
            .join("package.json"),
        r#"{"name":"@agentclientprotocol/claude-agent-acp","version":"0.82.0"}"#,
    )
    .expect("changed version");
    let original = launch(&fixture.entry);
    let prepared = prepare_claude_launch(original.clone(), |_| std::future::pending()).await;
    assert!(prepared.qualification.is_err());
    assert_eq!(prepared.launch, original);
}

#[test]
fn installed_package_version_is_read_through_entry_shim_and_link_without_running_it() {
    use acp_provider_adapters::{QUALIFIED_CLAUDE_ACP_VERSION, inspect_claude_acp_package_version};

    let fixture = installation().expect("installation");
    let linked = fixture.directory.path().join("linked-claude-agent-acp");
    std::os::unix::fs::symlink(&fixture.entry, &linked).expect("npm-style bin link");
    for executable in [
        &fixture.entry,
        &fixture.shim,
        &fixture.relative_shim,
        &linked,
    ] {
        assert_eq!(
            inspect_claude_acp_package_version(executable).as_deref(),
            Some(QUALIFIED_CLAUDE_ACP_VERSION),
            "{}",
            executable.display()
        );
    }
    let custom = fixture.directory.path().join("custom");
    std::fs::write(&custom, "#!/bin/sh\nexit 0\n").expect("custom executable");
    assert_eq!(inspect_claude_acp_package_version(&custom), None);
    assert_eq!(
        inspect_claude_acp_package_version(&fixture.directory.path().join("absent")),
        None
    );
    let manifest = fixture
        .library
        .parent()
        .expect("dist")
        .parent()
        .expect("package")
        .join("package.json");
    std::fs::write(&manifest, r#"{"name":"other-package","version":"0.117.0"}"#)
        .expect("foreign package");
    assert_eq!(inspect_claude_acp_package_version(&fixture.shim), None);
    std::fs::write(
        &manifest,
        r#"{"name":"@agentclientprotocol/claude-agent-acp","version":"0.118.0"}"#,
    )
    .expect("newer package");
    for shim in [&fixture.shim, &fixture.relative_shim] {
        assert_eq!(
            inspect_claude_acp_package_version(shim).as_deref(),
            Some("0.118.0"),
            "{}",
            shim.display()
        );
    }
}

/// Oracle: Verifier report on ba0fe334e (LUNA-656): a shim whose
/// `cmd-shim-target` is empty names no entry, so it stays unrecognized and
/// its version unknown; a relative target that leads nowhere is no
/// qualified package. The wrong build resolves an empty target to the
/// shim's own folder, or reads a version from a missing entry.
#[tokio::test]
async fn an_empty_or_dangling_shim_target_names_no_package() {
    use acp_provider_adapters::{ClaudeLaunchUnavailable, inspect_claude_acp_package_version};

    let fixture = installation().expect("installation");
    let bin = fixture.directory.path().join("project/node_modules/.bin");
    let empty = bin.join("empty-target");
    std::fs::write(&empty, "#!/bin/sh\n# cmd-shim-target=\n").expect("empty-target shim");
    let dangling = bin.join("dangling-target");
    std::fs::write(
        &dangling,
        "#!/bin/sh\n# cmd-shim-target=../missing/dist/index.js\n",
    )
    .expect("dangling-target shim");

    for (shim, reason) in [
        (&empty, ClaudeLaunchUnavailable::UnrecognizedShim),
        (&dangling, ClaudeLaunchUnavailable::UnqualifiedPackage),
    ] {
        let prepared = prepare_claude_launch(launch(shim), |_| std::future::pending()).await;
        assert_eq!(prepared.qualification, Err(reason), "{}", shim.display());
        assert_eq!(inspect_claude_acp_package_version(shim), None);
    }
}

#[tokio::test]
async fn qualification_requires_the_v1_router_and_stream_encoder() {
    for module in ["dist/serve.js", "../sdk/v2.js"] {
        let fixture = installation().expect("installation");
        let package = fixture.library.parent().unwrap().parent().unwrap();
        std::fs::write(package.join(module), "export function unrelated() {}").unwrap();
        let original = launch(&fixture.entry);
        let prepared = prepare_claude_launch(original.clone(), |_| std::future::pending()).await;
        assert_eq!(
            prepared.qualification,
            Err(acp_provider_adapters::ClaudeLaunchUnavailable::PublicApiUnavailable)
        );
        assert_eq!(prepared.launch, original);
    }
}

#[tokio::test]
async fn qualification_requires_the_qualified_sdk_release() {
    let fixture = installation().expect("installation");
    let sdk_manifest = fixture
        .directory
        .path()
        .join("store/sdk/node_modules/@anthropic-ai/claude-agent-sdk/package.json");
    std::fs::write(
        &sdk_manifest,
        r#"{"name":"@anthropic-ai/claude-agent-sdk","version":"0.3.342","type":"module","exports":{".":"./sdk.mjs"}}"#,
    )
    .expect("newer sdk");
    let prepared = prepare_claude_launch(launch(&fixture.entry), |_| std::future::pending()).await;
    assert_eq!(
        prepared.qualification,
        Err(acp_provider_adapters::ClaudeLaunchUnavailable::PublicApiUnavailable)
    );
}

#[tokio::test]
async fn stalled_qualification_does_not_block_another_provider_and_keeps_original_launch() {
    use acp_provider_adapters::ClaudeLaunchUnavailable;
    use std::{
        cell::Cell,
        future::Future as _,
        task::{Context, Poll, Waker},
        time::Duration,
    };

    let stalled = installation().expect("stalled fixture");
    std::fs::write(
        stalled.library.with_file_name("serve.js"),
        r"import { createServer } from 'node:net';
           const held = createServer().listen(0, '127.0.0.1');
           await new Promise(() => {}); export function acpProtocolRouter() {}",
    )
    .expect("held import");
    let healthy = installation().expect("healthy fixture");
    let original = launch(&stalled.entry);
    let requested_budget = Cell::new(None);
    let (expire, deadline) = tokio::sync::oneshot::channel();
    let mut pending = Box::pin(prepare_claude_launch(original.clone(), |budget| {
        requested_budget.set(Some(budget));
        async move {
            deadline.await.expect("test supplies deadline");
        }
    }));

    let first = pending
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()));
    let budget = requested_budget.get();
    if first.is_ready() || budget != Some(Duration::from_secs(5)) {
        drop(pending);
        assert!(
            first.is_pending(),
            "held qualification completed before its deadline"
        );
        assert_eq!(
            budget,
            Some(Duration::from_secs(5)),
            "qualification did not arm the supplied deadline"
        );
        return;
    }
    let prepared = prepare_claude_launch(launch(&healthy.entry), |_| std::future::pending()).await;
    assert!(prepared.qualification.is_ok(), "independent qualification");
    expire
        .send(())
        .expect("qualification waiting on supplied deadline");
    let expired = pending
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()));
    drop(pending);
    let Poll::Ready(prepared) = expired else {
        panic!("the supplied deadline must settle held qualification");
    };
    assert_eq!(
        prepared.qualification,
        Err(ClaudeLaunchUnavailable::PublicApiUnavailable)
    );
    assert_eq!(prepared.launch, original);
    assert!(matches!(
        prepared.skill_source,
        ClaudeSkillSource::Unavailable(_)
    ));
}
