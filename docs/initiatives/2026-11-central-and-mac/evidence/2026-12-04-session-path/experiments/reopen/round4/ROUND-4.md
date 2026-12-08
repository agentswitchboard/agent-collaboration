# A fourth assignment: the history changed under a device that holds a copy

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if partial.

Round 3 is accepted. I opened the revert reducer and the id generator myself and reran seven cells with two real client processes: basic; clocks 2 s apart (the revert removed both prompts on both screens); ids from the log's order (right row kept); Escape armed on one turn hitting the next; your gesture guard refusing it; Enter after the other device's answer sending the draft; your guard swallowing it. All as you reported. It is on the report as its own section, with your ladder of what a second device may do, for the owner's decision.

## Why this
Tonight's design leans on the device holding a copy of the session and receiving the changes it missed in order. Your round 2 showed that works when the device's rows are still a prefix of the truth, and for a revert. You marked one case unresolved, and it is the common one in long agent sessions: the session is compacted. The agent's history is rewritten into a summary; rows the device holds no longer exist in that form. The same question arises when a device has been away for days and the machine no longer keeps the changes it missed.

## Your starting bet
**A device holding an old copy can be brought to the truth after a compaction, or after a gap too long to replay, without losing the person's place when the rows they were looking at still exist, and with an honest notice when they do not; and it never shows a mixture of old and new history.** Make the best honest case, then try to break it.

## Do (native harness, made-up content)
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round4/).
2. Read the client source for what a compaction looks like to it: the events (start, end, the compaction row), what it does to rows before the compaction point, whether it re-reads, what "summary" rows are, and whether ids before the point survive. File and line. Then the same for a session whose newest page no longer overlaps what the client holds at all.
3. Cases, exact-screen oracle: (a) compaction arrives while the device is live and at the bottom; (b) while it is scrolled into rows that the compaction replaces; (c) while the app is dead, then reopened from the store; (d) the device was away so long that the machine answers "I no longer hold changes back to your position": compare a fresh window with a named hole (which the client cannot show, as the client Sol found), a fresh window with the old rows dropped, and a fresh window with the old rows kept below a visible break put there by our plugin; (e) a second device triggers the compaction while this one is reading.
4. For each: what the store must hold to do it right (an epoch for the history, the position it was cut at, a mapping from old rows to surviving ones if any), what the shim must do in what order, and what the person sees. Show the wrong outcome when the epoch check is removed (old and new rows mixed).
5. The applied position after a compaction: the machine's log keeps counting, but the readable history was rewritten. Say precisely what "applied up to N" means across a compaction, and whether the shared window and the fresh-connection resume (both lean on N) still work unchanged.
6. Lateral: is there a way to keep the pre-compaction history readable on the device (it has the rows already) while the session continues from the summary, and would a person want that? What would the unchanged client need to be told?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round4/FINDINGS.md: verdict on the bet first, then what it changes in the design, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
