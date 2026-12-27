//! Exercise launch specifications and lifecycle transitions without starting provider processes.
use super::*;
use antigravity_account_adapter as agy;
use claude_account_adapter as claude;
use codex_account_adapter as codex;
use cursor_account_adapter as cursor;
use grok_account_adapter as grok;
use router_clock::RuntimeClock;
use std::{fs, path::Path};

struct ClockPort(Arc<ManualClock>);
impl agy::AntigravityClock for ClockPort {
    fn now_ms(&self) -> i64 {
        self.0.utc_now().timestamp_millis()
    }
    fn sleep_for(&self, delay: Duration) -> agy::ClockSleep<'_> {
        self.0.sleep_for(delay)
    }
}

fn first_epoch() -> DoorEpoch {
    DoorEpoch::initial().next().unwrap()
}

// Remove the fixture link after preparing the door so only launch can recreate it.
fn expect_instruction_refresh(user: &Path, profile: &Path, file: &str) -> impl FnOnce() {
    fs::create_dir_all(user).unwrap();
    let source = user.join(file);
    let destination = profile.join(file);
    fs::write(&source, b"fixture instructions").unwrap();
    if destination.is_symlink() {
        fs::remove_file(&destination).unwrap();
    }
    assert!(!destination.exists());
    move || {
        assert_eq!(fs::read_link(&destination).unwrap(), source);
        assert_eq!(fs::read(&destination).unwrap(), b"fixture instructions");
    }
}

fn env_value<'a>(entries: &'a [(String, String)], key: &str) -> Option<&'a str> {
    let mut matches = entries.iter().filter(|(k, _)| k == key);
    let value = matches.next().map(|(_, value)| value.as_str());
    assert!(matches.next().is_none(), "duplicate {key}");
    value
}

fn ambient(conflicts: &[&str]) -> Vec<(String, String)> {
    let mut entries = vec![
        ("HOME".into(), "/fixture/user".into()),
        ("SSH_AUTH_SOCK".into(), "/fixture/agent".into()),
        ("CODEX_ROUTER_TOKEN".into(), "wrong-route".into()),
    ];
    entries.extend(
        conflicts
            .iter()
            .map(|key| ((*key).to_owned(), "wrong-route".to_owned())),
    );
    entries
}

fn check_inheritance(entries: &[(String, String)]) {
    assert_eq!(env_value(entries, "HOME"), Some("/fixture/user"));
    assert_eq!(env_value(entries, "SSH_AUTH_SOCK"), Some("/fixture/agent"));
    assert!(!entries.iter().any(|(_, value)| value == "wrong-route"));
}

impl Matrix {
    pub(super) async fn codex(&self) {
        let clock = clock();
        let default = self.f.default_homes().codex;
        let homes =
            codex::CodexHomeManager::for_router_root(&self.f.root, default.clone()).unwrap();
        let adapter = codex::CodexAccountAdapter::new(
            homes.clone(),
            codex::UnixSocketCodexConnector::new(clock.clone(), BACKOFF),
            clock.clone(),
            self.f.root.join("unused"),
            false,
            BACKOFF,
        );
        self.check_policy(&adapter).await;
        // Synthetic file contents establish preservation only. No login RPC runs here.
        for (method, auth) in [
            (
                Auth::OAuth,
                serde_json::json!({"tokens":{"access_token": CANARY}}),
            ),
            (Auth::ApiKey, serde_json::json!({"OPENAI_API_KEY": CANARY})),
        ] {
            let profile = self.profile(method);
            let id = profile.profile_id;
            let home = homes.prepare_profile_home(&profile).unwrap();
            let mut owner = codex::AppServerLifecycleOwner::new(clock.clone(), BACKOFF);
            let auth_file = home.root_dir.join("auth.json");
            let bytes = serde_json::to_vec(&auth).unwrap();
            fs::write(&auth_file, &bytes).unwrap();
            fs::set_permissions(&auth_file, fs::Permissions::from_mode(0o600)).unwrap();
            let mut expected_epoch = first_epoch();
            for mode in self.modes() {
                let refreshed = expect_instruction_refresh(&default, &home.root_dir, "AGENTS.md");
                let epoch = owner.start_door(&home).unwrap();
                assert_eq!(epoch, expected_epoch);
                let spec = self.owner_launch(&adapter, &profile, epoch, &mode).await;
                refreshed();
                assert_eq!(fs::read(&auth_file).unwrap(), bytes);
                assert!(!format!("{spec:?}").contains(CANARY));
                assert_eq!(spec.door_epoch, epoch);
                assert_eq!(spec.codex_home, home.root_dir);
                assert!(
                    spec.environment
                        .iter()
                        .any(|(key, value)| key == "CODEX_HOME"
                            && value == home.root_dir.as_os_str())
                );
                for forbidden in [
                    "OPENAI_API_KEY",
                    "OPENAI_BASE_URL",
                    "CODEX_API_KEY",
                    "CODEX_ACCESS_TOKEN",
                    "CODEX_AUTHAPI_BASE_URL",
                    "CODEX_ROUTER_TOKEN",
                    "CODEX_SQLITE_HOME",
                ] {
                    assert!(!spec.environment.iter().any(|(key, _)| key == forbidden));
                }
                assert!(
                    spec.arguments
                        .iter()
                        .any(|arg| arg == r#"cli_auth_credentials_store="file""#)
                );
                assert_eq!(spec.mode, mode);
                owner.mark_ready(id, epoch).unwrap();
                owner.begin_load(&self.session, id, epoch).unwrap();
                owner.confirm_load(&self.session, id, epoch).unwrap();
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .unwrap();
                owner.on_door_crashed(id, epoch).unwrap();
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                expected_epoch = epoch.next().unwrap();
                clock.advance(BACKOFF).unwrap();
            }
        }
    }

    pub(super) async fn claude(&self) {
        let clock = clock();
        let default = self.f.default_homes().claude;
        let cli = claude::NativeClaudeCli::new(
            self.f.root.join("unused"),
            clock.clone(),
            BACKOFF,
            vec![],
        );
        let adapter = claude::ClaudeAccountAdapter::for_router_root(
            &self.f.root,
            default.clone(),
            cli,
            self.custody.clone(),
            self.custody.store_id(),
            clock.clone(),
        )
        .unwrap();
        self.check_policy(&adapter).await;
        let ambient = ambient(&[
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
            "CLAUDE_CONFIG_DIR",
        ]);
        for method in [Auth::OAuth, Auth::ApiKey, Auth::SetupToken] {
            let profile = self.profile(method);
            let id = profile.profile_id;
            let token = HarnessToken::copy_from(CANARY).unwrap();
            match method {
                Auth::OAuth => {}
                Auth::ApiKey => adapter.seal_api_key(&profile, &token).await.unwrap(),
                Auth::SetupToken => adapter.seal_setup_token(&profile, &token).await.unwrap(),
            }
            let home = adapter.prepare_door(&profile).await.unwrap();
            let mut owner = claude::ClaudeDoorLifecycleOwner::new(clock.clone(), BACKOFF);
            let mut expected_epoch = first_epoch();
            for mode in self.modes() {
                let refreshed = expect_instruction_refresh(&default, &home.config_dir, "CLAUDE.md");
                let epoch = owner.start_door(&home).unwrap();
                assert_eq!(epoch, expected_epoch);
                let spec = self.owner_launch(&adapter, &profile, epoch, &mode).await;
                refreshed();
                assert_eq!(spec.mode, mode);
                assert_eq!(spec.auth_method, method);
                assert!(!format!("{spec:?}").contains(CANARY));
                let env = spec.launch_environment(&[], &[], &ambient).unwrap();
                check_inheritance(&env);
                assert_eq!(
                    env_value(&env, "CLAUDE_CONFIG_DIR"),
                    home.config_dir.to_str()
                );
                assert_eq!(
                    env_value(&env, "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST"),
                    (method != Auth::OAuth).then_some("1")
                );
                assert_eq!(
                    env_value(&env, "CLAUDE_CODE_OAUTH_TOKEN"),
                    (method == Auth::SetupToken).then_some(CANARY)
                );
                assert_eq!(
                    env_value(&env, "ANTHROPIC_API_KEY"),
                    (method == Auth::ApiKey).then_some(CANARY)
                );
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                let handle = owner.mark_ready(id, epoch).unwrap();
                owner.begin_load(&self.session, id, epoch).unwrap();
                owner.confirm_load(&self.session, id, epoch).unwrap();
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .unwrap();
                owner.on_door_crashed(id, epoch).unwrap();
                assert!(!handle.is_alive());
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                expected_epoch = epoch.next().unwrap();
                clock.advance(BACKOFF).unwrap();
            }
        }
    }

    pub(super) async fn antigravity(&self) {
        let clock = clock();
        let port = Arc::new(ClockPort(clock.clone()));
        let default = self.f.default_homes().gemini;
        let cli = agy::NativeAntigravityCli::new(
            self.f.root.join("unused"),
            port.clone(),
            BACKOFF,
            vec![],
        );
        let adapter = agy::AntigravityAccountAdapter::for_router_root(
            &self.f.root,
            default.clone(),
            cli,
            self.custody.clone(),
            self.custody.store_id(),
            port.clone(),
        )
        .unwrap();
        self.check_policy(&adapter).await;
        let ambient = ambient(&[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_GEMINI_BASE_URL",
            "GEMINI_HOME",
            "GOOGLE_GENAI_USE_VERTEXAI",
        ]);
        for method in [Auth::OAuth, Auth::ApiKey] {
            let profile = self.profile(method);
            let id = profile.profile_id;
            if method == Auth::ApiKey {
                adapter
                    .seal_gemini_api_key(&profile, &HarnessToken::copy_from(CANARY).unwrap())
                    .await
                    .unwrap();
            }
            let home = adapter.prepare_door(&profile).await.unwrap();
            let mut owner = agy::AntigravityDoorLifecycleOwner::new(port.clone(), BACKOFF);
            let mut expected_epoch = first_epoch();
            for mode in self.modes() {
                let refreshed = expect_instruction_refresh(&default, &home.gemini_dir, "GEMINI.md");
                let epoch = owner.begin_door_start(&home).unwrap();
                assert_eq!(epoch, expected_epoch);
                let spec = self.owner_launch(&adapter, &profile, epoch, &mode).await;
                refreshed();
                assert_eq!(spec.mode, mode);
                assert!(!format!("{spec:?}").contains(CANARY));
                let env = spec.launch_environment(&[], &ambient).unwrap();
                check_inheritance(&env);
                assert_eq!(
                    env_value(&env, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
                    (method == Auth::OAuth).then_some("1")
                );
                assert!(env_value(&env, "GEMINI_API_KEY").is_none());
                assert!(env_value(&env, "GOOGLE_API_KEY").is_none());
                assert!(!env.iter().any(|(_, value)| value == CANARY));
                let params = spec
                    .acp_authenticate_params()
                    .map(|params| serde_json::to_value(params).unwrap());
                assert_eq!(
                    params,
                    (method == Auth::ApiKey).then(|| serde_json::json!({
                        "methodId":"gemini-api-key", "_meta": {"apiKey":CANARY}
                    }))
                );
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                let handle = owner.confirm_door_ready(id, epoch).unwrap();
                owner.begin_load(&self.session, id, epoch).unwrap();
                owner.confirm_load(&self.session, id, epoch).unwrap();
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .unwrap();
                owner.on_door_crashed(id, epoch).unwrap();
                assert!(!handle.is_alive());
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                expected_epoch = epoch.next().unwrap();
                clock.advance(BACKOFF).unwrap();
            }
        }
    }
}

// These exercise the deferred adapters directly. Host startup stays on its existing route.
macro_rules! deferred_adapter {
    ($method:ident, $provider:ident, $adapter:ident, $homes:ident, $system:ident, $coordinator:ident, $key:literal) => {
        pub(super) async fn $method(&self) {
            let clock = clock();
            let data_key = CoreDataKeyCustody::new(self.custody.as_ref(), self.custody.store_id())
                .load(DataKeyCreation::MayCreate)
                .unwrap();
            let homes =
                $provider::$homes::new(&self.f.root, self.f.root.parent().unwrap()).unwrap();
            let adapter = $provider::$adapter::new(
                homes.clone(),
                clock.clone(),
                self.f.root.join("unused"),
                $provider::$system,
                self.custody.clone(),
                Arc::new(HarnessTokenSealer::from_key(data_key)),
            )
            .with_requester(self.f.owner.clone());
            self.check_policy(&adapter).await;
            let profile = self.profile(Auth::ApiKey);
            let id = profile.profile_id;
            let other = String::from(key(7)).parse().unwrap();
            let owner = $provider::$coordinator::new(adapter, BACKOFF);
            assert!(
                owner
                    .prepare_session(&profile, &self.f.owner, &self.session, LaunchMode::Create)
                    .await
                    .is_err()
            );
            drop(homes.lock_directory(&profile).await.unwrap());
            assert!(
                owner
                    .validate_prompt_dispatch(&self.session, id, first_epoch())
                    .is_err()
            );
            clock.advance(BACKOFF).unwrap();
            owner
                .adapter()
                .store_personal_api_key(&profile, &HarnessToken::copy_from(CANARY).unwrap())
                .unwrap();
            let session = SessionRef {
                machine_id: self.session.machine_id.clone(),
                session_id: "deferred".parse().unwrap(),
            };
            let mut expected_epoch = first_epoch().next().unwrap();
            for mode in [
                LaunchMode::Create,
                LaunchMode::RestorePinned {
                    session: session.clone(),
                },
            ] {
                assert!(matches!(
                    owner
                        .adapter()
                        .launch_spec(&profile, &other, expected_epoch, mode.clone())
                        .await,
                    Err(AdapterPortError::Unavailable)
                ));
                let spec = owner
                    .prepare_session(&profile, &self.f.owner, &session, mode.clone())
                    .await
                    .unwrap();
                let epoch = spec.door_epoch;
                assert_eq!(epoch, expected_epoch);
                assert_eq!(spec.mode, mode);
                assert_eq!(env_value(spec.environment.entries(), $key), Some(CANARY));
                assert!(env_value(spec.environment.entries(), "CODEX_ROUTER_TOKEN").is_none());
                assert!(!format!("{spec:?}").contains(CANARY));
                assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
                owner.confirm_session_ready(&session, &spec).unwrap();
                owner.validate_prompt_dispatch(&session, id, epoch).unwrap();
                owner.on_door_crashed(id, epoch).unwrap();
                assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
                expected_epoch = epoch.next().unwrap();
                clock.advance(BACKOFF).unwrap();
            }
        }
    };
}

impl Matrix {
    deferred_adapter!(
        grok,
        grok,
        GrokAccountAdapter,
        GrokProfileHomeManager,
        SystemGrokCliPort,
        GrokSessionCoordinator,
        "XAI_API_KEY"
    );
    deferred_adapter!(
        cursor,
        cursor,
        CursorAccountAdapter,
        CursorProfileHomeManager,
        SystemCursorCliPort,
        CursorSessionCoordinator,
        "CURSOR_API_KEY"
    );
}
