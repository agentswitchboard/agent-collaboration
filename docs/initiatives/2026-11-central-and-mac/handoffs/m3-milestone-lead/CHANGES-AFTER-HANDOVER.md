# Changes to M3 records and pages after the handover (20:40 ET, 6 Dec 2026)

The design Lead appends here, newest first, every change to an M3 record or page made after the owner released M3. If this file has no entries below, nothing changed.


## 22:07 ET, 6 Dec: the last corrections (reviewer rounds 8 and 9); M3 lines only
- **Session-stream:** R35's kill case reads "the event and the projections it affects are all there or all absent". V25: the stop in M3 is the Router's existing local control, not a new remote command. V28: the reserved cause field may be filled with a made-up value; no M4 persistence. D47's statement says the cut is in the log and search too and is the Lead's decision, not D22's. R32: "every file stays listed" has one exception, the notice item. V19: the stale "waits on D22" note is gone. A22: the single-frame bound is gateway A19's value (one owner each; session-stream A20 owns the waiting list's caps).
- **Reviewer's verdict, twice:** "M3: plan now / M4: plan with named waits". Its M3 planning table is in `tmp/2026-12-06-design-review/sol/round8/REVIEW.md`.
- **Tooling:** Demistify 1.49.1; the check line and the wrapper are in `tmp/2026-12-06-demistify-convert/HOW-TO-REFRESH.md`.
- Everything else in rounds 27 and after is M4 (the status contract, receipts, large bodies). See [DESIGN-CLOSED.md](DESIGN-CLOSED.md).

## 21:45 ET, 6 Dec: your Q3, Q4 and Q5 are in the records; check exit 0
- **Q3 (gateway):** DEL-03's issue `real-socket-link-test-pair-replaces-the-quinn-proof` (id kept) no longer deletes the quinn proof peer: "this deliverable neither extends nor deletes the draft's quinn proof peer, which DEL-02 retires". DEL-02 has a new issue `retire-quinn-proof-peer-at-the-compiled-journey` naming the three observations.
- **Q4 (gateway):** DEL-01 has a new issue `minimal-fixture-page-read-route-for-v10`. DEL-07's issue `gateway-source-interface-gains-a-page-read` (id kept) is retitled "Replace DEL-01's minimal fixture page-read route with the bounded multi-session cache and Router search".
- **Q5 (session-stream):** new agent decision **D47** (the Lead's; the owner can change the numbers) under D22; R32 gains six cases and is governed by D22 and D47; V19 gains the same cases and two wrong builds; DEL-11's issue `sizes-for-cut-text-and-cut-diffs` (id kept) names the bounded-text type and D47's caps.
- Decisions behind these: `tmp/2026-12-06-round26/DECISIONS.md`, Z9 to Z11.

## 21:32 ET, 6 Dec: M3 keeps only seams (independent review, round 7, finding 1); check exit 0
Source: [the review](../../../../../tmp/2026-12-06-design-review/sol/round7/REVIEW.md); the Lead's decisions in `tmp/2026-12-06-round26/DECISIONS.md` (Z1). Its per-slice planning table supersedes round 6's.
- **Session-stream M3 records changed:** R32 (the large-user-message case is gone; three cases remain), R34 and R36 (receipt cases gone; no longer governed by D33), R50 (receipt case gone), R35 (statement ends "saved in the same forced batch as the projections it affects"), M18 (seven kinds of row; no waiting-list index, no blob rows; no longer realizes R78; "a minimum gap between forces is not adopted"), R47 (same 15 ms fix), A12 (M3's measurement: real items from Claude through ACP, Cursor and Antigravity; Codex later, not an M3 condition), R46/R48/A14 (queue clauses marked "from M4").
- **DEL-11 has a fourth open issue:** `reserved-seams-sender-and-request-id` (`sender` on the user body and `request_id` on events, both empty in M3; R50; V28's type cases). V28 was already in DEL-13's checks.
- **Moved to M4 (not yours to build):** new R80 "Receipts are events in the log", R78, R79, the waiting-list index and blob rows (M19), new A27. D46 (a stop when the disk cannot write) is now the owner's open choice and holds only DEL-15 and DEL-16; M3 builds only the gate on new work (R48).
- **What each M3 deliverable waits on, from the check at 21:32:** DEL-11: its four open issues. DEL-12: DEL-11. DEL-13: DEL-11; assumptions A12, A13, A5, A14, A19. DEL-14: DEL-12, DEL-13, mac-cutover DEL-11, sessions DEL-03, approvals DEL-08; assumptions A16, A17, A15, A18, A23.
- **Not on the typed graph yet (the Initiative Lead's, review finding 6):** D43 makes workspace membership and permissions an M3 need; no M2b gate is typed on session-stream DEL-14 or gateway DEL-02.
- **Gateway:** D12 as below. Round 26's gateway changes are M4 (R42, R44, R47, R49, R50, M15, V16, A33 to A36); the helper is finishing; a line follows here if any M3 gateway record moves.

## 20:53 ET, 6 Dec: D12 is now in the gateway records (check exit 0)
- Changed: gateway D12 (owner-decided, the TUI's repository), M2 (the daemon is built there and takes the Router's published session shapes, read-call types and ticket verification at a pinned revision of the Router's repository), M4 (the link wire crate is there), V6 (its simulated-network journey lives in the Router's repository today), DEL-02's daemon issue, DEL-03's wire-crate issue. DEL-02 and DEL-03 no longer list D12; DEL-03 reads "planned".
- Left "to be designed" and yours to plan around: how the daemon is released and installed on the session's Mac from the TUI's repository; where the signing rule for its binaries is stated; bringing the Turmoil simulated network into the TUI's repository.
- The tables in README.md and OPEN-AND-UNVERIFIED.md that say "design-blocked: D12" are the 20:11 snapshot; this file wins.
- Not M3 (for your awareness only): rewind moved to a later milestone by the owner; prompts sent in pieces designed for M4 (gateway R50, R49, M15, V16, A33). No M3 record changed for either.

## 20:46 ET, 6 Dec: gateway D12 decided by the owner: the daemon and link crates live in the TUI's repository
- Affects M3: gateway DEL-03 (the link) and DEL-02 are no longer held by D12. The gateway records helper is recording it now; mechanical wording changes in the gateway records where the code's home is named. Not in commit 3876ba796: it will be in the next commit.

