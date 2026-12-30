use super::*;
use MachineOnboardingReply as Answer;
use OnboardingCeremonyStateWire as State;
use collaboration_central_core::storage_secret_scanner::scan_bytes_for_secret_and_ciphertext;

fn status(id: &CeremonyIdWire) -> MachineOnboardingOp {
    MachineOnboardingOp::ReadStatus {
        ceremony_id: id.clone(),
    }
}
fn cancel(ceremony: &CeremonyIdWire) -> MachineOnboardingOp {
    MachineOnboardingOp::Cancel {
        operation_id: parse(json!(id(52))),
        ceremony_id: ceremony.clone(),
    }
}
fn submit(ceremony: &CeremonyIdWire, kem: &[u8], body: &[u8]) -> MachineOnboardingOp {
    parse(
        json!({"operation":"submitEnvelope","operationId":id(51),"ceremonyId":ceremony,"envelope":{"ceremonyId":ceremony,"algorithm":ALGO,"kemCiphertextB64":STANDARD.encode(kem),"nonceB64":STANDARD.encode([4;12]),"aeadCiphertextB64":STANDARD.encode(body)}}),
    )
}
fn state(answer: Answer) -> State {
    let Answer::Status {
        state, challenge, ..
    } = answer
    else {
        panic!("status missing: {answer:?}")
    };
    assert_eq!(challenge.is_some(), state == State::ChallengeReady);
    state
}
fn started(answer: Answer) -> CeremonyIdWire {
    let Answer::Status {
        state: State::PendingChallenge,
        ceremony_id,
        ..
    } = answer
    else {
        panic!("begin failed: {answer:?}")
    };
    ceremony_id
}

#[test]
fn generated_ceremonies_spend_at_most_one_claim_across_reopen() {
    use hegel::generators as gs;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut f = rt.block_on(Fixture::ready());
    let mut reached = ReachTracker::default();
    hegel::Hegel::new(|case| {
        let endpoint = case.draw(gs::integers::<u8>().max_value(6));
        let reopen = case.draw(gs::booleans());
        let token = case.draw(gs::integers::<u32>());
        rt.block_on(async {
            f.clock.set(NOW);
            let before = f.mac.relays.load(Ordering::SeqCst);
            *f.mac.mode.lock().unwrap() = if endpoint == 0 {
                Mode::Disconnect
            } else {
                Mode::Online
            };
            let begun = f.onboard(begin()).await;
            if endpoint == 0 {
                assert_eq!(state(begun), State::MacOffline);
                reached.hit("offline");
            } else {
                let ceremony = started(begun);
                challenge(&f, &ceremony, false).await;
                if reopen {
                    f.central.close().await;
                    f.central = Arc::new(ObjectStorage::new(
                        f.root.path().join("central.sqlite"),
                        Arc::new(central_migrator()),
                    ));
                    f.rt = Fixture::runtime(
                        &f.root,
                        f.mac.clone(),
                        f.clock.clone(),
                        f.central.clone(),
                        f.workspace.clone(),
                    );
                    assert_eq!(
                        state(f.onboard(status(&ceremony)).await),
                        State::ChallengeReady
                    );
                    reached.hit("restart");
                }
                let op = submit(&ceremony, &[42; 1088], &token.to_be_bytes().repeat(8));
                let expected = match endpoint {
                    1 => {
                        assert_eq!(state(f.onboard(cancel(&ceremony)).await), State::Cancelled);
                        reached.hit("cancel");
                        State::Cancelled
                    }
                    2 | 3 => {
                        f.clock.set(NOW + 10000 + i64::from(endpoint - 2));
                        assert_eq!(
                            f.onboard(op.clone()).await,
                            Answer::Refused {
                                reason: MachineOnboardingRefusal::CeremonyExpired {}
                            }
                        );
                        reached.hit(if endpoint == 2 { "expiry" } else { "expiry+1" });
                        State::Expired
                    }
                    4 => {
                        *f.mac.mode.lock().unwrap() = Mode::Lost;
                        assert_eq!(state(f.onboard(op.clone()).await), State::UnknownOutcome);
                        reached.hit("lost");
                        State::UnknownOutcome
                    }
                    _ => {
                        f.clock.set(NOW + 9999);
                        let (a, b) = tokio::join!(f.onboard(op.clone()), f.onboard(op.clone()));
                        let (won, lost) = if matches!(a, Answer::Status { .. }) {
                            (a, b)
                        } else {
                            (b, a)
                        };
                        assert_eq!(state(won), State::EnvelopeRelayed);
                        assert_eq!(
                            lost,
                            Answer::Refused {
                                reason: MachineOnboardingRefusal::CeremonyNotReady {}
                            }
                        );
                        let calls = f.mac.calls.load(Ordering::SeqCst);
                        assert_eq!(state(f.onboard(cancel(&ceremony)).await), State::Cancelled);
                        assert_eq!(f.mac.calls.load(Ordering::SeqCst), calls + 1);
                        assert_eq!(state(f.onboard(status(&ceremony)).await), State::Cancelled);
                        reached.hit("cancel-after-relay");
                        settle(&f, &ceremony).await;
                        reached.hit("expiry-1");
                        State::Completed
                    }
                };
                assert_eq!(state(f.onboard(status(&ceremony)).await), expected);
                assert!(matches!(f.onboard(op).await, Answer::Refused { .. }));
            }
            assert_eq!(
                f.mac.relays.load(Ordering::SeqCst) - before,
                usize::from(endpoint >= 4)
            );
            let pending = f
                .scalar(
                    "SELECT count(*) FROM machine_onboarding_ceremonies
                WHERE state IN ('pending_challenge','challenge_ready','envelope_relayed')
                OR challenge_json IS NOT NULL",
                )
                .await;
            assert_eq!(pending, 0);
            reached.cases += 1;
        });
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reached.check(
        "P19",
        &[
            "cancel",
            "cancel-after-relay",
            "lost",
            "restart",
            "offline",
            "expiry",
            "expiry-1",
            "expiry+1",
        ],
    );
    rt.block_on(f.close());
}
async fn challenge(f: &Fixture, ceremony: &CeremonyIdWire, device: bool) {
    let mut value = json!({"ceremonyId":ceremony,"machineId":id(2),"harness":"codex","kid":key(7).kid,"expiresAtMs":NOW+10000,"mlDsa65SignatureB64":STANDARD.encode(vec![8;3309])});
    if device {
        value["kind"] = json!("signedDeviceCode");
        value["userCode"] = json!("PUBLIC-DEVICE-CODE");
        value["verificationUri"] = json!("https://example.invalid/device");
    } else {
        value["kind"] = json!("sealedMachineHandoff");
        value["algorithm"] = json!(ALGO);
        value["method"] = json!("setupToken");
        value["authorizationUri"] = Value::Null;
        value["ephemeralMlKem768EkB64"] = json!(STANDARD.encode(vec![4; 1184]));
    }
    let report = ReportMachineOnboardingChallenge {
        ceremony_id: ceremony.clone(),
        challenge: parse(value),
    };
    assert_eq!(
        f.machine::<ReportMachineOnboardingChallengeRpc>(report)
            .await,
        ReportMachineOnboardingChallengeReply::Accepted {}
    );
}

#[tokio::test]
async fn browser_sign_in_address_is_validated_before_storage_and_returned_verbatim() {
    let f = Fixture::ready().await;
    let mut request = begin();
    let MachineOnboardingOp::Begin { method, .. } = &mut request else {
        panic!("expected begin");
    };
    *method = OnboardingMethodWire::BrowserCodePaste;
    let ceremony = started(f.onboard(request).await);
    let report = |uri: Option<&str>| ReportMachineOnboardingChallenge {
        ceremony_id: ceremony.clone(),
        challenge: parse(json!({
            "ceremonyId":ceremony, "machineId":id(2), "harness":"codex",
            "kid":key(7).kid, "expiresAtMs":NOW+10000,
            "mlDsa65SignatureB64":STANDARD.encode(vec![8;3309]),
            "kind":"sealedMachineHandoff", "algorithm":ALGO, "method":"browserCodePaste",
            "authorizationUri":uri, "ephemeralMlKem768EkB64":STANDARD.encode(vec![4;1184])
        })),
    };
    for invalid in [
        None,
        Some("https://example.test/#fragment"),
        Some("http://example.test/"),
    ] {
        assert_eq!(
            f.machine::<ReportMachineOnboardingChallengeRpc>(report(invalid))
                .await,
            ReportMachineOnboardingChallengeReply::Refused {
                reason: ReportMachineOnboardingChallengeRefusal::InvalidChallenge {}
            }
        );
        assert_eq!(
            state(f.onboard(status(&ceremony)).await),
            State::PendingChallenge
        );
    }
    let address = "https://Sign-In.example:443/auth?state=%2f&code_challenge=abc";
    let valid = report(Some(address));
    let expected = valid.challenge.clone();
    assert_eq!(
        f.machine::<ReportMachineOnboardingChallengeRpc>(valid)
            .await,
        ReportMachineOnboardingChallengeReply::Accepted {}
    );
    let Answer::Status {
        state: State::ChallengeReady,
        challenge,
        ..
    } = f.onboard(status(&ceremony)).await
    else {
        panic!("expected a challenge");
    };
    assert_eq!(challenge.as_deref(), Some(&expected));
    f.close().await;
}

async fn settle(f: &Fixture, ceremony: &CeremonyIdWire) {
    let report = SettleMachineOnboardingCeremony {
        ceremony_id: ceremony.clone(),
        outcome: OnboardingSettlementWire::Completed {
            profile_id: parse(json!(id(53))),
        },
    };
    assert_eq!(
        f.machine::<SettleMachineOnboardingCeremonyRpc>(report)
            .await,
        SettleMachineOnboardingCeremonyReply::Accepted {}
    );
}

#[tokio::test]
async fn ceremony_refuses_zero_and_caps_the_stored_deadline_at_fifteen_minutes() {
    let f = Fixture::ready().await;
    let request = |seconds| {
        let mut op = begin();
        let MachineOnboardingOp::Begin {
            expires_in_seconds, ..
        } = &mut op
        else {
            panic!()
        };
        *expires_in_seconds = Some(seconds);
        op
    };
    assert_eq!(
        f.onboard(request(0)).await,
        Answer::Refused {
            reason: MachineOnboardingRefusal::CeremonyExpired {}
        }
    );
    let answer = f.onboard(request(86_400)).await;
    let Answer::Status { expires_at_ms, .. } = &answer else {
        panic!("missing status")
    };
    assert_eq!(expires_at_ms.0, NOW + 900_000);
    assert_eq!(
        f.scalar("SELECT expires_at_ms FROM machine_onboarding_ceremonies")
            .await,
        NOW + 900_000
    );
    let ceremony = started(answer);
    assert_eq!(state(f.onboard(cancel(&ceremony)).await), State::Cancelled);
    f.close().await;
}

#[tokio::test]
async fn concurrent_begin_expiry_and_terminal_device_code_erasure() {
    let f = Fixture::ready().await;
    let mut op = begin();
    if let MachineOnboardingOp::Begin { method, .. } = &mut op {
        *method = OnboardingMethodWire::DeviceCode
    }
    let (a, b) = tokio::join!(f.onboard(op.clone()), f.onboard(op));
    let (won, lost) = if matches!(a, Answer::Status { .. }) {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(
        lost,
        Answer::Refused {
            reason: MachineOnboardingRefusal::CeremonyAlreadyActive {}
        }
    );
    let ceremony = started(won);
    challenge(&f, &ceremony, true).await;
    assert_eq!(f.scalar("SELECT count(*) FROM machine_onboarding_ceremonies WHERE challenge_json LIKE '%PUBLIC-DEVICE-CODE%'").await,1);
    f.clock.set(NOW + 9999);
    assert_eq!(
        state(f.onboard(status(&ceremony)).await),
        State::ChallengeReady
    );
    f.clock.set(NOW + 10000);
    let replacement = started(f.onboard(begin()).await);
    assert_ne!(replacement, ceremony);
    assert_eq!(state(f.onboard(status(&ceremony)).await), State::Expired);
    assert_eq!(
        f.scalar(
            "SELECT count(*) FROM machine_onboarding_ceremonies WHERE challenge_json IS NOT NULL"
        )
        .await,
        0
    );
    f.close().await;
}

#[tokio::test]
async fn relay_spends_one_claim_and_leaves_no_ciphertext_in_either_store() {
    let f = Fixture::ready().await;
    assert!(matches!(
        f.extensions(upsert(None)).await,
        WorkspaceExtensionsReply::Bundle { .. }
    ));
    let ceremony = started(f.onboard(begin()).await);
    challenge(&f, &ceremony, false).await;
    // The public ceremony id belongs in storage. No 32-byte window of
    // this independent canary should occur there.
    let mut canary = [0; 32];
    let mut kem = vec![0; 1088];
    let random = aws_lc_rs::rand::SystemRandom::new();
    use aws_lc_rs::rand::SecureRandom;
    random.fill(&mut canary).unwrap();
    let secret = format!("synthetic / secret \"{}\"\n", STANDARD.encode(canary));
    let mut aead = secret.as_bytes().to_vec();
    random.fill(&mut kem).unwrap();
    use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let mut session_key = [0; 32];
    random.fill(&mut session_key).unwrap();
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &session_key).unwrap())
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key([4; 12]),
            Aad::from(ceremony.as_str().as_bytes()),
            &mut aead,
        )
        .unwrap();
    let op = submit(&ceremony, &kem, &aead);
    assert_eq!(state(f.onboard(op.clone()).await), State::EnvelopeRelayed);
    assert_eq!(
        f.onboard(op).await,
        Answer::Refused {
            reason: MachineOnboardingRefusal::CeremonyNotReady {}
        }
    );
    assert_eq!(f.mac.relays.load(Ordering::SeqCst), 1);
    settle(&f, &ceremony).await;
    assert_eq!(state(f.onboard(status(&ceremony)).await), State::Completed);
    for name in ["central", "workspace"] {
        for suffix in ["", "-wal", "-shm"] {
            let file = format!("{name}.sqlite{suffix}");
            let mut bytes = std::fs::read(f.root.path().join(&file)).unwrap();
            assert!(!bytes.is_empty());
            let scan = |data: &[u8]| {
                scan_bytes_for_secret_and_ciphertext(&file, data, secret.as_bytes(), &kem, &aead)
            };
            let hits = scan(&bytes);
            assert!(hits.is_empty(), "{hits:?}");
            let len = bytes.len();
            for planted in [secret.as_bytes(), &kem, &aead] {
                bytes.extend(planted);
                assert!(!scan(&bytes).is_empty());
                bytes.truncate(len);
            }
            eprintln!("P21 {file} bytes={len} hits=0 controls=3");
        }
    }
    f.close().await;
}

#[tokio::test]
async fn policy_requires_owner_and_secret_mutations_also_require_a_fresh_passkey() {
    let f = Fixture::ready().await;
    let ceremony = started(f.onboard(begin()).await);
    challenge(&f, &ceremony, false).await;
    assert!(matches!(
        f.extensions(upsert(None)).await,
        WorkspaceExtensionsReply::Bundle { .. }
    ));
    let mut db = f.db("central").await;
    let mut ws = f.db("workspace").await;
    for (n, method, age, label) in [
        (5, "app", 0, "app"),
        (5, "recoveryCode", 0, "recovery"),
        (
            5,
            "passkey",
            fleet_contracts::PERSON_SECOND_FACTOR_WINDOW_SECONDS + 1,
            "stale",
        ),
        (8, "passkey", 0, "operator"),
        (9, "passkey", 0, "admin"),
        (10, "passkey", 0, "other org"),
        (5, "passkey", 0, "revoked"),
        (5, "passkey", 0, "old enrollment"),
    ] {
        if label == "revoked" {
            sqlx::query("UPDATE login_machines SET state='revoked'")
                .execute(&mut db)
                .await
                .unwrap();
        }
        if label == "old enrollment" {
            sqlx::query("UPDATE login_machines SET state='enrolled',enrollment_generation=2")
                .execute(&mut db)
                .await
                .unwrap();
        }
        let who = account(n, method, age);
        let stale = method != "passkey" || age > 0;
        let before = f.mac.calls.load(Ordering::SeqCst);
        macro_rules! denied {
            ($rpc:ty,$op:expr) => {
                match f.invoke::<$rpc>(&who, $op).await.unwrap() {
                    TypedCallResult::Answered { reply } => {
                        let body = <$rpc>::take_reply(reply).unwrap().body;
                        let value = serde_json::to_value(body).unwrap();
                        assert_eq!(value["result"], "refused", "{label}");
                        if stale {
                            assert_eq!(value["reason"]["kind"], "secondFactorRequired", "{label}")
                        }
                    }
                    TypedCallResult::Refused { .. } => assert_eq!(n, 10),
                }
            };
        }
        if stale {
            assert!(
                matches!(
                    f.person::<SetMachineProfilePolicyRpc>(&who, policy(500))
                        .await,
                    SetMachineProfilePolicyReply::Applied { .. }
                ),
                "{label}"
            );
            assert_eq!(f.mac.calls.load(Ordering::SeqCst), before + 1, "{label}");
        } else {
            denied!(SetMachineProfilePolicyRpc, policy(500));
            assert_eq!(f.mac.calls.load(Ordering::SeqCst), before, "{label}");
        }
        let before = f.mac.calls.load(Ordering::SeqCst);
        for op in [
            begin(),
            cancel(&ceremony),
            submit(&ceremony, &[4; 1088], &[5; 64]),
        ] {
            denied!(MachineOnboardingRpc, op);
        }
        denied!(WorkspaceExtensionsRpc, sync_request());
        // A manager editing the workspace bundle needs no machine enrollment.
        if !matches!(label, "revoked" | "old enrollment") {
            denied!(WorkspaceExtensionsRpc, upsert(Some(1)));
        }
        assert_eq!(f.mac.calls.load(Ordering::SeqCst), before, "{label}");
        assert_eq!(
            f.scalar("SELECT count(*) FROM machine_onboarding_ceremonies")
                .await,
            1
        );
        assert_eq!(f.scalar("SELECT count(*) FROM machine_onboarding_ceremonies WHERE state='challenge_ready' AND challenge_json IS NOT NULL").await,1);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT bundle_revision FROM workspace_extension_bundles")
                .fetch_one(&mut ws)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_extension_projections")
                .fetch_one(&mut ws)
                .await
                .unwrap(),
            0
        );
        eprintln!("P16 {label} no secret or workspace writes or Mac calls");
    }
    f.close().await;
}
