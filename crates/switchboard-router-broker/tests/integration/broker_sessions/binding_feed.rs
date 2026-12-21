use super::binding_stores::BindingStores;
use super::{LOCAL, MACHINE_LOCAL_DATABASE, Open, Pair, machine, private_root, read_feed};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use switchboard_router_broker::broker_wire::WorkspaceBindingBrokerEvent as Feed;
use tokio::{io::AsyncReadExt, task::yield_now};

#[tokio::test]
async fn daemon_binding_socket_tracks_sqlite_generation_and_withdrawal() {
    use switchboard_router_broker::broker_wire::FeedRefusal;

    let root = private_root();
    let mut pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    let stores = BindingStores::open(root.path(), &pair.clock).await;
    let mut expected = BindingStores::registered_binding();
    let stop = start_binding_hub(&mut pair, &stores);
    pair.bindings.wait_for_fixture_publication().await;
    let opening = |machine_id| Open::SubscribeSessionWorkspaceBindings {
        protocol_version: 1,
        machine_id,
    };
    let mut wrong = pair
        .connect(&pair.daemon, opening(LOCAL.parse().unwrap()))
        .await;
    assert!(matches!(
        read_feed::<Feed>(&mut wrong).await.unwrap(),
        Feed::Refused {
            reason: FeedRefusal::ScopeMismatch,
            ..
        }
    ));
    assert_eq!(wrong.read(&mut [0]).await.unwrap(), 0);

    let mut socket = pair.connect(&pair.daemon, opening(machine())).await;
    let Feed::SnapshotChunk {
        broker_epoch,
        revision,
        chunk_index: 0,
        last: true,
        bindings,
    } = read_feed(&mut socket).await.unwrap()
    else {
        panic!("expected one complete binding snapshot");
    };
    assert_eq!(bindings, [expected.clone()]);

    stores.advance_attachment().await;
    expected.attachment_generation = 2;
    assert_eq!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::BindingChanged {
            broker_epoch,
            revision: revision + 1,
            binding: expected.clone()
        }
    );
    stores.withdraw().await;
    expected.workspace_id = None;
    assert_eq!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::BindingChanged {
            broker_epoch,
            revision: revision + 2,
            binding: expected
        }
    );

    // Invalidate only the feed. The listener stays up to deliver the refusal.
    stop.cancel();
    assert!(matches!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::Refused {
            reason: FeedRefusal::Unavailable,
            ..
        }
    ));
    assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    pair.stop().await;
}

#[tokio::test]
async fn daemon_binding_socket_tracks_read_scope_without_sqlite_commits() {
    let root = private_root();
    let mut pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    let stores = BindingStores::open(root.path(), &pair.clock).await;
    let allowed = Arc::new(AtomicBool::new(false));
    let notifier = stores.restrict_reads(allowed.clone()).await;
    let commits = stores.directory.subscribe_commits().await;
    start_binding_hub(&mut pair, &stores);
    await_broker_event(
        "initial denied publication",
        pair.bindings.wait_for_fixture_publication(),
    )
    .await;

    let mut socket = pair
        .connect(
            &pair.daemon,
            Open::SubscribeSessionWorkspaceBindings {
                protocol_version: 1,
                machine_id: machine(),
            },
        )
        .await;
    let Feed::SnapshotChunk {
        broker_epoch,
        revision,
        chunk_index: 0,
        last: true,
        bindings,
    } = await_broker_event("empty snapshot", read_feed(&mut socket))
        .await
        .unwrap()
    else {
        panic!("expected one complete binding snapshot with reads denied");
    };
    assert!(bindings.is_empty());

    for (revision, allow) in ((revision + 1)..).zip([true, false, true]) {
        allowed.store(allow, Ordering::SeqCst);
        notifier.notify();
        let mut binding = BindingStores::registered_binding();
        if !allow {
            binding.workspace_id = None;
        }
        assert_eq!(
            await_broker_event("scope-driven binding delta", read_feed::<Feed>(&mut socket))
                .await
                .unwrap(),
            Feed::BindingChanged {
                broker_epoch,
                revision,
                binding,
            }
        );
        assert!(!commits.sessions.has_changed().unwrap());
        assert!(!commits.credentials.has_changed().unwrap());
    }
    pair.stop().await;
}

fn start_binding_hub(
    pair: &mut Pair,
    stores: &BindingStores,
) -> tokio_util::sync::CancellationToken {
    let directory = stores.directory.clone();
    let bindings = pair.bindings.clone();
    let stop = pair.shutdown.child_token();
    let shutdown = stop.clone();
    pair.tasks.spawn(async move {
        bindings.run(directory, shutdown).await;
        Ok(())
    });
    stop
}

async fn await_broker_event<T>(label: &str, event: impl Future<Output = T>) -> T {
    tokio::select! {
        biased;
        result = event => result,
        () = async {
            for _ in 0..1_000_000 {
                yield_now().await;
            }
        } => panic!("broker did not deliver {label}"),
    }
}
