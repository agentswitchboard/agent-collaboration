//! Temporary benchmark for view writes beside caller-awaited database writes.

use std::{
    collections::VecDeque,
    error::Error,
    fs::{self, File},
    os::unix::fs::FileExt,
    path::Path,
    time::{Duration, Instant},
};

use serde::Serialize;
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const TURNS: usize = 60;
const SESSIONS: usize = 10;
const UPDATES_PER_TURN: usize = 185;
const BATCH_SIZE: usize = 5;
const WINDOWS: usize = UPDATES_PER_TURN / BATCH_SIZE;
const SEED: u64 = 0x05e5_510a_2026_1126;
const OPERATION_SCHEMA: &str = include_str!("../migrations/202609200001_provider_operations.sql");
const VIEW_SCHEMA: &str =
    "CREATE TABLE items (session_id INTEGER NOT NULL,item_id INTEGER NOT NULL,
    item_order INTEGER NOT NULL,item_group INTEGER NOT NULL,body TEXT NOT NULL,
    last_changed INTEGER NOT NULL,PRIMARY KEY(session_id,item_id));
    CREATE INDEX items_session_order ON items(session_id,item_order);";

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    User,
    Assistant,
    Thinking,
    Tool,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Queued,
    Running,
    Complete,
}

#[derive(Serialize)]
struct Body {
    kind: Kind,
    phase: Phase,
    text: String,
}

struct ItemUpdate {
    id: i64,
    group: i64,
    sequence: i64,
    body: Body,
}

struct Seed(u64);

impl Seed {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(2_685_821_657_736_338_717)
    }

    fn text(&mut self, size: usize) -> String {
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        (0..size)
            .map(|_| char::from(ALPHABET[(self.next() as usize) % ALPHABET.len()]))
            .collect()
    }
}

// Same RNG draws, item ordering, chunk boundaries and body encoding as measurement 1.
fn generate_session(seed: u64) -> Vec<ItemUpdate> {
    let mut random = Seed(seed);
    let mut updates = Vec::with_capacity(TURNS * UPDATES_PER_TURN);
    let mut id = 0_i64;
    let mut tool = 0_usize;
    let mut large_slot = 0_usize;
    for turn in 0..TURNS {
        let mut push = |id, kind, phase, text| {
            updates.push(ItemUpdate {
                id,
                group: turn as i64,
                sequence: updates.len() as i64 + 1,
                body: Body { kind, phase, text },
            });
        };
        push(id, Kind::User, Phase::Complete, random.text(200));
        id += 1;
        for (kind, count, size, steps) in [
            (Kind::Assistant, 3, 2_000, 40),
            (Kind::Thinking, 2, 1_000, 20),
        ] {
            for _ in 0..count {
                let text = random.text(size);
                for step in 1..=steps {
                    let phase = if step == steps {
                        Phase::Complete
                    } else {
                        Phase::Running
                    };
                    push(id, kind, phase, text[..step * size / steps].to_owned());
                }
                id += 1;
            }
        }
        for _ in 0..8 {
            if tool.is_multiple_of(10) {
                large_slot = (random.next() % 10) as usize;
            }
            let size = if tool % 10 == large_slot {
                100_000
            } else {
                4_000
            };
            push(id, Kind::Tool, Phase::Queued, String::new());
            push(id, Kind::Tool, Phase::Running, String::new());
            push(id, Kind::Tool, Phase::Complete, random.text(size));
            id += 1;
            tool += 1;
        }
    }
    assert_eq!(updates.len(), TURNS * UPDATES_PER_TURN);
    updates
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Layout {
    Baseline,
    SharedFifo,
    SharedPriority,
    TwoConnectionsOneSecond,
    TwoConnectionsFiveSeconds,
    TwoFiles,
}

impl Layout {
    const ALL: [Self; 6] = [
        Self::Baseline,
        Self::SharedFifo,
        Self::SharedPriority,
        Self::TwoConnectionsOneSecond,
        Self::TwoConnectionsFiveSeconds,
        Self::TwoFiles,
    ];

    fn parallel(self) -> bool {
        matches!(
            self,
            Self::TwoConnectionsOneSecond | Self::TwoConnectionsFiveSeconds | Self::TwoFiles
        )
    }

    fn timeout_ms(self) -> u64 {
        if self == Self::TwoConnectionsFiveSeconds {
            5_000
        } else {
            1_000
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Admit,
    Mark,
    Terminal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    New,
    Admitted,
    Marked,
    Terminal,
}

#[derive(Clone, Copy)]
enum Work {
    Awaited(Operation),
    View,
}

struct Arrival {
    sid: usize,
    work: Work,
    arrived: Instant,
}

type WorkQueue = VecDeque<Arrival>;

#[derive(Clone, Copy, Serialize)]
struct WalSnapshot {
    salt: [u8; 8],
    frames: u32,
    backfilled: u32,
}

fn wal_snapshot(shm: &File) -> Option<WalSnapshot> {
    // libsqlite3-sys 0.35.0 SQLite WalIndexHdr is two 48-byte native-endian
    // copies, followed by WalCkptInfo.nBackfill at byte 96. Reject torn headers.
    let mut bytes = [0; 100];
    shm.read_exact_at(&mut bytes, 0).ok()?;
    if bytes[..48] != bytes[48..96] || bytes[12] != 1 {
        return None;
    }
    let frames = u32::from_ne_bytes(bytes[16..20].try_into().ok()?);
    let backfilled = u32::from_ne_bytes(bytes[96..100].try_into().ok()?);
    (backfilled <= frames).then_some(WalSnapshot {
        salt: bytes[32..40].try_into().ok()?,
        frames,
        backfilled,
    })
}

fn backfill_observed(before: Option<WalSnapshot>, after: Option<WalSnapshot>) -> Option<bool> {
    before.zip(after).map(|(before, after)| {
        if before.salt == after.salt {
            after.backfilled > before.backfilled
        } else {
            after.backfilled > 0
        }
    })
}

#[derive(Serialize)]
struct AwaitedSample {
    sid: usize,
    turn: usize,
    operation: Operation,
    latency_ns: u64,
    queue_ns: u64,
    service_ns: u64,
    busy: bool,
    wave: Option<WalSnapshot>,
    before: Option<WalSnapshot>,
    after: Option<WalSnapshot>,
    backfill_in_wave_through_return: Option<bool>,
    backfill_around_service: Option<bool>,
}

#[derive(Default)]
struct RunSamples {
    awaited: Vec<AwaitedSample>,
    view: Vec<u64>,
    view_busy: usize,
    skipped: usize,
    actual_terminal: usize,
    actual_admitted: usize,
    actual_sent: usize,
}

struct Pulse<'a> {
    turn: usize,
    window: usize,
    fixture: &'a [Vec<ItemUpdate>],
    operations: &'a [String],
    shm: &'a File,
    wave_snapshot: Option<WalSnapshot>,
}

fn work_arrivals(layout: Layout, turn: usize, window: usize, arrived: Instant) -> WorkQueue {
    let mut queue = WorkQueue::new();
    for slot in 0..SESSIONS {
        let sid = (slot + turn) % SESSIONS;
        if window == 0 {
            queue.push_back(Arrival {
                sid,
                work: Work::Awaited(Operation::Admit),
                arrived,
            });
        }
        if layout != Layout::Baseline {
            queue.push_back(Arrival {
                sid,
                work: Work::View,
                arrived,
            });
        }
        if window == WINDOWS - 1 {
            queue.push_back(Arrival {
                sid,
                work: Work::Awaited(Operation::Terminal),
                arrived,
            });
        }
    }
    queue
}

async fn open_database(path: &Path, timeout_ms: u64, explicit: bool) -> Result<SqliteConnection> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .foreign_keys(true)
        .busy_timeout(Duration::from_millis(timeout_ms));
    let mut connection = SqliteConnection::connect_with(&options).await?;
    if explicit {
        sqlx::query("PRAGMA wal_autocheckpoint=1000")
            .execute(&mut connection)
            .await?;
    }
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA journal_mode")
            .fetch_one(&mut connection)
            .await?,
        "wal"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA synchronous")
            .fetch_one(&mut connection)
            .await?,
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, u64>("PRAGMA busy_timeout")
            .fetch_one(&mut connection)
            .await?,
        timeout_ms
    );
    Ok(connection)
}

async fn apply_operation(
    connection: &mut SqliteConnection,
    operation: Operation,
    id: &str,
    sid: usize,
    turn: usize,
) -> std::result::Result<(), sqlx::Error> {
    let mut tx = connection.begin_with("BEGIN IMMEDIATE").await?;
    let stamp = (turn as i64) * 60_000;
    let result = match operation {
        Operation::Admit => sqlx::query(
            "INSERT INTO provider_operations
             (operation_id, operation_kind, binding_json, target_service_id, target_endpoint_id, target_session_id,
              stage, effect, reconciliation_state, admitted_at_ms, updated_at_ms)
             VALUES (?, 'conversation_prompt', ?, 'synthetic-service', 'synthetic-endpoint', ?,
                     'admitted', 'none', 'unresolved', ?, ?)",
        )
        .bind(id)
        .bind(r#"{"kind":"conversationPrompt","prompt":"Synthetic prompt for a session view write measurement."}"#)
        .bind(format!("synthetic-session-{sid}"))
        .bind(stamp)
        .bind(stamp)
        .execute(&mut *tx)
        .await?,
        Operation::Mark => sqlx::query(
            "UPDATE provider_operations SET stage='may_have_dispatched', effect='unknown',
             dispatched_at_ms=MAX(admitted_at_ms,?), updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND stage='admitted'",
        )
        .bind(stamp + 1).bind(stamp + 1).bind(id).execute(&mut *tx).await?,
        Operation::Terminal => sqlx::query(
            "UPDATE provider_operations SET stage='terminal', effect='applied', reconciliation_state='confirmed',
             terminal_at_ms=MAX(admitted_at_ms,?), updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND stage='may_have_dispatched'",
        )
        .bind(stamp + 59_999).bind(stamp + 59_999).bind(id).execute(&mut *tx).await?,
    };
    assert_eq!(result.rows_affected(), 1, "{operation:?} {id}");
    tx.commit().await
}

async fn apply_view(
    connection: &mut SqliteConnection,
    pulse: &Pulse<'_>,
    sid: usize,
) -> std::result::Result<(), sqlx::Error> {
    let start = pulse.turn * UPDATES_PER_TURN + pulse.window * BATCH_SIZE;
    let mut tx = connection.begin().await?;
    for item in &pulse.fixture[sid][start..start + BATCH_SIZE] {
        let body = serde_json::to_string(&item.body)
            .map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
        sqlx::query(
            "INSERT INTO items VALUES(?,?,?,?,?,?)
             ON CONFLICT(session_id,item_id) DO UPDATE SET item_order=excluded.item_order,
             item_group=excluded.item_group,body=excluded.body,last_changed=excluded.last_changed",
        )
        .bind(sid as i64)
        .bind(item.id)
        .bind(item.id)
        .bind(item.group)
        .bind(body)
        .bind(item.sequence)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

fn busy_outcome(result: std::result::Result<(), sqlx::Error>) -> Result<bool> {
    match result {
        Ok(()) => Ok(false),
        Err(sqlx::Error::Database(error))
            if error
                .code()
                .and_then(|code| code.parse::<i32>().ok())
                .is_some_and(|code| code & 255 == 5) =>
        {
            Ok(true)
        }
        Err(error) => Err(error.into()),
    }
}

fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).expect("time fits in u64 nanoseconds")
}

async fn drain(
    connection: &mut SqliteConnection,
    queue: &mut WorkQueue,
    prioritize: bool,
    pulse: &Pulse<'_>,
    progress: &mut [Progress; SESSIONS],
    samples: &mut RunSamples,
) -> Result<()> {
    while !queue.is_empty() {
        let index = if prioritize {
            queue
                .iter()
                .position(|entry| matches!(entry.work, Work::Awaited(_)))
                .unwrap_or(0)
        } else {
            0
        };
        let entry = queue.remove(index).expect("nonempty work queue");
        let sid = entry.sid;
        match entry.work {
            Work::View => {
                let result = apply_view(connection, pulse, sid).await;
                samples.view.push(nanos(entry.arrived.elapsed()));
                samples.view_busy += usize::from(busy_outcome(result)?);
            }
            Work::Awaited(operation) => {
                if operation == Operation::Terminal && progress[sid] != Progress::Marked {
                    samples.skipped += 1;
                    continue;
                }
                let before = wal_snapshot(pulse.shm);
                let service_start = Instant::now();
                let id = &pulse.operations[pulse.turn * SESSIONS + sid];
                let result = apply_operation(connection, operation, id, sid, pulse.turn).await;
                let finished = Instant::now();
                let after = wal_snapshot(pulse.shm);
                let busy = busy_outcome(result)?;
                samples.awaited.push(AwaitedSample {
                    sid,
                    turn: pulse.turn,
                    operation,
                    latency_ns: nanos(finished.duration_since(entry.arrived)),
                    queue_ns: nanos(service_start.duration_since(entry.arrived)),
                    service_ns: nanos(finished.duration_since(service_start)),
                    busy,
                    wave: pulse.wave_snapshot,
                    before,
                    after,
                    backfill_in_wave_through_return: backfill_observed(pulse.wave_snapshot, after),
                    backfill_around_service: backfill_observed(before, after),
                });
                match (operation, busy) {
                    (Operation::Admit, false) => {
                        samples.actual_admitted += 1;
                        progress[sid] = Progress::Admitted;
                        queue.push_back(Arrival {
                            sid,
                            work: Work::Awaited(Operation::Mark),
                            arrived: finished,
                        });
                    }
                    (Operation::Admit, true) => samples.skipped += 1,
                    (Operation::Mark, false) => {
                        assert!(progress[sid] == Progress::Admitted);
                        samples.actual_sent += 1;
                        progress[sid] = Progress::Marked;
                    }
                    (Operation::Terminal, false) => {
                        samples.actual_terminal += 1;
                        progress[sid] = Progress::Terminal;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Distribution {
    samples: usize,
    median_ns: Option<u64>,
    p99_ns: Option<u64>,
    worst_ns: Option<u64>,
    over_5_ms: usize,
    over_50_ms: usize,
    over_500_ms: usize,
}

fn distribution(values: impl IntoIterator<Item = u64>) -> Distribution {
    let mut values: Vec<_> = values.into_iter().collect();
    values.sort_unstable();
    let count = values.len();
    let percentile = |percent: usize| {
        count
            .checked_mul(percent)
            .map(|rank| rank.div_ceil(100))
            .and_then(|rank| rank.checked_sub(1))
            .and_then(|index| values.get(index).copied())
    };
    let above = |threshold| count - values.partition_point(|value| *value <= threshold);
    Distribution {
        samples: count,
        median_ns: percentile(50),
        p99_ns: percentile(99),
        worst_ns: values.last().copied(),
        over_5_ms: above(5_000_000),
        over_50_ms: above(50_000_000),
        over_500_ms: above(500_000_000),
    }
}

fn sqlite_file_bytes(path: &Path) -> Result<[u64; 3]> {
    let extra = |name| -> Result<u64> {
        let path = path.with_extension(name);
        match fs::metadata(path) {
            Ok(metadata) => Ok(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error.into()),
        }
    };
    Ok([
        fs::metadata(path)?.len(),
        extra("sqlite-wal")?,
        extra("sqlite-shm")?,
    ])
}

#[derive(Serialize)]
struct RunResult {
    layout: Layout,
    explicit_1000: bool,
    repetition: usize,
    wal_autocheckpoint_pages: i64,
    sqlite_version: String,
    wall_ns: u64,
    awaited: Distribution,
    awaited_busy: usize,
    skipped: usize,
    operation_rows: (i64, i64, i64),
    view: Distribution,
    view_busy: usize,
    view_rows: (i64, i64),
    awaited_active_bytes: [u64; 3],
    view_active_bytes: Option<[u64; 3]>,
    awaited_closed_bytes: [u64; 3],
    view_closed_bytes: Option<[u64; 3]>,
    worst_awaited: Vec<AwaitedSample>,
    awaits_with_backfill_in_wave: usize,
    awaits_with_backfill_around_service: usize,
    awaits_with_missing_snapshot: usize,
}

async fn measure(
    layout: Layout,
    explicit_1000: bool,
    repetition: usize,
    directory: &Path,
    fixture: &[Vec<ItemUpdate>],
    operations: &[String],
) -> Result<RunResult> {
    fs::create_dir(directory)?;
    let awaited_path = directory.join("operations.sqlite");
    let view_path = if layout == Layout::TwoFiles {
        directory.join("view.sqlite")
    } else {
        awaited_path.clone()
    };
    let mut awaited_db = open_database(&awaited_path, layout.timeout_ms(), explicit_1000).await?;
    sqlx::raw_sql(OPERATION_SCHEMA)
        .execute(&mut awaited_db)
        .await?;
    let mut second_db = if layout.parallel() {
        Some(open_database(&view_path, layout.timeout_ms(), explicit_1000).await?)
    } else {
        None
    };
    if layout != Layout::Baseline {
        sqlx::raw_sql(VIEW_SCHEMA)
            .execute(second_db.as_mut().unwrap_or(&mut awaited_db))
            .await?;
    }
    let wal_autocheckpoint_pages: i64 = sqlx::query_scalar("PRAGMA wal_autocheckpoint")
        .fetch_one(&mut awaited_db)
        .await?;
    if let Some(connection) = second_db.as_mut() {
        assert_eq!(
            sqlx::query_scalar::<_, i64>("PRAGMA wal_autocheckpoint")
                .fetch_one(connection)
                .await?,
            wal_autocheckpoint_pages
        );
    }
    if explicit_1000 {
        assert_eq!(wal_autocheckpoint_pages, 1_000);
    }
    let sqlite_version = sqlx::query_scalar("SELECT sqlite_version()")
        .fetch_one(&mut awaited_db)
        .await?;
    let shm = File::open(awaited_path.with_extension("sqlite-shm"))?;
    let mut awaited = RunSamples::default();
    let mut view = RunSamples::default();
    let started = Instant::now();
    for turn in 0..TURNS {
        let mut progress = [Progress::New; SESSIONS];
        let mut view_progress = [Progress::New; SESSIONS];
        for window in 0..WINDOWS {
            if layout == Layout::Baseline && window != 0 && window != WINDOWS - 1 {
                continue;
            }
            let pulse = Pulse {
                turn,
                window,
                fixture,
                operations,
                shm: &shm,
                wave_snapshot: wal_snapshot(&shm),
            };
            let mut arrivals = work_arrivals(layout, turn, window, Instant::now());
            if let Some(view_db) = second_db.as_mut() {
                let (mut awaited_queue, mut view_queue): (WorkQueue, WorkQueue) = arrivals
                    .into_iter()
                    .partition(|entry| matches!(entry.work, Work::Awaited(_)));
                tokio::try_join!(
                    drain(
                        &mut awaited_db,
                        &mut awaited_queue,
                        false,
                        &pulse,
                        &mut progress,
                        &mut awaited
                    ),
                    drain(
                        view_db,
                        &mut view_queue,
                        false,
                        &pulse,
                        &mut view_progress,
                        &mut view
                    ),
                )?;
            } else {
                drain(
                    &mut awaited_db,
                    &mut arrivals,
                    layout == Layout::SharedPriority,
                    &pulse,
                    &mut progress,
                    &mut awaited,
                )
                .await?;
            }
        }
    }
    let wall_ns = nanos(started.elapsed());

    let awaited_active_bytes = sqlite_file_bytes(&awaited_path)?;
    let view_active_bytes = (layout == Layout::TwoFiles)
        .then(|| sqlite_file_bytes(&view_path))
        .transpose()?;
    let operation_rows: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(dispatched_at_ms), count(terminal_at_ms) FROM provider_operations",
    )
    .fetch_one(&mut awaited_db)
    .await?;
    assert_eq!(
        operation_rows,
        (
            awaited.actual_admitted as i64,
            awaited.actual_sent as i64,
            awaited.actual_terminal as i64
        )
    );
    assert_eq!(
        awaited.awaited.len() + awaited.skipped,
        TURNS * SESSIONS * 3
    );
    view.view.extend(awaited.view);
    view.view_busy += awaited.view_busy;
    let view_rows = if layout == Layout::Baseline {
        assert!(view.view.is_empty());
        (0, 0)
    } else {
        assert_eq!(view.view.len(), TURNS * SESSIONS * WINDOWS);
        let rows = sqlx::query_as("SELECT count(*), coalesce(sum(length(body)),0) FROM items")
            .fetch_one(second_db.as_mut().unwrap_or(&mut awaited_db))
            .await?;
        if view.view_busy == 0 {
            assert_eq!(rows, (8_400, 70_583_400));
        }
        rows
    };
    drop(shm);
    if let Some(connection) = second_db {
        connection.close().await?;
    }
    awaited_db.close().await?;
    let awaited_closed_bytes = sqlite_file_bytes(&awaited_path)?;
    let view_closed_bytes = (layout == Layout::TwoFiles)
        .then(|| sqlite_file_bytes(&view_path))
        .transpose()?;

    let awaited_busy = awaited.awaited.iter().filter(|sample| sample.busy).count();
    let awaits_with_backfill_in_wave = awaited
        .awaited
        .iter()
        .filter(|sample| sample.backfill_in_wave_through_return == Some(true))
        .count();
    let awaits_with_backfill_around_service = awaited
        .awaited
        .iter()
        .filter(|sample| sample.backfill_around_service == Some(true))
        .count();
    let awaits_with_missing_snapshot = awaited
        .awaited
        .iter()
        .filter(|sample| {
            sample.backfill_around_service.is_none()
                || sample.backfill_in_wave_through_return.is_none()
        })
        .count();
    let awaited_distribution = distribution(awaited.awaited.iter().map(|sample| sample.latency_ns));
    awaited
        .awaited
        .sort_unstable_by_key(|sample| std::cmp::Reverse(sample.latency_ns));
    awaited.awaited.truncate(5);
    Ok(RunResult {
        layout,
        explicit_1000,
        repetition,
        wal_autocheckpoint_pages,
        sqlite_version,
        wall_ns,
        awaited: awaited_distribution,
        awaited_busy,
        skipped: awaited.skipped,
        operation_rows,
        view: distribution(view.view),
        view_busy: view.view_busy,
        view_rows,
        awaited_active_bytes,
        view_active_bytes,
        awaited_closed_bytes,
        view_closed_bytes,
        worst_awaited: awaited.awaited,
        awaits_with_backfill_in_wave,
        awaits_with_backfill_around_service,
        awaits_with_missing_snapshot,
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let directory = std::env::args_os()
        .nth(1)
        .ok_or("pass a fresh synthetic data directory")?;
    let directory = Path::new(&directory);
    fs::create_dir(directory)?;
    let fixture: Vec<_> = (0..SESSIONS)
        .map(|sid| generate_session(SEED + sid as u64))
        .collect();
    // Deterministic synthetic values have the textual size and layout of UUIDv7.
    let operations: Vec<_> = (0..TURNS * SESSIONS)
        .map(|index| format!("01890f2e-7b4c-7000-8000-{index:012x}"))
        .collect();
    for repetition in 0..3 {
        for index in 0..12 {
            let setting = (index + repetition * 5) % 12;
            let layout = Layout::ALL[setting % 6];
            let explicit = setting >= 6;
            let case = directory.join(format!("rep-{}-setting-{setting}", repetition + 1));
            let result = measure(
                layout,
                explicit,
                repetition + 1,
                &case,
                &fixture,
                &operations,
            )
            .await?;
            println!("{}", serde_json::to_string(&result)?);
        }
    }
    Ok(())
}
