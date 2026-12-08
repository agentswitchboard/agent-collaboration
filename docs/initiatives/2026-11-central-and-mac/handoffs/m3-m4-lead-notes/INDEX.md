# M3 and M4 design Lead: notes (ordered; read top to bottom)

Kept at the owner's request (5 Dec 2026: "keep a good note that's ordered, like your memories; the top rows are your main priorities for this project"). One line per note, most important first. After any compaction: read this file, then `owner-words.md`, then the plan page. Last ordered 11:52 ET 5 Dec 2026.

## State at 11:52 ET 5 Dec, after the restart (read this first)

1. **Round 10 is finished, checked, and told to the owner** (`tmp/2026-12-04-experiments/sol-holdback/round10/LEAD-CHECK.md`). Stock wrapper on a Mac: bursts, and it costs on a bad link (3 of 5 finished, 18 queue refusals). Our own timed loop: no bursts, too slow (0 of 5 finished). quinn reference 5 of 5. Neither is good enough yet.
2. **Why the loop was slow, read in source, not tested**: quiche never makes up for a late send (`quiche/src/recovery/gcongestion/pacer.rs:187-188`). On the explainer page.
3. **Round 11 was SENT at 13:17 ET 5 Dec** to the hold-back Sol (codex-local `01a24443-227c-72a3-83b0-514cad453625`): `tmp/2026-12-04-experiments/sol-holdback/ROUND-11.md` (a loop that aims early; the spare Mac as the quiet comparison). Owes `sol-holdback/round11/FINDINGS.md`. UNVERIFIED. The Lead's predictions are items 14 to 16 in `tmp/2026-12-05-partner/predictions-lead-round2.md`. The Router Host is up again since about 13:16. Keep-warm ticks are set every 55 minutes until 20:36 (session-only).
4. The docs server on 8791 was restarted by the Lead. The explainer page (`projects/2026-11-daemon-gateway-tui/quiche-explained.html`) passes check and nudges and all 8 drawings were looked at after the last change. **Render with a fresh browser profile and a `?v=` query: a reused profile served a stale copy.** Script: `tmp/2026-12-05-lead-kept/render/cdp.mjs`.
5. Nothing is running on Fly. `fly` is signed in. Not yet run there: tokio-quiche itself with its pacing setting on.
6. Next for the owner, one at a time, after round 11: our own driver for a Mac daemon against the stock wrapper unpaced, with the split by who sends; then the two boundary homes (a request's receipt; the meaning of a watch cut).
7. Rules that arrived on 5 Dec and stay: sign every Rust binary before running it; no fork of quiche, tokio-quiche or anything like them, public interfaces only; sunclaw is always available; Linux means Fly microVMs (personal org); `open` means the default app.

**The to-do list is `TODO.md` in this folder. Keep it current; he asked for it (5 Dec).**

## Priorities, in order

**THE GOAL, in his words (13:46 ET 5 Dec), which outranks everything below:** "I'm telling you this is experimental; all my decisions before are something we can discuss and advocate. And I want to know how the transport system will work for an efficient TUI and a remotely distributed one-to-many daemon to gateway with clients. You know Central's role already."
- So the thing to bring him is **how the transport works**, for two aims: an efficient TUI, and the distributed shape (one daemon serving many gateways and their clients; a gateway reaching many machines). Central's role is known and is not the question.
- His earlier decisions (quiche through tokio-quiche, BBR v2, no fork, the store model, two projects) are **experimental: open to discussion and advocacy with evidence**, not "do not reopen". Where the data argues against one, say so and argue it. The notes and briefs that say "do not reopen" are superseded by this.
- It still reaches him only after the partner Sol has attacked it (priority 0).


0. **Nothing design-shaped reaches him until the partner Sol has attacked it and the Lead has checked the result** (his words, 13:41 ET 5 Dec: "I literally keep asking you not to make slop; validate stuff with Sol before you come to me"). Pictures go on an HTML page and sit on the real system: the client's path, the topology, the session's structure. → `working-with-the-owner.md`
1. **Answer what he asked, from data you have opened.** Yes or no first, then part by part; say "not read" or "never tested" plainly. No side work while he waits. → `working-with-the-owner.md`
2. **Plan from his direction, in his words.** The store (committed path, hot path, text so far every X), the link (our heuristics, quiche through tokio-quiche, its priorities changing with focus, BBR v2), **no fork of quiche, tokio-quiche or any library like them; public interfaces only** (5 Dec), one-way flow with the Router the only writer, the shim close to OpenCode, the store as a pipeline with zstd. → `owner-words.md`
3. **Two projects, decided by him on 5 Dec: Session and Gateway** (the link with the daemon as its machine end, the session's copy on the device, and the OpenCode shim as its own boundary inside Gateway). M3 is the TUI MVP on the ACP agents; hardening is for later milestones; the design is still done whole. Next: a full design in each project. → `owner-words.md`, `open-items.md`
4. **Every statement in the plan carries its evidence or the word "untested".** Sols test; the Lead reruns before repeating a result; predictions are written first. Any Rust binary run on this Mac is signed first (his rule, 5 Dec). → `what-the-data-says.md`, `helpers.md`
5. **Keep the plan and old research apart.** → `where-things-are.md`
6. **Pictures first, plain English, one decision at a time, drawn.**
7. **Keep these notes current and ordered.** Move a line up when it matters more; delete what stops being true.

## Notes

- [The owner's words](owner-words.md) — the frame, what he fixed, his store model, his direction for the link; dated quotes
- [Working with the owner](working-with-the-owner.md) — the rules, how Leads failed him, what the Lead said on 5 Dec that tests corrected
- [What the data says](what-the-data-says.md) — does the data match his direction; what was tested and rerun; what was never run
- [Open items](open-items.md) — what is open with him and what waits on him
- [Where things are](where-things-are.md) — the plan page, the research record, the investigation, evidence folders, references
- [Helpers](helpers.md) — each Sol, each round's verified result, what is running
- [Reading state](reading-state.md) — what the current Lead has opened and what it has not
