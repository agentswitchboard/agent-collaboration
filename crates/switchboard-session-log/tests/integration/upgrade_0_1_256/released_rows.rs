//! The v0.1.256 rows, built independently of the current store and codec.
use crate::session_log_fixtures::AT_MS;
use serde_json::{Value, json};
use sqlx::{
    Connection, SqliteConnection,
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use std::{borrow::Cow, path::Path};

pub(super) const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";
pub(super) const BLOB: &str = "019f0000-0000-7000-8000-0000000000bb";
// SHA-256 of the million 'a' bytes in the released body store.
const BODY_HASH: &str = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
pub(super) const TITLE: &str = "Release notes";
pub(super) const GOOD: u32 = 1000;
pub(super) const DAMAGED: u32 = 2000;
pub(super) const QUEUE: u32 = 3000;

pub(super) fn id(n: u32) -> String {
    format!("019f0000-0000-7000-8000-{n:012x}")
}

// v0.1.256 switchboard-session-log/src/event_codec.rs (SessionLogCodec::encode)
// stores the payload alone. command_events.rs defines the inner tags and fields.
// Use literal JSON throughout. No current event or receipt serializer seeds the DB.
fn command(body: Value) -> Value {
    json!({"kind":"command","command":body})
}

fn receipt(action: Value) -> Value {
    json!({"sender":SENDER,"contentSha256":"a".repeat(64),"action":action})
}

fn received(action: Value) -> Value {
    command(json!({"kind":"received","receipt":receipt(action)}))
}

pub(super) fn inline_part() -> Value {
    json!({"kind":"text","text":"go"})
}

// v0.1.256 switchboard-session-payloads/src/command_receipt.rs LargeBodyRef
// and decimal_count.rs (fullBytes is a decimal string).
pub(super) fn large_part() -> Value {
    json!({"kind":"byReference","preview":"aaa","bodyRef":{
        "blobId":BLOB,"mediaType":"text/plain","name":"paste.txt","fullBytes":"1000000",
        "sha256Hex":BODY_HASH,"partOrder":0
    }})
}

fn queued(order: u32, state: &str, part: Value) -> Value {
    let prompt = json!({"verb":{"kind":"queue"},"parts":[part],"expiresAtMs":1900000000000_u64});
    command(json!({"kind":"queued","queueOrder":order,"state":state,
        "receipt":receipt(json!({"kind":"prompt","prompt":prompt})),
        "authority":{"personId":SENDER,"workspaces":[]}}))
}

pub(super) type EventRow = (u32, Value);

// v0.1.256 prompt_delivery.rs saves HandedBack and QueuePaused together if
// Central goes away after the claim. Later, send-now releases only request 24.
pub(super) fn queue_events() -> Vec<EventRow> {
    let mut rows = Vec::new();
    for (request, order, text) in [(22, 1, "first"), (23, 2, "middle"), (24, 3, "last")] {
        let mut event = queued(order, "queued", json!({"kind":"text","text":text}));
        let Some(authority) = event.pointer_mut("/command/authority") else {
            panic!("queued event has no authority");
        };
        *authority = json!({
            "personId": SENDER,
            "ticket": {
                "organizationRevision":1, "personRevision":1,
                "signingKeyId":id(601), "expiresAtMs":1900000000000_u64
            },
            "workspaces":[{"workspaceId":id(602),"workspaceAuthEpoch":1,"allowanceGeneration":1}]
        });
        rows.push((request, event));
    }
    rows.extend([
        (22, command(json!({"kind":"claimed","turnId":id(322),"admissionId":id(522)}))),
        (22, command(json!({"kind":"handedBack","queueOrder":1,"entryVersion":2,"reason":"sessionStateChanged"}))),
        (22, command(json!({"kind":"queuePaused","reason":"authorityUnavailable"}))),
        (25, received(json!({"kind":"queueChange","targetRequestId":id(24),"expectedVersion":2,"change":"sendNow"}))),
        (25, command(json!({"kind":"entryChanged","targetRequestId":id(24),"change":"released"}))),
        (25, done()),
        (24, command(json!({"kind":"claimed","turnId":id(324),"admissionId":id(524)}))),
        (24, command(json!({"kind":"handedBack","queueOrder":3,"entryVersion":4,"reason":"turnRunning"}))),
    ]);
    rows
}

// v0.1.256 switchboard-session-command-service/src/prompt_delivery.rs saves
// Received + Claimed, then Placed + ItemFinished. User item layout from the
// tagged switchboard-session-payloads/contracts/Item.fixtures.json.
fn prompt_events(request: u32, order: u32) -> [EventRow; 4] {
    let turn = id(300 + request);
    let item = id(400 + request);
    let prompt = json!({"verb":{"kind":"start","auto":true},"parts":[inline_part()],"expiresAtMs":1900000000000_u64});
    [
        (request, received(json!({"kind":"prompt","prompt":prompt}))),
        (
            request,
            command(json!({"kind":"claimed","turnId":turn,"admissionId":id(500+request)})),
        ),
        (
            request,
            command(json!({"kind":"placed","turnId":turn,"itemId":item})),
        ),
        (
            request,
            json!({"kind":"itemFinished","item":{
                "id":item,"turn":turn,"order":order.to_string(),"firstSeenAtMs":AT_MS,
                "body":{"kind":"user","body":{"kind":"message","sender":SENDER,"text":{"cut":false,"text":"go"}}}
            }}),
        ),
    ]
}

// v0.1.256 queue_commands.rs records a change under the actor's request,
// while command_projection.rs also moves the target receipt to that event.
fn change(target: u32, action: &str, result: &str) -> [EventRow; 4] {
    let actor = target + 1;
    [
        (target, queued(1, "queued", inline_part())),
        (
            actor,
            received(
                json!({"kind":"queueChange","targetRequestId":id(target),"expectedVersion":1,"change":action}),
            ),
        ),
        (
            actor,
            command(json!({"kind":"entryChanged","targetRequestId":id(target),"change":result})),
        ),
        (actor, done()),
    ]
}

fn done() -> Value {
    command(json!({"kind":"ended","outcome":{"kind":"done"}}))
}

pub(super) fn released_events() -> Vec<EventRow> {
    let mut rows = Vec::new();
    // Exercise both intermediate states as well as complete placements.
    rows.extend(prompt_events(1, 1).into_iter().take(1));
    rows.extend(prompt_events(2, 1).into_iter().take(2));
    rows.extend(prompt_events(3, 1));
    rows.extend(prompt_events(4, 2));
    // v0.1.256 stop_and_status.rs records output_seen and status retirements.
    rows.push((4, command(json!({"kind":"seenAtAgent"}))));
    // v0.1.256 session_actions.rs records the title between claim and success.
    rows.extend([
        (5, received(json!({"kind":"rename","title":TITLE}))),
        (5, command(json!({"kind":"claimed","admissionId":id(505)}))),
        (5, json!({"kind":"titleChanged","title":TITLE})),
        (5, done()),
    ]);
    rows.extend(prompt_events(6, 3).into_iter().take(2));
    rows.push((
        6,
        command(json!({
            "kind":"ended",
            "outcome":{"kind":"failedBeforeEffect","reason":"permissionWithdrawn"}
        })),
    ));
    // v0.1.256 command_events.rs Refused and Retired (no stage).
    rows.push((
        7,
        command(json!({
            "kind":"refused","sender":SENDER,"contentSha256":"a".repeat(64),"reason":"queueFull"
        })),
    ));
    rows.push((
        8,
        command(
            json!({"kind":"retired","sender":SENDER,"routerRunId":id(600),"confirmedThrough":20}),
        ),
    ));
    // v0.1.256 queue_commands.rs expiry, delete, pull-back and resume.
    rows.push((9, queued(1, "queued", inline_part())));
    rows.push((
        9,
        command(json!({"kind":"entryChanged","targetRequestId":id(9),"change":"expired"})),
    ));
    rows.extend(change(10, "delete", "cancelled"));
    rows.extend(change(12, "pullBack", "pulledBack"));
    rows.extend([
        (14, queued(1, "paused", inline_part())),
        (15, received(json!({"kind":"resumeQueue"}))),
        (15, command(json!({"kind":"queueResumed"}))),
        (15, done()),
        (16, queued(2, "queued", large_part())),
        (17, queued(3, "paused", inline_part())),
    ]);
    rows
}

// v0.1.256 command_projection.rs stored_state, open_receipt and set_state.
// Request, stored state, opening and latest event numbers, turn suffix, refusal.
// Resumed is a synthetic vocabulary check. The release knows the spelling but
// QueueResumed normally writes queued to the receipt and increments the version.
pub(super) type ReceiptRow = (
    u32,
    &'static str,
    u32,
    u32,
    Option<u32>,
    Option<&'static str>,
);
pub(super) const RECEIPTS: &[ReceiptRow] = &[
    (1, "received", 1, 1, None, None),
    (2, "claimed", 2, 3, Some(302), None),
    (3, "placed", 4, 6, Some(303), None),
    (4, "seenAtAgent", 8, 12, Some(304), None),
    (5, "ended", 13, 16, None, None),
    (
        6,
        "failedBeforeEffect",
        17,
        19,
        Some(306),
        Some("permissionWithdrawn"),
    ),
    (7, "refused", 20, 20, None, Some("queueFull")),
    (8, "retired", 21, 21, None, None),
    (9, "expired", 22, 23, None, None),
    (10, "cancelled", 24, 26, None, None),
    (11, "ended", 25, 27, None, None),
    (12, "pulledBack", 28, 30, None, None),
    (13, "ended", 29, 31, None, None),
    (14, "resumed", 32, 34, None, None),
    (15, "ended", 33, 35, None, None),
    (16, "queued", 36, 36, None, None),
    (17, "paused", 37, 37, None, None),
];
pub(super) const QUEUE_RECEIPTS: &[ReceiptRow] = &[
    (22, "paused", 1, 6, None, None),
    (23, "paused", 2, 6, None, None),
    (24, "queued", 3, 11, None, None),
    (25, "ended", 7, 9, None, None),
];

// v0.1.256 session_rows.rs and session_log_commit.rs write the header, history,
// numbered event envelope and finished item index with these column names.
async fn write_history(db: &mut SqliteConnection, base: u32, key: &str, events: &[EventRow]) {
    sqlx::query(
        "INSERT INTO session_headers (session_log_id,session_key,current_history_id,
         central_session_id,workspace_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?)",
    )
    .bind(id(base))
    .bind(key)
    .bind(id(base + 1))
    .bind((base == QUEUE).then(|| id(603)))
    .bind((base == QUEUE).then(|| id(602)))
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(&mut *db)
    .await
    .expect("header");
    sqlx::query(
        "INSERT INTO session_histories (history_id,session_log_id,newest_event_number,
         next_item_place,start_may_be_missing,replaced,created_at,updated_at)
         VALUES (?,?,?,?,0,0,?,?)",
    )
    .bind(id(base + 1))
    .bind(id(base))
    .bind(i64::try_from(events.len()).expect("length"))
    .bind(match base {
        GOOD => 3,
        DAMAGED => 2,
        _ => 1,
    })
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(&mut *db)
    .await
    .expect("history");
    for (offset, (request, body)) in events.iter().enumerate() {
        let number = u32::try_from(offset).expect("offset") + 1;
        let event_id = id(base + 100 + number);
        let item = &body["item"];
        let turn = item["turn"]
            .as_str()
            .or_else(|| body.pointer("/command/turnId").and_then(Value::as_str));
        let text = if base == DAMAGED && number == 1 {
            "{".to_owned()
        } else {
            body.to_string()
        };
        sqlx::query(
            "INSERT INTO session_events (event_id,history_id,event_number,format_version,encoding,
                     request_id,event_kind,item_id,turn_id,body,created_at,updated_at)
                     VALUES (?,?,?,1,'plainJson',?,?,?,?,?,?,?)",
        )
        .bind(&event_id)
        .bind(id(base + 1))
        .bind(i64::from(number))
        .bind(id(*request))
        .bind(body["kind"].as_str().expect("kind"))
        .bind(item["id"].as_str())
        .bind(turn)
        .bind(text)
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut *db)
        .await
        .expect("event");
        if let Some(item_id) = item["id"].as_str() {
            sqlx::query(
                "INSERT INTO session_items (item_row_id,history_id,item_id,turn_id,place,
                 item_state,latest_event_id,created_at,updated_at)
                 VALUES (?,?,?,?,?,'finished',?,?,?)",
            )
            .bind(id(base + 200 + number))
            .bind(id(base + 1))
            .bind(item_id)
            .bind(turn)
            .bind(item["order"].as_str().expect("place"))
            .bind(event_id)
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("item");
        }
    }
}

async fn write_receipt(db: &mut SqliteConnection, base: u32, row: ReceiptRow) {
    let (request, state, first, last, turn, refusal) = row;
    sqlx::query(
        "INSERT INTO session_command_receipts (receipt_row_id,session_log_id,history_id,
         request_id,sender_person_id,content_sha256,receipt_state,receipt_event_id,
         latest_event_id,turn_id,refusal_code,created_at,updated_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(id(base + 300 + request))
    .bind(id(base))
    .bind(id(base + 1))
    .bind(id(request))
    .bind(SENDER)
    .bind((state != "retired").then(|| "a".repeat(64)))
    .bind(state)
    .bind(id(base + 100 + first))
    .bind(id(base + 100 + last))
    .bind(turn.map(id))
    .bind(refusal)
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(db)
    .await
    .expect("receipt");
}

pub(super) async fn write_released_log(path: &Path, events: &[EventRow], queue: &[EventRow]) {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await
    .expect("create WAL log");
    let released = Migrator {
        migrations: Cow::Owned(
            sqlx::migrate!("./migrations")
                .iter()
                .filter(|m| m.version <= 20261224010000)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert_eq!(
        released.iter().map(|m| m.version).collect::<Vec<_>>(),
        [
            20261207000000,
            20261208000000,
            20261210000000,
            20261224000000,
            20261224010000,
        ]
    );
    released.run(&mut db).await.expect("released migrations");
    write_history(&mut db, GOOD, "good", events).await;
    for &row in RECEIPTS {
        write_receipt(&mut db, GOOD, row).await;
    }
    write_history(&mut db, DAMAGED, "damaged", &prompt_events(18, 1)).await;
    write_receipt(&mut db, DAMAGED, (18, "placed", 1, 3, Some(318), None)).await;
    // A separate session died between a queued claim and its answer.
    let orphan = [
        (40, queued(1, "queued", inline_part())),
        (
            40,
            command(json!({"kind":"claimed","turnId":id(340),"admissionId":id(540)})),
        ),
    ];
    write_history(&mut db, 4000, "orphan", &orphan).await;
    write_receipt(&mut db, 4000, (40, "claimed", 1, 2, Some(340), None)).await;
    write_history(&mut db, QUEUE, "queue", queue).await;
    for &row in QUEUE_RECEIPTS {
        write_receipt(&mut db, QUEUE, row).await;
    }

    // v0.1.256 command_projection.rs apply_command and apply_command_indexes.
    // Hand-back preserves the original queued event. Only the middle index
    // row is damaged (version zero), so its full event history stays readable.
    for (base, request, order, version, paused, number) in [
        (GOOD, 14, 1, 2, 0, 32),
        (GOOD, 16, 2, 1, 0, 36),
        (GOOD, 17, 3, 1, 1, 37),
        (QUEUE, 22, 1, 3, 1, 1),
        (QUEUE, 23, 2, 0, 1, 2),
        (QUEUE, 24, 3, 4, 0, 3),
    ] {
        sqlx::query(
            "INSERT INTO session_waiting_prompts (waiting_row_id,session_log_id,request_id,
                     queue_order,entry_version,paused,queued_event_id,created_at,updated_at)
                     VALUES (?,?,?,?,?,?,?,?,?)",
        )
        .bind(id(700 + request))
        .bind(id(base))
        .bind(id(request))
        .bind(order)
        .bind(version)
        .bind(paused)
        .bind(id(base + 100 + number))
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut db)
        .await
        .expect("waiting");
    }
    sqlx::query(
        "INSERT INTO session_titles (title_row_id,session_log_id,title,title_event_id,
                 title_event_number,created_at,updated_at) VALUES (?,?,?,?,15,?,?)",
    )
    .bind(id(800))
    .bind(id(GOOD))
    .bind(TITLE)
    .bind(id(GOOD + 115))
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(&mut db)
    .await
    .expect("title");
    // v0.1.256 body_blobs.rs insert_body stores the full referenced bytes as a BLOB.
    sqlx::query(
        "INSERT INTO session_body_blobs (blob_id,session_log_id,request_id,sha256_hex,
                 media_type,name,full_bytes,is_text,body,released,created_at,updated_at)
                 VALUES (?,?,?,?,'text/plain','paste.txt',1000000,1,?,0,?,?)",
    )
    .bind(BLOB)
    .bind(id(GOOD))
    .bind(id(16))
    .bind(BODY_HASH)
    .bind(vec![b'a'; 1_000_000])
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(&mut db)
    .await
    .expect("body");
    db.close().await.expect("close released file");
}
