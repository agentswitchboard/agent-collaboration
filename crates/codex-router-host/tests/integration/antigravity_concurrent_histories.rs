//! Exercise the real admission index, command queue and profile processes together.
use super::{
    AsyncReadExt, AsyncWriteExt, OperationId, ReachTracker, Rig, UnixListener, fs, gs,
    submit_provider_create, submit_provider_prompt,
};

#[test]
fn generated_create_interleavings_match_the_idle_slot_oracle() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&[
        "same id",
        "before native id",
        "after native id",
        "reopen",
        "quota changed",
    ]);
    hegel::Hegel::new(|case| {
        let same = case.draw(gs::booleans());
        let after = case.draw(gs::booleans());
        let headroom = case.draw(gs::integers::<u8>().min_value(11).max_value(75));
        runtime.block_on(async {
            let rig = Rig::new().await;
            fs::write(rig.profile(1).join("quota"), format!("0.{headroom}")).unwrap();
            let running = rig.start().await;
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
            running.host.shutdown().await.unwrap();
            fs::write(rig.profile(0).join("quota"), "0").unwrap();
            let reopened = rig.start().await;
            reopened.load(&first_target).await;
            submit_provider_prompt(&reopened.client, reopened.prompt(&first_target))
                .await
                .unwrap();
            assert!(
                fs::read_to_string(rig.profile(0).join("calls"))
                    .unwrap()
                    .contains("session/prompt")
            );
            reach.mark("reopen");
            let fresh = OperationId::generate();
            submit_provider_create(&reopened.client, reopened.create(fresh.clone()))
                .await
                .unwrap();
            rig.pinned(&fresh, 1).await;
            reach.mark("quota changed");
            reopened.host.shutdown().await.unwrap();
        });
    })
    .settings(
        hegel::Settings::new()
            .test_cases(20)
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
