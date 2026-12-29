use super::*;
use futures_util::{FutureExt as _, poll};

fn session() -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"endpointId": "claude-local", "serviceId": "019abcde-f001-7a23-8b45-6789abcdef20"},
        "sessionId": "one",
    }))
    .unwrap()
}

fn failed(reason: &str) -> SessionLoadEnd {
    Err(PromptSessionLoadFailure {
        kind: ConversationOperationFailureKind::Unavailable,
        reason: reason.to_owned(),
    })
}

/// Whoever joined a load has that load's end, also when it asks only after another load began.
/// And that other one begins: it is not told the end of the load before it.
#[test]
fn a_joined_load_gives_its_own_end_and_a_later_load_begins_anew() {
    let turns = SessionLoadTurns::default();
    let target = session();
    let first = turns.begin(&target).ok().expect("nothing runs");
    let joined_first = turns.begin(&target).err().expect("the first runs");

    first.end(Some(failed("first")));
    let second = turns.begin(&target).ok().expect("the first is over");
    let joined_second = turns.begin(&target).err().expect("the second runs");

    assert_eq!(
        joined_first.ended().now_or_never(),
        Some(Some(failed("first")))
    );
    second.end(Some(Ok(())));
    assert_eq!(joined_second.ended().now_or_never(), Some(Some(Ok(()))));
    assert!(turns.running().is_empty());
}

/// A turn that is dropped without an end is over too, and says that it had none.
#[tokio::test]
async fn waiting_loads_go_one_after_the_other_and_a_dropped_turn_is_over() {
    let turns = SessionLoadTurns::default();
    let target = session();
    let first = turns.wait_and_begin(&target).await;
    let joined = turns.begin(&target).err().expect("the first runs");
    let (mut one, mut other) = (
        Box::pin(turns.wait_and_begin(&target)),
        Box::pin(turns.wait_and_begin(&target)),
    );
    assert!(poll!(&mut one).is_pending() && poll!(&mut other).is_pending());

    drop(first);
    assert_eq!(joined.ended().await, None);
    let next = one.await;
    assert!(poll!(&mut other).is_pending(), "one at a time");
    drop(next);
    drop(other.await);

    assert!(turns.running().is_empty());
}
