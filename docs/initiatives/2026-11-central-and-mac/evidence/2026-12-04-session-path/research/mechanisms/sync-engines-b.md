# Sync engines B: LiveStore, Linear, PowerSync, by mechanism (4 December)

Lane: mechanisms / sync-engines (b). Evidence only, no design recommendation.

Scratch and clones: `/private/tmp/claude-501/research-2026-12-04/mechanisms/sync-engines/`

| Clone | Commit | Commit date |
| --- | --- | --- |
| `livestore` (livestorejs/livestore) | `b7e3d4a777128e8720f1a128b5ee5c41d1c16285` | 2026-11-25 |
| `powersync-js` | `a70a6029ce475b82988f921e94d322aba432b695` | 2026-12-01 |
| `powersync-service` | `5ef6da2ca062865753120e0568ff40da1f3abc73` | 2026-12-04 |
| `reverse-linear-sync-engine` (wzhudev, third party) | `45dc91e78e03300b69cc088057a28c42cee35a41` | 2025-06-02 |

Paths written `LS:` are relative to `livestore/`, `PSJ:` to `powersync-js/`, `PSS:` to `powersync-service/`, and `RL:` to `reverse-linear-sync-engine/`. All of these sit under the scratch folder.

The PowerSync docs I extracted are saved in `.../sync-engines/ps-docs/doc0-2.md` (protocol, consistency and client architecture).

How to read the labels:

- **OBSERVED** means I read the source myself.
- **SOURCE** means a primary doc or a builder's own write-up or talk.
- **LEAD** means a third-party write-up. Per COMMON.md it is not an anchor. I use it where nothing primary exists, and say so.
- **INFERRED** means my own reasoning, and I name what it rests on.
- **UNRESOLVED** means I could not establish it.

I ran nothing. Everything here comes from reading source and docs. No benchmarks.

---

## One-screen comparison

| | LiveStore | Linear (LSE) | PowerSync |
| --- | --- | --- | --- |
| What crosses the wire | Up and down: named **events** `{seqNum, parentSeqNum, name, args}`. Never rows. | Up: **mutations** (GraphQL, batched); each returns only `lastSyncId`. Down: **sync actions**, row-level I/U/D/A/... carrying the full model data, each with a global sync ID. | Up: **row CRUD ops** (PUT/PATCH/DELETE) through *your* backend API, not PowerSync. Down: per-bucket **row ops** (PUT/REMOVE) plus **checkpoints** with per-bucket checksums. |
| Near-side store | OPFS SQLite (eventlog DB plus state DB) in a leader worker, and an in-memory SQLite copy in every tab. Kept forever: no compaction. | IndexedDB per workspace (model tables, `__transactions`, sync actions) plus a MobX in-memory object pool, loaded lazily. | SQLite: `ps_oplog` (per-bucket op history), `ps_data__*` (materialised rows), `ps_crud` (upload queue). |
| Own input before confirmation | Synchronous commit into the session's in-memory SQLite. Pending events are **rebased** (rolled back and replayed) when upstream moves. | The in-memory model mutates at once. The transaction is queued and persisted. Conflicting server deltas cause **rebase** (LWW). Rejection causes `rollback`. | Local SQLite write applied at once and queued in `ps_crud`. While the queue is non-empty the client **does not advance** to new server checkpoints. |
| Live fan-out batching | No timers. Batching is a natural effect of one-in-flight (10 / 50 / 100 events per hop). | Client batches mutations **per microtask**. Server broadcasts per delta packet. | Client upload throttle **1000 ms**. Server checkpoint loop yields **10 ms**. Keepalive **20 s**. |
| First open | Full eventlog replay from the backend (paginated). Local: a snapshot fast path from OPFS. | Full bootstrap (streamed JSON, served from a cache snapshot) or local bootstrap plus delta. Partial / lazy loading for large models. | Initial sync of current (compacted) bucket ops. **Prioritized sync** (0 to 3). On-demand stream subscriptions with TTL. |
| Resume | Persisted backend head plus opaque provider metadata. Full wipe only on `backendId` mismatch. | `lastSyncId` checkpoint, then a streamed delta. Full bootstrap when there is no `lastSyncId` or models are outdated. | Per-bucket `after` op ID. A checksum mismatch re-downloads that bucket. |

---

## 1. LiveStore (deep)

Primary anchors:

- The repo's own docs (`LS:docs/src/content/docs/...`).
- The repo's own contributor specs (`LS:context/02-system/...`). These specs cite file:line into the code, and I spot-checked those lines against the code (see the OBSERVED rows below).
- The source code.

### Q1. Where is the cut?

**SOURCE.** Events cross the network, not database rows.

> "it syncs events across clients (via a central sync backend) and then materializes the events in the local SQLite database. This means LiveStore isn't syncing the SQLite database itself"

This is `LS:docs/src/content/docs/building-with-livestore/syncing.mdx:12`.

An event is `seqNum`, `parentSeqNum`, `name` and `args` (`syncing.mdx:20-24`).

**SOURCE.** The provider contract is exactly `connect / pull(cursor,{live}) / push(batch) / ping` plus `isConnected` (`LS:context/02-system/03-sync/spec.md:36-46`).

The backend is the single ordering authority:

> "it accepts a push iff the batch's first event chains onto its current head, else it answers `ServerAheadError` ... Clients assign sequence numbers; the backend never renumbers."

This is `spec.md:23-26`.

**SOURCE.** There are three hops, each running the same state machine: client session ⇄ leader thread ⇄ sync backend (`spec.md:15-20`, `syncing.mdx:33-34`).

Client-session-only events are "not synced to the sync backend" (`syncing.mdx:59`).

**OBSERVED.** The sequence number is a composite `{global, client, rebaseGeneration}`, compared global > client > rebaseGeneration. See `LS:packages/@livestore/common/src/schema/EventSequenceNumber/client.ts:37-71`. The global part is "assigned by the sync backend" (`.../global.ts:3`). In practice the client proposes it and the backend arbitrates (spec R01).

### Q2. What is kept on the near side?

**SOURCE.** The leader worker owns two OPFS SQLite databases:

- `state<schemaHash>.db`
- `eventlog.db`

Both are on the AccessHandlePool VFS. See `LS:context/02-system/04-runtime/01-web/01-persistence/spec.md:14-26`.

If OPFS is unavailable (for example in private browsing), the leader falls back to in-memory databases with a boot warning (`:32-41`).

**SOURCE.** Every tab or session holds an **in-memory** SQLite copy so that queries are synchronous:

> "An in-memory SQLite database runs in each client session ... so queries are synchronous ... assumes app data fits in memory."

This is `LS:docs/src/content/docs/understanding-livestore/design-decisions.md:34-37`.

**SOURCE.** The eventlog is kept indefinitely: "Compaction isn't implemented yet" (`syncing.mdx:121-124`). The roadmap lists "Eventlog compaction #136" (`misc/state-of-the-project.md:39`).

**SOURCE.** A state DB is derived data. A schema change opens a fresh file named by the schema hash, and the leader rebuilds it from the local eventlog (`01-persistence/spec.md:18-23`).

### Q3. How does live state travel? Batching and rate limits

**OBSERVED.** There are no time-based throttles or debounces on the sync path.

I grepped `common/src`, `livestore/src` and `sync-cf/src` for `debounce` and `throttle`. The only hit is devtools at 20 ms (`LS:packages/@livestore/livestore/src/store/devtools.ts:133`).

Batching comes from size caps plus "one operation in flight per hop":

| What | Value | Where |
| --- | --- | --- |
| Session → leader admission per leader turn | 10 events | `LS:packages/@livestore/common/src/leader-thread/LeaderSyncProcessor.ts:148` (`localPushBatchSize ?? 10`) |
| Leader → backend push batch | 50 events | `LeaderSyncProcessor.ts:149` (`backendPushBatchSize ?? 50`), sliced at `:207` |
| Concurrent provider pushes / pulls | at most 1 each | spec `02-processors/spec.md:135`, `:164` |
| Pages read ahead of durability | 16 | `LeaderSyncProcessor.ts:798` (`MAX_PAGES_AHEAD = 16`), `:996` |
| Session applies pulls in steps of | 32 events | `LS:packages/@livestore/common/src/sync/ClientSessionSyncProcessor.ts:937` (`PULL_CHUNK_SIZE = 32`). A step widens to the pending count when a rebase replays pending (`:666`). |
| Cloudflare transport cap | 100 events per message, 900,000 bytes per frame | `LS:packages/@livestore/sync-cf/src/common/constants.ts:9,17-18`. The comment says: "Empirically, frames just below 1MB can fail on hibernated DO WebSockets" |
| WebSocket ping | every 10 s, timeout 10 s | `LS:packages/@livestore/sync-cf/src/client/transport/ws-rpc-client.ts:96,118` |
| HTTP transport fallback | polling ~5 s, 10 s request timeout | `LS:context/02-system/03-sync/03-cf/spec.md:75` |

**SOURCE.** Queued upstream pages are **coalesced** into one batch, so pending local events are rebased once per pull rather than once per page (`02-processors/spec.md:109-114`, `coalesceUpstreamBatches`).

**SOURCE.** Down-link liveness: the WebSocket transport is a "server-held stream (`live` flag + `Stream.never`), pushed chunks" (`03-cf/spec.md:74`). Providers that cannot stream are polled (`spec.md:53-55`).

### Q4. Own input before confirmation; correcting a wrong guess

**SOURCE + OBSERVED.** `store.commit` is synchronous. It assigns sequence numbers from the local head, materialises into the session's in-memory SQLite inside one SAVEPOINT, then queues a push to the leader. The relevant passages:

> "`Store.commit` runs `processor.commit` ... synchronously via `Effect.runSyncWith`"

> "No browser task runs before `store.commit` returns"

Both are from `02-processors/spec.md:317-329`.

The leader's acknowledgement means "durable, published, and scheduled for the backend — not backend-accepted" (`:130-131`).

**SOURCE.** The correction mechanism is a git-style rebase:

> "pull: origin advanced? → re-parent my pending commits on the new head; push: ... backend either appends them in order or tells me I'm behind (→ pull first, then retry)"

This is `LS:context/02-system/03-sync/intuition.md:12-16`.

**OBSERVED.** A rebase rolls the materialisation journal back to the first rolled-back event's parent, deletes those eventlog rows, then re-materialises upstream events followed by the replayed pending events. See `LS:packages/@livestore/common/src/leader-thread/LeaderPersistence.ts:116-127`.

**OBSERVED.** The session does the same in one savepoint per 32-event step (`02-processors/spec.md:349-356`).

**OBSERVED.** On `ServerAheadError` the push moves to `awaiting-pull` and is never retried in place:

> "Pulling first will either confirm or rebase these events"

This is `LeaderSyncProcessor.ts:628-638`.

**SOURCE.** No conflict resolution exists beyond total order: "Merge conflict handling isn't implemented yet" (`syncing.mdx:118`).

**INFERRED.** There is no business-rule rejection path. The error taxonomy (`spec.md:68-73`) has ordering, offline and backend-identity errors, but no "server refused this event". A "wrong guess" therefore means *wrong order*, fixed by replay. It never means a discarded write. Determinism is guarded in development by materializer hash comparison (`02-processors/spec.md:390-400`).

### Q5. How is the first open made fast?

**SOURCE.** On a warm start, a tab reads the persisted state DB directly from OPFS and imports it into its in-memory DB. It does not ask the leader for a snapshot:

> "a booting session reads the persisted state DB directly from OPFS (`readPersistedStateDbFromClientSession`) instead of requesting a `GetRecreateSnapshot` from the leader"

This is `01-persistence/spec.md:43-55`.

The fallback snapshot is a full SQLite `export()` of the state DB (`LS:packages/@livestore/adapter-web/src/web-worker/leader-worker/make-leader-worker.ts:316-328`).

**OBSERVED.** Initial network sync is either `Skip` or `Blocking{timeout}` (`LS:packages/@livestore/common/src/leader-thread/types.ts:36-46`).

**INFERRED**, from no compaction (`syncing.mdx:121`) and a pull starting at the persisted cursor (`02-processors/spec.md:164-166`). A cold client has no server-side snapshot or partial sync. It pulls the **whole eventlog** from the beginning, paginated, and replays it.

**SOURCE.** Partial sync is not offered: "LiveStore assumes a 1:1 mapping between an eventlog and a SQLite database" (`syncing.mdx:128`).

### Q6. Dropped link and return

**SOURCE.** The cursor is the persisted backend head plus provider-opaque metadata (`syncMetadataJson`). It is persisted in the same transaction as the event inserts (`02-processors/spec.md:164-166`, `:246-252`).

**OBSERVED.** The cursor is read at `LeaderSyncProcessor.ts:1009`.

**OBSERVED.** Retry backoff is `min(30 s, 1 s·2^(attempt-1))` (`LeaderSyncProcessor.ts:1372`). The pull retry is jittered ×0.8–1.2 (`:232`) and wakes immediately on an `isConnected` false→true transition (`:227-249`).

**SOURCE.** Offline is not a mode:

> "Pending events wait indefinitely; offline is a longer gap between pulls, not a mode."

This is `intuition.md:72-73`.

**SOURCE.** A full wipe happens only on **backend identity change**. The client stores `backendId`; on mismatch, the default `onBackendIdMismatch: 'reset'` clears the local eventlog and state DBs and shuts down (`syncing.mdx:132-161`; `LeaderSyncProcessor.ts:90`).

A schema change rebuilds the state DB from the *local* eventlog, not from the network (`01-persistence/spec.md:18-23`).

### Q7. Published numbers

**SOURCE.** LiveStore runs Playwright perf tests (latency and memory on a minimal React app, modelled on js-framework-benchmark). Results go to a public Grafana dashboard (`LS:tests/perf/README.md`, `LS:docs/src/content/docs/misc/performance.md:11-25`).

**UNRESOLVED.** I did not open the dashboard, so I have no numbers. The repo contains no committed result numbers.

`tests/perf-eventlog/README.md` says the streaming perf harness "still require[s] more work before ... meaningful tracking in CI". It uses 10K and 100K-event snapshots.

"Syncing latency & throughput" is listed as current focus (`state-of-the-project.md:34`).

The only measured-sounding numbers are the transport constants above: the 900 kB frame margin is "empirically" chosen.

---

## 2. Linear sync engine (LSE)

Anchors, in order of strength:

- Linear's own engineering post (2026-08-18): *Rebuilding Linear's delta sync read path*, https://linear.app/now/rebuilding-delta-sync-read-path. Primary, written.
- Tuomas Artman (CTO) on devtools.fm #61: https://www.devtools.fm/episode/61. The builder's own words, in an auto-style transcript.
- Linear changelog: https://linear.app/changelog/page/17.
- The *Scaling the Linear Sync Engine* page is only a video wrapper with no text content (https://linear.app/now/scaling-the-linear-sync-engine).
- The wzhudev reverse-engineering (`RL:README.md`) is a **LEAD**. It is third party, from a minified 2024 client. Tuomas is quoted in its header calling it "pretty awesome (and correct)" (`RL:README.md:3-7`, linking x.com/artman and HN). That endorsement raises confidence, but it is still not a builder write-up and it may be stale.

### Q1. Where is the cut?

**SOURCE.** Downstream is an application-level log of sync actions:

> "Each sync action has an ordered ID, the affected model, the type of change, routing metadata, and the data a client must apply. These sync actions form an application-level log that clients replay into their local databases. ... Each workspace has its own immutable ordered sync action log"

Source: linear.app/now/rebuilding-delta-sync-read-path.

**LEAD** (RL:README.md:1300-1360, observed payloads). Each action carries `id` (sync ID), `modelName`, `modelId`, `action` ∈ {I, U, A, D, C, G, S, V}, and `data`. The `data` field is the **full model row**, not a field diff. One mutation fans out into several actions; the example shows Issue U plus IssueHistory I plus Activity I.

**LEAD** (RL:README.md:1126-1200). Upstream is GraphQL mutations batched into one request. Each mutation returns only `{ lastSyncId }`. The resulting data comes back through the delta stream, including to the author.

**SOURCE** (devtools.fm #61, Tuomas):

> "it'll send back the last sync id ... And then the client starts waiting on sync and ... counts through all the packets that come in until we hit that."

### Q2. What is kept on the near side?

**SOURCE.**

> "Each client maintains a local database so that creating an issue, changing its status, or navigating a workspace doesn't require a network round trip."

Source: linear.app/now/rebuilding-delta-sync-read-path.

**SOURCE** (devtools.fm #61):

> "whenever you refresh ... We load it all, all stored on the ... disk, and then ... load it from disk into ... memory."

**LEAD** (RL:README.md:977-988). There are IndexedDB databases `linear_databases` and `linear_database_<id>`, holding model tables, metadata and a `__transactions` table. Memory is a MobX object pool (`modelLookup` map). Models have load strategies:

- instant
- lazy
- partial
- explicitlyRequested
- local

**LEAD** (RL:README.md:1205-1207, 1231). The local model tables are never written by local edits, only by server deltas:

> "client-side operations will never directly modify the tables in the local database! Instead, they only alter in-memory models"

The rationale given is that the local DB is a subset of the server's single source of truth.

### Q3. How does live state travel? Batching and rate limits

**LEAD** (RL:README.md:1084-1112). The client queues transactions in `createdTransactions`. A **microtask** scheduler moves them to `queuedTransactions`, so "transactions created within the same event loop will share the same `batchIndex`". They are then sent in batches, subject to a queue-depth limit and a GraphQL mutation size threshold.

**UNRESOLVED.** The exact limits and timer values. The write-up gives none. The annotated `RL:code/Root.js` dump in the clone did not contain the `TransactionQueue` identifiers I searched for:

- `executingTransactions`
- `createdTransactions`
- `graphQLMutationPrepared`

The grep returned nothing.

**LEAD** (RL:README.md:1246-1286). Down-link: one WebSocket, with delta packets of sync actions broadcast to all connected clients including the author. Packets are applied strictly one at a time under `updateLock.runExclusive` (`:1460`).

**SOURCE.** Server-side scale is up to "close to one million sync actions per day" for the largest workspaces (linear.app/now/rebuilding-delta-sync-read-path).

**UNRESOLVED.** No source states whether the server coalesces or rate-limits live broadcast.

### Q4. Own input before confirmation; correcting a wrong guess

**LEAD** (RL:README.md:1004-1010, 1031-1037). Property assignment updates the in-memory model immediately. `save()` creates an `UpdateTransaction` that holds the old value. Transactions are persisted to `__transactions` so they survive a reload, and are replayed into memory on restart (`:1209-1221`).

**LEAD** (RL:README.md:1200-1203, 1425-1436). After a successful response, a transaction waits in `completedButUnsyncedTransactions` until the delta carrying its `lastSyncId` arrives.

When a server delta touches a field that a pending `UpdateTransaction` also changed, LSE **rebases**: it updates the transaction's `original` and re-applies the local value. The write-up calls this last-writer-wins and "similar to Operational Transformation".

If the server rejects a mutation, `transactionCompleted` is called with an error and the transaction's `rollback` undoes the in-memory change.

**LEAD** (`:1222-1225`). Persisted transactions can be re-sent after a crash. Some are not idempotent, so this produces errors such as "You can't delete a model that doesn't exist."

### Q5. How is the first open made fast?

**SOURCE** (devtools.fm #61, Tuomas). On first login:

> "we make what we call a bootstrap call to the backend saying ... give me all the objects ... as a JSON blob, and the server will look at ... what the access control says"

Bootstrap and delta catch-up moved from GraphQL to a **streaming REST** endpoint because tens of thousands of packets "would just crash the memory of your graphical servers". The endpoint pipes a DB cursor straight through:

> "the rest endpoint would stream them to the client and then immediately forget"

Bootstrap is served from **periodic cached snapshots**, which are safe because the client catches up with delta sync afterwards:

> "we can take a snapshot every now and then. Um, save that in some cache ... the clients can already catch up ... through Delta Sync"

**LEAD** (RL:README.md:551-566, 623-680). There are three bootstrap types:

- full
- local (from IndexedDB plus delta)
- partial

A full bootstrap response ends with `_metadata_` holding `"method":"mongo"` (the snapshot cache), `lastSyncId` and `subscribedSyncGroups`. In late 2024 bootstrap was split into multiple cacheable requests (`splitToCacheableRequests`).

Partial bootstrap loads a subset by sync group and model. Example: `type=partial&...&syncGroups=...&onlyModels=Issue,Attachment` (`:956-962`).

Lazy hydration fetches, for example, an issue's comments only when viewed (`:722`).

**SOURCE** (changelog, linear.app/changelog/page/17). Warm ("pre-warmed") starts were optimised by:

> "Lazy loading parts of the application and data that are used infrequently"

> "Pre-warmed startups account for most sessions"

### Q6. Dropped link and return

**SOURCE.**

> "the client sends a checkpoint containing the ID of the last change it applied. Delta sync uses that checkpoint to retrieve only what has changed in the meantime."

> "a client that's been offline for only a few hours can return hundreds of thousands of sync actions behind."

Both from linear.app/now/rebuilding-delta-sync-read-path.

The server filters the range by sync groups (access) and **sync subscriptions** ("narrow that further to the models and views the client currently needs"). It serves a two-stage pipeline:

1. A metadata scan, with access checks, deduplication and packet transformations applied.
2. Late enrichment from Postgres, streamed in order.

On staleness of the secondary index:

> "Postgres serves a small, authoritative slice at the head of the sync action log, while turbopuffer serves the larger historical range behind it. The two ranges intentionally overlap, and the server deduplicates"

**SOURCE.** What can force a full bootstrap: "nor should large permission and subscription sets force clients into a full bootstrap". This implies such sets did, or could, force one. **INFERRED** from that sentence.

**LEAD** (RL:README.md:551-555). The client does a full bootstrap when:

- no stores are ready, or
- `lastSyncId` is undefined, or
- "Models are outdated" while online (a schema or database-version change).

On WebSocket handshake the client compares the server `lastSyncId` with its own and fetches the missing deltas (`:1255-1258`).

**SOURCE** (devtools.fm #61). The snapshot age is bounded by what the client has seen:

> "if the client has ... only seen the last ... 20 minutes of ... sync packets, then you can't load from a snapshot that is older than that."

### Q7. Published numbers

**SOURCE** (rebuilding-delta-sync-read-path, measured in production):

- Change-data-capture replication from Postgres to turbopuffer takes "roughly one second at p50 and a few seconds at p95".
- More than 20 TB of sync actions.
- Up to about 1M sync actions per day per largest workspace.
- After the change, catch-up p95/p99 stayed "largely flat as workspace size increased". A chart is shown; no absolute milliseconds are given in the text.
- Validated in shadow mode by comparing sync-action ID sets.

**SOURCE** (changelog page 17, measured on Linear's own workspace of "around 4000 issues and hundreds of projects"; relative only):

| Measure | Safari | Other browsers / desktop |
| --- | --- | --- |
| Startup to active issues | 59% faster | 40–50% faster |
| Startup to huge backlog | 82% faster | 60–65% faster |

Memory was 70–80% more efficient.

**SOURCE.** The 2026-03-24 incident post-mortem says about 7,000 full client bootstraps occurred in about a one-hour window: https://linear.app/now/linear-incident-on-mar-24th-2026. Seen via search snippet only; I did not open the page.

**LEAD.** "10,000 users on an $80/month server keep the CPU almost idle". This is an Evil Martians recap of Tuomas's Local-First Conf 2024 talk (https://evilmartians.com/chronicles/recapping-the-first-local-first-conference-in-15-minutes). It is not verified against the talk.

**UNRESOLVED.** I found no absolute bootstrap or delta latency in milliseconds, and no client-perceived mutation round-trip time.

---

## 3. PowerSync (brief to medium)

Anchors:

- docs.powersync.com pages: architecture/powersync-protocol, architecture/consistency, architecture/client-architecture, sync/streams/*, resources/performance-and-limits, maintenance-ops/replication-lag.
- `powersync-service` and `powersync-js` source.

Note that much client sync logic now lives in a Rust SQLite core extension (`core-instruction.ts` in PSJ). I did not clone that.

### Q1. Where is the cut?

**SOURCE.** Down: rows grouped into **buckets**.

> "Each bucket keeps an ordered list of changes to rows within the bucket (operation history) — generally as `PUT` or `REMOVE` operations."

The stream protocol has three message kinds:

> "Checkpoint available: A new checkpoint ID, with a checksum for each bucket ... Data: New operations for the above checkpoint for each relevant bucket, starting from the last operation ID as sent by the client. ... Checkpoint complete"

Both quotes are from docs.powersync.com/architecture/powersync-protocol.

**SOURCE.** Up: does **not** go through PowerSync. Mutations are recorded as `PUT`, `PATCH` or `DELETE` per client transaction into an upload queue, and an app-supplied `uploadData()` calls *your* backend API (architecture/consistency; architecture/client-architecture).

The service then sees the write through change-data-capture replication from the source DB (architecture/powersync-service).

### Q2. What is kept on the near side?

**SOURCE** (architecture/client-architecture). SQLite on disk holds:

- `ps_oplog`: operation history per bucket.
- `ps_data__<table>`: rows as JSON, exposed through views.
- `ps_crud`: the upload queue.
- `ps_updated_rows`
- `ps_buckets`

> "The copy of the row in `ps_oplog` may be newer than the one in `ps_data__` ... When a full checkpoint has been downloaded, data is copied over from `ps_oplog`"

**OBSERVED.** The `ps_crud` FIFO is read with `SELECT * FROM ps_crud ORDER BY id ASC LIMIT 1` (`PSJ:packages/shared-internals/src/client/sync/bucket/SqliteBucketStorage.ts:119`).

**SOURCE + OBSERVED.** Stream subscriptions have a TTL. After the last unsubscribe "the ttl starts ticking and will eventually evict the stream" (`PSJ:packages/common/src/client/sync/sync-streams.ts:66-72,93-97`).

**UNRESOLVED.** The default TTL value. It lives in the Rust core and I did not check it.

### Q3. How does live state travel? Batching and rate limits

| What | Value | Where |
| --- | --- | --- |
| Client CRUD upload throttle | 1000 ms | `PSJ:packages/shared-internals/src/client/sync/options.ts:27`; loop waits `max(upload, throttle)` at `stream/AbstractStreamingSyncImplementation.ts:254-259` |
| Upload retry delay | 5000 ms | `options.ts:26`, used `:312` |
| Connect timeout | 30 s | `options.ts:11` |
| Server keepalive line | 20 s ±10% jitter | `PSS:packages/service-core/src/sync/util.ts:19,72` |
| Server yield between checkpoint iterations | 10 ms | `PSS:packages/service-core/src/sync/sync.ts:334` |
| Server switches to a newer checkpoint after | ≥1000 ops synced and one priority done | `sync.ts:213-217,239` |
| Bucket data read batch | 1000 docs / 1 MiB | `PSS:packages/service-core/src/storage/BucketStorage.ts:39-40` |
| Buckets per connection (default) | 1000 | `PSS:packages/service-core/src/util/config/defaults.ts:4` |
| Max concurrent connections per instance (default) | 200 | `defaults.ts:2` |
| In-flight write-checkpoint batches | 3 | `PSS:packages/service-core/src/util/write-checkpoint-batcher.ts:15` |

**OBSERVED.** Checkpoints coalesce. The service watches for checkpoint changes and builds the next "checkpoint line" as a diff. If a new checkpoint arrives while lower-priority data is still streaming, the current batch is interrupted and the newer checkpoint is synced instead:

> "When a new checkpoint comes in while we're still busy syncing data for lower priorities, interrupt the current operation and start syncing the new checkpoint."

This is `sync.ts:213-217`.

### Q4. Own input before confirmation; correcting a wrong guess

**SOURCE** (architecture/consistency):

> "Client-side mutations are applied on top of the last checkpoint received ... While mutations are present in the upload queue, the client does not advance to a new checkpoint. This means the client never has to resolve conflicts locally. Only once all the client-side mutations have been acknowledged by the server, and the data for that new checkpoint is downloaded by the client, does the client advance"

The upload queue is "a blocking FIFO queue, and the queue cannot advance if the backend does not [acknowledge]". Rejected writes are the application's problem: discard, re-create, or record and notify.

**INFERRED**, from client-architecture ("data is copied over from `ps_oplog`" on a complete checkpoint) and `ps_updated_rows`. A wrong local guess is overwritten by the server's checkpoint state once the queue drains. There is no per-op rollback object; the correction is "replace with authoritative rows".

**OBSERVED.** The write checkpoint closes the loop. After the queue empties, the client requests a write checkpoint (`/write-checkpoint2.json` or `/sync/checkpoint-request`) (`PSJ:.../AbstractStreamingSyncImplementation.ts:203-240`).

The service records the current source replication head against the client (`PSS:packages/service-core/src/routes/endpoints/checkpointing.ts:82-146`). The client waits for a checkpoint at or after it, so its own writes are visible before it applies new server state.

The legacy path polls every 30 ms for up to 50 s (`checkpointing.ts:63-77`).

**SOURCE** (sync/streams/prioritized-sync). An escape hatch exists: "Priority 0 streams sync regardless of pending uploads ... may cause flickering or inconsistencies".

### Q5. How is the first open made fast?

**SOURCE** (powersync-protocol). One mechanism serves initial download, bulk catch-up and live streaming. Buckets are **compacted** ("Stale updates are replaced with marker entries"), so the initial sync downloads current ops rather than full history.

**SOURCE** (prioritized-sync). Priorities 0–3 let higher-priority data become queryable first:

> "Lower-priority data will never appear before higher-priority data"

Full consistency holds only after all priorities finish.

**SOURCE** (sync/streams/overview). Streams are subscribed **on demand**. `auto_subscribe: true` gives upfront sync.

### Q6. Dropped link and return

**SOURCE** (powersync-protocol). The client reconnects with "A list of current buckets that the client has, and the latest operation ID in each". The service streams from those op IDs.

**OBSERVED.** The client retries after `retryDelayMs` = 5 s (`options.ts:26`). If the stream is disconnected, the upload loop exits and is re-triggered on reconnect (`AbstractStreamingSyncImplementation.ts:313-317`).

**SOURCE.** What triggers a re-download:

- A per-bucket **checksum mismatch**: "the client will re-download the entire bucket" (powersync-protocol).
- A Sync Config redeploy that recreates buckets: "existing clients download the new buckets" (usage-and-billing FAQ, search snippet).
- Compaction can invalidate a checkpoint mid-calculation (`PSS:sync.ts:146-160`, `checkpoint_invalidated`).

### Q7. Published numbers

These are advertised expectations from resources/performance-and-limits. The method of measurement is not stated.

Sync to clients:

- "2,000-20,000 operations per second per client, depending on the client".
- "Good performance expected up to 1 million rows per client". 10M "may still work".

Replication from source to service:

- 2,000–4,000 ops/s for small rows.
- Up to 5 MB/s for large rows.
- About 60 transactions/s for small transactions (replication-lag page).

Other limits:

- More than 50,000 concurrent clients per instance.
- 1,000 buckets per user by default, configurable to 10,000.

**SOURCE** (architecture/consistency). Causal+ consistency is "tested and verified" through Jepsen-style tests (github.com/nurturenature/jepsen-powersync). I did not read that report.

---

## Advertised versus shown

| Claim | Kind |
| --- | --- |
| LiveStore "fast, synchronous" queries | Design property (in-memory SQLite per session). No numbers in the repo; the dashboard was not checked. |
| LiveStore batch sizes, backoff, frame caps | Source constants (OBSERVED). |
| Linear delta-sync p50 ~1 s change-data-capture lag; flat p95/p99 | Builder-published production measurement, with a chart and no absolute milliseconds. |
| Linear startup % improvements | Builder-published, own workspace, relative only. |
| Linear queue mechanics, microtask batching, rebase, rollback | Third-party reverse engineering (LEAD), CTO-endorsed. |
| PowerSync ops/s and row counts | Vendor "performance expectations". No method published. |
| PowerSync throttles, keepalive, checkpoint interruption | Source constants (OBSERVED). |

## Searches that found nothing or little

- Grep of `livestore` `common/src`, `livestore/src` and `sync-cf/src` for `debounce|throttle`: only devtools (20 ms).
- Grep of `RL:code/Root.js` and `html.js` for `executingTransactions`, `createdTransactions`, `graphQLMutationPrepared`, `syncIdNeededForCompletion`, `TransactionQueue`: no hits. The annotated dump does not expose those names, so I could not verify the reverse-engineered queue limits.
- `linear.app/blog/scaling-the-linear-sync-engine` and `/now/...`: only video-embed text, no written content.
- Perplexity: "Linear sync engine Tuomas Artman transcript bootstrap sync id delta packets lazy loading". This found devtools.fm #61 (used), the 2026-08 delta-sync post (used), and several forks of the reverse-engineering repo (ignored).
- Perplexity: "Tuomas Artman local-first conf 2024 Linear sync engine talk transcript lessons". This found the localfirst.fm #15 transcript (not read in depth) and third-party recaps only.
- `LS:docs/.../misc/performance.md`: points to an external dashboard; no numbers in the repo.

## Gaps (could not establish)

1. LiveStore measured sync latency, throughput or memory. They exist only on an external Grafana dashboard I did not open. The cold first-open time for a large eventlog is also unknown.
2. LiveStore behaviour of contrib backends (ElectricSQL, S2). They are not in the conformance matrix (`LS:context/02-system/03-sync/realizations.md:13-17`) and I did not read them.
3. Linear: exact client transaction batching limits and timers, any server-side broadcast coalescing, absolute bootstrap or delta latencies, and the current (post-2024) bootstrap request split. The Local-First Conf 2024 and 2023 offsite talks are video only; I did not watch them.
4. Linear: the reverse-engineered mechanics (rebase and rollback, microtask batching, `completedButUnsyncedTransactions`) are LEAD-grade only. No Linear-authored text confirms them, beyond the CTO's endorsement tweet quoted in the repo.
5. PowerSync: the default stream TTL, and the exact request and resume encoding. Both are now in the Rust `powersync-sqlite-core`, which I did not clone. The Jepsen verification details are also unread.
6. PowerSync: the methodology behind the 2,000–20,000 ops/s and 1M-rows figures.
