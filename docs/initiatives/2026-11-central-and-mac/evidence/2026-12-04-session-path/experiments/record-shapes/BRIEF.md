# A build assignment for the challenger: is a numbered log the right record at all?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if partial, writing each result as it completes. Made-up content only; read no real transcripts.

Round 11 is accepted. I confirmed the facts under it in the raw rows and evidence files and applied 39 corrections, including the decision box (A, B and C now side by side, B a conditional lean). One claim I did not adopt because I could not find its rows: quinn finishing 10 of 12 on a separate composed hard-cut test. If you can point me to the files, add a line at the top of your findings.

## Why this, and why you
Your last section said it: the owner reopened the record ("open to something else") and the night never compared the numbered log with anything. Every test assumed it. You have argued all night that the report reads more settled than it is; this is the largest place where that is true, and you know the evidence better than any other helper. So this time build, do not audit.

## Your starting bet
**A record with no event log (one row per item carrying a version from a per-session counter, deletions kept as markers, and devices asking "what changed since version V") gives every guarantee tonight's tests needed from the numbered log, writes less per change, and restarts more simply.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record-shapes/).
2. State what tonight's tests actually needed from the record, as a short list of guarantees, each with the test that needed it (the crash cases in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/d28 and round3, the two-device cases, the return and reopen cases in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return, the action outcomes). Not what a log happens to give; what was needed.
3. Build four shapes in SQLite in your own folder, same content, same journey:
   - the numbered event log per session (tonight's candidate; the record Sol's store is in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/record-store.ts);
   - versioned rows with no event history (your bet);
   - a saved view plus a short tail of events since it;
   - no Router record at all: the provider's own transcript is the truth and the Router re-reads it (closest to today; say what you had to assume about a provider's transcript, and check today's Router source for what it keeps: crates/codex-router-host/src/collaboration_runtime/ and crates/collaboration-protocol/src/session_observation_contract.rs).
4. The journey, the same for all four: a 2,000-item session with tool results that are updated many times before they finish (one updated 200 times); a device away for 10, 1,000 and 50,000 changes; two devices at different places; the Router killed at five points around a save; a revert of the last 40 items; a compaction; a search; a permission asked and answered; live text in flight at a kill.
5. Measure for each shape: bytes written per change and per finished item; disk after the journey; bytes and time for each returning device to be current; what the device must hold to ask; what a restart does to a device's place (and whether false continuity is possible, with a failing control); whether two devices can end disagreeing; what cannot be expressed at all.
6. The unchanged client consumes events. For the shapes with no event history, say what the shim would have to synthesise for the client, and whether anything the client needs (order of parts, a removal, a revert) is lost. Source lines in vendors/opencode for what it needs.
7. Where your bet breaks, say so plainly; where the log is doing work nothing else does, name that work.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record-shapes/FINDINGS.md: verdict on the bet first, then one table (the four shapes by the guarantees: holds, holds with a condition, fails), then one table of costs, then what each shape makes easy and what it makes impossible, in sentences a non-specialist can read. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
