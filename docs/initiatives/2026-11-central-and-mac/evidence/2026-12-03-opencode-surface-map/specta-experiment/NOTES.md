# Specta TypeScript export for the session item and watch types: experiment notes

Scope: evidence only. Source: read-only export of Router main at 7259892a949fa9dfcb4f05b707329d4b48d44424 (`crates/`, root `Cargo.toml`), plus `Cargo.lock`, `rust-toolchain.toml`, `clippy.toml`, `rustfmt.toml` and `prototypes/ux_prototype` (a workspace member missing from the export) read from that commit with `git show` / `git archive` (read-only). Note: `origin/main` is now 3ac52c0 (one commit later); its `Cargo.lock` differs by one line, so the lock from 7259892 was used.

Each claim is marked **[ran]** (observed by running something here) or **[read]** (read from source or docs).

## Layout

| Path | What |
|---|---|
| `base/` | untouched copy of the export |
| `work/` | working copy with the changes; build with `CARGO_TARGET_DIR=…/exp-specta/target` |
| `changes.patch` | `diff -ruN base/crates work/crates` (root `Cargo.toml` unchanged) |
| `cargo-lock.patch` | lockfile change: dependency edges only, no new packages |
| `generated/session-items.ts`, `generated/session-calls.ts` | generated TypeScript (also committed at `work/crates/*/contracts/`) |
| `ts-check/` | serde-produced samples, probe results, `.ts` check files, tsc output |
| `validator-probe/` | specta-zod output and specta-jsonschema error from a throwaway copy |
| `zod-probe.patch` | the throwaway copy's extra changes (copy and its build dir were deleted) |
| `scripts/make_ts_checks.py` | writes the `.ts` check files from the samples |
| `final-run.log` | last full test/clippy/fmt run |

## 1. Did both crates export? Yes **[ran]**

Changes (see `changes.patch`):

- Both `Cargo.toml`: `wire-export = ["dep:specta", "dep:specta-typescript", "workspace-ids/wire-export"]`, non-wasm optional `specta` (`derive`) and `specta-typescript`, non-wasm dev-dependency `specta-serde`. Same shape as `crates/approval-request-protocol/Cargo.toml`.
- `#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]` added to: the three macros in `switchboard-session-payloads/src/object_reader.rs` (`wire_object!`, `wire_enum!`, `wire_string_enum!`), the `item_identifier!` macro, `ItemOrder`, `DecimalCount`, `MoneyAmount`, `MoneyCurrency`, `FirstSeenAtMs`, `LineRange`, `LoadRequest`, `LoadQuery`; in calls: `Continuation`, `WatchStart`, the `decimal_position_number!` macro, `FrameOrdinal`. 16 derive sites cover every public wire type.
- Export tests: `switchboard-session-payloads/tests/integration/typescript_export.rs` registers `Item`, `LoadRequest`, `LoadQuery` and writes `contracts/session-items.ts` (`UPDATE_SESSION_ITEM_TYPES=1`); `switchboard-session-calls/tests/integration/typescript_export.rs` registers `WatchStart`, `Continuation`, `FrameOrdinal` and writes `contracts/session-calls.ts` (`UPDATE_SESSION_CALL_TYPES=1`). Both use `specta_serde::PhasesFormat` and the header/trim code of the approval test, and assert generated == committed. Both files also hold a sample writer used only when `TS_CHECK_SAMPLES_OUT` is set.

### Obstacles and workarounds

| # | Obstacle | Seen as | Workaround | Status |
|---|---|---|---|---|
| 1 | `FirstSeenAtMs` is `#[serde(try_from = "u64", into = "u64")]`; specta-serde resolves the wire type to `u64`, and specta-typescript refuses 64-bit integers | **[ran]** `Attempted to export "…FirstSeenAtMs" but Specta forbids exporting BigInt-style types` | container `#[specta(type = specta_typescript::Number)]` (value is capped at 2^53-1 by `TryFrom`) | fixed **[ran]** |
| 2 | `RawInput::Value { value: serde_json::Value }`: specta's own `Value` impl contains `Number`'s `i64`/`u64` variants | **[ran]** `Attempted to export "serde_json::Value.Number.0.i64.0" …` | field `#[specta(type = specta_typescript::Unknown)]` → `value: unknown`. With the override, specta's `serde_json` feature is not needed **[ran]** | fixed |
| 3 | Field attributes inside `wire_object!`/`wire_enum!` are repeated onto the private `Wire` reader type, which has no `specta::Type` derive, so a `#[specta(...)]` field attribute would not compile there | **[read]** macro body `object_reader.rs` | add the same `cfg_attr(derive(specta::Type))` to the two `Wire` reader types in the macros | fixed **[ran]** (builds, clippy clean) |
| 4 | `WatchStart::Fresh.target` has `#[serde(deserialize_with = "deserialize_object")]` | **[ran]** `Unsupported serde attribute at 'WatchStart::Fresh.target': #[serde(deserialize_with)] changes the wire type. Add #[specta(type = ...)]` | field `#[specta(type = SessionRef)]` | fixed **[ran]** |
| 5 | `FrameOrdinal` is `#[serde(try_from = "u64", into = "u32")]`; the deserialize phase resolves to `u64` | **[ran]** `Attempted to export "…FrameOrdinal_Deserialize" but Specta forbids …` | container `#[specta(type = u32)]` (reader refuses anything above `u32::MAX`) | fixed **[ran]** |
| 6 | `contract_artifacts.rs` asserts the exact file inventory of `contracts/`; the new `.ts` file broke it | **[ran]** `session-read contract file inventory` assertion failed | add `"session-items.ts"` to the expected list | fixed **[ran]** |

No workaround was needed for (all **[ran]**, by successful export and matching tsc checks):

- Hand-written `Deserialize` impls (`LoadRequest`, `LoadQuery`, `Continuation`, `LineRange`, all macro types): specta reads the type's own `#[serde]` attributes and ignores the impl. The macros keep the reader's attributes identical to the public type's, so the shape is the same. A future divergence between the hand-written reader and the type's attributes would not be seen by Specta **[read]**.
- `deny_unknown_fields`: accepted; it has no visible effect in the TypeScript output (TS object types are open; see §3).
- Private-field `LineRange`: exports as `{ firstLine: number, lineCount: number }`.
- Decimal-text newtypes (`DecimalCount`, `ItemOrder`, `HistoryEpoch`, `IssuedPosition`, `MoneyAmount`, `MoneyCurrency`, ids): `try_from/into = "String"` and `transparent` resolve to `string`; the inner `u64` is never seen, so no BigInt error.
- `Option` + `skip_serializing_if`: `PhasesFormat` splits every affected type into `X_Serialize` (`field?: T`) and `X_Deserialize` (`field?: T | null`), plus `X = X_Serialize | X_Deserialize`.
- `SessionRef`, `SessionOperationId`, `MachineId`, `SessionId`, `RouterRunId` from workspace-ids: already derive `specta::Type` behind `workspace-ids/wire-export` **[read]** `crates/workspace-ids/src/lib.rs:101-118,170-175,216-221`.
- `tag = "kind"`, `rename_all`, `rename_all_fields`: rendered as `{ kind: "…"; …camelCase fields }` unions.
- `i32` (`exitCode`), `u32` (`line`, `firstLine`): `number`.

Other facts:
- Lockfile: only adds `specta`, `specta-serde`, `specta-typescript` as dependency edges of the two crates; no new packages (all already in the workspace lock) **[ran]** `cargo-lock.patch`.
- `switchboard-session-calls` does not use `specta_typescript` in `src/` after the workarounds; the optional `specta-typescript` dependency there is copied from the pattern and could be dropped **[read]**.
- `specta-serde` is a plain (non-optional) dev-dependency, as in approval-request-protocol, so `cargo test` compiles `specta` and `specta-serde` even without the feature **[ran]** (timings in §5).

## Commands run (exit codes)

All from `work/` with `CARGO_TARGET_DIR=…/exp-specta/target`, `--offline` (nothing was downloaded; every crate was already in `~/.cargo/registry`). Each cargo invocation also prints unrelated `invalid character '{' in package name` errors from template manifests under `~/.cargo/git/checkouts/workers-rs-*/…/templates/`; they do not affect the exit code.

| Command | Exit |
|---|---|
| `cargo metadata --locked --offline` (before changes) | 0 |
| `cargo build --locked -p … --features …` (after adding deps) | 101: lock needs new edges; re-run without `--locked` |
| `cargo build --offline -p switchboard-session-payloads -p switchboard-session-calls --features …/wire-export` | 0 |
| `UPDATE_SESSION_ITEM_TYPES=1 cargo test -p switchboard-session-payloads --features wire-export --test integration typescript_export` | 101 (obstacle 1), 101 (obstacle 2), then 0 |
| `UPDATE_SESSION_CALL_TYPES=1 cargo test -p switchboard-session-calls --features wire-export --test integration typescript_export` | 101 (obstacle 4), 101 (obstacle 5), then 0 |
| `cargo test -p switchboard-session-payloads --features wire-export` | 101 (obstacle 6), then 0 |
| `cargo test -p switchboard-session-payloads` | 0 (51 passed) |
| `cargo test -p switchboard-session-payloads --features wire-export` | 0 (53 passed) |
| `cargo test -p switchboard-session-calls` | 0 (6 passed) |
| `cargo test -p switchboard-session-calls --features wire-export` | 0 (8 passed) |
| `cargo clippy -p both --all-targets -- -D warnings` with and without the features | 0, 0 |
| `cargo fmt -p both --check` | 1 (only my sample writer), then 0 after `cargo fmt` |
| `TS_CHECK_SAMPLES_OUT=… cargo test … typescript_export` (both crates) | 0, 0 |

## 2. Generated TypeScript **[ran]**

Requested types, all in the files below: `Item` (+`_Serialize`/`_Deserialize`), `ItemBody`, `AssistantBody`, `ToolCall`, `ToolAction`, `ToolState`, `FileChange`, `RawInput`, `UsageReading` in `session-items.ts`; `WatchStart`, `Continuation` in `session-calls.ts`. Types that have no `skip_serializing_if` field anywhere below them (`UserBody`, `GroupPlace`, `BoundedText`, `LineRange`, `FileChangeKind`, `UsageMetric`, `RawInput`, `Continuation`, `SessionRef`) are not split. `WatchStart` is split into two identical halves because of `deserialize_with`.

### session-items.ts

```ts
// Generated by switchboard-session-payloads' TypeScript export test.
// This file has been generated by Specta. Do not edit this file manually.
export type AssistantBody = AssistantBody_Serialize | AssistantBody_Deserialize;

export type AssistantBody_Deserialize = { kind: "message"; text: string } | { kind: "thinking"; text: string } | { kind: "toolCall"; call: ToolCall_Deserialize } | { kind: "plan"; entries: PlanEntry_Deserialize[] } | { kind: "other"; sourceKind: string; text?: string | null };

export type AssistantBody_Serialize = { kind: "message"; text: string } | { kind: "thinking"; text: string } | { kind: "toolCall"; call: ToolCall_Serialize } | { kind: "plan"; entries: PlanEntry_Serialize[] } | { kind: "other"; sourceKind: string; text?: string };

/**  Text as reported, with a marker when the producer shortened it. */
export type BoundedText = {
	text: string,
	cut: boolean,
};

/**  A nonnegative integer represented on the wire by its exact decimal digits. */
export type DecimalCount = string;

export type FileChange = FileChange_Serialize | FileChange_Deserialize;

export type FileChangeKind = { kind: "added" } | { kind: "changed" } | { kind: "removed" } | { kind: "moved"; from: string };

export type FileChange_Deserialize = {
	path: string,
	change: FileChangeKind,
	diff?: FileDiff_Deserialize | null,
};

export type FileChange_Serialize = {
	path: string,
	change: FileChangeKind,
	diff?: FileDiff_Serialize,
};

export type FileDiff = FileDiff_Serialize | FileDiff_Deserialize;

export type FileDiff_Deserialize = { kind: "texts"; old?: string | null; new: string } | { kind: "unifiedPatch"; patch: string };

export type FileDiff_Serialize = { kind: "texts"; old?: string; new: string } | { kind: "unifiedPatch"; patch: string };

export type FileLocation = FileLocation_Serialize | FileLocation_Deserialize;

export type FileLocation_Deserialize = {
	path: string,
	line?: number | null,
};

export type FileLocation_Serialize = {
	path: string,
	line?: number,
};

/**
 *  Milliseconds since the Unix epoch when the Router first saw an item.
 *
 *  This u64 is a JSON integer because its maximum is the largest safe JavaScript integer.
 *  The producer sets it once and carries the value forward when updating the item.
 */
export type FirstSeenAtMs = number;

/**  The name of an assistant group within a session. */
export type GroupId = string;

/**  The assistant group and its fixed place in session history. */
export type GroupPlace = {
	id: GroupId,
	order: ItemOrder,
};

/**  The latest body of an item at its fixed place in session history. */
export type Item = Item_Serialize | Item_Deserialize;

/**  The role an item is drawn under determines the bodies it can carry. */
export type ItemBody = ItemBody_Serialize | ItemBody_Deserialize;

/**  The role an item is drawn under determines the bodies it can carry. */
export type ItemBody_Deserialize = { kind: "user"; body: UserBody } | { kind: "assistant"; group: GroupPlace; body: AssistantBody_Deserialize } | { kind: "session"; body: SessionBody_Deserialize };

/**  The role an item is drawn under determines the bodies it can carry. */
export type ItemBody_Serialize = { kind: "user"; body: UserBody } | { kind: "assistant"; group: GroupPlace; body: AssistantBody_Serialize } | { kind: "session"; body: SessionBody_Serialize };

/**  A stable name for an item within a session. */
export type ItemId = string;

/**  An item's or group's fixed place, written as exact decimal text. */
export type ItemOrder = DecimalCount;

/**  The latest body of an item at its fixed place in session history. */
export type Item_Deserialize = {
	id: ItemId,
	turn?: TurnId | null,
	order: ItemOrder,
	/**  Set when the Router first sees this item and carried forward on updates. */
	firstSeenAtMs: FirstSeenAtMs,
	body: ItemBody_Deserialize,
};

/**  The latest body of an item at its fixed place in session history. */
export type Item_Serialize = {
	id: ItemId,
	turn?: TurnId,
	order: ItemOrder,
	/**  Set when the Router first sees this item and carried forward on updates. */
	firstSeenAtMs: FirstSeenAtMs,
	body: ItemBody_Serialize,
};

/**  A nonempty range starting at a one-based line number. */
export type LineRange = {
	firstLine: number,
	lineCount: number,
};

/**  The caller's read-only query for a load identified by its original target and operation ID. */
export type LoadQuery = {
	target: SessionRef,
	operationId: SessionOperationId,
};

/**  The caller's request to start a session load under an operation ID it already holds. */
export type LoadRequest = {
	target: SessionRef,
	operationId: SessionOperationId,
};

/**  The Router install's durable identity, shared with central. */
export type MachineId = string;

/**  A reported nonnegative decimal amount with its original fractional precision. */
export type MoneyAmount = string;

/**  The currency name supplied with a money amount. */
export type MoneyCurrency = string;

export type PlanEntry = PlanEntry_Serialize | PlanEntry_Deserialize;

export type PlanEntryPriority = "high" | "medium" | "low";

export type PlanEntryState = "pending" | "inProgress" | "completed";

export type PlanEntry_Deserialize = {
	text: string,
	state: PlanEntryState,
	priority?: PlanEntryPriority | null,
};

export type PlanEntry_Serialize = {
	text: string,
	state: PlanEntryState,
	priority?: PlanEntryPriority,
};

export type RawInput = { kind: "notReported" } |
/**
 *  An opaque JSON value, including null. Equality follows serde_json;
 *  numbers outside its exact representation are subject to its numeric limits.
 */
{ kind: "value"; value: unknown } | { kind: "tooLarge"; bytes: DecimalCount };

export type SearchOver = "fileNames" | "fileContents" | "web";

export type SessionBody = SessionBody_Serialize | SessionBody_Deserialize;

export type SessionBody_Deserialize = { kind: "notice"; text: string } | { kind: "settingChange"; text: string } | { kind: "usage"; reading: UsageReading_Deserialize } | { kind: "other"; sourceKind: string; text?: string | null };

export type SessionBody_Serialize = { kind: "notice"; text: string } | { kind: "settingChange"; text: string } | { kind: "usage"; reading: UsageReading_Serialize } | { kind: "other"; sourceKind: string; text?: string };

/**
 *  One agent conversation, as its provider (Claude Code, Codex) minted it:
 *  stored as given, 1 to 4096 UTF-8 bytes without NUL.
 */
export type SessionId = string;

/**  One operation on a session, made by the caller before it sends, so a repeat can be recognised. */
export type SessionOperationId = string;

/**
 *  The one session address (owner, 2026-11-18): the Router install that holds
 *  the session, by its machine id, and the provider's session id. Used on the
 *  wire, at central and by agents. It has no endpoint: which harness holds a
 *  session is the Router's own business.
 */
export type SessionRef = {
	machineId: MachineId,
	sessionId: SessionId,
};

export type ToolAction = ToolAction_Serialize | ToolAction_Deserialize;

export type ToolAction_Deserialize = { kind: "notReported" } | { kind: "shell"; command: string; folder?: string | null } | { kind: "fileChange"; changes: FileChange_Deserialize[] } | { kind: "fileRead"; path: string; lines?: LineRange | null } | { kind: "search"; query: string; over: SearchOver } | { kind: "fetch"; url: string } | { kind: "subAgent"; description?: string | null; child?: SessionRef | null } | { kind: "other"; input: RawInput };

export type ToolAction_Serialize = { kind: "notReported" } | { kind: "shell"; command: string; folder?: string } | { kind: "fileChange"; changes: FileChange_Serialize[] } | { kind: "fileRead"; path: string; lines?: LineRange } | { kind: "search"; query: string; over: SearchOver } | { kind: "fetch"; url: string } | { kind: "subAgent"; description?: string; child?: SessionRef } | { kind: "other"; input: RawInput };

export type ToolCall = ToolCall_Serialize | ToolCall_Deserialize;

export type ToolCall_Deserialize = {
	sourceName?: string | null,
	kind: ToolKind,
	title?: string | null,
	action: ToolAction_Deserialize,
	state: ToolState_Deserialize,
	locations: FileLocation_Deserialize[],
};

export type ToolCall_Serialize = {
	sourceName?: string,
	kind: ToolKind,
	title?: string,
	action: ToolAction_Serialize,
	state: ToolState_Serialize,
	locations: FileLocation_Serialize[],
};

export type ToolKind = "read" | "edit" | "delete" | "move" | "search" | "execute" | "think" | "fetch" | "other";

export type ToolState = ToolState_Serialize | ToolState_Deserialize;

export type ToolState_Deserialize = { kind: "pending" } | { kind: "running"; outputSoFar?: BoundedText | null } | { kind: "completed"; output?: BoundedText | null; exitCode?: number | null } | { kind: "failed"; output?: BoundedText | null; exitCode?: number | null; message?: BoundedText | null } | { kind: "declined"; message?: BoundedText | null };

export type ToolState_Serialize = { kind: "pending" } | { kind: "running"; outputSoFar?: BoundedText } | { kind: "completed"; output?: BoundedText; exitCode?: number } | { kind: "failed"; output?: BoundedText; exitCode?: number; message?: BoundedText } | { kind: "declined"; message?: BoundedText };

/**  The name of a turn to which an item belongs. */
export type TurnId = string;

export type UsageAmount = UsageAmount_Serialize | UsageAmount_Deserialize;

export type UsageAmount_Deserialize = { kind: "count"; value: DecimalCount; capacity?: DecimalCount | null } | { kind: "money"; amount: MoneyAmount; currency: MoneyCurrency };

export type UsageAmount_Serialize = { kind: "count"; value: DecimalCount; capacity?: DecimalCount } | { kind: "money"; amount: MoneyAmount; currency: MoneyCurrency };

export type UsageMetric = { kind: "contextUsed" } | { kind: "inputTokens" } | { kind: "outputTokens" } | { kind: "reasoningTokens" } | { kind: "cacheReadTokens" } | { kind: "cacheWriteTokens" } | { kind: "cost" } | { kind: "other"; sourceName: string };

export type UsageReading = UsageReading_Serialize | UsageReading_Deserialize;

export type UsageReading_Deserialize = {
	metric: UsageMetric,
	scope: UsageScope,
	amount: UsageAmount_Deserialize,
};

export type UsageReading_Serialize = {
	metric: UsageMetric,
	scope: UsageScope,
	amount: UsageAmount_Serialize,
};

export type UsageScope = "turn" | "session";

export type UserBody = { kind: "message"; text: string };
```

### session-calls.ts

```ts
// Generated by switchboard-session-calls' TypeScript export test.
// This file has been generated by Specta. Do not edit this file manually.
/**  An exact position made by the issuing Router for a session, Router run and history epoch. */
export type Continuation = {
	target: SessionRef,
	routerRunId: RouterRunId,
	historyEpoch: HistoryEpoch,
	after: IssuedPosition,
};

/**  The positive frame number assigned by the Router within one watch call. */
export type FrameOrdinal = number;

/**  The issuing Router's epoch for the history to which a watch position belongs. */
export type HistoryEpoch = string;

/**  The issuing Router's exact position within the history of a session. */
export type IssuedPosition = string;

/**  The Router install's durable identity, shared with central. */
export type MachineId = string;

/**  One Router process run registered with central. */
export type RouterRunId = string;

/**
 *  One agent conversation, as its provider (Claude Code, Codex) minted it:
 *  stored as given, 1 to 4096 UTF-8 bytes without NUL.
 */
export type SessionId = string;

/**
 *  The one session address (owner, 2026-11-18): the Router install that holds
 *  the session, by its machine id, and the provider's session id. Used on the
 *  wire, at central and by agents. It has no endpoint: which harness holds a
 *  session is the Router's own business.
 */
export type SessionRef = {
	machineId: MachineId,
	sessionId: SessionId,
};

/**  The caller's choice to start a new watch or resume at a position obtained from the Router. */
export type WatchStart = WatchStart_Serialize | WatchStart_Deserialize;

/**  The caller's choice to start a new watch or resume at a position obtained from the Router. */
export type WatchStart_Deserialize = { kind: "fresh"; target: SessionRef } | { kind: "resume"; position: Continuation };

/**  The caller's choice to start a new watch or resume at a position obtained from the Router. */
export type WatchStart_Serialize = { kind: "fresh"; target: SessionRef } | { kind: "resume"; position: Continuation };
```

## 3. Generated types against serde output

### Method **[ran]**

- Samples: `ts-check/items-samples.json` and `ts-check/calls-samples.json`, written by the sample-writer tests from Rust values through `serde_json::to_value` (so serde-produced). Shapes: `userMessage`, `assistantMessageNoTurn` (turn omitted, group order `u64::MAX`), `toolCallRunning` (`outputSoFar`), `toolCallCompleted` (output with `cut: true`, `exitCode: -1`), `fileChangeWithDiff` (`texts` old+new, and `moved` + `unifiedPatch`), `fileReadRange` (`LineRange`), `rawInputLargeNumber` (`{"n": u64::MAX, "f": 1.5, "x": null}` + `failed`), `usageCountItem` (capacity `u64::MAX`), `usageReadingMoney`, `watchStartResume` (after `u64::MAX`), `watchStartFresh`, `frameOrdinalFirst`.
- Also all 45 committed `contracts/Item.fixtures.json` values (produced by `contract_artifacts.rs` from Rust values; the test asserts they match generation).
- `scripts/make_ts_checks.py` writes `ts-check/pos/*.ts` (each sample as a literal with `satisfies` against `X_Serialize`, `X` and `X_Deserialize`; fixtures against `Item_Serialize`), `ts-check/neg/*.ts` and `ts-check/probe/*.ts`.
- Compiler: TypeScript 5.9.3 run by Bun 1.4.4 from Bun's local cache (`bun ~/.bun/install/cache/typescript@5.9.3@@@1/bin/tsc`), no network. Flags `--strict --noEmit --target ES2022 --module ESNext --moduleResolution Bundler`, separately with `--exactOptionalPropertyTypes` (the Router's `verification/tsconfig.json` uses it).

### Results **[ran]** (`ts-check/tsc-results.txt`)

| Check | Result |
|---|---|
| generated files alone | exit 0 |
| 34 `satisfies` on the required shapes + 45 fixtures | exit 0 |
| same with `--exactOptionalPropertyTypes` | exit 0 |
| negative: wrong tag (`body.kind: "person"`) vs `Item_Serialize`, `Item`, `Item_Deserialize` | exit 2 each, `TS2322: Type '"person"' is not assignable to type '"session" \| "user" \| "assistant"'` |
| negative: missing `firstSeenAtMs` vs the same three | exit 2 each, `TS1360 … Property 'firstSeenAtMs' is missing` |

### Where TypeScript accepts more or less than serde **[ran]**

Each probe input was given to the Rust reader (`serde_json::from_str`) and to tsc (literal `satisfies` the type). Table: `ts-check/probe-table.md`.

| probe | Rust reader | TS _Deserialize | TS _Serialize | agree? |
|---|---|---|---|---|
| exitCodeAboveI32 | refuses | accepts | accepts | NO |
| exitCodeFraction | refuses | accepts | accepts | NO |
| firstSeenAboveMax | refuses | accepts | accepts | NO |
| firstSeenFraction | refuses | accepts | accepts | NO |
| firstSeenNegative | refuses | accepts | accepts | NO |
| frameOrdinalAboveU32 | refuses | accepts | - | NO |
| frameOrdinalZero | refuses | accepts | - | NO |
| idControlChar | refuses | accepts | accepts | NO |
| idEmpty | refuses | accepts | accepts | NO |
| lineRangeZero | refuses | accepts | accepts | NO |
| locationLineNull | accepts | accepts | refuses | yes |
| missingRequired | refuses | refuses | refuses | yes |
| moneyExponent | refuses | accepts | accepts | NO |
| orderAsNumber | refuses | refuses | refuses | yes |
| orderLeadingZero | refuses | accepts | accepts | NO |
| orderNotDigits | refuses | accepts | accepts | NO |
| pendingExtraField | refuses | refuses | refuses | yes |
| positionAsNumber | refuses | refuses | refuses | yes |
| positionLeadingZero | refuses | accepts | accepts | NO |
| resumeUnknownField | refuses | refuses | refuses | yes |
| runIdNotUuid | refuses | accepts | accepts | NO |
| toolKindAsObject | refuses | refuses | refuses | yes |
| turnNull | accepts | accepts | refuses | yes |
| unitVariantExtraField | refuses | refuses | refuses | yes |
| unknownField | refuses | refuses | refuses | yes |
| unknownFieldViaVariable | refuses | accepts | - | NO |
| wrongTag | refuses | refuses | refuses | yes |

Summary of the mismatches:

1. **Value rules the Rust readers check are not in the types** (TS accepts, Rust refuses): decimal text (`order: "042"`, `"forty"`, epoch `"00"`), money text (`"1e3"`), identifier rules (empty id, control character), UUIDv7 format (`routerRunId: "run"`), number ranges and integrality (`firstSeenAtMs` 1.5, -1, 2^53; `exitCode` 1.5, 2^31; `FrameOrdinal` 0, 2^32; `LineRange.firstLine` 0). All of these are `string` or `number` in the output.
2. **Unknown fields** (`deny_unknown_fields`): TS refuses extra properties only on fresh object literals (excess-property check). Assigning the same object through a variable is accepted (`unknownFieldViaVariable`). Data from `JSON.parse` is never checked.
3. **Optional vs null**: Rust writes `field` absent, never `null` (`_Serialize` = `field?: T`). The Rust reader accepts absent or `null` (`_Deserialize` = `field?: T | null`; `turnNull` and `locationLineNull` are accepted by Rust). The plain alias `Item = Item_Serialize | Item_Deserialize` accepts both, so it is looser than what Rust writes.
4. **Number vs string**: no mismatch in kind. 64-bit counts and positions are `string` on the wire and in TS; `firstSeenAtMs`, `exitCode`, `line`, `firstLine`, `lineCount`, `FrameOrdinal` are `number` on both sides.
5. **`RawInput.value`** is `unknown`; Rust writes any JSON there, including integers beyond 2^53 (sample `rawInputLargeNumber` has `18446744073709551615`). **[ran]** `JSON.parse('{"n":18446744073709551615}').n` gives `18446744073709552000` in Bun; the type says nothing about it.

## 4. Run-time validation

### (a) Validator generators in the pinned Specta family

- `~/.cargo/registry` holds `specta-zod-0.0.6` and `specta-jsonschema-0.0.6`; both depend on `specta = "=2.0.0-rc.28"` (zod also on `specta-typescript = "=0.0.15"`), the same family as the workspace pin **[read]** `specta-zod-0.0.6/Cargo.toml:57-61`, `specta-jsonschema-0.0.6/Cargo.toml:66-67`. Neither is in the workspace `Cargo.lock` at 7259892 **[ran]** `grep`; they were only in the local registry cache.
- Maturity, as stated in their own README: Zod "🧪 Experimental … Zod 4 schemas, inferred types, generics, layouts"; JSON Schema "🧪 Experimental … Draft 7/2019-09/2020-12"; Valibot "🧪 Experimental" (crate not cached); TypeScript "✅ Stable". Legend: "Experimental: Pre-1.0 and still evolving. The API and generated output may change …" **[read]** `specta-zod-0.0.6/README.md:26-34` and its Legend section. Descriptions in Cargo metadata: "Export your Rust types to Zod schemas for TypeScript", "Export your Rust types to a JSON Schema" **[read]**.
- Tried on `Item` in a throwaway copy (`zod-probe.patch`) **[ran]**:
  - With the TypeScript overrides from §1 both fail: `unsupported opaque reference … OpaqueReference("specta_typescript::opaque::Number") … not supported by the Zod exporter`. The overrides `specta_typescript::Number` and `specta_typescript::Unknown` are TypeScript-exporter opaque types. Each exporter has its own (`specta_zod::Unknown`, …); core specta 2.0.0-rc.28 has no exporter-neutral `unknown` **[read]** `specta-zod-0.0.6/src/lib.rs:39`, `specta-typescript-0.0.15/src/types.rs:94-120`.
  - With `f64` for `FirstSeenAtMs` and `specta_zod::Unknown` for `RawInput.value`: specta-zod produced `validator-probe/session-items.zod.ts` (596 lines). It uses `z.union` (not discriminated), `z.object` (0 `strictObject` in the output, even with `deny_unknown_fields`), range-checked ints (`exitCode: z.int().min(-2147483648).max(2147483647).nullable().optional()`, `LineRange` `z.int().min(0)…`), plain `z.string()` for `DecimalCount`/ids (no pattern), and `FirstSeenAtMs = number | null` (from `f64`). specta-jsonschema refused `specta_zod::Unknown` (`validator-probe/session-items.specta-jsonschema.error.txt`).
  - So a single set of field overrides cannot serve the TypeScript, Zod and JSON Schema exporters at once at this version.

### (b) What the existing wire-export crates' TypeScript consumers do

- 11 crates declare `wire-export` **[read]**: approval-request-protocol, central-link-protocol, collaboration-central-core, fleet-identity-protocol (these 4 export TypeScript), plus workspace-ids, workspace-model, message-board, fleet-signin, fleet-engine, fleet-contracts, fleet-runtime-ports (derive only, used transitively).
- Committed outputs: `approval-request-protocol/contracts/approval-requests.ts`, `central-link-protocol/contracts/{mac-call-capabilities,message-settlement,request-status-unavailable}.ts`, `collaboration-central-core/contracts/central-sign-in.ts`, `fleet-identity-protocol/contracts/session-lifecycle.ts` **[read]** `git ls-tree` at 7259892.
- Only `approval-requests.ts` is referenced by any non-Rust file at 7259892 **[read]** `git grep`:
  - `crates/approval-request-protocol/tests/typescript/approval-wire-shapes.ts`: compile-time only (`satisfies` and `@ts-expect-error`), typechecked by `tsc --noEmit --strict --skipLibCheck …` per `crates/approval-request-protocol/tests/README.md:16`.
  - `verification/targets/workerd-approval-stop-markers.test.ts` and `workerd-approval-store-witness.ts`: `import type { Raise_Serialize … }` only. Their run-time checks are hand-written Zod schemas for the test witness envelope, with the protocol payload left as `z.unknown()` (`workerd-approval-store-witness.ts:59-75`). No generated validator.
- The other five `.ts` files have no importer in the Router repo. Nothing in `agentswitchboard-tui/packages` or `apps` imports any of them **[ran]** grep.
- Context: `agentswitchboard-tui/packages/agentstudio-gateway-client/generate-contract.ts` builds Effect Schema validators from JSON Schema in `crates/agentstudio-gateway/contract`, and `exact-u64.ts` parses chosen numeric fields with a `JSON.parse` reviver into `bigint` **[read]**.

### (c) JSON Schema for `Item` through schemars

- Every session type derives `schemars::JsonSchema` (macros in `object_reader.rs`, and each hand-written type; `FirstSeenAtMs` has a manual impl) **[read]**.
- `Item.schema.json` is produced today by `schema_for::<Item>()` in `tests/integration/contract_schema.rs:39-52` (draft 2020-12, `for_deserialize()`, `ReplaceBoolSchemas`) and compared byte-for-byte to the committed file by `contract_artifacts::session_read_contract_artifacts_match_generation`; that test passed in every run here **[ran]**.
- Size **[ran]**: 28,328 bytes, 1,235 lines, 35 `$defs`; 55 `"additionalProperties": false`, 8 `pattern`, 7 `maxLength`, 5 `x-maxUtf8Bytes`, 4 `minimum`, 11 `oneOf`, 45 `const`. It encodes most of the value rules TypeScript lacks: 12 of 13 entries in `Item.negatives.json` are marked `schemaExpressible: true` (the exception is `first-seen-integral-float-token`).
- `switchboard-session-calls` types also derive `schemars::JsonSchema`; that crate commits no schema file **[read]**.

### (d) Walking Specta's type graph from Rust (specta 2.0.0-rc.28) **[read]**

- Entry points: `Types::default().register::<T>()` (`types.rs:211`), `Types::roots()` (`:431`), `Types::get(&NamedReference)` (`:439`), `Types::into_sorted_iter()` / `into_unsorted_iter()` (`:500`, `:517`), `Types::iter_mut` / `map` (`:525`, `:535`). Each `NamedDataType` has `name`, `docs`, `module_path`, `generics`, `ty: Option<DataType>` (`datatype/named.rs:43-66`).
- `DataType` = `Primitive | List | Map | Struct | Enum | Tuple | Nullable | Intersection | Generic | Reference` (`datatype.rs:40-61`). `Struct { fields: Fields, attributes }`, `Fields = Unit | Unnamed | Named`, `Enum { variants: Vec<(name, Variant)>, attributes }`, `Variant { skip, docs, fields, attributes }`, `Field { optional, docs, attributes, ty: Option<DataType> }` (`datatype/struct.rs:10`, `fields.rs:10-60`, `enum.rs:17-50`).
- Fields: yes. Optionality: `Option<T>` is `DataType::Nullable`; `Field.optional` is `#[specta(optional)]`; `skip_serializing_if` is an attribute. Tags and renames: raw serde attributes are stored as `Attributes` keys such as `serde:container:tag`, `serde:container:deny_unknown_fields`, `serde:field:skip_serializing_if`, `serde:container:try_from_resolved` (`markers.rs:100-227`); `markers` is `#[doc(hidden)] pub mod` (`lib.rs:21-22`) and its doc calls the key strings "an implementation detail of the internal contract, not part of the public API".
- To get the graph with serde already applied (tags as fields, renames done, `_Serialize`/`_Deserialize` split), `specta::Format::map_types(&types)` (`format.rs:15-20`) can be called with `specta_serde::Format` or `specta_serde::PhasesFormat` (`specta-serde-0.0.15/src/lib.rs:100-200`), which is what the exporters call.

## 5. Cost

### Dependencies **[ran]** `cargo tree -e normal,build`

Each crate goes from 23 to 29 unique packages with the feature: `specta 2.0.0-rc.28`, `specta-macros 2.0.0-rc.28`, `specta-typescript 0.0.15`, `Inflector 0.11.4`, `rustc_version 0.4.1`, `semver 1.0.28` (the last three come from specta's build script and macros). Tests also need `specta-serde 0.0.15`, which is compiled for `cargo test` with or without the feature. All were already in the workspace lockfile.

### Compile time **[ran]** (16 cores, clean target dir each, `cargo build/test --timings`)

| Build | Without feature | With feature |
|---|---|---|
| `cargo build` both crates, wall (two plain runs) | 5.1 s, 4.4 s | 5.0 s, 4.9 s |
| `cargo build --timings`, wall | 4.8 s | 5.4 s |
| `cargo test --no-run --timings` both crates, wall | 10.5 s | 11.7 s |

Per-unit times with the feature (`cargo build --timings`): specta build script run 1.36 s, specta 0.58 s, specta-macros 0.43 s, specta-typescript 0.54 s, semver 0.25 s, rustc_version 0.21 s, Inflector 0.15 s; `switchboard-session-payloads` 0.57 → 0.74 s, `switchboard-session-calls` 0.11 → 0.14 s. Most of the specta work overlaps with other crates, so the wall-clock difference is under about one second on this machine. The numbers come from one or two runs and are within noise of each other.

## What I could not establish

- Whether the hand-written readers ever diverge from the attributes Specta reads: nothing checks it; Specta never sees the `Deserialize` impls.
- `specta-valibot`: not in the cache, so not inspected.
- Whether specta-jsonschema's output for `Item` (with exporter-neutral overrides) would match `Item.schema.json`: it refused the Zod opaque, and I did not search for an override that satisfies both.
- How other consumers (the Mac app, the gateway client) would use these `.ts` files: none import them today.
- Compile time on CI hardware, or as part of a full workspace build where specta is already built for other crates.
