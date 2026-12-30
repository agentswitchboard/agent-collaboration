//! Retention over rows it cannot read: they stay, they are passed over, and they never hide an
//! operation retention may delete or keep the worker busy with one it may not (T-0076).
use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
const NOW_MS: i64 = 1_765_000_000_000;
/// Settled long enough ago for the default two months.
const OLD_MS: i64 = NOW_MS - 100 * DAY_MS;

fn valid_id(index: usize) -> OperationId {
    OperationId::try_from(format!("01900000-0000-7000-8000-{index:012x}")).expect("operation id")
}

async fn opened() -> (tempfile::TempDir, ProviderOperationStore) {
    let folder = tempfile::tempdir().expect("folder");
    let store = ProviderOperationStore::open(&folder.path().join("operations.sqlite"))
        .await
        .expect("store");
    (folder, store)
}

/// Adds one settled operation whose id and time are the given SQL values.
async fn settle(store: &mut ProviderOperationStore, id: &str, at: &str, resolved: bool) {
    let reconciliation = if resolved {
        ProviderReconciliationState::Confirmed
    } else {
        ProviderReconciliationState::Unresolved
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO provider_operations (operation_id, operation_kind, binding_json, stage, \
         effect, reconciliation_state, admitted_at_ms, terminal_at_ms, updated_at_ms) \
         VALUES ({id}, 'conversationPrompt', '{{}}', ?, ?, ?, 1, {at}, 1)"
    )))
    .bind(encode_enum(ProviderOperationStage::Terminal).expect("stage"))
    .bind(encode_enum(ProviderOperationEffect::Applied).expect("effect"))
    .bind(encode_enum(reconciliation).expect("reconciliation"))
    .execute(store.connection_mut().await.unwrap())
    .await
    .expect("settled row");
}

/// The stored ids as bytes, because some of them are not text.
async fn stored_ids(store: &mut ProviderOperationStore) -> Vec<String> {
    sqlx::query_scalar("SELECT hex(operation_id) FROM provider_operations ORDER BY 1")
        .fetch_all(store.connection_mut().await.unwrap())
        .await
        .expect("ids")
}

fn hex_id(id: &OperationId) -> String {
    id.as_str()
        .bytes()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn cutoff() -> i64 {
    super::super::provider_operation_retention_cutoff_ms(NOW_MS, None).expect("cutoff")
}

#[derive(Clone, Default)]
struct Warnings(Arc<AtomicUsize>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("switchboard_session_store")
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn more_than_a_batch_of_unreadable_ids_at_one_time_does_not_hide_the_operation_behind_them() {
    let bad_count = RETENTION_BATCH_LIMIT + 2;
    for (name, id) in [
        ("text that is no id", "'!bad-' || n"),
        ("bytes", "CAST('!bad-' || n AS BLOB)"),
        ("not UTF-8", "CAST(X'21ff' AS TEXT) || n"),
    ] {
        let (_folder, mut store) = opened().await;
        let warnings = Warnings::default();
        let _capture = tracing::subscriber::set_default(warnings.clone());
        settle(&mut store, "''", "1", true).await;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "WITH RECURSIVE counted(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM counted WHERE n < ?) \
             INSERT INTO provider_operations (operation_id, operation_kind, binding_json, stage, \
               effect, reconciliation_state, admitted_at_ms, terminal_at_ms, updated_at_ms) \
             SELECT {id}, operation_kind, binding_json, stage, effect, reconciliation_state, 1, \
               {OLD_MS}, 1 \
             FROM counted, provider_operations WHERE operation_id = ''"
        )))
        .bind(bad_count)
        .execute(store.connection_mut().await.unwrap())
        .await
        .expect("a batch of bad ids");
        // Same time as the bad ids, and one day after them.
        let good = [valid_id(1), valid_id(2)];
        settle(
            &mut store,
            &format!("'{}'", good[0].as_str()),
            &OLD_MS.to_string(),
            true,
        )
        .await;
        settle(
            &mut store,
            &format!("'{}'", good[1].as_str()),
            &(OLD_MS + DAY_MS).to_string(),
            true,
        )
        .await;
        let before = stored_ids(&mut store).await;
        let protected = HashSet::new();

        let due = store.retention_due_ms(NOW_MS, None, &protected).await;
        let removed = store.prune_terminal_before(cutoff(), &protected).await;
        let due_after = store.retention_due_ms(NOW_MS, None, &protected).await;
        let removed_after = store.prune_terminal_before(cutoff(), &protected).await;

        assert_eq!(due.expect("due"), Some(NOW_MS), "{name}");
        assert_eq!(removed.expect("prune"), 2, "{name}");
        assert_eq!(
            due_after.expect("due"),
            None,
            "{name}: the worker may sleep"
        );
        assert_eq!(removed_after.expect("prune"), 0, "{name}");
        let kept: Vec<_> = before
            .into_iter()
            .filter(|id| !good.iter().any(|good| *id == hex_id(good)))
            .collect();
        assert_eq!(kept.len(), usize::try_from(bad_count + 1).expect("count"));
        assert_eq!(
            stored_ids(&mut store).await,
            kept,
            "{name}: nothing bad is deleted"
        );
        assert_eq!(warnings.0.load(Ordering::SeqCst), 1, "{name}: said once");
    }
}

#[tokio::test]
async fn an_operation_whose_time_cannot_be_read_is_passed_over_and_stays() {
    for at in ["1.5", "'soon'", "X'00'", "-9223372036854775808"] {
        let (_folder, mut store) = opened().await;
        settle(&mut store, &format!("'{}'", valid_id(1).as_str()), at, true).await;
        settle(
            &mut store,
            &format!("'{}'", valid_id(2).as_str()),
            &OLD_MS.to_string(),
            true,
        )
        .await;
        let protected = HashSet::new();

        let due = store.retention_due_ms(NOW_MS, None, &protected).await;
        let removed = store.prune_terminal_before(cutoff(), &protected).await;

        assert_eq!(due.expect("due"), Some(NOW_MS), "{at}");
        assert_eq!(removed.expect("prune"), 1, "{at}");
        assert_eq!(stored_ids(&mut store).await, [hex_id(&valid_id(1))], "{at}");
        assert_eq!(
            store
                .retention_due_ms(NOW_MS, None, &protected)
                .await
                .expect("due"),
            None,
            "{at}"
        );
    }
}

/// One stored operation as drawn. Only `Settled` may ever be deleted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Drawn {
    Settled,
    Protected,
    Unresolved,
    TextId,
    BytesId,
    NotUtf8Id,
    UnreadableTime,
}

impl Drawn {
    const ALL: [Self; 7] = [
        Self::Settled,
        Self::Protected,
        Self::Unresolved,
        Self::TextId,
        Self::BytesId,
        Self::NotUtf8Id,
        Self::UnreadableTime,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Settled => "settled",
            Self::Protected => "protected",
            Self::Unresolved => "unresolved",
            Self::TextId => "text id",
            Self::BytesId => "bytes id",
            Self::NotUtf8Id => "id not UTF-8",
            Self::UnreadableTime => "unreadable time",
        }
    }

    fn id(self, index: usize) -> String {
        match self {
            Self::TextId => format!("'!bad-{index}'"),
            Self::BytesId => format!("CAST('!bad-{index}' AS BLOB)"),
            Self::NotUtf8Id => format!("CAST(X'21ff' AS TEXT) || {index}"),
            Self::Settled | Self::Protected | Self::Unresolved | Self::UnreadableTime => {
                format!("'{}'", valid_id(index).as_str())
            }
        }
    }
}

#[test]
fn a_due_read_always_names_work_the_next_prune_does() {
    let mut reach = ReachTracker::new(&[
        "settled",
        "protected",
        "unresolved",
        "text id",
        "bytes id",
        "id not UTF-8",
        "unreadable time",
        "due after unreadable rows",
        "nothing due",
        "due later",
    ]);
    hegel::Hegel::new(|case| {
        let count = case.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let drawn: Vec<(Drawn, i64)> = (0..count)
            .map(|_| {
                let kind = case.draw(gs::sampled_from(Drawn::ALL.to_vec()));
                // Two days on either side of the cutoff, so equal times are common.
                let age_days = case.draw(gs::sampled_from(vec![100_i64, 99, 10, 9]));
                (kind, NOW_MS - age_days * DAY_MS)
            })
            .collect();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let due = runtime.block_on(check_retention(&drawn));
        for (kind, _) in &drawn {
            reach.mark(kind.label());
        }
        let oldest_settled = drawn
            .iter()
            .filter(|(kind, _)| *kind == Drawn::Settled)
            .map(|(_, at)| *at)
            .min();
        match due {
            None => reach.mark("nothing due"),
            Some(due) if due > NOW_MS => reach.mark("due later"),
            Some(_)
                if drawn.iter().any(|(kind, at)| {
                    matches!(kind, Drawn::TextId | Drawn::BytesId | Drawn::NotUtf8Id)
                        && Some(*at) < oldest_settled
                }) =>
            {
                reach.mark("due after unreadable rows");
            }
            Some(_) => {}
        }
    })
    .settings(hegel::Settings::new().test_cases(150))
    .run();
    reach.assert_all_reached();
}

async fn check_retention(drawn: &[(Drawn, i64)]) -> Option<i64> {
    let (_folder, mut store) = opened().await;
    let mut protected = HashSet::new();
    for (index, (kind, at)) in drawn.iter().enumerate() {
        let time = if *kind == Drawn::UnreadableTime {
            "0.5".to_owned()
        } else {
            at.to_string()
        };
        let resolved = *kind != Drawn::Unresolved;
        settle(&mut store, &kind.id(index), &time, resolved).await;
        if *kind == Drawn::Protected {
            protected.insert(valid_id(index));
        }
    }
    let settled = |old: bool| {
        drawn
            .iter()
            .filter(|(kind, at)| *kind == Drawn::Settled && (*at < cutoff()) == old)
            .count()
    };
    let first_due = store
        .retention_due_ms(NOW_MS, None, &protected)
        .await
        .expect("due");
    assert_eq!(
        first_due.is_some_and(|due| due <= NOW_MS),
        settled(true) > 0,
        "{drawn:?}"
    );
    assert_eq!(first_due.is_none(), settled(true) + settled(false) == 0);

    // The worker's own loop: while something is due, a prune must remove something.
    let mut removed = 0;
    while store
        .retention_due_ms(NOW_MS, None, &protected)
        .await
        .expect("due")
        .is_some_and(|due| due <= NOW_MS)
    {
        let batch = store
            .prune_terminal_before(cutoff(), &protected)
            .await
            .expect("prune");
        assert!(batch > 0, "due, but nothing was removed: {drawn:?}");
        removed += batch;
    }
    assert_eq!(removed, u64::try_from(settled(true)).expect("count"));
    assert_eq!(
        stored_ids(&mut store).await.len(),
        drawn.len() - settled(true),
        "{drawn:?}"
    );
    first_due
}
