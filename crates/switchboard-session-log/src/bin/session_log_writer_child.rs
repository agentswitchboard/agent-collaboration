//! The crash child: drives the real session log store through the scripted workload the
//! e2e journeys name, and stops the process outright at a named fault point of a named step,
//! so a test can restart the store and compare it against its own record (V21, V34, V37).
//!
//! Usage: `session-log-writer-child <log path> <workload> [<step> <fault point>]
//! [--confirm-early] [--split-commit]`
//!
//! After each step's save is confirmed the child prints `confirmed <step>` on stdout. Wrong
//! builds the e2e records must reject:
//! - `--confirm-early` prints before saving: it tells readers too soon.
//! - `--split-commit` saves each event of a step in its own transaction.
//! - the `repair-duplicate` workload repairs, then writes the repair's events again without
//!   checking what is already closed.

use std::{
    io::Write as _,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use switchboard_session_log::{
    DraftBounds, DraftLayout, DraftPart, DraftRowInput, NewSessionLogEvent, SessionLogEventContext,
    SessionLogEventId, SessionLogEventPayload, SessionLogFaultPoint, SessionLogGroupMember,
    SessionLogKey, SessionLogSessionInput, SessionLogStore, TurnEndOutcome, WaitCloseState,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};

const AT_MS: i64 = 1_765_000_000_000;
const SESSION: &str = "crash-session";

/// One step of a workload: a sealed group the store saves in one forced transaction.
enum Step {
    Group(Vec<SessionLogGroupMember>),
    Draft(DraftStep),
    Repair,
    /// Wrong build: the repair's events are written a second time.
    DuplicateRepair,
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (Some(path), Some(workload)) = (arguments.first(), arguments.get(1)) else {
        eprintln!("usage: session-log-writer-child <log path> <workload> [<step> <point>]");
        return ExitCode::FAILURE;
    };
    let kill_step = arguments.get(2).and_then(|step| step.parse::<usize>().ok());
    let kill_point = arguments.get(3).and_then(|point| fault_point(point));
    let confirm_early = arguments
        .iter()
        .any(|argument| argument == "--confirm-early");
    let split_commit = arguments
        .iter()
        .any(|argument| argument == "--split-commit");
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(run(
        PathBuf::from(path),
        workload,
        kill_step.zip(kill_point),
        confirm_early,
        split_commit,
    ))
}

async fn run(
    path: PathBuf,
    workload: &str,
    kill: Option<(usize, SessionLogFaultPoint)>,
    confirm_early: bool,
    split_commit: bool,
) -> ExitCode {
    let current_step = Arc::new(AtomicUsize::new(0));
    let probe_step = Arc::clone(&current_step);
    let bounds = if workload == "v37-byte-bound" {
        V37_BYTE_BOUND
    } else {
        DraftBounds::default()
    };
    let mut store = match SessionLogStore::open(&path).await {
        Ok(store) => store
            .with_draft_bounds(bounds)
            .with_probe(Box::new(move |point| {
                if kill.is_some_and(|(step, kill_point)| {
                    probe_step.load(Ordering::SeqCst) == step && point == kill_point
                }) {
                    // Stop outright: no destructor, no flush, no rollback by this process.
                    std::process::abort();
                }
            })),
        Err(error) => {
            eprintln!("open: {error}");
            return ExitCode::FAILURE;
        }
    };
    let steps = match workload {
        "v21" => v21_workload(&store),
        "v34" => v34_workload(&store, IntervalSaves::Replace),
        "v34-end-only" => v34_workload(&store, IntervalSaves::EndOnly),
        "v34-naive-append" => v34_workload(&store, IntervalSaves::NaiveAppend),
        "v37-replace" => v37_workload(&store, JournalLayouts::WholeTextEachRow),
        "v37-append" => v37_workload(&store, JournalLayouts::AppendWhenOnlyAdded),
        "v37-replace-as-append" => v37_workload(&store, JournalLayouts::WrongReplaceAsAppend),
        "v37-byte-bound" => v37_workload(&store, JournalLayouts::AppendPastTheByteBound),
        "repair" => vec![Step::Repair],
        "repair-duplicate" => vec![Step::DuplicateRepair],
        other => {
            eprintln!("unknown workload {other}");
            return ExitCode::FAILURE;
        }
    };
    for (index, step) in steps.into_iter().enumerate() {
        let number = index + 1;
        current_step.store(number, Ordering::SeqCst);
        if confirm_early {
            confirm(number);
        }
        let saved = match step {
            Step::Group(members) if split_commit => {
                let mut saved = true;
                for part in split_into_single_events(members) {
                    saved &= store.commit_group(&part, AT_MS).await.is_ok();
                }
                saved
            }
            Step::Group(members) => store.commit_group(&members, AT_MS).await.is_ok(),
            Step::Draft(draft) => save_draft_step(&mut store, draft).await,
            Step::Repair => store.repair_open_work(AT_MS).await.is_ok(),
            Step::DuplicateRepair => match store.repair_open_work(AT_MS).await {
                Ok(report) => {
                    let written = report
                        .items
                        .saturating_add(report.turns)
                        .saturating_add(report.waits);
                    write_last_events_again(&path, written).await.is_ok()
                }
                Err(_) => false,
            },
        };
        if !saved {
            eprintln!("step {number} was not saved");
            return ExitCode::FAILURE;
        }
        if !confirm_early {
            confirm(number);
        }
    }
    ExitCode::SUCCESS
}

/// Wrong build: one sealed group's events become one transaction each.
fn split_into_single_events(
    members: Vec<SessionLogGroupMember>,
) -> Vec<Vec<SessionLogGroupMember>> {
    let mut parts = Vec::new();
    for member in members {
        match member {
            SessionLogGroupMember::Events {
                session_key,
                events,
            } => {
                for event in events {
                    parts.push(vec![SessionLogGroupMember::Events {
                        session_key: session_key.clone(),
                        events: vec![event],
                    }]);
                }
            }
            other => parts.push(vec![other]),
        }
    }
    parts
}

/// Wrong build: writes the newest `count` events of the one history again, straight into the
/// table, as a repair that never checks what is already closed would. Each copy gets its own
/// UUIDv7 (the original's time, version and variant, a new last field), so the record, not the
/// stored-id check, is what rejects this build.
async fn write_last_events_again(path: &std::path::Path, count: u64) -> Result<(), sqlx::Error> {
    use sqlx::Connection as _;
    if count == 0 {
        return Ok(());
    }
    let mut raw = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display())).await?;
    let count = i64::try_from(count).unwrap_or(i64::MAX);
    let (history_id, newest): (String, i64) = sqlx::query_as(
        "SELECT history_id, newest_event_number FROM session_histories WHERE replaced = 0",
    )
    .fetch_one(&mut raw)
    .await?;
    sqlx::query(
        "INSERT INTO session_events (event_id, history_id, event_number, format_version, encoding, \
         request_id, event_kind, item_id, turn_id, body, created_at, updated_at) \
         SELECT substr(event_id, 1, 24) || printf('%012x', event_number + ?1), history_id, \
                event_number + ?1, format_version, encoding, \
                request_id, event_kind, item_id, turn_id, body, created_at, updated_at \
         FROM session_events WHERE history_id = ?2 AND event_number > ?3",
    )
    .bind(count)
    .bind(&history_id)
    .bind(newest - count)
    .execute(&mut raw)
    .await?;
    sqlx::query("UPDATE session_histories SET newest_event_number = ? WHERE history_id = ?")
        .bind(newest + count)
        .bind(&history_id)
        .execute(&mut raw)
        .await?;
    raw.close().await
}

fn confirm(step: usize) {
    let mut stdout = std::io::stdout();
    let _written = writeln!(stdout, "confirmed {step}");
    let _flushed = stdout.flush();
}

fn fault_point(name: &str) -> Option<SessionLogFaultPoint> {
    use SessionLogFaultPoint as Point;
    Some(match name {
        "GroupBegun" => Point::GroupBegun,
        "EventInserted" => Point::EventInserted,
        "ViewUpdated" => Point::ViewUpdated,
        "SearchUpdated" => Point::SearchUpdated,
        "DraftsDeleted" => Point::DraftsDeleted,
        "HeadMoved" => Point::HeadMoved,
        "DraftSaved" => Point::DraftSaved,
        "BeforeCommit" => Point::BeforeCommit,
        "AfterCommit" => Point::AfterCommit,
        "RepairBegun" => Point::RepairBegun,
        "RepairEventInserted" => Point::RepairEventInserted,
        "RepairBeforeCommit" => Point::RepairBeforeCommit,
        "RepairAfterCommit" => Point::RepairAfterCommit,
        _ => return None,
    })
}

fn key() -> SessionLogKey {
    SessionLogKey::new(SESSION)
}

fn event(store: &SessionLogStore, payload: SessionLogEventPayload) -> NewSessionLogEvent {
    NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), AT_MS),
        request_id: String::new(),
        context: SessionLogEventContext {
            router_run_id: matches!(payload, SessionLogEventPayload::ApprovalWaitOpened { .. })
                .then(|| "01930000-0000-7000-8000-0000000000aa".to_owned()),
            ..SessionLogEventContext::default()
        },
        payload,
    }
}

fn events(store: &SessionLogStore, payloads: Vec<SessionLogEventPayload>) -> Step {
    Step::Group(vec![SessionLogGroupMember::Events {
        session_key: key(),
        events: payloads
            .into_iter()
            .map(|payload| event(store, payload))
            .collect(),
    }])
}

fn draft(item: &str, revision: u64, layout: DraftLayout, text: &str) -> Step {
    draft_at(item, revision, layout, text, AT_MS)
}

fn draft_at(
    item: &str,
    revision: u64,
    layout: DraftLayout,
    text: &str,
    captured_at_ms: i64,
) -> Step {
    Step::Draft(DraftStep {
        item_id: item.parse().unwrap_or_else(|_| parse_failed()),
        revision,
        layout,
        text: text.to_owned(),
        captured_at_ms,
    })
}

/// One draft row; it is taken in the session's current history when its step runs, as a
/// live writer takes text in the history it is streaming into.
struct DraftStep {
    item_id: switchboard_session_payloads::ItemId,
    revision: u64,
    layout: DraftLayout,
    text: String,
    captured_at_ms: i64,
}

async fn save_draft_step(store: &mut SessionLogStore, draft: DraftStep) -> bool {
    let Ok(Some(head)) = store.head(&key()).await else {
        return false;
    };
    let row = DraftRowInput {
        session_key: key(),
        history_id: head.history_id,
        item_id: draft.item_id,
        part: DraftPart::Text,
        attempt: 1,
        revision: draft.revision,
        extends_revision: draft.revision.saturating_sub(1),
        layout: draft.layout,
        text: draft.text,
        captured_at_ms: draft.captured_at_ms,
    };
    store
        .commit_group(&[SessionLogGroupMember::Draft(row)], AT_MS)
        .await
        .is_ok()
}

fn session_and_open_item(store: &SessionLogStore) -> [Step; 2] {
    [
        Step::Group(vec![SessionLogGroupMember::EnsureSession(
            SessionLogSessionInput {
                session_key: key(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: None,
            },
        )]),
        events(
            store,
            vec![
                SessionLogEventPayload::TurnStarted { turn_id: turn() },
                SessionLogEventPayload::ItemOpened {
                    item: message("item-a", 1, ""),
                },
            ],
        ),
    ]
}

fn finish_item_and_turn(store: &SessionLogStore, text: &str) -> Step {
    events(
        store,
        vec![
            SessionLogEventPayload::ItemFinished {
                item: message("item-a", 1, text),
            },
            SessionLogEventPayload::TurnEnded {
                turn_id: turn(),
                outcome: TurnEndOutcome::Ended,
            },
        ],
    )
}

/// How the V34 build saves a streaming reply between its finishes.
#[derive(Clone, Copy)]
enum IntervalSaves {
    /// One `Replace` row of the whole text so far at every interval.
    Replace,
    /// Wrong build: nothing is saved until the reply finishes.
    EndOnly,
    /// Wrong build: the whole text so far is appended at every interval.
    NaiveAppend,
}

/// How many interval saves the V34 stream makes, 100 ms apart.
const V34_INTERVALS: u64 = 8;

/// The text a V34 stream holds after `interval` interval saves.
fn v34_text(interval: u64) -> String {
    (1..=interval)
        .map(|word| format!("w{word}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The V34 workload: one continuous reply saved at every 100 ms interval, then finished.
fn v34_workload(store: &SessionLogStore, saves: IntervalSaves) -> Vec<Step> {
    let mut steps: Vec<Step> = session_and_open_item(store).into();
    for interval in 1..=V34_INTERVALS {
        let text = v34_text(interval);
        let captured_at = AT_MS.saturating_add(i64::try_from(interval * 100).unwrap_or(i64::MAX));
        steps.push(match saves {
            IntervalSaves::Replace => {
                draft_at("item-a", interval, DraftLayout::Replace, &text, captured_at)
            }
            IntervalSaves::EndOnly => Step::Group(Vec::new()),
            IntervalSaves::NaiveAppend => draft_at(
                "item-a",
                interval,
                if interval == 1 {
                    DraftLayout::Replace
                } else {
                    DraftLayout::Append
                },
                &text,
                captured_at,
            ),
        });
    }
    steps.push(finish_item_and_turn(store, "w-final"));
    steps
}

/// The `v37-byte-bound` journal's bounds: three appended rows fit in 8 bytes, the fourth does
/// not, so its save retires every older row with one `Replace` of the whole text.
const V37_BYTE_BOUND: DraftBounds = DraftBounds {
    max_rows: 64,
    max_bytes: 8,
};

/// Which row layouts the V37 build saves its texts with.
#[derive(Clone, Copy)]
enum JournalLayouts {
    WholeTextEachRow,
    AppendWhenOnlyAdded,
    /// Wrong build: the third row's `Replace` is saved as an `Append`.
    WrongReplaceAsAppend,
    /// "abc", "abcde", "abcdefgh", "abcdefghij" appended under [`V37_BYTE_BOUND`].
    AppendPastTheByteBound,
}

/// The V37 workload: four drafts of one reply ("abc", "abcdef", "é", "é!", or the byte-bound
/// texts), then its finish.
fn v37_workload(store: &SessionLogStore, layouts: JournalLayouts) -> Vec<Step> {
    let finished = match layouts {
        JournalLayouts::AppendPastTheByteBound => "abcdefghij final",
        JournalLayouts::WholeTextEachRow
        | JournalLayouts::AppendWhenOnlyAdded
        | JournalLayouts::WrongReplaceAsAppend => "é! final",
    };
    let rows: [(DraftLayout, &str); 4] = match layouts {
        JournalLayouts::WholeTextEachRow => [
            (DraftLayout::Replace, "abc"),
            (DraftLayout::Replace, "abcdef"),
            (DraftLayout::Replace, "é"),
            (DraftLayout::Replace, "é!"),
        ],
        JournalLayouts::AppendWhenOnlyAdded => [
            (DraftLayout::Replace, "abc"),
            (DraftLayout::Append, "def"),
            (DraftLayout::Replace, "é"),
            (DraftLayout::Append, "!"),
        ],
        JournalLayouts::WrongReplaceAsAppend => [
            (DraftLayout::Replace, "abc"),
            (DraftLayout::Append, "def"),
            (DraftLayout::Append, "é"),
            (DraftLayout::Append, "!"),
        ],
        JournalLayouts::AppendPastTheByteBound => [
            (DraftLayout::Replace, "abc"),
            (DraftLayout::Append, "de"),
            (DraftLayout::Append, "fgh"),
            (DraftLayout::Append, "ij"),
        ],
    };
    let mut steps: Vec<Step> = session_and_open_item(store).into();
    for (revision, (layout, text)) in (1_u64..).zip(rows) {
        steps.push(draft("item-a", revision, layout, text));
    }
    steps.push(finish_item_and_turn(store, finished));
    steps
}

/// A fixed workload literal failed to parse: the child stops rather than saving anything.
fn parse_failed<T>() -> T {
    std::process::abort()
}

fn message(item: &str, order: u64, text: &str) -> Item {
    Item {
        id: item.parse().unwrap_or_else(|_| parse_failed()),
        turn: Some("turn-1".parse().unwrap_or_else(|_| parse_failed())),
        order: ItemOrder::from(order),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).unwrap_or_else(|_| parse_failed()),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().unwrap_or_else(|_| parse_failed()),
                order: ItemOrder::from(order),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

fn turn() -> switchboard_session_payloads::TurnId {
    "turn-1".parse().unwrap_or_else(|_| parse_failed())
}

/// The V21 workload: every finish, correction, draft and approval boundary of one turn.
fn v21_workload(store: &SessionLogStore) -> Vec<Step> {
    vec![
        Step::Group(vec![SessionLogGroupMember::EnsureSession(
            SessionLogSessionInput {
                session_key: key(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: None,
            },
        )]),
        events(
            store,
            vec![
                SessionLogEventPayload::TurnStarted { turn_id: turn() },
                SessionLogEventPayload::ItemOpened {
                    item: message("item-a", 1, ""),
                },
            ],
        ),
        draft("item-a", 1, DraftLayout::Replace, "alpha draft"),
        draft("item-a", 2, DraftLayout::Append, " more"),
        events(
            store,
            vec![SessionLogEventPayload::ItemFinished {
                item: message("item-a", 1, "alpha final"),
            }],
        ),
        events(
            store,
            vec![SessionLogEventPayload::ItemCorrected {
                item: message("item-a", 1, "bravo final"),
            }],
        ),
        events(
            store,
            vec![
                SessionLogEventPayload::ItemOpened {
                    item: message("item-b", 2, ""),
                },
                SessionLogEventPayload::ApprovalWaitOpened {
                    private_ref: "wait-1".to_owned(),
                    turn_id: Some(turn()),
                    item_id: Some("item-b".parse().unwrap_or_else(|_| parse_failed())),
                },
            ],
        ),
        draft("item-b", 1, DraftLayout::Replace, "charlie draft"),
        events(
            store,
            vec![
                SessionLogEventPayload::ApprovalWaitClosed {
                    private_ref: "wait-1".to_owned(),
                    turn_id: Some(turn()),
                    item_id: Some("item-b".parse().unwrap_or_else(|_| parse_failed())),
                    local_state: WaitCloseState::Closed,
                },
                SessionLogEventPayload::ItemFinished {
                    item: message("item-b", 2, "delta final"),
                },
                SessionLogEventPayload::TurnEnded {
                    turn_id: turn(),
                    outcome: TurnEndOutcome::Ended,
                },
            ],
        ),
    ]
}
