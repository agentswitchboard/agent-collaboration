# Real OpenCode screen under load (experiment)

Date: 2026-12-03. Vendored OpenCode pinned at 521ceac. Evidence only; no product code changed.
All content in messages and events is synthetic (lorem filler, numbered tokens, markers).

"Observed" = seen on a captured pane or in a trace. "Inferred" = from code only.

Short names used below:

- `X` = `/Users/shravansunder/code/projects/agentswitchboard-tui/tmp/2026-12-03-first-principles-experiments/client-load`
- `R` = `/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-client-load`
- `V` = `/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages`

## How it was run

### Pieces

The harness is an extended copy of `tmp/2026-12-03-screen-events/` (the earlier screen-events experiment). The launch shape is unchanged: the real vendored screen, compiled with an in-process shim, run in an isolated tmux server at 140x45 under `env -i`.

- `X/experiment.ts`: entry point. What changed from the original:
  - History is generated (`X/history.ts`), not read from the scenario. `eager` builds and holds all N messages at startup; `lazy` builds a message when a page asks for it.
  - `GET /api/session/{id}/message` slices by index (newest first, `limit`, `cursor`). Each page is traced with its build time and byte size. The body is a zero-buffer stream, so the trace also shows when the screen took the body and when it finished reading it.
  - The trace is written asynchronously. High-rate events are not traced one by one.
  - A sampler writes one line every 250 ms: memory, cumulative CPU time of the whole process (all threads), the worst event-loop delay seen by a 5 ms timer, messages served, events sent, and time spent inside the shim's own send function.
  - The step list is replaced by programs (`X/programs.ts`): `open`, `deltas`, `snapshots`, `mixed`, `toolLate`, `multiblock`, `stale`, `pageup`, `home`.
- `X/history.ts`: N messages, alternating user and assistant, no idle markers (the screen treats that as history from before markers: `V/tui/src/routes/session/rows.ts:359-361`).
  - A message's content depends on its distance from the newest message, so the newest 20 are the same text for every N (checked: 20 of 20 identical apart from ids and times).
  - Assistant text size is drawn log-linearly through 24 B / 170 B (median) / 2.1 KB (90th) / 4.3 KB (99th) / 8 KB.
  - Every third assistant message has one completed `shell` tool whose output is 1 to 50 KiB of numbered filler lines (uniform).
  - Every message ends with a marker `h<7-digit index>z`.
  - Realised sizes (`bun X/history-stats.ts`): see the table under A.
- `X/programs.ts`: live text is a run of numbered tokens, `s0000001z s0000002z …`, with a blank line every 48 tokens. Any missing, repeated or reordered text shows on a pane as a break in the numbers.
- `X/poll.ts`: a separate process. It runs `tmux capture-pane -p` in a loop (5 ms pause between captures) and records, for each capture, which tokens are on the pane, whether their order is unbroken, and the first time each token was seen. It keeps one full pane every 250 ms and every pane whose order is broken (`<run>/frames/`).
- `X/run.sh`: starts the poller, records the load average and the spawn time, launches the scenario, samples `ps` resident size twice a second, waits for `<run>/DONE`, keeps the final pane, kills the session.
- `X/series.sh`: runs a list of scenarios round-robin, so a change in machine load spreads across them.
- `X/analyze.ts`: turns run folders into `summary.json` and prints median and worst per metric.

### Exact commands (from the repo root)

```sh
X=tmp/2026-12-03-first-principles-experiments/client-load
R=/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-client-load
mkdir -p $R/bin $R/runs
bun $X/build.ts $R/bin/client-load          # compile
bun $X/scenarios.ts $R/scenarios            # write scenario JSON
$X/run.sh $R <scenario> [timeout s]         # one run -> $R/runs/<scenario>-HHMMSS/
$X/series.sh $R <rounds> <timeout s> <scenario>...
bun $X/analyze.ts $R/runs/<scenario>-*      # numbers
cd $R && tmux -S ./tmux.sock kill-server    # cleanup
```

Each run folder holds `trace.jsonl`, `polls.jsonl`, `first-seen.json`, `frames/`, labelled panes (`*.txt`), `zz-final-pane.txt`, `loadavg.txt`, `ps.log`, `summary.json` and, for live runs, `stream.json` (what was sent and when).

### What the numbers mean, and their limits

- **Machine.** 16 cores, 64 GB, shared and busy. The 1-minute load average is recorded at the start and end of every run and shown with each table.
- **Clock.** The shim stamps sends and the poller stamps captures with the same wall clock (`performance.timeOrigin + performance.now()`), in two processes.
- **Pane delay.** "Seen on the pane" means the first capture that contains the token. The time used is the end of that capture. So a delay is an upper bound, and it cannot be finer than the poll period (reported per run; about 10 ms).
- **Torn captures.** `capture-pane` can read the pane while tmux is half way through one screen update. A scrolled region then shows one line twice for one poll. The analysis reports how long a broken order lasted; a pane that is in order again at the next capture is this effect, not wrong text.
- **One process.** The shim and the screen share one process and one thread, as in the app. So:
  - CPU and memory figures are for the screen plus the shim. The shim's send cost is reported separately; `lazy` history keeps the shim's stored messages out of the memory figures.
  - There is no socket. Page bodies and events reach the screen as in-process streams. No HTTP parsing or kernel buffering is measured.
  - When the screen blocks the thread, the shim's emitter is blocked too and sends what it owes in a burst afterwards. The largest burst is reported.
- **Two memory figures.** `process.memoryUsage().rss` in this Bun build is the macOS physical footprint (checked against `vmmap --summary` and `footprint`: 137 MB each, while `ps` said 251 MB at the same moment). `ps` resident size also counts the resident pages of the 111 MB executable. Both are reported: "footprint" and "ps RSS".
- **Process start.** `spawn` is the wall clock just before `tmux new-session`. `process` is the binary's own time origin. The first run after a build took 921 ms from spawn to process (the system checking a new 111 MB binary, inferred); later runs took about 40 ms. One warm-up run was discarded before the series.
- **Machine load during the runs.** A ran at a 1-minute load average of 5 to 8. B ran at 5 to 15. C ran at 10 to 38, D at 16 to 45: other work on the machine grew through the session. Worst-case delays in C and D are therefore mixed with the poller and tmux themselves being stalled (see "Longest poll gap").
- `stderr.log` is the same 34 lines in every run: `Native scene shutdown failed … RangeError` and `EIO: i/o error, write`. Both appear when the session is killed. Not a finding.
- `bun X/tables.ts R/runs` prints the tables below from the `summary.json` files. Cells are `median / worst` over the runs; worst is the largest value.

## A. Opening a long session

**Command:** `X/series.sh R 5 90 A-open-20 A-open-200 A-open-2000 A-open-10000`, then `X/series.sh R 3 90 A-open-20-high A-open-200-high A-open-2000-high A-open-10000-high`. One warm-up run was discarded first.

**History as generated** (`bun X/history-stats.ts`):

| N | JSON bytes, all messages | Assistant text 50th / 90th / 99th (bytes) | Tool rows | Tool output min / median / max (bytes) |
|---|---|---|---|---|
| 20 | 101,399 | 234 / 3,234 / 3,234 | 3 | 19,119 / 24,250 / 42,100 |
| 200 | 970,198 | 116 / 1,764 / 6,118 | 33 | 1,883 / 26,204 / 49,793 |
| 2,000 | 9,974,022 | 159 / 1,931 / 5,368 | 333 | 1,061 / 24,250 / 51,171 |
| 10,000 | 50,021,981 | 161 / 1,996 / 4,345 | 1,667 | 1,046 / 25,479 / 51,187 |

The newest 20 messages are the same in all four (three tool rows; 101 KB as JSON). The newest message is a 3.2 KB assistant text, so the first pane shows that one message.

**Results, default verbosity, 5 runs each, load 5.8 to 7.7** (ms, `median / worst`):

| N | Spawn to first page request | Screen start to first page request | Shim history build | Page build | Page bytes | Request to body fully read | Page request to marker on pane | Spawn to marker on pane | Screen start to marker on pane |
|---|---|---|---|---|---|---|---|---|---|
| 20 | 1418 / 1469 | 1044 / 1049 | 1.1 / 1.1 | 0.13 / 0.15 | 101,441 | 1.8 / 2.1 | 105 / 113 | 1524 / 1583 | 1149 / 1162 |
| 200 | 1425 / 1482 | 1045 / 1048 | 4.6 / 4.7 | 0.13 / 0.19 | 101,466 | 1.8 / 2.0 | 96 / 108 | 1524 / 1576 | 1141 / 1153 |
| 2,000 | 1445 / 1563 | 1051 / 1062 | 32.8 / 34.5 | 0.13 / 0.16 | 101,466 | 1.9 / 2.2 | 113 / 119 | 1563 / 1676 | 1164 / 1176 |
| 10,000 | 1564 / 1586 | 1051 / 1057 | 151 / 154 | 0.13 / 0.19 | 101,466 | 1.8 / 2.1 | 106 / 112 | 1671 / 1693 | 1160 / 1164 |

High verbosity, 3 runs each, load 5.0 to 6.4: the same shape. Page request to marker on pane: 114 / 117, 114 / 116, 103 / 108, 104 / 113 ms for N = 20, 200, 2,000, 10,000.

Pane poll period in these runs: about 9.6 ms (median), so the pane figures are good to about 10 ms.

**Observed:**

- The screen sent exactly one message-page request in every opening run (38 of 38 runs): `limit=20&order=desc`, no cursor. It did not ask for more when a `next` cursor was present.
- From the page request to the marker on the pane: 96 to 113 ms median, 119 ms worst, with no trend in N.
- From the screen's start to the marker: 1,141 to 1,164 ms median for every N.
- The only part that grows with N is `spawn to …`. It grows by the shim's own history build (1 ms, 5 ms, 33 ms, 151 ms). That build happens in the test binary before the screen starts. It is a cost of this harness, not of the screen.
- The opened panes for N = 200, 2,000 and 10,000 are identical to N = 20 apart from the marker number and the title (`diff` after replacing the marker; `R/runs/A-open-*/opened.txt`). All 20 default-verbosity runs show the newest marker.
- Building the page took 0.13 ms and the screen had read all 101 KB 1.8 ms after asking. The shim slices by index; it does not scan N messages.

**Answer:** yes. With the newest-20 page, time to first screen did not depend on N between 20 and 10,000.

**Surprise: a fixed one-second wait before the first request.** Every run shows `GET /api/fs/list` about 10 ms after the screen starts, then nothing for about 1,017 ms, then the event stream connects and the page is requested (`R/runs/A-open-10000-230851/trace.jsonl`, t=442 to t=1459). The code waits up to 1,000 ms for the terminal to report its colour scheme: `await renderer.waitForThemeMode(1000)` (`V/tui/src/app.tsx:316`). Under tmux no answer comes, so the full second is spent (cause inferred from code; the gap is observed). About two thirds of the 1.5 s to first screen is this wait.

**Under heavy load** (lazy history, load 24 to 36, 3 runs each, run later for D): page request to marker was 244 / 248 ms for N = 20 and 143 / 193 ms for N = 10,000. Still no dependence on N; the whole pipeline is slower when the machine is busier.

## B. Live text as deltas

**Command:** `X/series.sh R 3 240 B-deltas-47x23 B-deltas-363x5 B-deltas-2400x4`.

Each run: 18 finished messages and one user message on the first page; then `execution.started`, `step.started`, `text.started`, deltas for 20 s at the stated rate, a 2 s pause (pane kept as `before-ended.txt`), `text.ended` with the whole text, `step.ended`, `execution.succeeded` (pane kept as `final.txt`), then a page-up sweep of the whole reply (`sweep-NNN.txt`).

**Delay from sending a token to seeing it on the pane** (ms, `median / worst` over 3 runs):

| Stream | Events sent | Text bytes | Sent per second, lowest second | Largest send burst | Per-second marker: median | Per-second marker: worst | Every token: median | Every token: 95th | Every token: worst | Tokens never seen | Load (1 min) |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 47/s x 23 B | 944 | 21,623 | 47 | 1 | 23.5 / 24 | 33 / 35 | 24.0 / 24.3 | 33.1 / 33.1 | 44.1 / 58.6 | 0 | 4.6 to 14.9 |
| 363/s x 5 B | 7,264 | 36,304 | 363 | 5 | 20.5 / 21 | 28 / 30 | 20.1 / 20.4 | 30.8 / 31.0 | 45.4 / 56.2 | 0 | 4.6 to 12.9 |
| 2,400/s x 4 B | 48,005 | 192,008 | 2,396 | 31 / 32 | 21 / 24.5 | 34 / 52 | 20.4 / 22.0 | 30.9 / 34.4 | 47.3 / 62.2 | 0 | 4.8 to 14.9 |

- "Per-second marker" is the brief's measure: the first token sent at or after each whole second (20 a run). "Every token" is the same delay for all 2,158 / 3,623 / 19,161 tokens.
- Poll period 9.8 to 10.4 ms median. The delays include up to one poll period.

**Cost** (`median / worst` over 3 runs):

| Stream | CPU idle before (% of one core) | CPU during the stream | CPU, worst quarter second | Shim's own send cost (% of wall time) | Worst event-loop delay (ms) | Footprint start → end (MB) | ps RSS at end (MB) |
|---|---|---|---|---|---|---|---|
| 47/s x 23 B | 0.6 | 8.1 / 8.2 | 19.2 / 21.7 | 0.06 | 9.1 / 9.4 | 135 → 122 | 265 / 267 |
| 363/s x 5 B | 0.6 | 11.4 / 11.8 | 21.6 / 21.7 | 0.13 | 11.1 / 12.9 | 130 → 128 | 278 / 280 |
| 2,400/s x 4 B | 0.6 | 21.8 / 26.3 | 34.7 / 42.9 | 0.32 / 0.51 | 12.1 / 16.9 | 138 → 163 / 189 | 396 / 398 |

CPU is the whole process (all threads), from `process.cpuUsage()` over the 20 s.

**Completeness (observed, all 9 runs):**

- `before-ended.txt` (built by deltas only) ends at the last token sent: 2,158, 3,623, 19,161.
- `final.txt` ends at the same token.
- The page-up sweep after `text.ended` (17, 29 and 155 panes) contains every token from 1 to the last, each pane in unbroken order. No token missing, none repeated.

**Torn captures (observed).** 3 to 8, 9 to 13 and 25 to 69 polls per run showed a line twice or out of order while the pane was scrolling. Each was gone at the next changed poll in 8 of 9 runs. In `B-deltas-2400x4-231618` three polls in a row were out of order (99.6 ms); the saved panes show a different break in each (`frames/anomaly-001867.txt` to `-001869.txt`). Across all saved out-of-order panes in the 9 runs (192 panes), none shares a break with the pane before it. So these are captures taken mid-update, not text that stayed wrong. Example: `R/runs/B-deltas-363x5-231133/frames/` (`anomaly-*.txt`).

**Answer:** at all three rates the screen kept up. A token was on the pane a median of 20 to 24 ms after it was sent, worst 62 ms, with no backlog building over 20 s (the last second's markers are as fast as the first). The fastest real rate cost about a quarter of one core.

## C. Skipping to the latest state

**Command:** `X/series.sh R 1 240 <list>` once, then `X/series.sh R 2 240 <list>`, with the list `C-whole-100ms C-whole-500ms C-whole-2000ms C-whole-100ms-fast C-mixed C-mixed-overlap C-mixed-norepair C-whole-500ms-nostart C-tool-late C-tool-late-high C-multiblock C-multiblock-nostart C-stale`. 3 runs each. Load 10 to 38.

### C1. Whole-text replacements only (no deltas)

`text.started` once, then `text.ended` carrying the text so far at a fixed interval, then a final `text.ended`. The text is the 363 x 5 reply (36,304 bytes over 20 s). `-fast` uses the 2,400 x 4 reply (192,008 bytes), replaced whole every 100 ms.

| Interval | Whole texts sent | Largest (bytes) | Event bytes sent | Never shown | Delay median (ms) | Delay 95th | Delay worst | Longest poll gap in the run (ms) | Panes not matching any sent text | Most such panes in a row | Step panes checked / wrong | CPU during stream (%) | Load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 100 ms | 202 | 36,304 | 3.7 MB | 0 | 21.8 / 22.4 | 50.3 / 60.3 | 142 / 225 | 109 / 161 | 0 / 1 | 0 / 1 | not taken | 6.1 / 6.1 | 11.5 to 20.1 |
| 500 ms | 42 | 36,304 | 0.79 MB | 0 | 22.2 / 24.2 | 35.2 / 66.5 | 37.9 / 233 | 93 / 306 | 1 / 3 | 1 / 1 | 41 / 0 | 4.0 / 4.0 | 11.5 to 18.4 |
| 2 s | 12 | 36,304 | 0.24 MB | 0 | 20.5 / 28.8 | 34.8 / 80.8 | 34.8 / 80.8 | 113 / 183 | 0 / 2 | 0 / 1 | 11 / 0 | 3.5 / 3.5 | 10.0 to 21.7 |
| 100 ms, fast reply | 201 | 192,008 | 19.4 MB | 0 | 23.1 / 25.9 | 31.4 / 94.8 | 41.9 / 190 | 148 / 263 | 6 / 17 | 1 / 3 | not taken | 7.1 / 7.3 | 10.0 to 25.3 |

How each step was checked:

- **Every poll (all four):** the last whole token on the pane must be the last whole token of some `text.ended` that was sent, and the tokens on the pane must be in unbroken order. "Panes not matching any sent text" counts the polls that fail the first test during the live part.
  - All but one of these panes are out-of-order panes (a capture mid-update), and the next changed poll matches again. The exception is in order but partial: `C-whole-500ms-232911` poll 441 shows tokens 1 to 36 of the first whole text (its first four rows), 11 ms before the pane shows all 90. No pane was kept for that poll; the record is in `polls.jsonl`. In the one run with three in a row (`C-whole-100ms-fast-233532`, polls 804 to 806, load 21.7) the three panes show one screen update moving down the pane row by row (`frames/anomaly-000804.txt` to `-000806.txt`); one of those captures itself took 86 ms.
  - No break stayed for two polls in any of the 12 runs (`sameBreakMostConsecutiveChangedPolls` = 1).
- **Step panes (500 ms and 2 s):** one pane kept after each `text.ended` (`step-NNN.txt`). Each ends at exactly the token that step's text ended at, in unbroken order: 41 of 41 and 11 of 11, in each of 3 runs.
- **End:** `before-final.txt` and `final.txt` end at the last token; the sweep holds every token once, in order (3 of 3 runs for each interval).
- **Worst delays** of 142 to 233 ms come from runs where the poller itself had gaps of 109 to 306 ms. In the first round (load 11 to 17, poll gaps 20 to 64 ms) the worst delays were 35.6, 37.9, 34.8 and 35.5 ms.

**Finding (observed):** with `text.started` sent once, whole-text replacements alone draw the right text at every step and at the end, at 100 ms, 500 ms and 2 s. Every replacement was shown; none was skipped. It cost less CPU than deltas for the same reply (6% against 11%), even when each replacement was 192 KB (7%).

### C2. Deltas, a gap, the whole text so far, more deltas

5 s of deltas (363/s x 5 B; tokens 1 to 905), 3 s with nothing sent (tokens 906 to 1,449 "dropped"), one `text.ended` with tokens 1 to 1,449, 5 s more deltas from token 1,450, then the final `text.ended`. The delta-built transcript is swept before the final replacement (`sweep-before-final-NNN.txt`) and again after it.

| Case | Before the final replacement | After it | Load |
|---|---|---|---|
| `C-mixed` (as designed) | All 2,355 tokens, in order, none repeated (3 of 3 runs) | Same | 11.0 to 25.3 |
| `C-mixed-overlap` (break attempt: deltas resume 10 tokens before the whole text's end) | **Wrong:** tokens 1,440 to 1,449 appear twice (`…1449 1440…`), 3 of 3 runs | Correct | 13.4 to 21.8 |
| `C-mixed-norepair` (control: no whole text after the gap) | **Wrong:** tokens 906 to 1,449 missing (`…905 1450…`), 3 of 3 runs | Correct | 15.7 to 25.6 |

- In `C-mixed`, the pane ended at token 905 during the gap (`in-gap.txt`). 21 ms after the whole text was sent it showed tokens 1,210 to 1,451 in order, and went on in order (`R/runs/C-mixed-232601/polls.jsonl`, polls 1061 to 1072; `frames/frame-001066.txt`).
- Captures of the wrong states: `R/runs/C-mixed-overlap-232629/frames/anomaly-001062.txt` and `sweep-before-final-*.txt`; `R/runs/C-mixed-norepair-232657/frames/anomaly-001101.txt`.

**Finding (observed):** one whole text repairs a gap exactly, provided the deltas after it start where it ended. The screen does not compare positions. Deltas that overlap the whole text are appended again, and stay duplicated until the next whole text.

### C3. Other break attempts

| Case | Sent | Screen | Capture |
|---|---|---|---|
| No `text.started` at all (`C-whole-500ms-nostart`) | `step.started`, then 13 `text.ended` 500 ms apart, then the final one | **Nothing drawn, ever.** Not at any step, not after the final `text.ended`, not after the turn ended. 3 of 3 runs. | `R/runs/C-whole-500ms-nostart-232724/step-006.txt`, `final.txt` |
| Second text block after a tool, with `text.started` for it (`C-multiblock`, high verbosity) | block 0 by whole texts, tool (3 events), `text.started` ordinal 1, block 1 by whole texts | Correct: block 0, tool, block 1 | `R/runs/C-multiblock-232759/3-second-block.txt`, `4-final.txt` |
| Same, without the second `text.started` (`C-multiblock-nostart`) | as above minus `text.started` ordinal 1 | **Wrong and stays wrong:** block 1's text replaces block 0's, above the tool. Block 0's text is gone. 3 of 3 runs. | `R/runs/C-multiblock-nostart-232808/3-second-block.txt`, `4-final.txt` |
| An older whole text arriving late (`C-stale`) | whole text 1-100, deltas 101-120, then a whole text 1-50, deltas 121-140, final | **Wrong until the final:** the text drops back to 1-50, then shows `…50 121…140`. The final whole text repairs it. 3 of 3 runs. | `R/runs/C-stale-232816/2-after-stale-whole-text.txt`, `3-after-more-deltas.txt` |
| A whole text that is empty (my scripting mistake in a first try) | `text.ended` with `""` | The block went blank, as sent. | `R/probe-c/C-multiblock-232120/1-first-block.txt` |

The run folder names above are from round 1; rounds 2 and 3 match (the kept panes are identical across the 3 runs apart from the turn duration in the footer).

**Finding:** "send the latest whole text" is safe only inside these rules, all observed:

1. Each text block needs its `session.text.started` first. Without it a whole text is dropped (first block) or overwrites the previous block (later blocks). The reducer edits "the last text part" (`V/client/src/solid/data.ts:562-567`).
2. Whole texts must arrive in order. An older one wins if it arrives last.
3. Deltas after a whole text must continue from exactly its end.

### C4. A finished tool delivered late

`tool.input.started`, `tool.called`, `tool.success` sent in the same tick (one 10 ms batch), while the turn is still running.

- High verbosity: the row draws finished at once: `$ echo LATETOOLCOMMAND` with both output lines, no spinner (`R/runs/C-tool-late-high-232750/2-after-late-tool-turn-running.txt`). 3 of 3 runs. (observed)
- Default verbosity: the row draws as `+ 1 command` at once, and stays so after the turn ends (`R/runs/C-tool-late-232741/2-after-late-tool-turn-running.txt`, `4-final.txt`). 3 of 3 runs. (observed)
- Control: the same finished tool without `tool.input.started` (only `called` + `success`) draws nothing; the count stays `+ 1 command` (`3-after-orphan-control.txt`). (observed)

## D. Memory

**Commands:** `X/series.sh R 3 90 D-open-20-lazy D-open-10000-lazy`; `X/series.sh R 3 400 D-pageup-10000-lazy` (plus one more run after the keepalive fix below); `X/run.sh R D-pageup-10000-eager 400`; `X/run.sh R D-home-2000-lazy 400` three times. Load 16 to 45.

"Footprint" is the macOS physical footprint (what `process.memoryUsage().rss` returns in this build). "ps RSS" also counts the executable's resident pages and pages the allocator has freed but the system has not taken back. "JS heap" is `heapUsed`. "After GC" means after a forced full collection.

### Just after opening (newest 20 loaded)

| Case | Runs | Footprint (MB) | JS heap (MB) | ps RSS (MB) | Load |
|---|---|---|---|---|---|
| N = 20, shim builds messages on demand | 3 | 132 / 139 | 40.0 / 40.3 | 245 / 252 | 24.2 to 35.7 |
| N = 10,000, shim builds messages on demand | 3 | 135 / 135 | 40.0 / 40.5 | 245 / 251 | 33.1 to 35.8 |
| N = 20, shim holds all messages | 5 | 135 / 139 | 40.0 / 40.0 | 246 / 247 | 6.0 to 7.4 |
| N = 10,000, shim holds all messages | 5 | 202 / 209 | 88.7 / 88.8 | 323 / 327 | 6.0 to 7.6 |

**Observed:** the screen's memory after opening does not depend on N (132 against 135 MB footprint; 40.0 MB heap in both). The 67 MB difference in the last row is the shim's own copy of 10,000 messages (50 MB as JSON), which lives in the same process.

### Loading older history with PageUp (N = 10,000, to 2,000 messages)

Driving it worked. The script sends `PageUp` every 50 ms. Each press scrolls half a screen; near the top the screen asks for the next older page of 20 (`limit=20&cursor=…`). 2,000 messages took 99 older pages, 374 to 565 key presses and 29 to 36 s. That rate is set by my key cadence, not by the screen (each page was built in about 0.6 ms).

Memory against messages loaded, sampled every 250 ms while paging (footprint / JS heap before any forced GC / ps RSS, MB):

| Messages loaded | Run 234149 (load 16) | Run 234236 (load 19) | Run 234320 (load 37) | Run 234511 (load 32) |
|---|---|---|---|---|
| 20 (opened) | 138 / 40 / 248 | 133 / 40 / 245 | 132 / 40 / 243 | 132 / 40 / 248 |
| 200 | 155 / 66 / 311 | 149 / 66 / 292 | 152 / 68 / 284 | 157 / 62 / 308 |
| 400 | 184 / 97 / 370 | 196 / 95 / 336 | 182 / 97 / 345 | 183 / 98 / 356 |
| 600 | 208 / 128 / 439 | 254 / 128 / 413 | 206 / 125 / 421 | 203 / 116 / 393 |
| 800 | 231 / 160 / 502 | 354 / 153 / 423 | 224 / 160 / 464 | 224 / 146 / 444 |
| 1,000 | 271 / 185 / 554 | 373 / 170 / 517 | 240 / 172 / 513 | 248 / 179 / 495 |
| 1,200 | 256 / 198 / 569 | 383 / 201 / 536 | 255 / 210 / 546 | 385 / 196 / 564 |
| 1,400 | 299 / 227 / 680 | 428 / 234 / 689 | 303 / 234 / 656 | 453 / 230 / 610 |
| 1,600 | 332 / 256 / 837 | 431 / 260 / 716 | 309 / 256 / 692 | 457 / 259 / 685 |
| 1,800 | 430 / 276 / 836 | 439 / 293 / 738 | 333 / 287 / 780 | 462 / 294 / 699 |
| 2,000 | 534 / 300 / 948 | 454 / 327 / 762 | 342 / 325 / 793 | 528 / 337 / 884 |

(Rows are the first sample at or after each count; a few are 20 messages later.)

Settled values at 2,000 messages (4 runs, `median / worst`): footprint 485 / 520 MB; JS heap after GC 303 / 303 MB (302.2 to 302.8 in all four); ps RSS 838 / 948 MB.

- **JS heap grows in a straight line: about 133 KB per loaded message** ((302.6 − 39.8) MB over 1,980 messages). The messages themselves are about 5 KB each as JSON.
- Footprint and ps RSS vary between runs (footprint 342 to 534 MB at 2,000) because they depend on when the collector last ran. `footprint` at the end of one run: 273 MB dirty and 486 MB reclaimable in the JS heap region (`R/runs/D-pageup-10000-lazy-234511/footprint-end.txt`). ps RSS counts the reclaimable part; footprint does not.
- With the shim holding all 10,000 messages (1 run): footprint 203 → 438 MB, heap after GC 352 MB, ps RSS 1,000 MB. Same growth, plus the shim's copy.

**After returning to the newest message** (`End`, 4 s, forced GC): JS heap 72.6 to 73.1 MB in the three runs where the stream stayed up; footprint 326 to 368 MB; ps RSS unchanged (769 to 952 MB). So the heap is given back when the reader leaves the old history, but the process's footprint and RSS do not fall back within 4 s.

### Loading all history with Home (N = 2,000)

`Home` runs "first message", which loads every older message in pages of 200 (`V/tui/src/routes/session/index.tsx:1015-1020`, `V/client/src/solid/data.ts:1960`). Observed: 10 requests of `limit=200` (about 987 KB each, 4.2 ms to build), all 1,980 older messages served within 0.11 to 0.12 s of the key press, pane at the first message (`R/runs/D-home-2000-lazy-234649/loaded.txt`).

| | Opened | All 2,000 loaded | Back at the bottom |
|---|---|---|---|
| Footprint (MB) | 134 / 135 | 158 / 159 | 150 / 152 |
| JS heap after GC (MB) | 40 | 70.7 / 70.8 | 65.1 / 67.4 |
| ps RSS (MB) | 291 / 299 | 299 / 299 | 301 / 302 |

3 runs, load 19 to 26.

**Finding:** the same 2,000 messages cost 31 MB of heap when loaded by Home and 263 MB when loaded by paging up. So about 16 KB per message is the stored message, and about 117 KB per message is the drawn transcript: paging up keeps every row it has revealed mounted, while Home mounts only the first 60 rows (inferred from `index.tsx:465-479` and `:1003-1005`; the two heap figures are observed).

### An artifact found on the way: the stream idle timeout

The copied shim sent no keepalive on the event stream. The screen aborts a stream that is silent for 45 s and reconnects 1 s later, then re-reads the newest page (`V/client/src/solid/connection.ts:33-34`, `:91`). Seen in two page-up runs at t = 46.3 s: `event stream disconnected … Event stream stalled`, then the full reconnect request burst (`R/runs/D-pageup-10000-lazy-234320/trace.jsonl`). In run 234320 it landed before the "back at the bottom" sample: the loaded history was replaced by the newest 20 and the heap read 52.8 MB instead of 73 MB. All "loaded" samples and curves were taken before 46 s and are not affected. I then added a 15 s keepalive comment to the shim, as the app's own shim has (`apps/agentswitchboard-tui/open-code-stream.ts:25-27`), and ran one more page-up run (234511) and the Home runs with it. No A, B or C run reached 45 s of silence (checked: no `Event stream stalled` in any other trace).

## Failures and surprises

1. **One-second wait at startup** under tmux (`waitForThemeMode(1000)`), before the first request. Observed gap; cause from code.
2. **`ps` RSS is not the process's real memory here.** It read 245 MB at open and up to 1,000 MB with 2,000 messages, against a footprint of 135 and 438 to 534 MB.
3. **Paging up costs about 133 KB of heap per message**, 27 times the message's JSON size. Home costs about 16 KB per message.
4. **No `text.started`, no text.** A stream of whole texts for a block that never got `text.started` draws nothing, even at the end.
5. **Overlapping deltas duplicate text; a late older whole text rolls the text back.** Both last until the next correct whole text.
6. **Stream idle timeout** of 45 s (harness artifact, fixed mid-experiment; see D).
7. **My own bug, fixed:** the first two-block script built 27 tokens and indexed the 30th, which sent an empty whole text. Those runs are in `R/probe-c/` and are not counted.
8. **Analysis fix:** my first pass counted the page-up sweep as "panes not matching a sent text" (26 of 27 hits in the first 100 ms run). The checks now stop at the pane kept before the final replacement.
9. The first run after each build took about 0.9 s longer from spawn to process start. Warm-up runs are excluded.

## Not measured, and why

- **A real socket.** Page and events travel in-process. HTTP parsing, TCP and a slow or lossy link are not in any number here.
- **The screen's CPU and memory alone.** The shim shares the process. Its send cost was at most 0.5% of wall time, and lazy history removes its stored messages, but its closures, trace buffers and the test's timers remain in the figures.
- **Delays finer than about 10 ms**, and delays in rounds where the machine load was above about 15: the poller and tmux were stalled too (poll gaps up to 306 ms), so the worst delays in C are upper bounds on the screen plus the measuring tools.
- **What a person sees on a real terminal.** The pane is tmux's grid, read by `capture-pane`. A real terminal adds its own drawing time; tmux's mid-update states may or may not be visible there.
- **Realistic reply content.** Live text was plain numbered tokens in paragraphs. Code blocks, lists and tables go through more of the Markdown renderer and were not exercised. History used plain lorem text and `shell` tool rows only.
- **Idle markers.** The generated history has none (as the brief described alternating user and assistant). Real sessions written by this server version have one per turn; a page of 20 then holds fewer turns.
- **Memory beyond 2,000 loaded messages**, and memory over time while idle. Footprint after returning to the bottom was sampled once, 4.5 s after the key.
- **Tool rows expanded.** At default verbosity tool output is not drawn. High verbosity was run for opening (A) and the late tool only, not for B, C streaming or D.
- **B with break positions recorded per poll.** That poller change came after B ran; for B the same check was done from the saved out-of-order panes (one run saved 60 of its 69 to 75).
- **Reasoning deltas, tool input deltas, and several sessions or tabs at once.** Not in the brief; not run.
