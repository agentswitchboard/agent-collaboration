use super::{DaemonPeerGenerationStore, GenerationError};
use workspace_ids::MachineId;

#[tokio::test]
async fn reservations_survive_reopening_and_competing_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(crate::MACHINE_LOCAL_DATABASE);
    let machine: MachineId = "019f0000-0000-7000-8000-00000000c003".parse().unwrap();
    let mut first = DaemonPeerGenerationStore::open(&path).await.unwrap();
    assert_eq!(first.current_generation(&machine).await.unwrap(), None);
    assert_eq!(
        first.allocate_next_generation(&machine, 100).await.unwrap(),
        1
    );
    first.close().await.unwrap();
    let mut left = DaemonPeerGenerationStore::open(&path).await.unwrap();
    let mut right = DaemonPeerGenerationStore::open(&path).await.unwrap();
    assert_eq!(left.current_generation(&machine).await.unwrap(), Some(1));
    let (a, b) = tokio::join!(
        left.allocate_next_generation(&machine, 200),
        right.allocate_next_generation(&machine, 200)
    );
    let mut actual = [a.unwrap(), b.unwrap()];
    actual.sort();
    assert_eq!(actual, [2, 3]);
    assert_eq!(right.current_generation(&machine).await.unwrap(), Some(3));
    let other = "019f0000-0000-7000-8000-00000000c004".parse().unwrap();
    assert_eq!(
        right.allocate_next_generation(&other, 201).await.unwrap(),
        1
    );
}

#[tokio::test]
async fn refuses_corruption_and_exhaustion_without_resetting_the_counter() {
    let dir = tempfile::tempdir().unwrap();
    let machine = "019f0000-0000-7000-8000-00000000c003".parse().unwrap();
    let mut store =
        DaemonPeerGenerationStore::open(&dir.path().join(crate::MACHINE_LOCAL_DATABASE))
            .await
            .unwrap();
    store.allocate_next_generation(&machine, 10).await.unwrap();
    for invalid in ["1.25", "2oops"] {
        sqlx::query("UPDATE daemon_peer_generation SET serving_generation = ?")
            .bind(invalid)
            .execute(store.0.connection_mut().await.unwrap())
            .await
            .unwrap();
        assert!(matches!(
            store.current_generation(&machine).await,
            Err(GenerationError::Corrupt("serving_generation"))
        ));
    }
    for value in [-1, 0, i64::MAX] {
        sqlx::query("UPDATE daemon_peer_generation SET serving_generation = ?")
            .bind(value)
            .execute(store.0.connection_mut().await.unwrap())
            .await
            .unwrap();
        let result = store.allocate_next_generation(&machine, 11).await;
        if value == i64::MAX {
            assert!(matches!(result, Err(GenerationError::Exhausted)));
        } else {
            assert!(matches!(
                result,
                Err(GenerationError::Corrupt("serving_generation"))
            ));
            assert!(store.current_generation(&machine).await.is_err());
        }
    }
    sqlx::query("UPDATE daemon_peer_generation SET id = 'broken', serving_generation = 2")
        .execute(store.0.connection_mut().await.unwrap())
        .await
        .unwrap();
    assert!(matches!(
        store.allocate_next_generation(&machine, 12).await,
        Err(GenerationError::Corrupt("id"))
    ));
}
