use super::*;
use sqlx::Connection;
use std::fs;
use switchboard_session_calls::session_account::AccountSwitchPhase;

struct Rig {
    _root: tempfile::TempDir,
    service: SessionCommandService,
    provider: Arc<ProviderFixture>,
    owner: VerifiedReadPrincipal,
    address: SessionReadAddress,
    profiles: [String; 3],
    stop: CancellationToken,
    writer: tokio::task::JoinHandle<()>,
}

async fn profiles(
    root: &std::path::Path,
    proxy: &AsyncSqliteStateStore,
    clock: &ManualClock,
    scenario: Scenario,
) -> [String; 3] {
    if scenario == Scenario::Proxy {
        for label in ["alpha", "beta", "gamma"] {
            proxy
                .upsert_account(
                    &AccountRecord::new(
                        Provider::Claude,
                        AccountId::new(label).expect("account"),
                        label,
                        AccountStatus::Enabled,
                    )
                    .with_active_credential_generation(1),
                )
                .await
                .expect("insert");
        }
        proxy
            .force_rebind_session_account_affinity(
                Provider::Claude,
                CHAT,
                &AccountId::new("alpha").expect("source"),
                1,
            )
            .await
            .expect("pin")
            .expect("source");
        return ["alpha".into(), "beta".into(), "gamma".into()];
    }
    let mut ids = Vec::new();
    for label in ["alpha", "beta", "gamma"] {
        let now = clock.utc_now();
        let account = AntigravityAccountId::new(now).expect("profile");
        let home = root.join(format!("antigravity-accounts/{}/home", account.uuid()));
        let data = home.join(".gemini/antigravity-cli");
        for part in ["brain", "annotations", "conversations"] {
            fs::create_dir_all(data.join(part)).expect("profile");
        }
        if label == "alpha" {
            sqlx::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(data.join(format!("conversations/{CHAT}.db")))
                    .create_if_missing(true),
            )
            .await
            .expect("chat")
            .close()
            .await
            .expect("close");
        }
        proxy
            .register_antigravity_account(
                account,
                &AntigravityAccountLabel::parse(label).expect("label"),
                &AntigravityProfileHome::parse(&home).expect("home"),
                &EnrolledPrincipal::from_status(label).expect("principal"),
                now,
            )
            .await
            .expect("register");
        ids.push(account.uuid().to_string());
    }
    ids.try_into().expect("three profiles")
}

impl Rig {
    async fn open(scenario: Scenario) -> Self {
        let folder = tempfile::tempdir().expect("folder");
        let root = folder.path().canonicalize().expect("root");
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp(1_800_000_000, 0).expect("epoch"),
        ));
        let proxy =
            AsyncSqliteStateStore::open(&codex_router_state::provider_proxy_database_path(&root))
                .await
                .expect("proxy");
        let profiles = profiles(&root, &proxy, &clock, scenario).await;
        let endpoint = if scenario == Scenario::Proxy {
            "claude-local"
        } else {
            "antigravity-local"
        };
        let key = SessionLogKey::for_hub_session(CHAT, endpoint, CHAT);
        let (writer, task) = SessionLogWriter::open(
            &root.join("log.sqlite"),
            clock.clone(),
            RecordingBudget::default(),
        )
        .await
        .expect("log");
        writer.run_startup_recovery().await.expect("recovery");
        let stop = CancellationToken::new();
        let running = tokio::spawn(task.run(stop.clone()));
        writer
            .ensure_session(&SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            })
            .await
            .expect("session");
        let store = Arc::new(Mutex::new(SwitchStore {
            pin: (scenario != Scenario::Proxy).then(|| profiles[0].parse().expect("pin")),
            ..Default::default()
        }));
        let provider = Arc::new(ProviderFixture {
            key,
            scenario,
            interrupt_result: Mutex::default(),
            closing: CancellationToken::new(),
            release: CancellationToken::new(),
            store: store.clone(),
            proxy,
            starts: Mutex::default(),
            live: Mutex::new(AgentLiveState {
                loaded: true,
                turn: AgentTurn::Running(original()),
                last_ended: None,
                turn_stalled_on_quota: false,
                capabilities: Some(AgentCapabilities::default()),
            }),
        });
        let address = SessionReadAddress {
            machine_id: CHAT.parse().expect("machine"),
            session_id: CHAT.parse().expect("session"),
            attachment_generation: AttachmentGeneration::INITIAL,
        };
        let service = SessionCommandService::with_shutdown(
            CommandServiceParts {
                writer,
                directory: provider.clone(),
                gate: Arc::new(RevocationGate::new(clock.clone())),
                agent: provider.clone(),
                central: provider.clone(),
                clock,
                machine_id: address.machine_id.clone(),
                router_run_id: CHAT.parse().expect("run"),
                limits: CommandLimits::default(),
                steps: Arc::new(NoCommandSteps),
            },
            stop.clone(),
        );
        AccountSwitchRuntime::new(root.clone(), root, true, store).install(&service);
        Self {
            _root: folder,
            service,
            provider,
            owner: local_owner_reader(CHAT.parse().expect("owner")).expect("reader"),
            address,
            profiles,
            stop,
            writer: running,
        }
    }
    async fn close(self) {
        self.service.stop_forks().await;
        self.stop.cancel();
        self.writer.await.expect("writer");
    }
    async fn command(&self, n: u32, action: CommandAction) -> CommandEnding {
        let reply = self
            .service
            .submit_command(
                &self.owner,
                CommandRequest {
                    address: self.address.clone(),
                    read_version: ReadContractVersion::V3,
                    request_id: request(n),
                    side_lease_id: None,
                    display_alias: None,
                    sender_sequence: None,
                    expires_at_ms: u64::MAX,
                    action,
                },
            )
            .await;
        let CommandResponse::Answered { ending, .. } = reply else {
            panic!("command {reply:?}")
        };
        ending
    }
    async fn queue(&self, n: u32) {
        let reply = self
            .command(
                n,
                CommandAction::QueuePrompt {
                    parts: vec![PromptPart::Text {
                        text: format!("queued {n}"),
                    }],
                    settings: PromptSettings::unchanged(),
                },
            )
            .await;
        assert!(matches!(reply, CommandEnding::Queued { .. }), "{reply:?}");
    }
    async fn pick(&self, n: u32, target: &str, timing: Timing) -> Outcome {
        let answer = self
            .service
            .switch_account(
                &self.owner,
                SessionAccountSwitchRequest {
                    address: self.address.clone(),
                    read_version: ReadContractVersion::V3,
                    request_id: request(n).to_string(),
                    target_profile_id: Some(target.into()),
                    timing,
                },
            )
            .await;
        let ClientReply::Answer(outcome) = answer.reply() else {
            panic!("switch {:?}", answer.reply())
        };
        outcome.clone()
    }
    async fn finish(&self, ending: TurnEnding) {
        let turn = {
            let mut live = self.provider.live.lock().await;
            let turn = live.running_turn().expect("running").clone();
            live.last_ended = Some((turn.clone(), ending));
            live.turn = AgentTurn::Idle;
            turn
        };
        self.service.turn_ended(&self.provider.key, &turn).await;
    }
    async fn paused(&self) {
        let waiting = self
            .service
            .core
            .writer
            .waiting_prompts(&self.provider.key)
            .await
            .expect("queue");
        assert_eq!(waiting.entries.len(), 1);
        assert_eq!(waiting.entries[0].state, WaitingState::Paused);
        assert!(self.provider.starts.lock().await.is_empty());
    }
}

const CANCEL: Timing = Timing::CancelActiveTurnAndContinue;
#[tokio::test]
async fn concurrent_picks_reply_before_backup_and_refusal_survives_settlement() {
    let rig = Rig::open(Scenario::Move).await;
    let [_, b, c] = &rig.profiles;
    rig.provider.release.cancel();
    let held = rig
        .service
        .hold_account_backup_for_test()
        .await
        .expect("barrier");
    let first = rig.pick(10, b, CANCEL);
    let refused = Outcome::Refused {
        code: Code::SwitchAlreadyInProgress,
    };
    let probes = async {
        let current = loop {
            if let State::BackingUp(r) = &rig.provider.store.lock().await.state {
                break r.clone();
            }
            tokio::task::yield_now().await;
        };
        for _ in 0..2 {
            assert_eq!(rig.pick(11, c, CANCEL).await, refused);
        }
        assert_eq!(
            rig.pick(10, b, CANCEL).await,
            Outcome::Accepted {
                switch_id: current.switch_id.to_string(),
                phase: AccountSwitchPhase::BackingUp,
                warnings: current.warnings.clone()
            }
        );
        for (profile, timing) in [(c, CANCEL), (b, Timing::AtTurnEnd)] {
            assert_eq!(
                rig.pick(10, profile, timing).await,
                Outcome::Refused {
                    code: Code::RequestIdConflict
                }
            );
        }
        assert_eq!(
            rig.provider.store.lock().await.state,
            State::BackingUp(current)
        );
        drop(held);
    };
    let result = {
        tokio::pin!(first);
        tokio::select! {biased; ()=probes=>{}, early=&mut first=>panic!("early {early:?}")}
        first.await
    };
    assert!(matches!(result, Outcome::Switched { .. }), "{result:?}");
    assert_eq!(rig.pick(11, c, CANCEL).await, refused);
    assert_eq!(
        rig.provider.store.lock().await.pin,
        Some(b.parse().expect("B"))
    );
    rig.close().await;
}
#[tokio::test]
async fn proxy_cancel_waits_for_late_callback_then_dispatches_in_order_on_b() {
    let rig = Rig::open(Scenario::Proxy).await;
    rig.queue(21).await;
    rig.queue(22).await;
    assert!(matches!(
        rig.pick(10, "beta", CANCEL).await,
        Outcome::Switched { .. }
    ));
    assert!(rig.provider.starts.lock().await.is_empty());
    rig.finish(TurnEnding::Cancelled).await;
    assert_eq!(
        *rig.provider.starts.lock().await,
        [(request(21).to_string(), "beta".into())]
    );
    rig.finish(TurnEnding::Finished).await;
    assert_eq!(
        *rig.provider.starts.lock().await,
        [
            (request(21).to_string(), "beta".into()),
            (request(22).to_string(), "beta".into())
        ]
    );
    rig.close().await;
}
#[tokio::test]
async fn antigravity_cancel_releases_on_settled_profile_with_or_without_callback() {
    for scenario in [Scenario::Move, Scenario::Rollback, Scenario::Locked] {
        for callback in [true, false] {
            let rig = Rig::open(scenario).await;
            let [a, b, _] = &rig.profiles;
            rig.queue(21).await;
            let during = async {
                rig.provider.closing.cancelled().await;
                assert!(matches!(
                    rig.provider.store.lock().await.state,
                    State::QuiescingSource(_)
                ));
                if callback {
                    rig.finish(TurnEnding::Cancelled).await;
                }
                assert!(rig.provider.starts.lock().await.is_empty());
                rig.provider.release.cancel();
            };
            let (result, ()) = tokio::join!(rig.pick(10, b, CANCEL), during);
            assert!(
                matches!(
                    (scenario, &result),
                    (Scenario::Move, Outcome::Switched { .. })
                        | (Scenario::Rollback, Outcome::RolledBack { .. })
                        | (Scenario::Locked, Outcome::WaitingForLock { .. })
                ),
                "{result:?}"
            );
            let expected = if scenario == Scenario::Move { b } else { a };
            assert_eq!(
                *rig.provider.starts.lock().await,
                [(request(21).to_string(), expected.clone())]
            );
            rig.close().await;
        }
    }
}
#[tokio::test]
async fn explicit_stop_and_previously_paused_entries_are_not_resumed() {
    for settled in [true, false] {
        let rig = Rig::open(Scenario::Proxy).await;
        rig.queue(21).await;
        assert!(matches!(
            rig.command(
                22,
                CommandAction::InterruptTurn {
                    target_turn_id: original()
                }
            )
            .await,
            CommandEnding::StopRequested { .. }
        ));
        if settled {
            rig.finish(TurnEnding::Cancelled).await;
            rig.paused().await;
        }
        assert!(matches!(
            rig.pick(10, "beta", CANCEL).await,
            Outcome::Switched { .. }
        ));
        if !settled {
            rig.finish(TurnEnding::Cancelled).await;
        }
        rig.paused().await;
        rig.close().await;
    }
}

#[tokio::test]
async fn user_stop_during_source_close_overrides_automatic_release() {
    let rig = Rig::open(Scenario::Move).await;
    rig.queue(21).await;
    let stop = async {
        rig.provider.closing.cancelled().await;
        let ending = rig
            .command(
                22,
                CommandAction::InterruptTurn {
                    target_turn_id: original(),
                },
            )
            .await;
        assert!(
            matches!(ending, CommandEnding::StopRequested { .. }),
            "{ending:?}"
        );
        rig.finish(TurnEnding::Cancelled).await;
        rig.provider.release.cancel();
    };
    let (result, ()) = tokio::join!(rig.pick(10, &rig.profiles[1], CANCEL), stop);
    assert!(matches!(result, Outcome::Switched { .. }), "{result:?}");
    rig.paused().await;
    rig.close().await;
}

#[tokio::test]
async fn refused_interrupt_withdraws_only_the_switch_fence() {
    for outcome in [StopOutcome::Lost, StopOutcome::Unsupported] {
        let rig = Rig::open(Scenario::Proxy).await;
        *rig.provider.interrupt_result.lock().await = Some(outcome);
        rig.queue(21).await;
        assert_eq!(
            rig.pick(10, "beta", CANCEL).await,
            Outcome::Refused {
                code: Code::AffinityRebindFailed
            }
        );
        let owner = rig.service.core.owner(&rig.provider.key);
        let state = owner.lock().await;
        assert!(state.gate.stop_fence.is_none());
        assert!(matches!(
            state.gate.after_stop,
            crate::command_core::AfterStop::Pause
        ));
        drop(state);
        rig.finish(TurnEnding::Finished).await;
        assert_eq!(
            *rig.provider.starts.lock().await,
            [(request(21).to_string(), "alpha".into())]
        );
        rig.close().await;
    }
}

#[tokio::test]
async fn already_ended_turn_needs_no_callback_to_release_the_queue() {
    let rig = Rig::open(Scenario::Proxy).await;
    *rig.provider.interrupt_result.lock().await = Some(StopOutcome::TurnAlreadyEnded);
    rig.queue(21).await;
    assert!(matches!(
        rig.pick(10, "beta", CANCEL).await,
        Outcome::Switched { .. }
    ));
    assert_eq!(
        *rig.provider.starts.lock().await,
        [(request(21).to_string(), "beta".into())]
    );
    rig.close().await;
}

#[tokio::test]
async fn lag_recheck_waits_for_the_watched_turn_then_switches_and_releases() {
    let rig = Rig::open(Scenario::Proxy).await;
    let key = &rig.provider.key;
    let mut changes = rig
        .service
        .core
        .writer
        .subscribe_live(key)
        .expect("live subscription")
        .changes;
    assert!(matches!(
        rig.pick(10, "beta", Timing::AtTurnEnd).await,
        Outcome::Accepted {
            phase: AccountSwitchPhase::PendingAtTurnEnd,
            ..
        }
    ));
    rig.queue(21).await;
    rig.service.recheck_pending_switch_after_lag(key).await;
    assert!(matches!(
        rig.provider.store.lock().await.state,
        State::PendingAtTurnEnd(_)
    ));
    assert!(rig.provider.starts.lock().await.is_empty());
    {
        let mut live = rig.provider.live.lock().await;
        live.turn = AgentTurn::Idle;
        live.last_ended = Some((original(), TurnEnding::Finished));
    }
    // Overflow a single-entry subscription with real non-terminal log entries.
    // The watcher must recover from Lagged without seeing any TurnEnded record.
    let (tx, mut rx) = tokio::sync::broadcast::channel(1);
    tx.send(changes.recv().await.expect("switch event"))
        .expect("receiver");
    tx.send(changes.recv().await.expect("queue event"))
        .expect("receiver");
    drop(tx);
    rig.service.observe_turn_ends(key, &mut rx, &rig.stop).await;
    assert!(matches!(
        rig.pick(10, "beta", Timing::AtTurnEnd).await,
        Outcome::Switched { .. }
    ));
    assert_eq!(
        *rig.provider.starts.lock().await,
        [(request(21).to_string(), "beta".into())]
    );
    rig.close().await;
}
