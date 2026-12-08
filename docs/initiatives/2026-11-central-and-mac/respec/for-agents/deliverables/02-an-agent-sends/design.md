# Delivery 2 · An agent sends: the outbox row becomes one state machine

Written by the Lead, 23 November 2026. Governed by `../../plan.md`. The evidence and the proposal are the builder's step zero, copied beside this file unchanged: `outbox-row-as-it-is-and-proposed-machine.md` (read from main `e95c23b32`; source review only, nothing run).

## What the reading found

- An outbox row has **eight stored states** and the eight suffice. No stored form changes: same nine columns, same tags.
- The row's decisions are made in the **store crate**, inside the transaction that writes the row (`switchboard-machine-core-store/src/outbox_transitions.rs`, `sender_outcome_store.rs`), at several separate write sites. The outbox-and-inbox crate above it drives batches, clocks and the link.
- So the row's state machine belongs in `switchboard-machine-core-store`, the crate that drives it (the owner's rule of 21 November). It is pure: time and checked evidence arrive in the event.
- **Events:** claim, return-not-transmitted, return-unanswered, end-due, ordinary result, late result, sender delivery, prune.
- The once-a-minute flush is a separate, already pure reducer (`outbox_flush.rs`). It is a schedule, not the row. It moves into the driver in change 3; one of its events (`LocalDeadlineChanged`) has tests and no production caller and is deleted.

## Rulings

1. The proposal is accepted as the design: `OutboxRowMachine` on `state-machine-core` in `switchboard-machine-core-store`, with its transition table, the shared checker and generated histories.
2. **Behaviour-preserving.** The three places where today's paths give different answers for the same evidence are NOT fixed inside this move. They are kept exactly, made visible as rows of the table, and listed here as findings for a later decision:
   - a claim proven untouched at the cutoff ends differently depending on which path saw it;
   - an inconclusive live result and an inconclusive recovery read are treated differently;
   - the same proof of acceptance leaves a different stored state and a different 60-day retention start depending on whether the ordinary answer or the sender's notice was processed first.
   **The first of the three is ruled right after change 2, not later (the checker's point, accepted):** it decides whether a sender reads "not sent" or "not confirmed" for a message that provably never left the Mac, which is what the outbox receipt is for. When the machine exists it is one row of the table; the Lead rules it and shows the before and after on the owner's page for this delivery. The other two wait; the third only moves a retention start.
3. Built in the builder's four small changes. **Changes 1 and 2 now** (the store crate: the waiting and claimed edges; then settlement, sender evidence and prune). **Changes 3 and 4 after deliveries 2 and 3 have landed**, because they reorganise files two other builders are editing.
4. No change to the tools' public submit and status shapes.
5. **The send path goes first.** If this refactor and the send builder collide on fixtures or `Cargo.lock`, what the owner watches (an agent sends; status says in outbox, then central's id) lands first and this takes the conflict.

## The send and status tools (pull request 417)

- One port in `collaboration-protocol` that names no frame, link or store type; the adapter inside `switchboard-message-system` does all the mapping.
- **Who is calling:** `AdmittedLocalSession` (in `workspace-ids`), constructed in one place in production, `V0MessageAdmission::admit` in `collaboration-service`. That is true by name, not by the compiler: the constructor is a public function, so any crate could call it. Accepted for this first version (the owner's D29: the place exists). **Delivery 8 must make the constructor unreachable from the tool crates.**
- **Named limit:** the caller reports its own session id; any caller on this Mac can send as any session on this Mac, never as another Mac's.
- The words are in one module. "Accepted by central" is never shown as "seen". The claimed-for-sending state reads "Being sent to central. No answer yet.", never "sent", because the row is claimed before any byte is written (the checker's condition).
- Later, not now: the tool vocabulary copies the Supervisor's nine refusals one for one; fold them when a tenth appears or when the owner asks.

## What the owner watches

Nothing new on screen: the send and status tools behave the same. What he can read is one table of every state and transition of a message this Mac is sending, and the code goes through that table. It is on his page for this delivery.
