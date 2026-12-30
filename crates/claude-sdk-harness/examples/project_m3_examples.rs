//! Export the typed snapshot for one recorded turn. Only supply notifications
//! and prompt text that have been cleared for inclusion in the public fixture.
use chrono::DateTime;
use claude_sdk_harness::{item_projection::Projection, protocol::Notification};
use router_clock::ManualClock;
use session_event_model::{SessionState, SkillView};
use std::{
    env,
    error::Error,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_harness_contracts::SessionObservation;
use switchboard_session_events::{
    ProviderSessionEventHub, RouterUserMessage, SessionLogKey, SessionRegistrationScopeLookup,
    hub_session_for_log_key,
    owner_inbox::{
        HubHistoryAvailability, HubPublication, HubPublicationBaseline, HubPublicationFact,
        HubPublicationStamp,
    },
};
use switchboard_session_payloads::{BoundedText, FirstSeenAtMs, Item, TurnId};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_ids::{CentralSessionId, SessionId, WorkspaceId};

type ExportResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
const USAGE: &str = "project_m3_examples INPUT.jsonl OUTPUT.jsonl [--turn-id ID] [--prompt-text TEXT] [--first-seen-ms MS]";

struct RecordedTurn {
    id: TurnId,
    prompt: Option<String>,
    first_seen: FirstSeenAtMs,
}

impl RecordedTurn {
    fn arguments() -> ExportResult<(PathBuf, PathBuf, Self)> {
        let mut args = env::args_os().skip(1);
        let input = PathBuf::from(args.next().ok_or(USAGE)?);
        let output = PathBuf::from(args.next().ok_or(USAGE)?);
        if input != Path::new("-")
            && output.exists()
            && input.canonicalize()? == output.canonicalize()?
        {
            return Err("output would overwrite the recording".into());
        }
        let mut id = None;
        let mut prompt = None;
        let mut first_seen = None;
        while let Some(flag) = args.next() {
            let value = args.next().ok_or(USAGE)?.into_string().map_err(|_| USAGE)?;
            match flag.to_str() {
                Some("--turn-id") if id.is_none() => id = Some(value),
                Some("--prompt-text") if prompt.is_none() => prompt = Some(value),
                Some("--first-seen-ms") if first_seen.is_none() => {
                    first_seen = Some(value.parse::<u64>()?)
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok((
            input,
            output,
            Self {
                id: id
                    .unwrap_or_else(|| Uuid::now_v7().to_string())
                    .try_into()?,
                prompt,
                first_seen: first_seen.unwrap_or_default().try_into()?,
            },
        ))
    }
}

fn project_notifications(input: &Path) -> ExportResult<Vec<HubPublicationFact>> {
    let mut projection = Projection::default();
    let mut facts = Vec::new();
    let reader: Box<dyn BufRead> = if input == Path::new("-") {
        Box::new(io::stdin().lock())
    } else {
        Box::new(BufReader::new(File::open(input)?))
    };
    for (index, line) in reader.lines().enumerate() {
        let notification: Notification = serde_json::from_str(&line?)
            .map_err(|_| format!("invalid bridge notification at line {}", index + 1))?;
        for observation in projection.observe(&notification) {
            if let SessionObservation::Item(item) = observation {
                facts.push(HubPublicationFact::Item(item));
            }
        }
    }
    if facts.is_empty() {
        return Err("recording produced no typed items".into());
    }
    Ok(facts)
}

// A recording has no live Central registration or durable log.
struct OfflineRecording;
impl SessionRegistrationScopeLookup for OfflineRecording {
    fn lookup_registered_scope<'a>(
        &'a self,
        _: &'a SessionId,
    ) -> futures_util::future::BoxFuture<'a, Option<(CentralSessionId, WorkspaceId)>> {
        Box::pin(async { None })
    }
}

async fn place_items(
    turn: RecordedTurn,
    facts: Vec<HubPublicationFact>,
) -> ExportResult<Vec<Item>> {
    let timestamp = DateTime::from_timestamp_millis(turn.first_seen.get().try_into()?)
        .ok_or("first-seen time outside the clock range")?;
    let hub = Arc::new(ProviderSessionEventHub::new(
        Arc::new(ManualClock::new(timestamp)),
        Arc::new(OfflineRecording),
    ));
    let session = hub_session_for_log_key(&SessionLogKey::for_hub_session(
        &Uuid::now_v7().to_string(),
        "claude-local",
        &Uuid::now_v7().to_string(),
    ))
    .ok_or("invalid recording address")?;
    let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
    let incarnation = Uuid::now_v7();
    inbox.install_incarnation(None, incarnation)?;
    let stop = CancellationToken::new();
    let task = tokio::spawn(worker.ok_or("missing hub worker")?.run(stop.clone()));
    let guard = stop.drop_guard();
    inbox
        .try_offer(HubPublication::Rebase {
            stamp: HubPublicationStamp {
                incarnation,
                sequence: 1,
            },
            baseline: Box::new(HubPublicationBaseline {
                state: SessionState::Running,
                turn_running: true,
                active_turn_id: Some(turn.id.as_str().to_owned()),
                capabilities: None,
                settings: None,
                skills: SkillView::Unknown,
                history: HubHistoryAvailability::Unavailable,
            }),
        })?
        .await??;
    if let Some(text) = turn.prompt {
        hub.place_router_user_message_live(
            &session,
            RouterUserMessage {
                item_id: Uuid::now_v7().to_string().try_into()?,
                turn: turn.id,
                text: BoundedText::whole(text.clone()),
                sender: String::new(),
                display_alias: None,
                body_ref: None,
                first_seen_at_ms: turn.first_seen,
                echo_match_text: text,
            },
        )
        .await?;
    }
    inbox
        .try_offer(HubPublication::Commit {
            stamp: HubPublicationStamp {
                incarnation,
                sequence: 2,
            },
            facts,
            observed_at_seconds: timestamp.timestamp(),
        })?
        .await??;
    let snapshot = hub.typed_items_snapshot_live(&session).await?;
    drop(guard);
    task.await?;
    Ok(snapshot.items)
}

fn write_items(output: &Path, items: Vec<Item>) -> ExportResult<()> {
    let mut writer = BufWriter::new(File::create(output)?);
    for item in items {
        serde_json::to_writer(&mut writer, &item)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExportResult<()> {
    let (input, output, turn) = RecordedTurn::arguments()?;
    let facts = tokio::task::spawn_blocking(move || project_notifications(&input)).await??;
    let items = place_items(turn, facts).await?;
    tokio::task::spawn_blocking(move || write_items(&output, items)).await?
}
