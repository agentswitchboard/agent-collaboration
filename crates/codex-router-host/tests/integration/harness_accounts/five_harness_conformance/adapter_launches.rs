//! Real Switchboard adapters and their lifecycle owners. Each case starts at 100 ms.
use super::*;
use antigravity_account_adapter as agy;
use claude_account_adapter as claude;
use codex_account_adapter as codex;
use cursor_account_adapter as cursor;
use grok_account_adapter as grok;
use router_clock::ClockNow as _;
use router_clock::RuntimeClock;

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

impl Matrix {
    fn modes(&self) -> [LaunchMode; 2] {
        [
            LaunchMode::Create,
            LaunchMode::RestorePinned {
                session: self.session.clone(),
            },
        ]
    }

    pub(super) async fn codex(
        &self,
        input: VaultInput,
        clock: Arc<ManualClock>,
        delay: u64,
    ) -> Result<(), Refusal> {
        use codex::CodexAdapterError as Error;
        let delivery = input.delivery;
        let expires = input.expires;
        let dir = tempfile::tempdir_in(".").unwrap();
        let root = PathBuf::from(dir.path().file_name().unwrap());
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let homes = codex::CodexHomeManager::new(root.clone(), root.join(".codex"), vec![]);
        let adapter = codex::CodexAccountAdapter::new(
            homes.clone(),
            codex::UnixSocketCodexConnector::new(clock.clone(), BACKOFF),
            clock.clone(),
            root.join("unused"),
            false,
            BACKOFF,
        );
        let adapter = if matches!(delivery, Delivery::Held) {
            self.check_policy(&adapter);
            for mode in self.modes() {
                let [(default, owner), (personal, foreign)] = self.personal_cases();
                assert!(matches!(
                    adapter
                        .launch_spec_for_requester(&default, &owner, first_epoch(), mode.clone())
                        .await,
                    Err(Error::DefaultHomeProtected)
                ));
                assert!(matches!(
                    adapter
                        .launch_spec_for_requester(&personal, &foreign, first_epoch(), mode.clone())
                        .await,
                    Err(Error::PersonalCrossPersonForbidden)
                ));
                assert!(matches!(
                    adapter
                        .launch_spec(&personal, first_epoch(), mode.clone())
                        .await,
                    Err(AdapterPortError::NotSupported)
                ));
                assert!(matches!(
                    adapter
                        .launch_spec(&self.profile, first_epoch(), mode)
                        .await,
                    Err(AdapterPortError::Unavailable)
                ));
            }
            adapter
        } else {
            adapter.with_custody(Arc::new(input))
        };
        let mut owner = codex::AppServerLifecycleOwner::new(clock.clone(), BACKOFF);
        let id = self.profile.profile_id;
        let mut expected_epoch = first_epoch();
        for mode in self.modes() {
            let spec = adapter
                .launch_spec_for_requester(
                    &self.profile,
                    &self.f.owner,
                    expected_epoch,
                    mode.clone(),
                )
                .await
                .map_err(|e| {
                    if matches!(e, Error::HeldVaultSeamUnavailable) {
                        Refusal::Held
                    } else if matches!(e, Error::InvalidCommercialDelivery) {
                        Refusal::Invalid
                    } else {
                        assert!(
                            matches!(e, Error::CommercialLeaseExpired),
                            "unexpected Codex refusal {e:?}"
                        );
                        Refusal::LaunchExpired
                    }
                })?;
            let home = homes.prepare_profile_home(&self.profile).unwrap();
            let epoch = owner.bind_probed_door(&home).unwrap();
            assert_eq!(spec.door_epoch, epoch);
            self.check_environment(
                delivery,
                &format!("{spec:?}"),
                spec.environment
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.to_str().unwrap().to_owned(),
                            v.to_str().unwrap().to_owned(),
                        )
                    })
                    .collect(),
                vec![
                    ("CODEX_HOME".into(), home.root_dir.display().to_string()),
                    (
                        "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED".into(),
                        "1".into(),
                    ),
                ],
            );
            clock.advance(Duration::from_millis(delay)).unwrap();
            let confirmed = owner.bind_session_launch(&self.session, id, spec);
            if matches!(confirmed, Err(Error::CommercialLeaseExpired)) {
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                return Err(Refusal::ConfirmationExpired);
            }
            assert_eq!(confirmed.unwrap().mode, mode);
            owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .unwrap();
            if expires != 1000 || mode != LaunchMode::Create {
                break;
            }
            owner.on_door_crashed(id, epoch).unwrap();
            expected_epoch = epoch.next().unwrap();
            assert!(
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .is_err()
            );
            clock.advance(BACKOFF).unwrap();
        }
        Ok(())
    }
}

impl Matrix {
    pub(super) async fn claude(
        &self,
        input: VaultInput,
        clock: Arc<ManualClock>,
        delay: u64,
    ) -> Result<(), Refusal> {
        use claude::ClaudeAdapterError as Error;
        let delivery = input.delivery;
        let expires = input.expires;
        let cli = claude::NativeClaudeCli::new(
            self.f.root.join("unused"),
            clock.clone(),
            BACKOFF,
            vec![],
        );
        let adapter = claude::ClaudeAccountAdapter::for_router_root(
            &self.f.root,
            self.f.default_homes().claude,
            cli,
            self.custody.clone(),
            self.custody.store_id(),
            input,
            clock.clone(),
        )
        .unwrap();
        if matches!(delivery, Delivery::Held) {
            self.check_policy(&adapter);
            for mode in self.modes() {
                let [(default, owner), (personal, foreign)] = self.personal_cases();
                assert!(matches!(
                    adapter
                        .launch_spec_for_requester(&default, &owner, first_epoch(), mode.clone())
                        .await,
                    Err(Error::DefaultHomeProtected)
                ));
                assert!(matches!(
                    adapter
                        .launch_spec_for_requester(&personal, &foreign, first_epoch(), mode)
                        .await,
                    Err(Error::CrossPersonForbidden)
                ));
            }
        }
        let mut owner = claude::ClaudeDoorLifecycleOwner::new(clock.clone(), BACKOFF);
        let id = self.profile.profile_id;
        let mut epoch = first_epoch();
        for mode in self.modes() {
            let spec = adapter
                .launch_spec_for_requester(&self.profile, &self.f.owner, epoch, mode.clone())
                .await
                .map_err(|e| {
                    if matches!(e, Error::VaultSeamUnavailable) {
                        Refusal::Held
                    } else if matches!(e, Error::InvalidLeaseVariable) {
                        Refusal::Invalid
                    } else {
                        assert!(
                            matches!(e, Error::CommercialLeaseExpired),
                            "unexpected Claude refusal {e:?}"
                        );
                        Refusal::LaunchExpired
                    }
                })?;
            let home = adapter.prepare_door(&self.profile).await.unwrap();
            assert_eq!(
                owner
                    .prepare_session_door(&home, &self.session, &mode)
                    .unwrap(),
                epoch
            );
            self.check_environment(
                delivery,
                &format!("{spec:?}"),
                spec.launch_environment(&[], &[], &[]).unwrap(),
                vec![(
                    "CLAUDE_CONFIG_DIR".into(),
                    home.config_dir.display().to_string(),
                )],
            );
            assert_eq!(spec.mode, mode);
            clock.advance(Duration::from_millis(delay)).unwrap();
            let confirmed = owner.confirm_door_ready(&self.session, &spec);
            if matches!(confirmed, Err(Error::CommercialLeaseExpired)) {
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                return Err(Refusal::ConfirmationExpired);
            }
            let handle = confirmed.unwrap();
            owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .unwrap();
            if expires != 1000 || mode != LaunchMode::Create {
                break;
            }
            owner.on_door_crashed(id, epoch).unwrap();
            assert!(!handle.is_alive());
            assert!(
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .is_err()
            );
            epoch = epoch.next().unwrap();
            clock.advance(BACKOFF).unwrap();
        }
        Ok(())
    }

    pub(super) async fn antigravity(
        &self,
        input: VaultInput,
        clock: Arc<ManualClock>,
        delay: u64,
    ) -> Result<(), Refusal> {
        use agy::AntigravityAdapterError as Error;
        let delivery = input.delivery;
        let expires = input.expires;
        let port = Arc::new(ClockPort(clock.clone()));
        let cli = agy::NativeAntigravityCli::new(
            self.f.root.join("unused"),
            port.clone(),
            BACKOFF,
            vec![],
        );
        let adapter = agy::AntigravityAccountAdapter::for_router_root(
            &self.f.root,
            self.f.default_homes().gemini,
            cli,
            self.custody.clone(),
            self.custody.store_id(),
            input,
            port.clone(),
        )
        .unwrap();
        if matches!(delivery, Delivery::Held) {
            self.check_policy(&adapter);
            for mode in self.modes() {
                let [(default, owner), (personal, foreign)] = self.personal_cases();
                assert!(matches!(
                    adapter
                        .launch_spec_for_requester(&default, &owner, first_epoch(), mode.clone())
                        .await,
                    Err(Error::DefaultHomeProtected)
                ));
                assert!(matches!(
                    adapter
                        .launch_spec_for_requester(&personal, &foreign, first_epoch(), mode)
                        .await,
                    Err(Error::PersonalCrossPersonForbidden)
                ));
            }
        }
        let mut owner = agy::AntigravityDoorLifecycleOwner::new(port, BACKOFF);
        let id = self.profile.profile_id;
        let mut epoch = first_epoch();
        for mode in self.modes() {
            let spec = adapter
                .launch_spec_for_requester(&self.profile, &self.f.owner, epoch, mode.clone())
                .await
                .map_err(|e| {
                    if matches!(e, Error::VaultSeamUnavailable) {
                        Refusal::Held
                    } else if matches!(e, Error::InvalidLeaseVariable) {
                        Refusal::Invalid
                    } else {
                        assert!(
                            matches!(e, Error::CommercialLeaseExpired),
                            "unexpected Antigravity refusal {e:?}"
                        );
                        Refusal::LaunchExpired
                    }
                })?;
            let home = adapter.prepare_door(&self.profile).await.unwrap();
            assert_eq!(
                owner
                    .prepare_session_door(&home, &self.session, &mode)
                    .unwrap(),
                epoch
            );
            self.check_environment(
                delivery,
                &format!("{spec:?}"),
                spec.launch_environment(&[], &[]).unwrap(),
                vec![
                    ("HOME".into(), home.home.display().to_string()),
                    ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
                ],
            );
            assert_eq!(spec.mode, mode);
            clock.advance(Duration::from_millis(delay)).unwrap();
            let confirmed = owner.confirm_session(&self.session, &spec);
            if matches!(confirmed, Err(Error::CommercialLeaseExpired)) {
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                return Err(Refusal::ConfirmationExpired);
            }
            let handle = confirmed.unwrap();
            owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .unwrap();
            if expires != 1000 || mode != LaunchMode::Create {
                break;
            }
            owner.on_door_crashed(id, epoch).unwrap();
            assert!(!handle.is_alive());
            assert!(
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .is_err()
            );
            epoch = epoch.next().unwrap();
            clock.advance(BACKOFF).unwrap();
        }
        Ok(())
    }
}

// Both command-line adapters expose the same typed two-phase interface.
macro_rules! managed_launch {
    ($method:ident,$provider:ident,$adapter:ident,$homes:ident,$system:ident,$coordinator:ident,$error:ident) => {
        pub(super) async fn $method(
            &self,
            input: VaultInput,
            clock: Arc<ManualClock>,
            delay: u64,
        ) -> Result<(), Refusal> {
            use $provider::$error as Error;
            let delivery = input.delivery;
            let expires = input.expires;
            let homes =
                || $provider::$homes::new(&self.f.root, self.f.root.parent().unwrap()).unwrap();
            let adapter = $provider::$adapter::new(
                homes(),
                clock.clone(),
                self.f.root.join("unused"),
                $provider::$system,
                input,
                self.custody.clone(),
                self.sealer.clone(),
            );
            if matches!(delivery, Delivery::Held) {
                self.check_policy(&adapter);
                for mode in self.modes() {
                    for (profile, requester) in self.personal_cases() {
                        assert_eq!(
                            adapter
                                .launch_for(&profile, Some(&requester), first_epoch(), mode.clone())
                                .await
                                .unwrap_err(),
                            Error::OutsideScope
                        );
                    }
                }
            }
            let owner = $provider::$coordinator::new(adapter, BACKOFF);
            let id = self.profile.profile_id;
            for mode in self.modes() {
                let spec = owner
                    .prepare_session(&self.profile, &self.f.owner, &self.session, mode.clone())
                    .await
                    .map_err(|e| {
                        if matches!(e, Error::VaultSeamUnavailable) {
                            assert!(!owner.lifecycle().unwrap().is_epoch_alive(id, first_epoch()));
                            Refusal::Held
                        } else if matches!(e, Error::InvalidDelivery) {
                            Refusal::Invalid
                        } else if matches!(e, Error::LeaseExpired) {
                            Refusal::LaunchExpired
                        } else {
                            panic!("unexpected managed launch refusal {e:?}")
                        }
                    });
                if matches!(spec, Err(Refusal::Held)) {
                    let _lock = homes().lock_directory(&self.profile).await.unwrap();
                    assert!(
                        owner
                            .validate_prompt_dispatch(&self.session, id, first_epoch())
                            .is_err()
                    );
                }
                let spec = spec?;
                let epoch = spec.door_epoch;
                let mut expected = vec![
                    ("HOME".into(), spec.home.root().display().to_string()),
                    (
                        "XDG_CONFIG_HOME".into(),
                        spec.home.xdg_config().display().to_string(),
                    ),
                    (
                        "XDG_DATA_HOME".into(),
                        spec.home.xdg_data().display().to_string(),
                    ),
                    (
                        "PATH".into(),
                        "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin".into(),
                    ),
                    ("LANG".into(), "C".into()),
                    ("LC_ALL".into(), "C".into()),
                ];
                if self.profile.harness == Harness::Cursor {
                    expected.push(("NO_OPEN_BROWSER".into(), "1".into()));
                }
                self.check_environment(
                    delivery,
                    &format!("{spec:?}"),
                    spec.environment.entries().to_vec(),
                    expected,
                );
                assert_eq!(spec.mode, mode);
                clock.advance(Duration::from_millis(delay)).unwrap();
                let confirmed = owner.confirm_session_ready(&self.session, &spec);
                if matches!(confirmed, Err(Error::LeaseExpired)) {
                    assert!(
                        owner
                            .validate_prompt_dispatch(&self.session, id, epoch)
                            .is_err()
                    );
                    return Err(Refusal::ConfirmationExpired);
                }
                confirmed.unwrap();
                owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .unwrap();
                if expires != 1000 || mode != LaunchMode::Create {
                    break;
                }
                owner.on_door_crashed(id, epoch).unwrap();
                assert!(
                    owner
                        .validate_prompt_dispatch(&self.session, id, epoch)
                        .is_err()
                );
                clock.advance(BACKOFF).unwrap();
            }
            Ok(())
        }
    };
}
impl Matrix {
    managed_launch!(
        grok,
        grok,
        GrokAccountAdapter,
        GrokProfileHomeManager,
        SystemGrokCliPort,
        GrokSessionCoordinator,
        GrokAdapterError
    );
    managed_launch!(
        cursor,
        cursor,
        CursorAccountAdapter,
        CursorProfileHomeManager,
        SystemCursorCliPort,
        CursorSessionCoordinator,
        CursorAdapterError
    );
}
