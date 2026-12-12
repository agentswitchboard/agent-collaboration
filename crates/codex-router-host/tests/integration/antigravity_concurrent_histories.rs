//! Exercise the real admission index, command queue and profile processes together.
use super::{
    AsyncReadExt, AsyncWriteExt, OperationId, ReachTracker, Rig, UnixListener, fs, gs,
    submit_provider_create, submit_provider_prompt,
};

enum Step {
    Replay(u8),
    Prompt(u8),
    Create,
    FlipAndRestart,
}

async fn assert_replay(
    running: &super::Running,
    id: &OperationId,
    target: &super::SessionRef,
    restarted: bool,
) {
    use collaboration_client::{ClientError, ConversationClientError};
    use collaboration_protocol::{
        ConversationOperationSettlement, ConversationOperationWaitOutput,
        ConversationOperationWaitRequest, ConversationOutputUnavailableReason,
        ProviderOperationEffect, ProviderOperationStage,
    };
    let replay = submit_provider_create(&running.client, running.create(id.clone())).await;
    let result = running
        .client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id: id.clone(),
            timeout_seconds: 5.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert_eq!(result.operation.stage, ProviderOperationStage::Terminal);
    assert_eq!(result.operation.effect, ProviderOperationEffect::Applied);
    assert_eq!(result.operation.target.as_ref(), Some(target));
    if restarted {
        // The snapshot survives restart. The composite create also needs its in-memory settlement.
        assert!(matches!(
            result.output,
            ConversationOperationWaitOutput::OutputUnavailable {
                reason: ConversationOutputUnavailableReason::HostRestarted
            }
        ));
        let Err(ConversationClientError::Client(ClientError::Rejected {
            data: Some(data), ..
        })) = replay
        else {
            panic!("expected a settlement refusal for a restarted Host: {replay:?}")
        };
        assert_eq!(data["operationId"], id.as_str());
        assert_eq!(data["kind"], "providerRejected");
        assert_eq!(data["stage"], "settlement");
        assert_eq!(data["effect"], "applied");
    } else {
        replay.unwrap();
        assert!(
            matches!(result.output,ConversationOperationWaitOutput::Available{settlement:ConversationOperationSettlement::Created{target:ref saved,..}} if saved==target)
        );
    }
}

#[test]
fn generated_create_interleavings_match_the_idle_slot_oracle() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&[
        "same id",
        "before native id",
        "after native id",
        "reopen",
        "quota changed",
        "replayed",
        "replayed after restart",
        "extra create",
        "prompted",
        "0.9 vs 0.8",
    ]);
    eprintln!("concurrent create seed=0xa676");
    hegel::Hegel::new(|case| {
        let same = case.draw(gs::booleans());
        let after = case.draw(gs::booleans());
        let headroom = if case.draw(gs::booleans()) {
            80
        } else {
            case.draw(gs::integers::<u8>().min_value(11).max_value(75))
        };
        let count = case.draw(gs::integers::<u8>().min_value(2).max_value(5));
        let restart = case.draw(gs::integers::<u8>().max_value(count));
        let mut actions: Vec<_> = (0..count)
            .map(|_| {
                let slot = case.draw(gs::integers::<u8>());
                match case.draw(gs::integers::<u8>().max_value(2)) {
                    0 => Step::Replay(slot),
                    1 => Step::Prompt(slot),
                    _ => Step::Create,
                }
            })
            .collect();
        actions.insert(usize::from(restart), Step::FlipAndRestart);
        runtime.block_on(async {
            let rig = Rig::new().await;
            fs::write(rig.profile(1).join("quota"), format!("0.{headroom}")).unwrap();
            let mut running = rig.start().await;
            let first = OperationId::generate();
            let second = if same {
                first.clone()
            } else {
                OperationId::generate()
            };
            let path = rig
                .profile(0)
                .join(if after { "after.sock" } else { "before.sock" });
            let barrier = UnixListener::bind(&path).unwrap();
            let create = submit_provider_create(&running.client, running.create(first.clone()));
            let overlap = async {
                let (mut peer, _) = barrier.accept().await.unwrap();
                assert_eq!(peer.read_u8().await.unwrap(), b'R');
                let row = rig.store().await.inspect(&first).await.unwrap().unwrap();
                assert_eq!(row.antigravity_account_id, Some(rig.accounts[0]));
                if after {
                    assert!(
                        fs::read_to_string(rig.profile(0).join("calls"))
                            .unwrap()
                            .contains("session/set_mode")
                    );
                } else {
                    assert!(row.target.is_none());
                }
                fs::remove_file(path).unwrap();
                let competing =
                    submit_provider_create(&running.client, running.create(second.clone()));
                if same {
                    let release = async {
                        peer.write_all(b"go").await.unwrap();
                        peer.shutdown().await.unwrap();
                    };
                    let (result, ()) = tokio::join!(competing, release);
                    result.unwrap();
                } else {
                    competing.await.unwrap();
                    rig.pinned(&second, 1).await;
                    peer.write_all(b"go").await.unwrap();
                    peer.shutdown().await.unwrap();
                }
            };
            let (result, ()) = tokio::join!(create, overlap);
            result.unwrap();
            let first_target = rig.pinned(&first, 0).await;
            assert_eq!(
                fs::read_to_string(rig.profile(0).join("calls"))
                    .unwrap()
                    .lines()
                    .filter(|line| *line == "session/new")
                    .count(),
                1
            );
            let other = fs::read_to_string(rig.profile(1).join("calls")).unwrap();
            assert_eq!(
                other.lines().filter(|line| *line == "session/new").count(),
                usize::from(!same)
            );
            if same {
                reach.mark("same id");
            } else if after {
                reach.mark("after native id");
            } else {
                reach.mark("before native id");
            }
            let mut pinned = vec![(first, 0, first_target)];
            if !same {
                pinned.push((second.clone(), 1, rig.pinned(&second, 1).await));
                if headroom == 80 {
                    reach.mark("0.9 vs 0.8");
                }
            }
            let mut before_restart = 0;
            let mut preferred = 0;
            let mut prompts = [0usize; 2];
            for step in actions {
                let label = match step {
                    Step::Replay(slot) => {
                        let index = usize::from(slot) % pinned.len();
                        let (id, _, target) = &pinned[index];
                        assert_replay(&running, id, target, index < before_restart).await;
                        if index < before_restart {
                            "replayed after restart"
                        } else {
                            "replayed"
                        }
                    }
                    Step::Prompt(slot) => {
                        let (_, account, target) = &pinned[usize::from(slot) % pinned.len()];
                        submit_provider_prompt(&running.client, running.prompt(target))
                            .await
                            .unwrap();
                        prompts[*account] += 1;
                        "prompted"
                    }
                    Step::Create | Step::FlipAndRestart => {
                        if matches!(step, Step::FlipAndRestart) {
                            running.host.shutdown().await.unwrap();
                            fs::write(rig.profile(0).join("quota"), "0").unwrap();
                            preferred = 1;
                            before_restart = pinned.len();
                            running = rig.start().await;
                            for (_, _, target) in &pinned {
                                running.load(target).await;
                            }
                            submit_provider_prompt(&running.client, running.prompt(&pinned[0].2))
                                .await
                                .unwrap();
                            prompts[0] += 1;
                            reach.mark("reopen");
                        }
                        let fresh = OperationId::generate();
                        submit_provider_create(&running.client, running.create(fresh.clone()))
                            .await
                            .unwrap();
                        pinned.push((
                            fresh.clone(),
                            preferred,
                            rig.pinned(&fresh, preferred).await,
                        ));
                        if matches!(step, Step::FlipAndRestart) {
                            "quota changed"
                        } else {
                            "extra create"
                        }
                    }
                };
                for (id, index, target) in &pinned {
                    assert_eq!(&rig.pinned(id, *index).await, target);
                }
                for (i, count) in prompts.iter().enumerate() {
                    let calls = fs::read_to_string(rig.profile(i).join("calls")).unwrap();
                    assert_eq!(
                        calls.lines().filter(|m| *m == "session/new").count(),
                        pinned
                            .iter()
                            .filter(|(_, account, _)| *account == i)
                            .count()
                    );
                    assert_eq!(
                        calls.lines().filter(|m| *m == "session/prompt").count(),
                        *count
                    );
                }
                reach.mark(label);
            }
            running.host.shutdown().await.unwrap();
        });
    })
    .settings(
        hegel::Settings::new()
            .test_cases(20)
            .seed(Some(0xa676))
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

#[tokio::test]
async fn two_simultaneous_sessions_share_quota_but_not_error_rows() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let first = OperationId::generate();
    let second = OperationId::generate();
    for id in [&first, &second] {
        submit_provider_create(&running.client, running.create(id.clone()))
            .await
            .unwrap();
    }
    let error_session = rig.pinned(&first, 0).await;
    let quote_session = rig.pinned(&second, 0).await;
    let home = rig.profile(0);
    fs::write(home.join("quota"), "0").unwrap();
    fs::write(home.join("action"), "quota").unwrap();
    let barrier = UnixListener::bind(home.join("prompt.sock")).unwrap();
    let error = crate::provider_conversation_submission::spawn_provider_prompt(
        &running.client,
        running.prompt(&error_session),
    );
    let (mut peer, _) = barrier.accept().await.unwrap();
    assert_eq!(peer.read_u8().await.unwrap(), b'R');
    fs::write(home.join("action"), "quote").unwrap();
    fs::remove_file(home.join("prompt.sock")).unwrap();
    let quote = crate::provider_conversation_submission::spawn_provider_prompt(
        &running.client,
        running.prompt(&quote_session),
    );
    let mut store = rig.store().await;
    let row = store.session_record(&quote_session).await.unwrap().unwrap();
    assert_eq!(row.antigravity_account_id, Some(rig.accounts[0]));
    quote.await.unwrap().unwrap();
    assert!(
        !error.is_finished(),
        "the quota turn must still be held while the quote completes"
    );
    peer.write_all(b"go").await.unwrap();
    peer.shutdown().await.unwrap();
    let message = format!("{:?}", error.await.unwrap().expect_err("exhaustion"));
    assert!(message.contains("RESOURCE_EXHAUSTED") && message.contains("resets"));
    running.host.shutdown().await.unwrap();
}
