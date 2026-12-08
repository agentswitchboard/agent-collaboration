# Event-log measurements, 2 December 2026

Measured by the M3 Design Lead (claude-local `b6c5a046`, Fable 5.2) for `projects/2026-11-session-stream/event-log.html`. The script prints numbers only, never session content. Node 26 (built-in `zlib` zstd) and the `zstd` 1.5.7 command line.

## Input

Real session logs on the owner's Mac from three agent kinds, each reshaped by the script into Router-shaped item events: one JSON event per finished item (a user message, a reply, a thought, or a tool call with its input and output), with the D22 cuts applied (output 64 KiB as first 48 and last 16; raw input 64 KiB).

- Claude: `~/.claude/projects/**/*.jsonl`
- Codex: `~/.codex/sessions/2026/**/*.jsonl`
- Cursor: `~/.cursor/projects/*/agent-transcripts/**/*.jsonl`

Up to 40 files per kind, taken evenly across the size range (300 KB to 80 MB; 30 KB to 80 MB for Cursor). Sessions with 20 events or fewer are dropped. Dictionaries are trained on the even-numbered sessions and every number below is from the odd-numbered ones, so no dictionary saw the data it was scored on.

## What was decided before the run

1. Compressing each row as it is written is worth considering only if row plus dictionary reaches at least 0.6 of the per-turn-frame ratio and costs under 50 millionths of a second a row.
2. One shared dictionary is enough only if it loses less than 25% against a dictionary per agent kind.
3. A whole-session file at level 19 must beat per-turn frames at level 3 by more than 15% to justify shipping a file that cannot be read from the middle.

## Run

`node measure-compression-placement.mjs <scratch folder>`

| Kind | Sessions | Events | Raw MiB | Row median / 99th (bytes) | Row | Row + own dictionary | Row + shared dictionary | Frame per turn | Session, level 3 | Session, level 19 |
|---|---|---|---|---|---|---|---|---|---|---|
| Claude | 17 | 2,732 | 8.1 | 831 / 27,576 | 2.8x | 3.3x | 3.3x | 4.0x | 4.4x | 5.3x |
| Codex | 11 | 1,041 | 8.5 | 409 / 54,712 | 3.2x | 3.6x | 3.6x | 3.9x | 4.6x | 5.7x |
| Cursor | 20 | 3,739 | 2.2 | 317 / 6,504 | 1.7x | 2.9x | 2.7x | 3.3x | 4.4x | 5.0x |

Speed, from `zstd -b3 -i2 -B1024 [-D <kind>.dict] <kind>.events` (1 KiB blocks, the dictionary prepared once): 275 to 308 MB/s compressing and 690 to 775 MB/s reading back with a dictionary; 212 to 216 MB/s and 490 to 526 MB/s without. The script's own per-row timing with a dictionary (about 170 to 200 millionths of a second) reloads the dictionary on every call and is not the cost of a real implementation.

## Result against what was decided

1. Passed: 0.83, 0.92 and 0.88 of the per-turn-frame ratio; a few millionths of a second a row with a prepared dictionary.
2. Passed: the shared dictionary loses 0%, 0% and 7%.
3. Passed: 33%, 46% and 52% better. At the same level 3 the whole session is 10%, 18% and 33% better than per-turn frames. Larger frames were not measured.

## Reply sizes

A separate one-off count over the owner's 40 largest Claude logs: 1,992 assistant text blocks, median 167 bytes, 90th percentile 2,126, 99th 4,334, largest 25,884.

## Limits

- These are harness logs reshaped by this script, not items the Router produced.
- Antigravity is not measured: its store is protobuf blobs in SQLite.
- Cursor's transcripts hold tool calls without their results.
- Nothing here measures the cost of saving an event with its view row and search entry on the Router's database.
