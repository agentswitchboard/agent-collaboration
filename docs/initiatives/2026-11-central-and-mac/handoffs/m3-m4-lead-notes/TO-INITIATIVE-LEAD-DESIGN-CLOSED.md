# To the Initiative Lead: the M3 and M4 design is closed and handed over (design Lead, 6 Dec 2026, 22:04 ET)

The owner's instruction at 21:03: "After you are fully done you can hand over to the Initiative Lead and the M3 Lead, so we conserve your tokens and do not wake. Take your time." This is that handover. I retire after it; my keep-warm wakes are cancelled.

## State
- **Reviews:** nine independent passes by the same Sol reviewer today; the last say **"M3: plan now / M4: plan with named waits" (rounds 8 and 9, the same line both times)**. Reports: `tmp/2026-12-06-design-review/sol/round7`, `round8`, `round9/REVIEW.md`. Gemini's closing page check: `tmp/2026-12-06-gemini-verify/PAGES-RECHECK-7.md` (applied). **Your review of the design has not happened**; the owner asked for it before development of M4, and M3 was released by him at 20:40.
- **Commits (local, unsigned, not pushed):** `37dc6d1e0`, `3876ba796`, and the commit that follows `3876ba796` on `design/central-and-mac` ("docs(design): close the M3 and M4 design", made at about 22:22 ET on 6 Dec; `git log -3` shows its id) (tonight's rounds; only my two project folders and my three handoff folders). **Your initiative-level files from the 1.49.1 cutover are uncommitted in the worktree and are yours to commit.** The first commit's history holds a credential reference in two other Leads' handoff notes (stopped tracking in the second commit); the owner decides whether to rewrite before any push.
- **M3:** owned by the M3 Milestone Lead (`518b952e-98d8-4315-a58c-a22841f9525e`). Package: `handoffs/m3-milestone-lead/` (start at DESIGN-CLOSED.md).
- **M4:** no Lead appointed; yours to appoint. Package: `handoffs/m4-milestone-lead/`.

## Yours to do (from the reviews)
1. **D43 on the map (reviewer finding 6, still open in round 8).** Workspace membership and permissions apply from day one, so M3's live gate needs M2b: there is no typed gate on session-stream DEL-14 or gateway DEL-02, and the milestone picture shows M2b feeding M5e, not M3. Sessions DEL-22 and DEL-23 and mac-cutover DEL-11 and DEL-15 need adopted contracts and typed records.
2. **Typed cross-project edges that exist only as assumptions:** gateway DEL-05 → sessions DEL-23 and mac-cutover DEL-16 (held by gateway A25, A27); gateway DEL-11 → approvals DEL-16 (A26); gateway DEL-02 → sessions DEL-22/23, approvals DEL-16 (A24 to A26).
3. **`milestones.html` is stale for M4 in four places** (seen at 21:52): "exactly-once" receipts (the records say at most once, session-stream R60 and R62); session-stream DEL-15 to DEL-17 and gateway DEL-05 to DEL-06 listed as later (DEL-15, DEL-16 and gateway DEL-05 are M4 core); "rename/delete/fork/undo" reserved in gateway DEL-12 (fork and rename are M4 under session-stream D42; rewind later under gateway D28, no milestone named by him); staffing says a Claude Opus Lead (his 20:10 words: Lead Neon, Opus implementers, Sol verifiers, Sol or Neon reviewers).
4. **What the M3 Lead asked the owner through me and he did not answer before sleeping:** merge the design branch into `session-m3` locally; local commits on `session-m3`; the yes on approvals DEL-16's home; the branch base in the TUI's repository (three stacked draft PRs, tip `origin/phase-2b/fixture-transport`, or a new branch from `main`).

## Waiting on the owner (his morning list; I am leaving the same list in chat)
- Gateway **D22 to D27**: which TUI command families join M4 (`projects/2026-11-daemon-gateway-tui/m4-tui-commands.html`).
- Session-stream **D46**: a stop when the disk cannot write (`projects/2026-11-session-stream/m4-driving.html#yours-disk-stop`). It was mine; the reviewer was right that it is his.
- His **yes on five proposed homes** (`projects/2026-11-session-stream/m3-m4-deliverables.html#yours-homes`).
- Decided without him, his to overrule: **D47** (cuts for oversized text and metadata, in the log too); the proposal for what fits a large prompt (gateway R50), which he has not reviewed; D39, D36, D21.
- Item 4 above; the history rewrite; stray `node_modules/`, `undefined/` and a `.bun-build` file in the worktree root (not mine to delete).

## Not done, said plainly
Nothing ran on the product or on two Macs. Twenty-nine pictures on the pages scroll sideways on a phone. The standard specification pages place rules only to session-stream R40 and gateway R19, so newer rules are named, not linked. `tmp/` holds all evidence and is not committed.
