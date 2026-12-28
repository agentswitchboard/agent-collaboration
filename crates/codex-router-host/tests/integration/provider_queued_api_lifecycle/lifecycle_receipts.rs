use super::*;

/// Every ACP request the fixture recorded. No receipt is a program that was asked nothing; one
/// that cannot be read says nothing, so it fails the test.
fn recorded_requests(receipt: &Path) -> Vec<Value> {
    let bytes = match std::fs::read(receipt) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("the receipt cannot be read: {error}"),
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("half a receipt: {error}"))
}

/// How many requests with `method` the fixture recorded.
pub(in super::super) fn recorded(receipt: &Path, method: &str) -> usize {
    recorded_requests(receipt)
        .iter()
        .filter(|request| request.get("method").and_then(Value::as_str) == Some(method))
        .count()
}

/// The text of every prompt the fixture received, in the order it received them.
pub(in super::super) fn prompt_texts(receipt: &Path) -> Vec<String> {
    recorded_requests(receipt)
        .iter()
        .filter(|request| request.get("method").and_then(Value::as_str) == Some("session/prompt"))
        .map(|request| {
            request
                .pointer("/params/prompt/0/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

/// Loops until the fixture recorded `count` requests with `method`.
pub(in super::super) async fn until_recorded(receipt: &Path, method: &str, count: usize) {
    while recorded(receipt, method) < count {
        tokio::task::yield_now().await;
    }
}

/// Ends the fixture's held first turn.
pub(in super::super) fn release(receipt: &Path) {
    if let Err(error) = node_test_fixture::release_fixture(receipt, ".release") {
        panic!("release the held turn: {error}");
    }
}

/// The failure an operation wait or prompt reported, as the Host shaped it.
pub(in super::super) fn conversation_failure(
    error: &ClientError,
) -> collaboration_protocol::ConversationOperationFailure {
    error
        .conversation_failure()
        .unwrap_or_else(|| panic!("a typed conversation failure: {error:?}"))
}
