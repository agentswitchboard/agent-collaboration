use super::{
    CommandAction, ExpectedIdleState, NonZeroU32, PromptPart, PromptSettings, RequestId, TurnId,
    session_key,
};
use sqlx::Connection as _;
use switchboard_session_log::{CommandEvent, SessionLogEventPayload, SessionLogStore};
/// One count from the log file, read through a connection of its own.
pub async fn count_rows(path: &std::path::Path, query: &str) -> i64 {
    let mut connection = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("second connection");
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(query.to_owned()))
        .fetch_one(&mut connection)
        .await
        .expect("count");
    connection.close().await.expect("close");
    count
}

/// Every command event the log file holds for session `name`, in order, decoded through a
/// store of its own that runs no repair, so a killed run's file is read as it was left.
pub async fn saved_commands(path: &std::path::Path, name: &str) -> Vec<CommandEvent> {
    let mut store = SessionLogStore::open(path).await.expect("store");
    let head = store
        .head(&session_key(name))
        .await
        .expect("head")
        .expect("session");
    let mut commands = Vec::new();
    let mut after = 0;
    loop {
        let page = store
            .events_after(&head.history_id, after, 512)
            .await
            .expect("events");
        let Some(last) = page.last() else { break };
        after = last.event_number;
        commands.extend(
            page.into_iter()
                .filter_map(|event| match event.record.payload {
                    SessionLogEventPayload::Command { command } => Some(command),
                    _ => None,
                }),
        );
    }
    store.close().await.expect("the store closes");
    commands
}

/// How many events the log file holds under `request_id`, read through a connection of its own.
pub async fn count_events_of_request(path: &std::path::Path, request_id: &RequestId) -> i64 {
    count_rows(
        path,
        &format!(
            "SELECT COUNT(*) FROM session_events WHERE request_id = '{}'",
            request_id.as_str()
        ),
    )
    .await
}

/// Text parts of a prompt.
pub fn text(words: &str) -> Vec<PromptPart> {
    vec![PromptPart::Text {
        text: words.to_owned(),
    }]
}

pub fn auto(words: &str) -> CommandAction {
    CommandAction::AutoPrompt {
        parts: text(words),
        settings: PromptSettings::unchanged(),
    }
}

pub fn queue(words: &str) -> CommandAction {
    CommandAction::QueuePrompt {
        parts: text(words),
        settings: PromptSettings::unchanged(),
    }
}

pub fn steer(words: &str, target: &TurnId) -> CommandAction {
    CommandAction::ExplicitSteer {
        parts: text(words),
        target_turn_id: target.clone(),
    }
}

pub fn start(words: &str, expected: ExpectedIdleState) -> CommandAction {
    CommandAction::ExplicitStart {
        parts: text(words),
        settings: PromptSettings::unchanged(),
        expected_idle_state: expected,
    }
}

pub fn interrupt(target: &TurnId) -> CommandAction {
    CommandAction::InterruptTurn {
        target_turn_id: target.clone(),
    }
}

pub fn version(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).expect("positive")
}

pub fn turn(name: &str) -> TurnId {
    name.parse().expect("turn id")
}

/// The parts a pull-back of a prompt of `words`, sent inline, returns to the composer (R67).
pub fn pulled_back_text(words: &str) -> Vec<switchboard_session_calls::PulledBackPart> {
    vec![switchboard_session_calls::PulledBackPart::Text {
        text: words.to_owned(),
    }]
}
