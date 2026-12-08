# A second assignment: why did quiche not carry a page across an address change?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Your first round is accepted and on the report (one timed seed; quiche quicker to fresh text after a switch, quinn sooner caught up).

## Why this
The owner leans towards quiche. The one result tonight that weighs most against it came from another Sol's composed journey: when the phone's address changed with a page of history in flight, quinn carried the page across every time; raw quiche (0.30.1, its own move call, not the tokio wrapper) did not continue the page before an 18 s deadline in any run, and finished it only on a replacement connection. I reran one seed and saw the same: 18 s waiting, then 0.9 s for a new connection and 2.7 s for the page. That harness is at /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round3/ (code, TRACE.md, TABLES.md; read FINDINGS.md there only after writing your predictions). If this is a mistake in how that harness drives quiche, the report is being unfair to the library the owner prefers. If it is the library, he should know exactly what it is.

## Your starting bet
**It is the harness, not the library: with the right sequence of calls (probe the new path, wait for validation, then migrate; keep sending on the old path meanwhile; respect the peer's connection-id budget) quiche carries a stream across an address change as well as quinn does.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-quiche/round2/).
2. Read quiche 0.30.1's path code in the cargo registry: probe_path, migrate, migrate_source, path events, what happens to in-flight stream data and to congestion state on a new path, the connection-id requirements (active_connection_id_limit, spare ids), and what the server side must do. File and line for each claim.
3. Read how the composed journey drives the address change for quiche and for quinn. Name the exact difference.
4. A minimal reproduction on the injected clock: one stream sending a 137 KB page, address change part way, phone link and capped link, client-initiated. Arms: the journey's sequence as it is; your corrected sequence; quinn doing the same thing as the reference. Measure time from the address change to the page continuing and completing, bytes resent, and whether the old path's congestion state was kept or reset.
5. If your corrected sequence works, put it through the composed journey's address-change step (copy that harness into your folder; do not edit the other Sol's files) and report the same step's result.
6. Also answer for the owner in plain words: with quiche, what must our own code do at an address change that quinn does for us, and what does the tokio wrapper prevent (the fixed local address).

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-quiche/round2/FINDINGS.md: verdict on the bet first, then one small table (arm, time to continue, time to finish, bytes resent), then the exact call sequence that works or the exact reason none does. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
