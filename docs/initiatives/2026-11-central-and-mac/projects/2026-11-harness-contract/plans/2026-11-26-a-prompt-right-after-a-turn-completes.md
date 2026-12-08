# Plan · a prompt sent right after a turn completes is not told "busy"

From the Lead, 26 November 2026. A repair on main, found tonight. Small, caller-visible (fewer false refusals), version 0.1.165.

## What happens today, with the evidence

A caller sees a turn's completion notice and sends the next prompt at once. Sometimes the answer is `-32600 "provider session is busy"`, though the session is idle.

- Seen on two hosted runs tonight (the D48 head `f43c16479`; main at `1d0fd6d2d`), once in about 4,800 local runs, and on the first of sixty samples in the hosted diagnostic run (draft pull request 452, never to be merged).
- The diagnostic line from that hosted run names it exactly. The producer is the operation index's reservation. The session owner is live and idle with no foreground. The admission class is independent. The one blocker is the **previous prompt's own operation**, still in the live index: its record says it may have dispatched, and its custody is held with the host writing and the last lane already written. The owner's own snapshot names that operation's input as the turn it last ended.
- So the turn has ended and its completion has been published, but the operation that ran it has not yet released its terminal write. The next prompt arrives in that gap.
- The record of the investigation and the map of every Busy producer on this path are in `evidence/2026-11-25-reading-and-checks/busy-after-turn-completes-investigation.md`; D48 changed none of the three producers. Why it surfaced more often after D48 is not established; the gap is in the source on both sides of it.

## What the code already does, read by the Lead on main `f67d41847`

`reserve_operation` in `crates/codex-router-host/src/external_provider_supervisor/provider_operation_admission.rs` (lines 173–290) is a loop. Each pass it looks for an earlier operation on the same session whose **dispatch outcome is still pending** (`outcomes.pending_dispatches_for(target)`). If it finds one and the request is not a notice, it does not answer: it waits for the cell's eligibility signal (`subscribe_eligibility`), bounded by the admission deadline (`within_admission`), and goes round again. Otherwise it calls `operations.reserve(...)` (`provider_operation_index.rs:359`), which answers with the blockers at once when any live holder overlaps (`admission_blockers`), and that becomes Busy.

So the design already says "wait for an earlier send on this session to settle". The gap is between two views of "settled": the previous operation's dispatch outcome is no longer pending, so the loop does not wait, but the operation is still a live holder while its terminal write is in custody, so the reservation refuses.

## The change

In `reserve_operation`, for a request that is **not a notice**: when the only in-flight blocker the reservation reports is the operation whose input is the turn the session owner last ended, and the owner is live and idle with no foreground, the loop waits on the same eligibility signal within the same admission deadline and goes round again, exactly as it does for a pending dispatch. Nothing else changes.

- **Still refused at once, as today:** a prompt while another prompt is being dispatched or its turn is running (the owner is not idle, or the blocker is not the last-ended turn's operation); any unknown blocker; a holder on another session of the binding; the notice path; queued delivery.
- **At the deadline:** the existing admission-expired answer, unchanged.
- **The signal:** the release of that operation's custody must already raise the eligibility signal the loop waits on; if it does not, raising it there is part of this change. Say which in the hand-back.
- No new state, table, timer or public shape. The exact predicate (how the blocker is matched to the owner's last-ended turn) is the builder's to settle from the types; it must be an identity match, not "the owner looks idle".

## Proof (the Verifier challenges this before the build)

- **Causal, not by repetition.** Hold the first prompt's terminal write after its turn's completion has been published (the existing terminal-write hold fits, per the investigation); send the next native `turn/start`; it must be pending, not refused; release the hold; it is admitted and its turn starts. The same through the prompt tool.
- **Wrong build:** the wait removed; the same test answers Busy and fails on that assertion.
- **Controls that must still answer Busy at once:** a second prompt while the first is still being dispatched (before its turn starts); a second prompt while the first turn runs; a blocker that is unknown; a held operation that is not the last-ended turn's.
- **The deadline:** the hold never released; the injected clock advanced past the admission deadline; the existing expired answer, and nothing sent.
- The original hosted test and its sixty-sample copy pass on the hosted runners (the diagnostic branch rebased onto the fix, run once, then closed).
- No wall-clock wait in any of it.

## Ending checks

The Host's unit and integration tests for admission, prompts and native skills; Clippy; format; the module-cycle check; under the load cap (4 build jobs, 4 test threads). Version 0.1.165 with the lock file and one release note line.

## Stop and return to the Lead when

- the previous operation's custody release has no single place that can raise the signal;
- the identity match cannot be made without new stored state;
- a control above changes its answer.

## Not in this change

What a success answer guarantees in general (this gap, a restore's answer before its history is published, the Host not noticing an interrupt during start-up) is one question for the owner. This plan closes only the instance that makes main fail.

## The Verifier's challenge before the build, 03:01 EST: accepted whole

The owner's last-ended witness holds a turn, an input, an outcome and a time, and no operation; the live index is keyed by operation and holds no input; the native side generates input ids independently. So the match is **operation to operation**: the owner carries, in memory only, the operation and run it already has in hand when it finishes a turn; nothing is stored. "No new state" in this plan means no new stored state, table or public shape. The predicate is re-read after every wake; it holds only for the direct independent prompt; the decisive control is a second prompt held before its take, with the first as the last-ended witness, which must still answer Busy at once in a state with no pending dispatch. Each caller test asserts the previous prompt is a live custody blocker and that no pending dispatch exists, so the existing wait cannot be what passes it.

**Scope question raised by the builder, 03:04 EST.** The MCP prompt tool does not take independent admission: it is owner-placed with automatic delivery, the reservation ignores in-flight holders for it, and with the earlier holder still in custody an idle automatic prompt can reach the lane mark and be blocked there as an earlier send in flight. "The same through the prompt tool" in the proof above is therefore not yet meaningful. Ruling: build the native repair as planned; observe (not fix) what the real prompt tool answers in the same held window; report before widening. If the tool gives a false refusal or a stuck submission there, it is the same defect on the main route and is repaired too.

## The second site, 03:11 EST: the prompt tool has the same defect, and the repair covers it

Observed by the builder with the same causal hold: the real MCP conversation prompt (default delivery) is admitted and stays pending while the previous operation's terminal write is held; on release it answers Busy at the dispatch stage, citing the previous operation, with nothing sent and no dispatch mark. That is a false refusal on the route most callers use.

Ruling: at the lane-blocker decision for an owner-placed prompt, a blocker that is exactly the operation of the turn the owner last ended (the same identity as above) does not refuse the submission; when its custody is released the decision is taken again against the state that is then true and the prompt goes on to its dispatch. Every other answer at that site is unchanged. No new stored state, public shape or timer. If closing it needs the lane's custody model to change, it becomes its own piece and this pull request ships the native repair alone. Proof: the observation as a test (pending, then dispatched once, success), the wrong build answering Busy, and the controls (a different live blocker, a running turn, the deadline).

## The independent code review at `e43e5b1c1`, 03:40 EST: not ready; two must-fix, two should-fix, one note; all accepted

Report: `evidence/2026-11-25-reading-and-checks/review-prompt-after-turn-completes.md`. Rechecking, lock order, racing callers, replacement, the row phases and the module boundary were read and found sound.

1. **The observation schema export still says 0.1.164** (must fix). The generator stamps the package version and its tests compare bytes; they fail at this head. Refresh the export; no shape change.
2. **The same false Busy by a third path** (must fix). The completion notice can reach the client before the owner's watch shows idle. A native follow-up that samples the old Running watch is classed "refuse while running, foreground A", which exempts A at the reservation; the command is then reduced on the now idle owner and reaches the lane, where A is the last-ended operation but the lane's exception is limited to owner-placed prompts; it settles Dispatch/Busy and native answers busy. The lane's exception covers any prompt whose sole blocker is exactly the last-ended operation, whatever class it was stamped with at sampling. Proof: the initial snapshot gated so the follow-up is classified against Running/A and admitted on Idle, with A's custody held; the present native test waits for the idle snapshot before sending and cannot see this.
3. **Compaction** (the Lead's ruling). A compaction is the same operation kind and admission class as a prompt, so it now waits too, and the predecessor may itself be a compaction. That is right and is made deliberate: the rule is about the turn the owner last ended and the next turn-starting request, prompt or compaction. Names say "turn", not "prompt"; a compaction successor and a compaction predecessor each get a test; the description says so.
4. **One deciding cutoff at the second site** (should fix). The actor arms its dispatch-mark deadline from the outbox's commit time while the storage retry takes its own later clock sample; a release between the two cutoffs can let a late offer save a dispatch time for an input the actor has already expired. The retry uses the actor's deadline. If that cannot be passed without new machinery, prove a stale offer cannot save a mark across that boundary, with the release forced between the two.
5. **Which endings qualify** (the Lead's ruling on the note). Any observed ending qualifies, whatever its stop reason (normal end, refusal, cancelled, unknown, a local cause such as output overflow): the session is idle and the previous operation is only settling. A lost turn does not qualify and answers as before. One control each: an observed non-normal ending waits; a lost turn is refused at once.
6. **Three tests the review found missing:** a different live holder appearing while a prompt already waits (refused); two waiters at one release (one goes, the other answers as the state then requires); the owner or its run replaced while the wait is held (the existing stale answer, nothing sent).

**Hosted result on the first commit (`e43e5b1c1`), 03:59 EST.** The only hosted failures were the two observation-schema tests (review finding 1). The sixty-sample copy of the failing test, run on top of the repair on the hosted runners (pull request 452), passed, with no busy diagnostic line; before the repair it failed on the first sample there. The third path (finding 2) is still to be closed.

## The reviewer's recheck at `c3f542b56`, 04:13 EST: not ready; the five findings closed; one new must-fix

7. **A notice does not take the new wait.** A direct notice is reduced as an ordinary direct turn start and so emits the same dispatch mark; with the class filter gone the lane compares only the predecessor's identity and the blocker count. A notice admitted while the session was idle and paused before its owner command, with a prompt then running and ending in between, would now wait at the lane and could be sent after the release, where before it was refused at once. Nothing is sent twice; it is an unintended change to where a notice is placed, and the plan said the notice path keeps its answers. The lane's wait excludes a request whose class is a notice; the stale-watch class stays included. Control: the notice held after its reservation, the prompt brought to ended-with-custody, no pending dispatch, the notice refused as before with no frame sent.

**The reviewer's third recheck at `801aad070`, 04:22 EST: ready.** The notice finding is closed: the sole-holder exception also requires the requesting operation, as indexed, to be other than a notice. Heads: `e43e5b1c1`, `c3f542b56`, `801aad070`. The merge waits for the Verifier's observation at the last head and the hosted checks, including the sixty-sample copy.

**Merged**, 26 November, 04:48 EST: PR 453 squash-merged as `e4708e9098ec34c32dbfc1fb39f4b7a98ce9f25b`, version 0.1.165. Hosted: 11 checks green; the sixty-sample copy of the failing test passed on the hosted runners on top of the final head (pull request 452, closed unmerged). Nothing released. Left for the owner: what a success answer guarantees in general.
