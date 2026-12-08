# Specification: retire session-registry.sqlite

Governing requirements: [requirements.md](requirements.md). Evidence: the consumer inventory at origin/main `a9aeebd9d` (`tmp/session-storage/consumer-inventory.md` on `feat/acp-cli-actions`).

## Entities

| ID | Entity | Meaning |
| --- | --- | --- |
| E1 | Provider operations database | `agent-communication/provider-operations.sqlite`, keeping its own job. Unchanged schema: `provider_operations`, `provider_session_records`. |
| E2 | Thread load signal | An in-memory, per-Router-process notice that a Codex thread on an endpoint left `notLoaded`. It carries an ordinal so a reader can ask "since my mark". It has no durability. |
| E3 | Completion signal | An in-memory notice that some native turn completed (or any thread change), used only to wake the scheduler. |
| E4 | Retired history | The lifecycle journal, address book and checkpoint in `session-registry.sqlite`, and the tools that read them. |

## Obligations

- **R1 (U1).** A Router started from this change never opens or creates `session-registry.sqlite`. If the file (and its `-wal`/`-shm` companions) exists in the Router's communication directory, startup removes it once and logs that it did. A removal failure is logged and does not stop startup.
- **R2 (U2).** `provider-operations.sqlite` gains no table or column from this change. No Codex catalog field or lifecycle history is written anywhere by the Router.
- **R3 (U3, held mail).** For mail held for Codex thread T:
  - a reader marks the thread load signal before each presence check;
  - if T leaves `notLoaded` after that mark, including during the check, the reader owes exactly one more presence check;
  - a load of a different thread U owes T's reader no check;
  - if the reader's mark can no longer be answered (the signal's bounded memory moved past it), the reader owes one check, as an expired journal position does today;
  - no timer polling while healthy.
- **R4 (U3, ACP held mail).** Provider-supervisor completions still owe held ACP mail a check (unchanged).
- **R5 (U3, scheduler).** The scheduler wakes on each native turn completion and on provider completions and observation retries, as today. On startup it still does its full pass over automation state.
- **R6 (U3, observation gaps).** While the native observer cannot connect, observation retries are still signals with the existing 1 s doubling to 30 s backoff. The separate "journal storage unavailable" recheck loop is removed, because there is no journal to be unavailable.
- **R7 (U3, restart).** After a Router restart, readers rediscover held mail and recheck presence from live routes, as today. Nothing in memory from before the restart is used; no lifecycle state is treated as live authority.
- **R8 (U4).** The MCP tools `journal_status`, `journal_read` and `addresses_list`, and the CLI commands `agent-collaboration journal status|read` and `agent-collaboration addresses list`, no longer exist. Calling a removed MCP tool gets the MCP unknown-tool error. The removed CLI words are no longer commands: like any other unrecognized first word, they fall through to the existing sessions launcher. No tombstone is added for them (hard cutover). No repository guidance teaches them.
- **R9 (U4).** Protocol types used only by the retired surface are removed: `JournalPosition`, `JournalBounds`, `LifecycleRecord`, `JournalPage`, `JournalStatus`, `JournalReadParams`, `AddressListParams`, `AddressEntry`, `AddressPage`, `LifecycleDisposition`, `Existence`, `ArchiveState`, `StatusOrdering`, `CoverageState`, `CoverageView`. `NativeThreadStatus` and `NativeActiveFlag` stay; they serve live session catalogs and Codex ACP.

## Trace

| Need | Obligations |
| --- | --- |
| U1 | R1 |
| U2 | R2 |
| U3 | R3, R4, R5, R6, R7 |
| U4 | R8, R9 |
