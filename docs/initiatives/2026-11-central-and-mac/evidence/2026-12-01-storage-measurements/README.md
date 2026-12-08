# Storage measurements, 1 December 2026

Measured by the M3/M4 Milestone Lead for `projects/2026-11-session-stream/storage-options.html`. The scripts print numbers only, never session content. Node 26 (built-in `zlib` zstd and `node:sqlite`); no Python.

## Input

Real Claude Code session logs on the owner's Mac (`~/.claude/projects/*/*.jsonl`). They stand in for Router items: the Router keeps only its own item per message or tool call, cut to the D22 sizes, and none of Claude's own bookkeeping.

- Large set: the 40 largest logs, 193 MiB. `ls -S ~/.claude/projects/*/*.jsonl | head -40 > large.txt`
- Typical set: every 25th log by size, 15 logs, 122 MiB. `ls -S ~/.claude/projects/*/*.jsonl | awk 'NR%25==0' > typical.txt`

## Runs and results

| Script | Run | Result |
|---|---|---|
| `measure-compression.mjs` | `node measure-compression.mjs $(cat large.txt)` | whole file zstd-3 5.7x; one row at a time 2.4x. Typical set: 5.6x and 2.4x. Rows: median 1.35 KB, 99th percentile 34-40 KB |
| (inline, see page) | dictionary trained with `zstd --train -B4096` on 10 large logs, applied per row to the typical set | per row 2.4x plain, 3.3x with the dictionary |
| (inline, see page) | zstd-3 on a 384 KiB slice, 200 runs | compress 0.42 ms, decompress 0.18 ms |
| `measure-split.mjs` | both sets | your messages and replies 2.0-2.1%; tool calls and results 16-23%; images 8.5-16%; the rest is Claude's bookkeeping |
| `measure-bookkeeping.mjs` | both sets | second copy of tool results (`toolUseResult`) about 10%; API request copies about 17%; hook output about 9%; injected instructions and skills about 6%; per-line envelope about 15%; the conversation about 27% |
| `measure-fts.mjs` | `node measure-fts.mjs typical.txt` | messages: 1.6 MiB text, 2.7 MiB FTS5 database; messages + tool text cut to 64 KiB: 14.1 MiB text, 21.9 MiB database (both store a copy of the text) |
| `check-fts-columns.mjs` | `node check-fts-columns.mjs` | column filter, bm25 column weights and contentless delete all work. Run on node's SQLite 3.53.4; the Router bundles 3.50.2 (`rusqlite` 0.37.0, `libsqlite3-sys` 0.35.0, built with `SQLITE_ENABLE_FTS5`; corrected on 2 December from 3.51.3); contentless delete needs 3.43 or later |

## Limits

These are Claude's logs, not Router items. Router-shaped numbers (row sizes, write cost on the shared database, dictionary ratio) are the first experiments on the page.
