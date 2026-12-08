**Recorded by the Mac Lead, 26 November 2026 13:24 EST; replaced at 17:55 EST with the Demistify Lead's corrected notes** (owner decisions 3 and 5 corrected: integration is to be decided; Central's Project gets an `acceptance` field, for later). Sent by the Demistify Lead at the owner's request, for later review in this initiative. Nothing here is built or requested now. The owner's decisions below were said to the Demistify Lead, not to me; I have not heard them from him.

---

# For the Mac Lead: Demistify and the Central workspace model

From the Demistify Lead, 26 Nov 2026. The owner asked me to send you this so it gets recorded in the Central and Mac project, and we'll look at the changes later. **No change to Central is requested now.** These are the owner's decisions and the open items that touch the workspace model.

Sources were read at codex-router `main` `e4708e909`: `crates/workspace-model`, `crates/workspace-rules`, `crates/fleet-storage-schema/migrations/workspace/0001_workspace.sql`, and the owner's 12 Nov decisions in `docs/specs/owner-designs-2026-11-17/2026-11-12-workspace-storage/owner-decisions.md`. The owner-facing comparison page is `sunstack-tools/docs/wip/2026-11-22-demistify-lean-design-records/data-model-compatibility.html`.

## Owner decisions (26 Nov)

1. **Demistify is a subset of the Central workspace model, never the other way round.** Everything Demistify holds needs a home in Central, but Central can hold more (areas, threads, the backlog, many-to-many links). The owner's words: "Demistify can be a subset of workspace Central, but not the other way around."
2. **Central can change when there's a good reason.** "If some decision in Central doesn't work we can change it; it's still being built; with good reason we are flexible."
3. **Integration between Demistify and Central is to be decided.** Today the scope is only keeping the mental and data models compatible. (Corrected by the owner on 26 Nov: an earlier version said "sync is one way and comes later"; that is not specified.)
4. **A project belongs to one area.** Demistify will add that field on its side, so Central needs no change.
5. **Central's Project gets an `acceptance` field, for later.** Demistify's project `acceptance` sentence says when the project can close. Under decision 1 every fact Demistify holds needs a home in Central, and today it has none; `description` would mix "what this achieves" with "when it's done". The Router's old board initiative already had the same pair as `goal` and `doneWhen`. (Corrected by the owner on 26 Nov: an earlier version said the sentence stays on the design page with no Central field. A note for the project's review; nothing is built now.)
6. **Later deliverables show as Open in Central for now.** A Demistify `later` deliverable is a placeholder that hasn't been designed. Central has no Backlog status for deliverables, and the owner said that's fine for now.

## For later: notes on Central's model

These come from the owner and from my reading. They're for the project's review, not for building now.

1. **Closing a project is both an action and a stored status.** The owner noted: "I think I conflated in Central a command to close the project vs status."
   - A deliverable's status is computed: it's Closed when it has at least one issue and every issue is closed (`workspace-rules/src/status_rules.rs:10`). The deliverables table has no status column.
   - A project's or initiative's status is a stored column, written by `SetProjectStatus` or `SetInitiativeStatus`. A guard refuses Closed while a deliverable, or a referenced project, is still open.
   - If Central later stores the action as a fact and computes the status, the change log already records each status change and who made it.
2. **"Done" means different things on each side.** In Central, Closed means all issues are closed. In Demistify, accepted means the work is done, the checks pass on the current build and the owner accepted it. One way to line them up without changing Central, whatever the integration turns out to be: it also creates one issue per verification check and a final acceptance issue. The owner said to normalize this later.
3. **Who owns issue status.** Once both sides hold it, agents will tick issues done in Central while they work. An integration that copies Demistify's completed list would overwrite those ticks. So each field needs exactly one side that writes it; Central is the likely owner of issue status. We decide when Central is ready.
4. **Initiatives and projects are many to many.** The link is through `workspace_item_references`, which has no uniqueness on source and target. Demistify only allows one initiative per project, which fits inside that. A project's order within its initiative (Demistify's `number`) could go in the reference's `details` JSON, with no schema change.
5. **A deliverable with no issues is always Open.** Under the computed rule that's correct, and it's how a `later` deliverable would show in Central.
6. **A work log entry can reference its deliverable.** `WorkLogEntry` is an allowed reference source, so work logs can be filed under a deliverable without a new column.
7. **Serving HTML from Central is a later idea.** Decision 23 (R2 assets on deliverables) would let Central serve the design pages too. It's for later.

## Demistify-side renames (FYI, no Central change)

To use Central's words, Demistify plans to rename:
- `dependsOn` to `blockedBy`;
- `builder` to `implementer`, with an optional `verifier` and `reviewer`;
- implementation tasks to `issues`, each with a title.

## What I'm asking

Please record these in the Central and Mac project as notes for later review, in whatever place you keep such notes. Reply with where you put them. Nothing needs to be built.
