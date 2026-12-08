# The session stream · the first deliverable · write the log, and read it from the file

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 17:19 EST.

**Not seated.** Two of the owner's decisions hold it: D2 (what a record holds) and D3 (where the data lives; it creates new storage). This plan is written on the recommended answers, "the event as shown" and "files and memory", so that it can be seated the hour he answers. If he answers otherwise, slices 1 and 2 change and this plan is rewritten before anyone builds.

## What governs

- The design set in this project: `design.ts` rules R1 to R14 and R18, realizations M1 to M8 and M10, checks V1 to V6 and V8 to V10; `program-design.html` sections "The record and the hand-over", "Writing", "The log on disk" and "Reading the file".
- Six independent reviews are kept under `../evidence/`. None says "ready". The last three points are the Lead's own rulings (design tree `1a548c037`): the reader's table, what the writer keeps back until a write has returned, and a start record after a bad end. **Treat the tables as the specification, and stop on any two statements that disagree.**
- The repository's rules: no Python; files under 1,000 lines; no wall-clock tests and no source-scan tests; every clock is the injected `RuntimeClock`; new crates join the architecture check; a user-facing change advances the workspace version.

## What exists today, read at main `104d18139`

| Thing | Where | What matters |
| --- | --- | --- |
| The event worker | `crates/switchboard-session-events/src/provider_session_event_hub_inbox.rs`: `HubInboxTask::run` (:252), `apply_one` (:274), `apply_publication` (:312) | One task per session applies one publication at a time, under the inbox's lock and the history's lock, and never awaits inside the apply |
| Where an event is given to clients | `SessionHistory::retain_owner_event` (:411) | The event gets its memory sequence, is stored and is broadcast. This is the one place |
| A batch | `apply_owner_facts` (:339) | Checked against a throw-away copy first, then applied whole |
| A replay's boundary | `reset_owner_history(true)` from `ReplayBoundary` and `HistoryUnavailable` (:366) | Sends the notice to attach again; that notice is not a session event |
| A re-read | `rebase_owner_projection` (:457) | Resets, then commits capabilities, settings and state as events |
| The hub fact | `HubPublicationFact` (:30) | `Event` carries live and replayed events alike today |
| The Host's adapter | `crates/codex-router-host/src/session_owner_publication.rs`, `adapt_fact` (:114); the `Replay` arm is :128 | Replayed and live events both become `HubPublicationFact::Event` |
| The hub | `provider_session_event_hub.rs` (:34); it holds the clock; built for production at `codex-router-host/src/provider_startup_composition.rs:78` | |
| The Router's folder | `crates/codex-router-cli/src/lib.rs`, `router_root_or_default` (:690); `host_command/mod.rs`, `validate_router_root` (:412) | |

## The slices, in order

Each slice ends in a commit that builds and whose own checks pass. One pair builds them in this order.

### 1 · The record types · new crate `switchboard-session-records`

`SessionRecord`, `RecordBody`, `NotSavedReason`, `LoadedHistory`, `RecordNumber`, `RecordTime`, `RunId`, `EnvelopeVersion`, `RecordPlace`, as sketched in the program design. Serde to and from one JSON line; the JSON schema derived and snapshotted the way `session-event-model` does it. Validated constructors for the ids. No file work, no tokio. It depends on `session-event-model` and `collaboration-protocol`, and on nothing else of ours.

**Which `SessionRef`.** The workspace has three structs of that name (`message-board/src/board_identity.rs:220`, the hub's key; `collaboration-protocol/src/endpoint_identity.rs:107`, the address every command and MCP tool takes; `workspace-ids/src/lib.rs:195`). The record holds `collaboration_protocol::SessionRef`, so the address in a log line is the same JSON a caller passes to `--to`. The hub converts its own key once, when it starts a session's writer, with the conversion the Host already uses between the two; if there is none, stop.

Proof: V10 (hand-written golden lines of every record kind read to the values written beside them; a line of a newer version is refused, not guessed) and the type half of V2.

### 2 · The file · new crate `switchboard-session-log`

- `SessionLogRoot` (a value made from the Router's folder; the only way to name a log's folder) and the folder name from a hash of the session's address.
- **The first write of a run:** the look at two lines and the three outcomes, exactly the table "The first write of a run".
- **Appending:** a batch of lines as one write; numbers given when the write has returned; cut back to the earlier length on failure; stop for the run if the cut-back fails; flush after a saved boundary without anyone waiting.
- **The reader:** exactly the table "What the reader does with each line", including added text and its bases.
- File work is behind a small trait the tests replace, so a write or a flush can be held, failed or cut mid-line. It depends on slice 1 and on `tokio` for files. It does not depend on `switchboard-session-events`, the session store, a harness crate or the Codex integration crate.

Proof: V6 in full (every prepared file, bytes compared before and after), the text half of V2, V9's dependency rows.

### 3 · The hand-over and the writer task · in `switchboard-session-events`

- **Collect what memory gives.** `SessionHistory` gains a scratch list of hand-over entries. `retain_owner_event` (:411) adds the event to it. A replay's boundary adds a boundary entry. `rebase_owner_projection` (:457) adds a re-read entry before the events it commits. The throw-away copy in `apply_owner_facts` collects into its own list, which is dropped.
- **Replayed events are not collected.** `HubPublicationFact` gains `Replayed(SessionEvent)`. The apply treats it exactly as `Event` in memory and does not collect it.
- **Hand over after the apply.** In `apply_one` (:274), after `apply_publication` returns, the list is drained whatever the result (what was collected was shown) and, if it is not empty, offered to the session's writer with `try_send` on a bounded queue, with one reading of the hub's clock (`utc_now`) as its time. A full queue drops it and keeps the note. Nothing in `apply_one` awaits.
- **The writer task** owns the queue's other end, the file of slice 2, the text bases and the debt, by the tables "What the hand-over and the log writer guarantee", "What is missing, and the one record that says so" and "Text as what was added". It is started by `HubInboxTask::run` (:252) and stopped by the same stop signal, and `run` waits for it to end. The queue's length is a named constant, 256 waiting hand-overs, to be set again from the measurement.
- **Logs are on only when the hub was given a folder and a run id.** `ProviderSessionEventHub` gets one more constructor step for the two values. Hubs built without them (tests, fixtures) write no log.

Proof: V3 (the A to E schedule with two waiting places, and its two wrong builds), V4 (every case), V5 with a scripted agent that replays a known history, and the stand half of V1.

### 4 · The Host's two changes

- `adapt_fact` (`session_owner_publication.rs:128`): the `Replay` arm produces `HubPublicationFact::Replayed`. Nothing else in the adapter changes.
- Start-up (`provider_startup_composition.rs:78`): the hub is given `<Router's folder>/session-logs` and the run's id, which is the service epoch the Host already makes once per start.

No harness crate, no contract and no state machine changes. **If one seems to need to, stop.**

### 5 · The command · `crates/codex-router-cli`

`codex-router session-log --to '<SessionRef JSON>' [--router-root <folder>]`, exactly the table "codex-router session-log": the folder chosen by `router_root_or_default` after `validate_router_root`, the reader of slice 2, one JSON line per record, a damage line in its place, a refusal on standard error with a non-zero exit code. Help text and a contract test in the crate's existing style.

### 6 · On the debug Router · the Verifier

V1 (a real Claude turn on the small model with a tool call and an approval, a client attached; the file has one numbered line for each event the client received, in order), V8 (a scripted turn watched live, the Router restarted, the file printed by the command: the same events, ids included, text whole) and the kill in V3. Only the debug Router, its own folder, never the production process. The repository's verification skill drives it.

### 7 · The measurement

One hour of real work on the debug Router with logs on: the file's size, records per kind, the largest record, the longest time a hand-over waited, and whether the queue ever overflowed. It settles the guesses the design marks as guesses (assumption A1): the queue's length and the largest record.

## Stop and return to the Lead when

- two statements of the design disagree, or a rule is missing for a case you can reach;
- a harness crate, a contract type or a state machine would have to change;
- anything would wait for the log: an await in `apply_one`, a lock shared between the apply and a write;
- the architecture check refuses a new crate's dependency, or wants a row the plan does not give;
- the service epoch is not at hand where the hub is built;
- a file would pass 1,000 lines; a test would need a real clock or to read source.

## Before merging

The workspace version advances (a new command, and files in the Router's folder), with the schema snapshot and release notes. No release, tag or Homebrew step.
