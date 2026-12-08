# A turn is not over until it is recorded: the "provider session is busy" race

Written by the Lead, 24 November 2026, 03:05 EST. Part of delivery 10. The evidence is the builder's investigation, copied beside this file unchanged: `session-turn-busy-race-investigation.md` (source review of main `06a8c8115`; the hosted failure is real, the interleaving is source-confirmed and has not yet been forced in a local run).

## The fault

A Router test failed twice in the hosted checks on 23 and 24 November and passed on rerun. It was read instead of rerun. It is a fault in the product:

1. When the agent program ends a turn, the session's turn state machine goes from Running to Idle and publishes "turn ended" **before** the write that records the turn has finished.
2. The Router forwards `turn/completed` to the client.
3. A client that starts its next turn at once is refused `provider session is busy`, because a second holder outside the state machine (the Router's index of operations in flight) still counts the previous operation as in flight.

So "is this session busy" has **two owners**: the turn's state machine, which says Idle, and the operation index, which says busy. The owner's rule is one owner per truth. The same early order exists for an interrupted turn and a failed turn; a close publishes before its write too, though the close command's own reply already waits.

## The ruling: fix A, an explicit Settling state

`Running or Cancelling -> the provider's outcome observed -> Settling(turn, operation) -> the record is settled and admission is clear -> Idle + "turn ended"`

- `Settling` is a real state in the turn's state machine, with the exact turn and operation. In it the ended turn can no longer be steered or cancelled, and a new prompt is held by the session's own owner, not refused by a second holder.
- "Turn ended" is published when the machine reaches Idle. `turn/completed` therefore means what a client takes it to mean: the next turn may start.
- The operation index stops issuing its own busy verdict for the session's own just-ended prompt. It supplies evidence (who still holds the write, whether the outcome is uncertain) to the session's owner as an event. Its unrelated fences, across a binding and for durable uncertainty, stay.
- The three endings are separate rows, kept as the builder lists them: saved; the provider's effect confirmed but the save failed (the existing rule in the test `a_settlement_that_fails_to_save_answers_its_outcome_and_durable_stage` stands: one send, the answer says what was durably recorded); and an unknown provider or storage outcome (never eligible for an automatic replay; a remaining fence is shown to the next start as a typed reason, not as a passing "busy").

**Why not fix B** (publish at once and make the next start wait): it keeps two owners of "busy" unless the decision is also moved into the session's owner, and it makes the next caller pay with its own time budget for a write it cannot see.

**Cost of A:** a client sees `turn/completed` after the turn's record is written, later by one local write. Fifteen to twenty files including tests.

## The exits from Settling (the checker's condition, accepted: without these the design could freeze a session)

The bound in the investigation is on the terminal write's REPLY. The evidence that admission is clear comes from two other parties (the store lane releasing its writer, the Router releasing its custody), and nothing bounded them. A stuck writer, a release never sent, or a dead owner task would leave the session Settling for ever: `turn/completed` never published, a client waiting on a turn that ended. Today's fault refuses one request; that one would freeze a session. So these are explicit rows, with the clock injected:

| In Settling | Event | Next state and what the client is told |
| --- | --- | --- |
| | the record is settled and admission is clear | Idle; "turn ended" with the provider's observed status |
| | **SettleDeadlineReached** (a bound the session's owner arms on the injected clock when it enters Settling; the builder proposes the value from the existing terminal-write budget and names it) | Idle; "turn ended" with the provider's observed status; the unsettled record stays as the typed fence the next start is shown. This is the time-out interface of the "unknown" ending |
| | Close, or the generation is retired | which wins and what is published is a row, decided from how Running handles the same event today |
| | the owner task ends | what the client is told is a row, the same answer a lost Running turn gets today |
| | cancel or steer for the ended turn | at the owner: refused as stale, as a row, not left to a catch-all. **As built (corrected 05:19 EST 24 November):** from the control surface a steer never reaches that row; it is held with every other start for the one local write and is then answered "no active turn", which is true |

## Rulings after the build was read (24 November, 05:07 to 05:19 EST; the checker's check 19 and one independent review)

1. **The settle deadline is the only timed exit, and both budgets stay ten seconds.** The terminal write's own deadline answers "unknown" about the write; while the writer still holds custody that answer does NOT end Settling. I first ruled the settle deadline strictly later and withdrew it: at twenty seconds the answer is still "not known" and a person has waited twice as long. Tests force every order of the two deadlines and of uncertain evidence at the same instant and assert the same client-visible result.
2. **A named limit: a fence that nothing lifts.** Only the exact matching "clear" receipt lifts a fence. Close and reopen reuses the owner and does not. If the write of a turn's record never answers and its writer never lets go, that session takes no further turn until the Router restarts. The fence applies only to that session; a stall that holds the shared store itself can block other sessions too, and that is the store's failure, not this fence. No mechanism forces a fence open: that would be new machinery and it is the owner's to ask for. The refusal says: "The last turn on this session ended, but the Router could not confirm it was recorded. This session takes no new turn until that is confirmed; start a new session to continue."
3. **The exit must be unconditional (the review's F1, confirmed in `session_owner_task.rs`).** The owner task pops an alarm before reducing its deadline event and drops a refused reduction. The transitions that end Settling ran two more steps afterwards (continue a close, drive the queue line); a refusal in either rolled back the end of Settling with the alarm already gone. No input that triggers it was found. Ruled: the end of Settling commits and publishes in its own transition, and the two steps run as ONE internal follow-up event in the same pass, so no caller command can come between and a refusal of the follow-up cannot undo the end.
4. **The old edge that publishes at once has one caller**, an ending nobody observed (the prompt was taken and never reached the wire). It publishes nothing to a client. Named limit: after a close deadline or a lost run, a reopened session's next start can be refused busy until the abandoned operation's write ends.
5. **A public contract addition, for the owner:** the new failure kind `PreviousTurnSettlementUnresolved` first reused the failure's `operation_id` for the PREVIOUS turn's operation, where every other kind uses it for the request that failed. Ruled: `operation_id` keeps one meaning, and the previous operation is carried in its own field, `previous_operation_id`, set only for that kind. It is its own commit.
6. **Declined:** answering "none" where the operation index has no entry (it reads as clear today). An entry is evicted only after custody is released and a result is published, so "clear" is right; "none" could leave a fence nothing clears.

7. **A refused settle deadline ends the owner (the checker's residual, check 21; ruled 05:47 EST).** The deadline's own reduction still has three steps that could refuse (the witness, the cell move, the entry effects), and a refused reduction is dropped with the alarm popped. The builder's source check says none is reachable for a current deadline. Ruled anyway, and not as a re-arm (a deterministic reducer refuses the same state again): when the reduction of the settle deadline is refused and the machine still reports it pending, the owner task ends with a typed error. That is this design's existing exit "the owner task ends": held callers get the dead-owner answer and recovery replaces the owner. The diagnostic hook is required, with no default body.
8. **A fault on main that this exit inherits, named and not fixed here.** If a session's owner task dies while a turn is running or settling, a client subscribed to that session is not told the turn is over; it learns the session is not loaded on the next event. So the row above, "the owner task ends: the same answer a lost Running turn gets today", is true, and today's answer to a passive subscriber is nothing. No test pins it. A step zero follows (`TURN-LOST-STEP-ZERO`): what each face tells a client, what an upstream client does on "not loaded" mid-turn, and one proposal with its types; it changes a public signal, so it goes to the owner before any build.

## A public signal changes its meaning (decided, shown to the owner)

`turn/completed` is forwarded to native clients. After this change it arrives one local write later and means "the next turn may start". That is the better meaning, and it is a change in what a public signal promises. Cost: one local write of delay on every turn's completion.

## Order with open pull request 329

Pull request 329 ("Sessions: correct the four defects #291 merged with", last updated 21 November) changes the same files: `provider_admission_policy.rs`, `provider_operation_admission.rs`, `provider_operation_index.rs`, `provider_operation_finish.rs`. The builder's step zero says, for each of its four defects, whether it is still present on main, and whether this change builds on 329, replaces it, or needs it landed first. Decided before any code, not at merge.

## When

Built now on a branch. **Not merged before the owner has watched the first message**: it changes the session owner, the part of the Router his run ends in, and it stays out of the pinned build.

## Proof required

- The race is first **forced locally**: a test holds the terminal write, observes that `turn/completed` is not yet published, and that a start sent in that window is held, then admitted, never refused. Shown failing on main.
- The turn machine's table gains its rows with the shared checker and generated histories; interrupted, failed and closed are covered by the same rows.
- The existing save-failure and uncertainty tests pass unchanged in meaning.
- The flaky test passes 100 repetitions.
- **The terminal write is held for ever in the fixture and `turn/completed` still arrives at the deadline, with the fence visible to the next start.**
- A close, a retired generation and a dead owner task while Settling each have a test.

## Not in the owner's watched run

Both Macs run `da53ebf68`. This change is not in that build.
