# Review brief · the session stream, all four documents

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 15:36 EST.

You are the independent reviewer of a design set. You wrote none of it. Read-only: no product code, no design file, no Router is touched. One full report of everything wrong on substance; no second round is planned, so do not hold anything back for it.

## What to read

The set, in this order, in `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/`:

1. `index.html`: what it is, the three open owner choices, the Lead's own rulings, the assumptions, the deliverables.
2. `requirements.html`, `specification.html`, `program-design.html`, `verification.html`.
3. The typed records behind them: `design.ts` (needs U1–U10, rules R1–R20, realizations M1–M11, checks V1–V10), `design-decisions.ts` (D1–D10), `design-assumptions.ts` (A1–A9), `design-delivery.ts` and `deliverables/`.

What it stands on:

- The owner's needs as he dictated them: `../2026-11-sessions/session-persistence-requirements.html`.
- The three pages the owner and the Lead worked through on 26 November: `../2026-11-sessions/session-storage-layouts.html`, `session-log-record.html`, `session-data-forms.html`.
- The owner's standing rules, typed at the initiative: `../../initiative-decisions.ts`, D61 to D68 (declared state machines; verified on the real app; no machinery before the basic path; types first; closed unions and typed errors; the Host holds no logic; briefs name crates and seams; process, services, crates), D6 (clean start), D51 (one common system), D59 (payloads cross as type parameters).
- The code at product main `0029bdf5b6d152e495905376056bffca510e6292`. Read it with `git show` or `git grep` at that commit from your worktree.

## The question

Can a builder take this set and build the three core deliverables without inventing product meaning, an owner, an interface, a state or a failure rule; and can the owner read it and know what will be built and what he is being asked?

## What to check, at least

1. **Every code claim on the program design page.** The table "Where each step is" names eight places with file and line. Open each. Say for each whether the line holds what the page says. Then read what the page says it did not read (where the ACP harness makes the event; the prompt's path out; Codex's reader) and say whether assumptions A2, A3 and A9 are true, false or still open, with the lines.
2. **The harness hand-over (D5, M2).** The page changes one associated type and says the contract crate is not edited and the state machine is untouched. Find every place that names `SessionEvent` through `LifecycleFact`, `SessionLifecycleFact`, `OwnerEvent::Stream`, `OwnerEvent::Replay` and the publication facts, and say whether that claim survives. Name what else must change.
3. **Order and "saved before shown" (R2, R8, R9, D6).** Walk one turn through the proposed path and try to break it: a batch refused when the inbox is full, a write that fails, a kill between append and "applied", a client that attaches during an append, a load while a follow is open. For each say what a client sees and whether a rule covers it.
4. **Numbers.** A record gets a number only when saved, and a hole record follows a failure. Is there any order of events in which a client holds a number that the log does not hold, or two records get one number?
5. **The decoder (D6, M9, R18).** Today's reshaping keeps state per session (items, the text so far). Can it be a function of records that starts at any turn's first record? Name what state crosses a turn. Item ids "the agent's, or `r` plus the number of the item's first record": does that give the same id live and later, and what happens to ids the session machine itself uses today for approvals and tool ownership?
6. **Loading (R12, M7).** Dropping the agent's replay when a log exists: what does the session machine use the replay for today besides filling memory? Does anything break?
7. **What is taken away.** The in-memory history is removed. List every reader of it at main (`SessionEventHub` implementers and callers) and say what each needs that page, follow and list do not give.
8. **Scope and machinery.** Against the owner's rule D63: is anything here not needed to write the log, show the newest page and keep watching? Is anything missing that the basic path needs?
9. **The specification as a contract.** For each of R1 to R20: is it observable from outside, singular, and would two builders build the same thing? Is any noun undefined? Is any failure outcome missing?
10. **The verification plan.** For each of V1 to V10: would the named wrong build really fail it; is the reference something other than the Router's own output; does a check claim more than its target can show?
11. **The typed records against the pages.** Any rule, realization or check whose text on a page says something its record does not; any deliverable whose scope does not match its description on `index.html`.
12. **The reader.** The owner has said of earlier pages: undefined words, missing pictures, "I don't see data flow and details of what happens in each step", coined terms. Name every word a reader without this session would not know, every section with no picture that needs one, every place two pages disagree. The Lead may not use the word "door" for an interface.
13. **The three open choices (D2, D3, D4).** Is each a real choice with honest costs? Is an option missing? Does the design hold if the owner picks an option the Lead did not recommend, and where would it change?

## What you return

One file, `tmp/2026-11-26-session-stream-design-review/review.md` in your worktree, findings numbered, each with: what is wrong, where (page and anchor, or file and line), the evidence, and what would make it right. Order by how much it would change the design. End with what you did not read. Then one message to the Lead: `READY` or `NOT READY`, the file's path, and the count of findings.
