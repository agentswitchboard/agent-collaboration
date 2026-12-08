# Program design: retire session-registry.sqlite

Governing: [requirements.md](requirements.md), [specification.md](specification.md). All anchors are at origin/main `a9aeebd9d`. Revision 2 applies review findings F1–F6 (`tmp/design-review/review.md`, review of `3742e2aba`).

## Current model

```mermaid
flowchart LR
  obs["NativeObservationStream<br/>(lifecycle-observation)"] -- append --> store[("LifecycleStore<br/>session-registry.sqlite")]
  inv["CodexSessionInventory<br/>stored page"] -- append ThreadDiscovered --> store
  host["Host backend ready / unavailable,<br/>coverage lost"] -- append --> store
  store -- commits + read_wait --> held["HeldMailWatch"]
  store -- commits --> sched["ScheduleTimingWorker"]
  store -- read --> tools["journal_* / addresses_list<br/>MCP + CLI"]
```

- `NativeObservationStream` (`native_observation_stream.rs`) lists loaded threads, maps native notifications through `map_native_lifecycle`, reconciles reads, and appends each fact via `LifecycleStore::append` (`:277-281`, stamping `chrono::Utc::now()` directly). Its separate `coverage_restored` watch (`:34, :65, :128`) drives the Host's `ObserverAttempt::Ran` versus `StoppedBeforeCoverage` (`native_backend.rs:113-130`), which resets retry backoff.
- `HeldMailWatch` (`held_mail_signals.rs:33-238`) records a journal position before each presence check. While holding it keeps that position (`:91`), and on a commit it scans forward for its target's `ThreadStatus != NotLoaded`, then advances the position to what it read (`:201, :235`).
- The Host wires `journal.subscribe_commits()` into the scheduler (`startup_composition.rs:461-463`) and runs `recheck_while_journal_unavailable` when the store fails to open (`:855-862`).

## Selected design

Keep the live half of `lifecycle-observation` and delete its storage half. One in-memory component replaces the store's role as a signal source.

```mermaid
flowchart LR
  obs["NativeObservationStream"] -- publish --> sig["LiveThreadSignals<br/>(in memory)"]
  sig -- cursor / scan --> held["HeldMailWatch"]
  sig -- changes --> sched["ScheduleTimingWorker"]
  pc["provider completions"] --> held
  pc --> sched
  rc["observation rechecks"] --> held
  rc --> sched
```

### LiveThreadSignals (new, `lifecycle-observation`)

```rust
/// In-memory notices that Codex threads changed, for readers that recheck live state.
/// Nothing here is durable or authoritative: a reader rechecks the owning route.
pub struct LiveThreadSignals { /* Mutex<Ring>, watch::Sender<u64> */ }

/// An exclusive cursor: the ordinal of the last change a reader has accounted for.
/// Every change with a greater ordinal is still unread by that reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SignalCursor(u64);

pub enum ScanResult {
    /// Every change after the cursor was still retained. `loaded` says whether one of
    /// them was the thread leaving notLoaded; `through` is the newest ordinal scanned.
    Scanned { loaded: bool, through: SignalCursor },
    /// A change after the cursor was evicted, so the reader can't tell; `through` is the
    /// newest ordinal, so the owed check starts from a fresh cursor.
    Expired { through: SignalCursor },
}

impl LiveThreadSignals {
    pub fn new(capacity: NonZeroUsize) -> Self;
    /// Records one change under the next ordinal and wakes subscribers.
    pub fn publish(&self, change: ThreadChange);
    /// The current cursor: the newest ordinal published so far.
    pub fn cursor(&self) -> SignalCursor;
    pub fn subscribe(&self) -> watch::Receiver<u64>;
    /// One locked snapshot: scans every change after `after` for `thread` on `endpoint`
    /// leaving notLoaded, and returns the newest ordinal it covered.
    pub fn scan(&self, after: SignalCursor, endpoint: &EndpointRef, thread: &SessionId) -> ScanResult;
}

pub struct ThreadChange { pub endpoint: EndpointRef, pub thread: SessionId, pub kind: ThreadChangeKind }
pub enum ThreadChangeKind { Status(NativeThreadStatus), TurnCompleted, Removed }
```

- **Expiry (F1):** a cursor `c` is answerable when the oldest retained ordinal is at most `c + 1`, so every change after `c` is still present. A fresh cursor followed by one unrelated change is therefore not expired. `Expired` means a change strictly after the cursor was evicted.
- **Loaded predicate:** a `Status(s)` with `s != NotLoaded` for the target, the same predicate the journal scan uses. It doesn't need to see a prior `NotLoaded`.
- **Ring:** a bounded ring of `(ordinal, ThreadChange)`, 4,096 entries. Ordinals start at 1; cursor 0 means "nothing read".
- **No clock:** ordinals only. The direct `chrono::Utc::now()` stamp goes with the store.
- **Ownership:** the Host creates one instance in `startup_composition.rs`, where the store is created today, and passes `Arc<LiveThreadSignals>` down. `NativeObservationStream` is its only publisher.

### HeldMailWatch cursor rules (F1)

These are the existing journal rules with the cursor substituted:

1. **Before a presence check:** if the reader isn't holding mail, or holds no cursor, set `cursor = signals.cursor()`. If it is holding mail and has a cursor, keep that cursor; a later one would hide a load between the two.
2. **On a signal:** `scan(cursor, endpoint, thread)`. On `Scanned { loaded, through }`, set `cursor = through` and owe a check if `loaded`. On `Expired { through }`, set `cursor = through` and owe one check.
3. **Never** take a fresh cursor after scanning in place of `through`. A publish between the scan and a new `cursor()` would be skipped.

So a consumed load of T is not counted again when an unrelated change arrives later; the cursor has moved past it.

### Observer coverage (F2, F3)

- **Kept:** `NativeObservationStream::coverage_restored` and the Host's `ObserverAttempt::{Ran, StoppedBeforeCoverage}`. They drive the retry reset.
- **Deleted:** the `observation_coverage` module. Its only owner was `LifecycleStore`, and its only reader was the address-page decoration being retired (`lifecycle_store.rs:216`).
- **Observation seam for proof:** the stream emits one structured `info` event when coverage is restored and one when it is lost, each carrying the endpoint, service epoch and native generation (`native_observer coverage=restored|lost endpoint=… epoch=… generation=…`). That is the only new observable. It's a log line, not a tool or a stored record, and it replaces the journal facts the verification startup reader used (see verification.md).

### Changed components

| Component | Change |
| --- | --- |
| `NativeObservationStream` | Its sink becomes `LiveThreadSignals::publish`. Reconciliation, ordering, the identical-status skip and `coverage_restored` stay. Adds the coverage log events. |
| `HeldMailWatch` / `HeldMailSignals` | `journal` becomes `threads: Option<(Arc<LiveThreadSignals>, Receiver)>`. `record_position` becomes the infallible cursor rule 1, `target_loaded_since_position` becomes rule 2, and the test-only `failed_captures` goes. |
| Scheduler wiring | `wake_on_completions(signals.subscribe())` replaces `journal.subscribe_commits()`. |
| Host startup | No store open, prepare, maintenance task or `recheck_while_journal_unavailable`. One-time removal of `session-registry.sqlite`, `-wal` and `-shm` (R1): info log on removal, warn log on failure, startup continues. |
| Host backend status | `record_backend` and the coverage-lost appends are deleted. Backend readiness is published through the endpoint directory as today. |
| `CodexSessionInventory` | The stored-page journal side effect (`codex_session_inventory.rs:293-314`) and `stored_inventory_observation.rs` are deleted. |
| Collaboration service | `JournalOperations` and the `journal_*`/`address_list` forwards in `SessionOperations` are deleted. |
| MCP, CLI, client, protocol | The three tools, the `journal` and `addresses` commands, the client methods and the R9 types go. The schema snapshots and `protocol_type_schemas.rs` are updated. |
| `lifecycle-observation` crate | Delete `observation_journal`, `journal_*`, `thread_address_book`, `address_*`, `lifecycle_store`, `observation_coverage`, `journal_schema.sql`, `migrations/`, `build.rs` and their tests. Keep `native_lifecycle_mapping`, `native_observation_stream` and `inventory_reconciliation`, and add `live_thread_signals`. The crate doc becomes "Live Codex lifecycle observation; nothing is stored". |

### Failure, concurrency and restart

- **Load during a presence check:** the cursor is taken before the check. A publish during the check gets a higher ordinal, so the next scan sees it.
- **Missed wake:** readers subscribe before taking their first cursor and check `has_changed` in `take_owed_check`, as today.
- **Overflow:** a reader whose unread changes were evicted gets `Expired` and owes one check, never a missed load.
- **Restart:** a new process gets a new instance and new readers, so no cursor crosses a restart. Startup rescans remain the restart path (R7).
- **Observer down:** observation rechecks fire with the existing backoff (R6). The ring receives nothing.

### Rejected alternatives

- **Move a trimmed journal into provider-operations.sqlite.** No product reader needs cross-restart lifecycle history, and the owner ruled out a cache.
- **One global "something changed" signal.** Every held-mail reader would recheck on every thread change, breaking "another thread caused no presence read" (`native_held_mail_proofs.rs:248`).
- **Keep the inspection tools over in-memory data.** They promise replay across restarts and remembered addresses. A memory-only version is a different contract nobody asked for.
- **Keep `observation_coverage` as a live projection.** Nothing reads it once the address page is gone.

## Entity bindings (F6)

| Entity | Semantic owner | Home | Shape at boundaries | Stored |
| --- | --- | --- | --- | --- |
| E1 Provider operations database | `ProviderOperationStore` | `collaboration-runtime`, `agent-communication/provider-operations.sqlite` | unchanged tables and migrations | persisted (existing) |
| E2 Thread load signal | `LiveThreadSignals` (Host-owned instance) | `lifecycle-observation::live_thread_signals` | `ThreadChange`, `SignalCursor`, `ScanResult` above | in memory, bounded, per process |
| E3 Completion signal | `LiveThreadSignals::subscribe` | same | `watch::Receiver<u64>` | in memory |
| E4 Retired history | none after the change | deleted: `lifecycle-observation` storage modules, `JournalOperations`, three MCP tools, two CLI commands, R9 types | none | the file is removed at startup |

## Trace (F6)

| R | Need / entity | Owner and interface | State and failure | Proof seam |
| --- | --- | --- | --- | --- |
| R1 | U1 / E4 | Host startup composition: no store open; `remove_retired_registry(dir)` | removes three files once; failure → warn, startup continues | startup test with pre-seeded files; journey root listing |
| R2 | U2 / E1, E4 | `ProviderOperationStore` migrations unchanged; no lifecycle or catalog writer remains | none: no new state | migration comparison plus the production-writer inventory (verification.md) |
| R3 | U3 / E2 | `HeldMailWatch` over `LiveThreadSignals::{cursor, scan, subscribe}` | cursor rules 1–3; `Expired` owes one check | held-mail proofs moved to the signal, plus new cursor cases |
| R4 | U3 | `HeldMailWatch` provider-completions receiver (unchanged) | unchanged | `native_held_mail_proofs.rs:36` (provider trigger at `:101`) |
| R5 | U3 / E3 | scheduler `wake_on_completions(signals.subscribe())`, provider completions, observation rechecks | startup full pass unchanged | `scheduler_completion_tests`; `schedule_timing_worker_ordering_test.rs:151` |
| R6 | U3 | `observe_with_restart` with `ObserverAttempt` (unchanged); journal-unavailable loop deleted | 1 s doubling to 30 s on the injected clock; reset after `Ran` | the observer-attempt test extended to the full cap sequence |
| R7 | U3 | subscription service startup (unchanged) | fresh owners, no cursor | `native_held_mail_proofs.rs:354` |
| R8 | U4 / E4 | MCP tool router and CLI command table, with entries removed | unknown tool and unknown subcommand | served tools/list contract; CLI rejection test |
| R9 | U4 / E4 | `collaboration-protocol` exports, with types removed; `NativeThreadStatus` and `NativeActiveFlag` kept | none | schema snapshots; `protocol_type_schemas.rs` |
