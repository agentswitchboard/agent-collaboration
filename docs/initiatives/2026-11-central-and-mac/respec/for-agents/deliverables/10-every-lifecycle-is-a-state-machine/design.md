# Delivery 10 · Every lifecycle is a state machine: "who this Mac is"

Written by the Lead, 24 November 2026, 02:12 EST. Governed by `../../plan.md`. The evidence and the proposal are the builder's step zero, copied beside this file unchanged: `who-this-mac-is-as-it-is-and-proposed-machines.md` (source review of main `0cbd66054`; nothing run).

## What the reading found

Four lifetimes, each with its own evidence, none on the library today:

| Lifetime | Stored? | Is it a lifecycle? | Proposed machine and home |
| --- | --- | --- | --- |
| The Mac's enrollment row (Empty, Active, Ended, with a generation) | **yes**, the one `machine_identity` row | yes: Replace and End events | `EnrollmentRowMachine` in `switchboard-machine-enrollment-store`, which drives both writes |
| The machine id | yes | no: created once, two states. A closed type, no machine | none |
| Sign-in on a device, and saving its approval | no, memory only | yes, and they are TWO: a server approval can precede several local save attempts | `DeviceSignInMachine` and `ApprovedEnrollmentSaveMachine` in `switchboard-machine-enrollment` |
| Token renewal, and retirement of an enrollment | only as the row above | yes, two | `RenewalMachine` and `RetirementMachine` in `switchboard-machine-enrollment` |
| The enrollment store's worker (running, exited, reported) | no | yes | `EnrollmentWorkerMachine` in `switchboard-machine-enrollment-store` |
| "A reply was lost before or after the transaction started" | no | no: a one-way two-state fact | none |

No stored form changes in any of them.

## Rulings

1. The proposal is accepted as the design, machine by machine, each in the crate that drives it.
2. **Order, one at a time, each its own small behaviour-preserving change:**
   1. `EnrollmentRowMachine` first: it is the stored truth of who this Mac is.
   2. `DeviceSignInMachine` and `ApprovedEnrollmentSaveMachine`: the owner watches this one. The save earns a machine, and not just a typed enum, for one reason: it carries a hidden state today (`earlier_write_unresolved`) that changes the final answer between "not saved" and "unknown". That flag becomes an explicit known / possibly-committed payload; the two unreachable fallbacks go.
   3. `RetirementMachine` and `RenewalMachine`: retirement is where three places disagree about what proves an ending, so it is where a real fault is most likely.
   4. `EnrollmentWorkerMachine` last (it has the least to gain: one unreachable arm), with the resource handed to the worker by static ownership so the `OwnershipUnconfirmed` arm is removed by construction.
   (Order changed on the checker's advice, 24 November.)
3. **Kept exactly, and made visible as separate events, not harmonised:** the three different standards for proving an ending (initial cleanup accepts any ended reason for the same key; reconciling a submitted write needs key, reason and a generation floor; a direct replay needs key and reason). Whether they should be one is a later decision of the Lead's, shown to the owner.
4. **Not removed in this delivery:** the `mark_unusable` fallback on the port. In the durable Mac adapter it is the same write as `remove`; the two events are made explicit first, and removing the duplicate port is its own decision after every implementation is listed.
5. The scope predicate that is spelled independently at device preflight, worker preparation and the locked write becomes ONE shared predicate, with the early refusal and the locked decision both kept.

## The condition on the row machine (the checker's, accepted)

The enrollment row is a stored format. The change must **prove it writes the same bytes**: for every transition, the row produced through the machine equals what main writes today, column for column and byte for byte for `enrollment_json`, including the Ended row keeping its deployment and the generation arithmetic at the last generation. No migration, no new column, no new reason value.

For now TWO places still check Active to Ended: the machine, and the core store's metadata-only writer. The narrower write API removes the second; it is named in the builder's hand-back.

## Which commit the owner's Macs run

**`da53ebf68`** on both Macs (this Mac by the runbook; Sunclaw's signed build). Neither is rebuilt from a later main that has an enrollment change unless the same local two-Mac journey and the enroll command's tests have passed on that exact commit, and his page says which commit his Macs run. A behaviour-preserving change the night before the first real enrollment is fine on main; it does not go under his watched run unannounced.

## What the owner watches

Nothing new on screen. He can read one table per lifetime, and the page that lists every state machine in the system gains these six.

## The message path's three hand-written lifecycles (ruled 05:49 EST, 24 November)

From the survey (`lifecycle-survey-2026-11-24.md`); the builder's step zero is copied beside this file unchanged: `message-path-lifecycles-step-zero.md` (source reading of main `5835d9a86`; nothing run). Accepted as the design, one small behaviour-preserving change each, in this order:

| | Lifecycle | Ruling |
| --- | --- | --- |
| A | the outbox's claim recovery (Clear, ScanOwed, ParkedForScan, ParkedForReturn), changed by plain assignment beside `OutboxSchedule` since 419: the Lead's miss | its own small machine in the outbox driver; the schedule keeps slot, mark and clock; the pairs with the schedule's states show why one tag cannot carry both |
| B | the stored "seen" result inside a kept message (Owed, Recorded, Rejected) | folded into `DirectHandoffMachine` as one typed observation; the serialised form and SQL writer kept; raw JSON bytes and `updated_at` proven identical for every history |
| C | one inbox receipt frame (Idle, AwaitingAnswer, WaitingForRetry) | its own machine driven by the receipt pump; no stored flight record, no new timestamp |

Every quirk the reading found is preserved by these changes. Four are being read further as possible faults, with no fix until read: confirmations applied to every pending member whatever its individual result code; a clock or connection reset clearing the recovery gate without discharging the debt; a scan that returns Ok with issues counting as success; and an effect (`WakeReceiptPump`) that the reducer emits and nothing consumes (removed in change B if confirmed).
