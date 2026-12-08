//! Temporary synthetic session-view benchmark. The ordinals are fixture keys.

use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Connection, Row, Sqlite, SqliteConnection, Transaction};
use std::{
    collections::BTreeMap,
    error::Error,
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Write},
    os::unix::{fs::MetadataExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncBufReadExt as _;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
type View = BTreeMap<i64, Item>;
const TURNS: usize = 60;
const UPDATES_PER_TURN: usize = 185;
const SEED: u64 = 0x05e5_510a_2026_1126;
const ROUNDS: usize = 10;
const WIDTH: usize = 50;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    User,
    Assistant,
    Thinking,
    Tool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Queued,
    Running,
    Complete,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Body<T> {
    kind: Kind,
    phase: Phase,
    text: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    id: i64,
    group: i64,
    position: i64,
    body: Body<String>,
}

struct Update {
    item: Item,
    logical_ms: usize,
    suffix_start: Option<usize>,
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

fn generate(turns: usize, seed: u64) -> Vec<Update> {
    let mut random = Seed(seed);
    let mut updates = Vec::with_capacity(turns * UPDATES_PER_TURN);
    let mut id = 0_i64;
    let mut tool = 0_usize;
    let mut large_slot = 0_usize;
    for turn in 0..turns {
        let mut push = |id, kind, phase, text, suffix_start| {
            let index = updates.len();
            let logical_ms = turn * 60_000 + (index % UPDATES_PER_TURN) * 20;
            updates.push(Update {
                item: Item {
                    id,
                    group: turn as i64,
                    position: index as i64 + 1,
                    body: Body { kind, phase, text },
                },
                logical_ms,
                suffix_start,
            });
        };
        push(id, Kind::User, Phase::Complete, random.text(200), None);
        id += 1;
        for (kind, count, size, steps) in [
            (Kind::Assistant, 3, 2_000, 40),
            (Kind::Thinking, 2, 1_000, 20),
        ] {
            for _ in 0..count {
                let text = random.text(size);
                for step in 1..=steps {
                    let previous = (step - 1) * size / steps;
                    let length = step * size / steps;
                    let phase = if step == steps {
                        Phase::Complete
                    } else {
                        Phase::Running
                    };
                    push(
                        id,
                        kind,
                        phase,
                        text[..length].to_owned(),
                        (step > 1).then_some(previous),
                    );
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
            push(id, Kind::Tool, Phase::Queued, String::new(), None);
            push(id, Kind::Tool, Phase::Running, String::new(), None);
            push(id, Kind::Tool, Phase::Complete, random.text(size), None);
            id += 1;
            tool += 1;
        }
    }
    assert_eq!(updates.len(), turns * UPDATES_PER_TURN);
    updates
}

fn view(updates: &[Update]) -> View {
    updates
        .iter()
        .map(|event| (event.item.id, event.item.clone()))
        .collect()
}

#[derive(Clone, Copy)]
enum Shape {
    Full,
    Delta,
    Update,
    Window,
    Turn,
}
impl Shape {
    const ALL: [Self; 5] = [
        Self::Full,
        Self::Delta,
        Self::Update,
        Self::Window,
        Self::Turn,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Full => "file-full",
            Self::Delta => "file-delta",
            Self::Update => "sqlite-update",
            Self::Window => "sqlite-100ms",
            Self::Turn => "sqlite-turn",
        }
    }
    fn parse(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|shape| shape.name() == name)
            .ok_or_else(|| format!("unknown shape {name}").into())
    }
    fn is_file(self) -> bool {
        matches!(self, Self::Full | Self::Delta)
    }
    fn batch(self, update: &Update) -> i64 {
        match self {
            Self::Update => update.item.position,
            Self::Window => (update.logical_ms / 100) as i64,
            Self::Full | Self::Delta | Self::Turn => update.item.group,
        }
    }
    fn batches(self, updates: &[Update]) -> impl Iterator<Item = &[Update]> {
        updates.chunk_by(move |a, b| self.batch(a) == self.batch(b))
    }
}

#[derive(Default)]
struct Timing {
    individual_ns: Vec<u64>,
    batches: usize,
}
impl Timing {
    fn complete(&mut self, starts: Vec<Instant>) {
        let end = Instant::now();
        self.individual_ns.extend(
            starts
                .into_iter()
                .map(|start| nanos(end.duration_since(start))),
        );
        self.batches += 1;
    }
}
fn nanos(duration: Duration) -> u64 {
    duration
        .as_nanos()
        .try_into()
        .expect("fixture duration fits u64")
}
fn percentiles(mut values: Vec<u64>) -> serde_json::Value {
    values.sort_unstable();
    let p99 = (values.len() * 99).div_ceil(100) - 1;
    let median = (values[(values.len() - 1) / 2] as f64 + values[values.len() / 2] as f64) / 2.0;
    serde_json::json!({"median_ns":median,"p99_ns":values[p99],"worst_ns":values[values.len()-1]})
}
fn median(mut values: Vec<u64>) -> f64 {
    values.sort_unstable();
    (values[(values.len() - 1) / 2] as f64 + values[values.len() / 2] as f64) / 2.0
}

#[derive(Default, Serialize)]
struct Footprint {
    bytes: u64,
    allocated_bytes: u64,
    files: BTreeMap<String, u64>,
}
fn footprint(folder: &Path) -> Result<Footprint> {
    let mut total = Footprint::default();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.is_file() {
            total.bytes += metadata.len();
            total.allocated_bytes += metadata.blocks() * 512;
            total.files.insert(
                entry.file_name().to_string_lossy().into_owned(),
                metadata.len(),
            );
        }
    }
    Ok(total)
}

// BEGIN FILE SHAPE
mod log_file {
    use super::*;
    use std::ops::Bound::{Excluded, Unbounded};

    #[derive(Serialize, Deserialize)]
    struct Record<T> {
        id: i64,
        group: i64,
        position: i64,
        append: bool,
        body: Body<T>,
    }

    pub(super) fn path(dir: &Path, sid: usize) -> PathBuf {
        dir.join(format!("session-{sid}.jsonl"))
    }

    fn record(update: &Update, shape: Shape) -> Record<&str> {
        let item = &update.item;
        let suffix_start = if matches!(shape, Shape::Delta) {
            update.suffix_start
        } else {
            None
        };
        Record {
            id: item.id,
            group: item.group,
            position: item.position,
            append: suffix_start.is_some(),
            body: Body {
                kind: item.body.kind,
                phase: item.body.phase,
                text: &item.body.text[suffix_start.unwrap_or(0)..],
            },
        }
    }

    fn sync(writer: &mut BufWriter<File>) -> Result<()> {
        writer.flush()?;
        writer.get_ref().sync_data()?;
        Ok(())
    }

    pub(super) fn write(
        dir: &Path,
        sid: usize,
        updates: &[Update],
        shape: Shape,
        cut: Option<(usize, u64)>,
    ) -> Result<Timing> {
        let mut writer = BufWriter::with_capacity(64 * 1024, File::create_new(path(dir, sid))?);
        let mut timing = Timing::default();
        for batch in shape.batches(updates) {
            let mut starts = Vec::with_capacity(batch.len());
            for update in batch {
                starts.push(Instant::now());
                let record = record(update, shape);
                if let Some((position, selector)) = cut
                    && update.item.position as usize == position
                {
                    let bytes = serde_json::to_vec(&record)?;
                    let offset = 1 + (selector as usize) % (bytes.len() - 1);
                    writer.write_all(&bytes[..offset])?;
                    ready_to_kill(position, batch[0].item.position as usize)?;
                    loop {
                        std::thread::park();
                    }
                }
                serde_json::to_writer(&mut writer, &record)?;
                writer.write_all(b"\n")?;
            }
            sync(&mut writer)?;
            timing.complete(starts);
        }
        Ok(timing)
    }

    pub(super) fn replay(dir: &Path, sid: usize) -> Result<(View, usize, usize)> {
        let mut reader = BufReader::new(File::open(path(dir, sid))?);
        let mut items = View::new();
        let mut bytes = Vec::new();
        let mut complete = 0;
        loop {
            bytes.clear();
            if reader.read_until(b'\n', &mut bytes)? == 0 {
                return Ok((items, complete, 0));
            }
            if !bytes.ends_with(b"\n") {
                return Ok((items, complete, bytes.len()));
            }
            let record: Record<String> = serde_json::from_slice(&bytes)?;
            complete += 1;
            if record.position != complete as i64 {
                return Err("file position discontinuity".into());
            }
            if record.append {
                let item = items
                    .get_mut(&record.id)
                    .ok_or("delta has no predecessor")?;
                if item.group != record.group || item.body.kind != record.body.kind {
                    return Err("invalid delta identity".into());
                }
                item.body.text.push_str(&record.body.text);
                item.body.phase = record.body.phase;
                item.position = record.position;
            } else {
                items.insert(
                    record.id,
                    Item {
                        id: record.id,
                        group: record.group,
                        position: record.position,
                        body: record.body,
                    },
                );
            }
        }
    }

    pub(super) fn page(items: &View, before: Option<i64>) -> Vec<Item> {
        match before {
            Some(before) => items
                .range((Unbounded, Excluded(before)))
                .rev()
                .take(WIDTH)
                .map(|(_, item)| item.clone())
                .collect(),
            None => items.values().rev().take(WIDTH).cloned().collect(),
        }
    }
}
// END FILE SHAPE

// BEGIN SQLITE SHAPE
mod sqlite {
    use super::*;
    const UPSERT: &str = "INSERT INTO items VALUES(?,?,?,?,?,?)
        ON CONFLICT(session_id,item_id) DO UPDATE SET item_order=excluded.item_order,
            item_group=excluded.item_group,body=excluded.body,last_changed=excluded.last_changed";
    pub(super) fn path(dir: &Path) -> PathBuf {
        dir.join("view.sqlite")
    }

    fn options(dir: &Path) -> SqliteConnectOptions {
        SqliteConnectOptions::new()
            .filename(path(dir))
            .busy_timeout(Duration::from_secs(30))
    }
    pub(super) async fn start(dir: &Path, size: usize) -> Result<sqlx::SqlitePool> {
        let pool = SqlitePoolOptions::new()
            .max_connections(size as u32)
            .min_connections(size as u32)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("PRAGMA wal_autocheckpoint=1000")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(
                options(dir)
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Full),
            )
            .await?;
        sqlx::query(
            "CREATE TABLE items (session_id INTEGER NOT NULL,item_id INTEGER NOT NULL,
            item_order INTEGER NOT NULL,item_group INTEGER NOT NULL,body TEXT NOT NULL,
            last_changed INTEGER NOT NULL,PRIMARY KEY(session_id,item_id))",
        )
        .execute(&pool)
        .await?;
        sqlx::query("CREATE INDEX items_session_order ON items(session_id,item_order)")
            .execute(&pool)
            .await?;
        Ok(pool)
    }
    async fn apply(
        transaction: &mut Transaction<'_, Sqlite>,
        sid: usize,
        item: &Item,
    ) -> Result<()> {
        sqlx::query(UPSERT)
            .bind(sid as i64)
            .bind(item.id)
            .bind(item.id)
            .bind(item.group)
            .bind(serde_json::to_string(&item.body)?)
            .bind(item.position)
            .execute(&mut **transaction)
            .await?;
        Ok(())
    }
    pub(super) async fn write(
        connection: &mut SqliteConnection,
        sid: usize,
        updates: &[Update],
        shape: Shape,
        cut: Option<usize>,
    ) -> Result<Timing> {
        let mut timing = Timing::default();
        for batch in shape.batches(updates) {
            let started = Instant::now();
            let mut transaction = connection.begin().await?;
            let mut starts = Vec::with_capacity(batch.len());
            for (i, update) in batch.iter().enumerate() {
                starts.push(if i == 0 { started } else { Instant::now() });
                apply(&mut transaction, sid, &update.item).await?;
                if cut == Some(update.item.position as usize) {
                    ready_to_kill(
                        update.item.position as usize,
                        batch[0].item.position as usize,
                    )?;
                    std::future::pending::<()>().await;
                }
            }
            transaction.commit().await?;
            timing.complete(starts);
        }
        Ok(timing)
    }
    pub(super) async fn reader(dir: &Path) -> Result<SqliteConnection> {
        Ok(SqliteConnection::connect_with(&options(dir).read_only(true)).await?)
    }
    fn decode(row: sqlx::sqlite::SqliteRow) -> Result<Item> {
        Ok(Item {
            id: row.try_get(0)?,
            group: row.try_get(1)?,
            body: serde_json::from_str(row.try_get(2)?)?,
            position: row.try_get(3)?,
        })
    }
    pub(super) async fn read_open(connection: &mut SqliteConnection, sid: usize) -> Result<View> {
        let rows=sqlx::query("SELECT item_id,item_group,body,last_changed FROM items WHERE session_id=? ORDER BY item_order")
            .bind(sid as i64).fetch_all(connection).await?;
        rows.into_iter()
            .map(|row| decode(row).map(|item| (item.id, item)))
            .collect()
    }
    pub(super) async fn page(
        connection: &mut SqliteConnection,
        sid: usize,
        before: Option<i64>,
    ) -> Result<Vec<Item>> {
        let sql = match before {
            Some(_) => {
                "SELECT item_id,item_group,body,last_changed FROM items WHERE session_id=? AND item_order<? ORDER BY item_order DESC LIMIT 50"
            }
            None => {
                "SELECT item_id,item_group,body,last_changed FROM items WHERE session_id=? ORDER BY item_order DESC LIMIT 50"
            }
        };
        let mut query = sqlx::query(sql).bind(sid as i64);
        if let Some(before) = before {
            query = query.bind(before);
        }
        query
            .fetch_all(connection)
            .await?
            .into_iter()
            .map(decode)
            .collect()
    }
}
// END SQLITE SHAPE

async fn read_open(dir: &Path, sid: usize, shape: Shape, expected_updates: usize) -> Result<View> {
    if shape.is_file() {
        let (items, count, tail) = log_file::replay(dir, sid)?;
        if count != expected_updates || tail != 0 {
            return Err("incomplete completed fixture log".into());
        }
        return Ok(items);
    }
    let mut connection = sqlite::reader(dir).await?;
    sqlite::read_open(&mut connection, sid).await
}

async fn read_page(
    dir: &Path,
    shape: Shape,
    before: Option<i64>,
    updates: usize,
) -> Result<Vec<Item>> {
    if shape.is_file() {
        return Ok(log_file::page(
            &read_open(dir, 0, shape, updates).await?,
            before,
        ));
    }
    let mut connection = sqlite::reader(dir).await?;
    sqlite::page(&mut connection, 0, before).await
}

async fn reads(dir: &Path, shape: Shape, input: &[Arc<Vec<Update>>]) -> Result<serde_json::Value> {
    let expected = view(&input[0]);
    // Correctness checks are kept outside read timing.
    for (sid, updates) in input.iter().enumerate().skip(1) {
        assert_eq!(
            read_open(dir, sid, shape, updates.len()).await?,
            view(updates)
        );
    }
    let anchor = expected
        .keys()
        .nth(expected.len() - WIDTH)
        .copied()
        .expect("fixture has a page");
    let mut opens = Vec::with_capacity(ROUNDS);
    let mut newest = Vec::with_capacity(ROUNDS);
    let mut earlier = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let start = Instant::now();
        let observed = read_open(dir, 0, shape, input[0].len()).await?;
        opens.push(nanos(start.elapsed()));
        assert_eq!(observed, expected);
    }
    for (before, timings) in [(None, &mut newest), (Some(anchor), &mut earlier)] {
        let expected_page = log_file::page(&expected, before);
        assert_eq!(expected_page.len(), WIDTH);
        for _ in 0..ROUNDS {
            let start = Instant::now();
            let page = read_page(dir, shape, before, input[0].len()).await?;
            timings.push(nanos(start.elapsed()));
            assert_eq!(page, expected_page);
        }
    }
    Ok(serde_json::json!({
        "open_median_ns":median(opens.clone()),"newest_50_median_ns":median(newest.clone()),
        "before_50_median_ns":median(earlier.clone()),"before_item_order":anchor,
        "open_ns":opens,"newest_50_ns":newest,"before_50_ns":earlier,
    }))
}

async fn throughput(
    dir: &Path,
    label: &str,
    shape: Shape,
    input: &[Arc<Vec<Update>>],
) -> Result<()> {
    fs::create_dir(dir)?;
    let pool = if shape.is_file() {
        None
    } else {
        Some(sqlite::start(dir, input.len()).await?)
    };
    let async_barrier = Arc::new(tokio::sync::Barrier::new(input.len()));
    let blocking_barrier = Arc::new(std::sync::Barrier::new(input.len()));
    let started = Instant::now();
    let mut tasks = tokio::task::JoinSet::new();
    for (sid, updates) in input.iter().enumerate() {
        let updates = updates.clone();
        let dir = dir.to_owned();
        if let Some(pool) = pool.clone() {
            let barrier = async_barrier.clone();
            tasks.spawn(async move {
                let mut connection = pool.acquire().await?;
                barrier.wait().await;
                sqlite::write(&mut connection, sid, &updates, shape, None).await
            });
        } else {
            let barrier = blocking_barrier.clone();
            tasks.spawn_blocking(move || {
                barrier.wait();
                log_file::write(&dir, sid, &updates, shape, None)
            });
        }
    }
    let mut timing = Timing::default();
    while let Some(joined) = tasks.join_next().await {
        let result = joined??;
        timing.individual_ns.extend(result.individual_ns);
        timing.batches += result.batches;
    }
    let wall_ns = nanos(started.elapsed());
    let total_updates: usize = input.iter().map(|events| events.len()).sum();
    assert_eq!(timing.individual_ns.len(), total_updates);
    let active = footprint(dir)?;
    let read_results = reads(dir, shape, input).await?;
    if let Some(pool) = pool {
        pool.close().await;
    }
    let closed = footprint(dir)?;
    println!(
        "{}",
        serde_json::json!({
            "kind":"benchmark","shape":shape.name(),"workload":label,"sessions":input.len(),
            "updates":total_updates,"boundaries":timing.batches,"wall_ns":wall_ns,
            "wall_ns_per_update":wall_ns as f64 / total_updates as f64,
            "completion_latency":percentiles(timing.individual_ns),
            "active_disk":active,"closed_disk":closed,"reads":read_results,
        })
    );
    Ok(())
}

fn ready_to_kill(position: usize, batch_start: usize) -> Result<()> {
    let mut output = std::io::stdout().lock();
    writeln!(output, "ready {position} {batch_start}")?;
    output.flush()?;
    Ok(())
}

async fn child(dir: &Path, shape: Shape, position: usize, selector: u64) -> Result<()> {
    let data = generate(TURNS, SEED);
    if shape.is_file() {
        log_file::write(dir, 0, &data, shape, Some((position, selector)))?;
    } else {
        let pool = sqlite::start(dir, 1).await?;
        let mut connection = pool.acquire().await?;
        sqlite::write(&mut connection, 0, &data, shape, Some(position)).await?;
    }
    Err("child passed the requested kill point".into())
}

async fn kill_trial(
    root: &Path,
    shape: Shape,
    trial: usize,
    data: &[Update],
    position: usize,
    selector: u64,
) -> Result<()> {
    let dir = root.join(format!("{}-kill-{:02}", shape.name(), trial + 1));
    fs::create_dir(&dir)?;
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .arg("kill-child")
        .arg(&dir)
        .arg(shape.name())
        .arg(position.to_string())
        .arg(selector.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut output = tokio::io::BufReader::new(child.stdout.take().ok_or("missing child stdout")?);
    let mut signal = String::new();
    tokio::time::timeout(Duration::from_secs(120), output.read_line(&mut signal)).await??;
    let words: Vec<_> = signal.split_whitespace().collect();
    if words.len() != 3 || words[0] != "ready" || words[1].parse::<usize>()? != position {
        return Err(format!("invalid kill witness for {}: {signal:?}", shape.name()).into());
    }
    let batch_start = words[2].parse::<usize>()?;
    child.start_kill()?;
    let exit = child.wait().await?;
    assert_eq!(exit.signal(), Some(9), "fixture must end from SIGKILL");
    let before_recovery = footprint(&dir)?;
    let (actual, complete, tail) = if shape.is_file() {
        log_file::replay(&dir, 0)?
    } else {
        let mut connection = sqlite::reader(&dir).await?;
        let complete = batch_start - 1;
        (sqlite::read_open(&mut connection, 0).await?, complete, 0)
    };
    assert!(
        complete < position,
        "the interrupted update must remain uncommitted"
    );
    assert_eq!(
        actual,
        view(&data[..complete]),
        "reopened view must match the recovered update prefix"
    );
    println!(
        "{}",
        serde_json::json!({
            "kind":"kill","shape":shape.name(),"trial":trial+1,"attempted_position":position,
            "in_progress_batch_start":batch_start,"complete_updates":complete,"lost_updates":position-complete,
            "lost_completed_applications":position-1-complete,"trailing_bytes":tail,
            "items":actual.len(),"whole_reopened_view":true,"signal":exit.signal(),"before_recovery":before_recovery,
        })
    );
    Ok(())
}

fn print_recipe(label: &str, input: &[Arc<Vec<Update>>]) {
    let views: Vec<_> = input.iter().map(|updates| view(updates)).collect();
    println!(
        "{}",
        serde_json::json!({
            "kind":"recipe","workload":label,"sessions":input.len(),
            "items":views.iter().map(BTreeMap::len).sum::<usize>(),
            "updates":input.iter().map(|events|events.len()).sum::<usize>(),
            "final_payload_bytes":views.iter().flat_map(BTreeMap::values).map(|item|item.body.text.len()).sum::<usize>(),
            "final_json_body_bytes":views.iter().flat_map(BTreeMap::values)
                .map(|item|serde_json::to_vec(&item.body).expect("body serializes").len()).sum::<usize>(),
            "large_calls":views.iter().flat_map(BTreeMap::values).filter(|item|item.body.kind==Kind::Tool && item.body.text.len()==100_000).count(),
        })
    );
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [mode, dir, shape, position, selector] = args.as_slice()
        && mode == "kill-child"
    {
        return child(
            Path::new(dir),
            Shape::parse(shape)?,
            position.parse()?,
            selector.parse()?,
        )
        .await;
    }
    let [dir] = args.as_slice() else {
        return Err("pass one fresh data directory".into());
    };
    let root = Path::new(dir);
    fs::create_dir(root)?;
    let root = fs::canonicalize(root)?;
    let one = vec![Arc::new(generate(TURNS, SEED))];
    let long = vec![Arc::new(generate(TURNS * 10, SEED))];
    let concurrent = (0..10)
        .map(|sid| Arc::new(generate(TURNS, SEED + sid)))
        .collect::<Vec<_>>();
    let workloads = [
        ("1h", one.as_slice()),
        ("10h", long.as_slice()),
        ("10x1h", concurrent.as_slice()),
    ];
    for (label, input) in workloads {
        print_recipe(label, input);
    }
    let mut random = Seed(SEED ^ 0x5a17_d1e0);
    let kills = (0..ROUNDS)
        .map(|_| ((random.next() as usize) % one[0].len() + 1, random.next()))
        .collect::<Vec<_>>();
    for shape in Shape::ALL {
        for (label, input) in workloads {
            eprintln!("{} {label} throughput and reads", shape.name());
            throughput(
                &root.join(format!("{}-{label}", shape.name())),
                label,
                shape,
                input,
            )
            .await?;
        }
        eprintln!("{} kill trials", shape.name());
        for (trial, (position, selector)) in kills.iter().copied().enumerate() {
            kill_trial(&root, shape, trial, &one[0], position, selector).await?;
        }
    }
    Ok(())
}
