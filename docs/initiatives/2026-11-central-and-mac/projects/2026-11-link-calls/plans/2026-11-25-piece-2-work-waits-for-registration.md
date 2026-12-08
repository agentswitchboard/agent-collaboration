# Link project · piece 2 · Nothing but housekeeping is written before this run is registered

Plan by the Lead, 25 November 2026. **Second version, reviewed READY TO COMMISSION on its second read (the first said NOT READY on four points, `link-piece-2-plan-review.md` in the evidence folder; all four accepted, see the last section). Commissioned 25 November 2026.** Pinned to product main `ca31f9ca504cff6d0b4a223ff34f6481ae759f53` (link piece 1 and the session fix are on it). Line numbers are main's at that commit.

## Governing sources (read these; they win over this plan where they differ)

- Design: `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-link-calls/{specification,program-design,verification}.html`. Rules built here: **R1** (until connected, the Mac writes only four things of the contract; work asked before then is refused at once with the link's state; a call from central before then is not answered and the connection is closed) and **R15** (messages central sends before then are received and kept; nothing is written back about them until connected; waiting outgoing messages keep waiting; a refused or timed-out registration loses none of them and decides nothing locally). Program design section `#gates`.
- The evidence this plan is written from: `.../evidence/2026-11-25-reading-and-checks/link-piece-2-writers.md`. Its table 1 is every place the Mac writes to the link (W1 to W13); its table 2 is every reader of the two signals; its table 3 is what no test covers today. **Table 3 is the checklist this piece is accepted against.**
- Piece 1's plan and code (pull request 442, merged as `b11893e8f`): the registered signal exists and nothing in production reads it yet.
- Repository rules: `AGENTS.md` at the worktree root. Read it whole.

## What this piece is, in one paragraph

Piece 1 made the Router register its run and publish a "registered" signal beside the older "admitted" one. Custody (the part that sends and receives messages) still decides everything from "admitted", so today a message, a receipt, a status question or an immediate request can be written after the welcome and before central has acknowledged the run. After this piece, **permission to start or hand over work is read from "registered"**, and a call from central that arrives before then closes the connection with no reply. Receiving and keeping what central sends is unchanged: it still starts at admission.

Read by the Lead in the code: every one of custody's work frames passes one function, `LinkLaneHandle::handoff` (`crates/switchboard-central-link/src/link_lane.rs:212`), which checks the admitted signal for that exact connection (`:205-210`); the registered signal is exposed beside it (`:264`) and has no production reader.

## Assignment

- **Task guidance:** Designed Outcome. **Span:** Cross-domain (`switchboard-central-link`, `switchboard-message-custody`, `central-link-client` for one refusal cause, `switchboard-message-system` for the mapping of that cause only, their tests and fixtures).
- **Worktree and branch (Implementer writes here, nowhere else):** `/Users/shravansunder/code/projects/codex-router.feat-link-work-waits-for-registration`, branch `feat/link-work-waits-for-registration`, at main `ca31f9ca5`.
- **Pair:** Implementer and Verifier addresses are in `2026-11-25-piece-2-pair.md` beside this plan. They talk to each other directly for reproductions, repairs and rechecks. Blockers and design contradictions come to the Lead: claude-local session `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`.
- **Not in this piece:** typed calls to central other than registration (piece 3); handlers for calls from central (piece 4); central's code; any wire format; any stored data; the run gate or the registration exchange of piece 1; the outbox's minute-window rules; a release.

## Grants and limits

- Allowed: edit files in the worktree; `cargo check -p <crate>`, `cargo test -p <crate> <test>`, `cargo nextest run -p <crate>`, `cargo clippy -p <crate> --all-targets -- -D warnings`, `cargo fmt`; the architecture check as `AGENTS.md` says; commit on the branch with `--no-gpg-sign` (never `--no-verify`, never `--amend`); push the branch; open a **draft** pull request against `main`. This Mac needs `CC=/usr/bin/clang CXX=/usr/bin/clang++` for local builds.
- Not allowed: merging; pushing to `main`; force flags; `reset --hard`; deleting branches; stopping, starting or replacing any Router; anything under `$HOME/.codex*` or `$HOME/.codex-router*`; any sign-in as a person; staging or production; printing secrets. The repository is **public**: no secret, account id, machine id, real hostname or home path in code, tests, commit messages or the pull request.

## The rule that decides each reader

Each place that reads the admitted signal today is asking one of two questions. The piece gives each its own answer:

- **"May work be started or handed over on this connection?"** is answered by **registered**, for this exact connection.
- **"Which connection is this, what is its clock anchor, and may I receive and keep?"** is answered by **admitted**, as today.

The registered value wraps the same admitted connection and its anchor, so a reader that moves to registered loses nothing it reads today.

| Reader (evidence table 2) | Question | Reads after this piece |
| --- | --- | --- |
| `LinkLaneHandle::handoff` (`link_lane.rs:212`): the last fence for W5 to W9 | may work be handed over | **registered**. Not registered: untouched, with a cause that says so |
| `prepare_submission`, immediate branch (W9) | may work start | **registered**. Otherwise "central unavailable", at once, no frame, nothing queued |
| `prepare_request_status`, remote miss (W7) | may work start | **registered**. Local status still answers |
| `refresh_flush_wake`, first half: fencing an old drain and recording or rebasing the new welcome's clock anchor | which connection, what anchor | **admitted**, unchanged, and still done at every admission, whether or not that connection ever registers |
| `refresh_flush_wake`, second half, and `prepare_write_turn` with its re-read after the claim (W5) | may work start | **registered**. The outbox keeps items locally; no claim is taken and no minute is armed before then |
| `prepare_recovery_turn` (W8) | may work start | **registered**. Local scanning, returning and expiring of claims go on without it |
| `next_receipt_minute`, `prepare_receipt_turn`, and the second receipt read in `run_custody` at the due wake (W6) | may work start | **registered** for the exact attempt whose clock value is used; the mark is not consumed before then. Decisions and owed Seen rows are kept and owed |
| `run_custody`'s long-lived subscription | when to look again | **both**: it wakes on a change of either signal, so a registration that succeeds after admission wakes it |
| `prepare_submission`, local outbox branch | clock anchor for the advertised mark | **admitted**, unchanged |
| `settle_write_turn`, `observe_taken_event`'s fault branch, `settle_receipt_turn` | identity for settling what was already handed over | **admitted**, unchanged |
| the offer taker and custody's event readers (`ConnectionAdmitted`, `Deliver`, withdrawal, fault) | receive and keep | **admitted events**, unchanged |
| the socket lane's own state and the registration exchange | drive registration | unchanged |

If a reader in the evidence's table 2 is not in this table, or fits neither question, stop and tell the Lead.

## The steps

1. **One cause for "not registered".** Add a cause to `UntouchedCommand` (`central-link-client/src/ready_lane.rs:361`) that says the run is not registered on this connection, and map it wherever causes are mapped (exhaustive matches will show them). Two mappings are named: in `switchboard-message-system`, where a registration that was not written is turned into the operator's saved reason, map it to the **existing** reason for an untouched connection (a registration write cannot produce this cause, so no new reason is added); in the outbox, class it with the untouched connection refusals, so the claim returns as unsent with no writer-fault report. What a caller of custody is told keeps its present category ("central unavailable", "status unavailable", "not reached"). If any saved or sent form would gain a new value, stop.
2. **The fence.** `LinkLaneHandle::handoff` requires this exact connection to be registered. Keep the admitted check too: a connection that is registered is admitted, and the order of checks must not let a frame for an older connection through.
3. **The readers**, as the table says. `refresh_flush_wake` is split, not moved: the clock observation and the connection-change book-keeping stay on admission; only arming the flush and taking claims wait for registered. Do not replace the shared helper `offer_taker::admitted_for` / `CustodyLink::admitted_connection` wholesale: give "may work start" its own named read and leave the helper for the anchor and settlement reads.
4. **A call from central before registered** (W10). For both decode paths, a known call and an unknown typed call carrying a correlation: close this connection and write no `MacCallReply` (`link_driver_receive.rs`, the branches the evidence cites). After registered the present behaviour stands.
5. **The wake.** `run_custody` also wakes when registered changes.
6. Tests, as the proof section says. Then the ending checks.

## Proof (the Verifier challenges these before the build and observes them after)

The custody rows use the real driver and real custody against the in-test central, with the registration acknowledgement **held** after admission, and look at what central received on that connection. W10 uses the existing scripted driver peer, because the real central will not send a call to a Mac that advertises no capabilities. Hold the acknowledgement above the ordered byte stream (a held packet would also hold every later frame), or use piece 1's controlled read discard with a later accepted retry when proving a timeout. The custody-only scripted lane panics on `watch_registered()` today: its fixtures get an explicit registered value that can be held apart from admission.

- **R1, the allowlist.** With the acknowledgement held and work of every kind made eligible, the only contract frames central receives are the four: capabilities, "register this run", a token renewal, the heartbeat. Renewal and heartbeat do arrive during the hold.
- **W5.** A message and a thread post that become due during the hold are not written. After the acknowledgement they are written once, in a window the existing clock rules allow. Registering inside a window and registering after it has closed are two cases.
- **W6.** With a durably kept offer, a durably refused one and an owed Seen row, each eligible during the hold: no receipt is written at its due mark. After the acknowledgement each owed receipt is written once. The existing case of a receipt completing across a replaced mark still passes.
- **W7 and W8.** A status question that misses locally answers "status unavailable" with no frame; a queued recovery probe sends nothing; local claim scanning and expiry still run. After the acknowledgement, the same local miss asked again is sent, and a live orphan wakes and probes on registration alone, with no further admission event and no clock tick: this is the test of the new wake.
- **W9.** An immediate request attempted after admission and before registered answers "central unavailable" at once, with nothing serialized and nothing queued for later.
- **W10.** A known call and an unknown typed call from central, each arriving while admitted and unregistered, close that connection with no `MacCallReply`.
- **R15.** A message central sends during the hold is kept; it survives a refused and a timed-out registration and a reconnect; its receipt is written only once connected. A waiting outgoing message is not failed because registration failed.
- **The fence, alone.** A direct call on the lane for the exact, currently admitted connection, with its acknowledgement held: untouched at once, with the not-registered cause, and no frame; after the acknowledgement the same call goes. This isolates the fence from the readers. A command prepared on an older connection and handed over after a new one is admitted is its own case and is rejected as today.
- **The clock at admission.** A replacement connection is admitted with a different anchor, never registers, and drops; an offline submission afterwards computes its receipt mark from that replacement's anchor, not from the older one or from local time. A backward anchor is rebased at admission, not at a later minute.
- **Pressure, two orderings**, with the existing full-queue fixture and the acknowledgement placed behind enough deliveries to fill custody's intake: the consumer is released before the stall limit, and the offers and the registration complete on the same socket; the consumer stays blocked through the limit, and the existing stall outcome and the re-offer on reconnect follow. Neither assumes an acknowledgement can pass unread offers.
- **Wrong builds these must fail:** the fence reading admitted (caught by the fence case); the readers moved and the fence removed; the whole of `refresh_flush_wake` moved to registered (caught by the clock case); a reply written to a call from central before registered; a receipt mark taken during the hold and so lost after it; the wake left on admission only (caught by the orphan probe).
- **Nothing else moved.** The existing suites of the three crates and the joined central and custody suites pass. A test whose **assertion** had to change is a finding for the Lead, except tests that submitted work on an admitted, unregistered connection as a shortcut: those must now wait for registered, and each such change is listed in the hand-back.

## Proof, sharpened by the Verifier's challenge before the build (accepted by the Lead, 25 November)

- **R15 is three cases**, each with a message central sent during the hold. Refused with a refusal the design retries on the same connection: the message stays kept, no receipt, the connection stays, and the receipt is written once after a later acknowledgement on that connection. Timed out: retried on the same connection, same assertions; a cut in this case is induced separately and said so. RunNotRegistered: that connection is retired, the Router dials again and registers the same run, central offers the message again, the Mac keeps one copy and writes its receipt once, when connected.
- **W5** also shows that no fresh claim was taken during the hold; the final fence can hide an early claim that was returned.
- **W6**: the acknowledgement arrives while the original due mark is still open and the receipts go in that same mark; a success a minute later can hide a mark consumed early.
- **R1**: the complete decoded receive boundary at central, with work eligible, and with a renewal and a heartbeat sent while that same attempt is unregistered.
- **W9** checks custody's result and the live status separately. The typed caller's refusal that carries the state is piece 3.

## Ending checks

- `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` on each touched crate; `cargo nextest run` on each touched crate and on the joined suites; the architecture check and the cycle ratchet. Counts and exit codes in the hand-back.
- No file over 1,000 lines. No source-scan test. No wall-clock waits in tests. No Python.
- The hand-back lists what was not verified and where the Implementer looked.

## Stop and return to the Lead when

- a reader of the admitted signal fits neither question, or the evidence's table misses one you find;
- holding work until registered needs a change to the outbox's window rules, the run gate, a wire format or stored data;
- the evidence's first finding bites: custody's intake filling while registration is pending delays the read that would bring the acknowledgement. If a test shows a stall or a reconnect caused by this piece, stop with the reproduction;
- an existing test's assertion would have to change for a reason other than the shortcut named above.

## Release

This piece changes what a caller sees while a run is registering, so it is user-facing: the workspace version, `Cargo.lock`, the release notes and the published schema's version stamp advance before merge. The Lead does that at merge; the owner's word of 25 November covers merging and the version, and nothing is released.

## What changed after the plan review, and why

| Finding | Checked by the Lead | Change |
| --- | --- | --- |
| Moving all of `refresh_flush_wake` to registered loses the clock observation that admission makes today | Read by me: `switchboard-message-custody/src/custody_outbox.rs`, `refresh_flush_wake` fences the old drain and observes the shared clock from the admitted anchor before it reads what is due and arms a mark | The function is split; a clock case is added to the proof |
| The wrong-build proof could not isolate the fence: an older connection's command is rejected anyway | Accepted | A direct lane call on the currently admitted connection, acknowledgement held |
| The real central will not send a call to a Mac with no capabilities | Accepted | W10 uses the existing scripted driver peer |
| The new cause is matched exhaustively in `switchboard-message-system`, outside the span | Accepted | That crate is in the span for the mapping only, to an existing reason |
| Notes: the second receipt read; the wake; pressure; test mechanics | Accepted | In the reader table and the proof |

## Lead acceptance · pull request 444 at `7777d67afe6f9092815b9d4df51a3a905e895bcc` (25 November 2026 19:44 EST)

Written by the Lead before the independent delivery review. It accepts the implementation scope below; it does not merge. Each condition names what I opened myself.

| Condition | What I opened | Judgment |
| --- | --- | --- |
| The scoped outcome matches the owner's intent | Specification R1 and R15 as the plan states them; the plan's reader table | Before a run is registered on a connection, nothing but the four housekeeping frames is written on it; what central sends is kept. Met |
| The implementation respects the agreed ownership and contracts | The whole production diff, nine files: `ready_lane.rs` (the new cause), `link_lane.rs` (the fence, after the admitted check), `admitted_lane_socket.rs` and `link_driver_receive.rs` (a call from central before registered closes the connection, both decode paths), `custody_link.rs`, `custody_outbox.rs`, `custody_task.rs`, `outbox_driver/batch.rs`, `status_reason.rs` | Each reader in the plan's table reads what the table says. `refresh_flush_wake` is split: the old drain is fenced and the clock observed from the admitted connection, then it returns unless that exact connection is registered. The receipt mark is taken only after the registered check for the exact attempt. The worker wakes on registration. No stored or sent form gains a value: the new cause maps to the existing operator reason and is classed with the untouched refusals. Met |
| Deciding evidence proves the required behaviour on the declared target | The fence-alone test `switchboard-central-link/tests/integration/registered_commands.rs`, whole; the Verifier's report and correction recheck at this head (`codex-router.verify-link-work-waits-for-registration/tmp/2026-11-25-link-piece-2/entries-verifier.md`, last two sections); the Implementer's entries | The Verifier's own runs at this head: 8 joined native tests passed; earlier at the integrated head 10 driver and custody tests passed, unchanged by the fixture-only correction. Its three proof findings are closed. The Implementer's runs: 339 of 339 across five packages, architecture 122 of 122 with the cycle check, Clippy and format clean; six wrong builds each failed as intended. **Hosted checks were still running when this was written; merging waits for them.** Met for acceptance |
| The workstreams work together | The branch is three commits on main `ca31f9ca5`, which holds link piece 1 and the session fix | Met |
| No prerequisite, proof gap or hold remains without a decision | See limits | Met for the scope accepted |

**Limits, named, for the reviewer to weigh:**

- I read the production diff and one test file. I did not read the other test files (about 1,650 added lines), in particular the joined cases in `simulated_link/registration_gate_cases.rs`, `registration_custody_recovery.rs`, `registration_pressure.rs` and the receive observer `central_receive.rs`.
- The wrong builds were run by the Implementer only. The Verifier read those receipts and saw two of the sensitivities in earlier red runs; it ran no wrong build itself.
- The 339-test run, the architecture check and Clippy at this head are the Implementer's receipts; the Verifier did not rerun them. The hosted checks rerun the suite and the cycle check.
- Existing tests that had submitted work on an admitted, unregistered connection now complete the acknowledgement first (the plan's named exception). I did not check each one; the Implementer's entries list them.
- No live Mac, Worker or staging run is part of this piece.

**Not accepted here:** merging. This piece is user-facing by the plan's reading (a caller sees "central unavailable" while a run registers), so the version advances at merge.

## Independent delivery review and the Lead's disposition (25 November 2026, 19:53 EST)

Review of pull request 444 at `7777d67afe6f9092815b9d4df51a3a905e895bcc` by codex-local `01a20e65-83b7-7711-a1c6-587889edf97d` (OpenAI Sol, high; the same lineage as the Implementer and the Verifier, a different lineage from the Lead; no other reviewer was seated): **accept with fixes**. Report: `evidence/2026-11-25-reading-and-checks/review-link-piece-2-code.md`. It found no production path that writes work on an admitted, unregistered connection, and ran 45 tests of its own.

| Finding | Lead's ruling | Why |
| --- | --- | --- |
| 1 (P3). The R15 cases count outgoing batch **frames** that contain the queued write, not occurrences of the write: one batch carrying it twice would pass | **Accepted.** | Read by the Lead at `simulated_link/registration_custody_recovery.rs:256-260`: the batch filter uses `any`, while the receipt filter beside it counts members. A test-only change of a few lines. |

**The correction, for the Implementer**, in existing `crates/switchboard-central-link-test/tests/integration/simulated_link/registration_custody_recovery.rs`: count the batch members whose write request id is the outgoing id, as the receipt count beside it does, and require exactly one, at the expected time and on the successful port, in all three cases. If the helper that finishes the write also looks for "a matching answered member", make it require exactly one. No production code changes.

**Also in this correction, on the Lead's word (the owner's of 25 November covers merging and the version; nothing is released):** advance the workspace version to `0.1.161` (`Cargo.toml`), update `Cargo.lock` with `cargo update --workspace --offline`, re-bless the published schema snapshot (`BLESS_PROVIDER_OBSERVATION_SCHEMA=1 cargo nextest run -p collaboration-mcp published_schema_matches_the_rust_types`), and add a `RELEASE_NOTES.md` entry in the form of the 0.1.160 entry, saying in plain words: until a Router's run is registered on a connection to central, only housekeeping is written on it; outgoing messages, receipts, status questions and recovery probes wait and are sent once it is registered; an immediate request answers "central unavailable" at once; what central sends meanwhile is kept. One commit for the test, one for the version. No tag, no release.

**The Verifier** reruns the three R15 cases at the new head and confirms the version commit touches only the version, the lock file, the schema snapshot's stamp and the release notes.

**After that** the Lead merges once hosted checks pass, after pull request 443.

### Correction accepted (20:00 EST)

Head `75bbb97bdd56cffe6d44d1694532cc985763cc59`. Read by the Lead: commit `f66820a95` counts matching members in each batch and asserts one, beside the receipt count; commit `75bbb97bd` changes four files only (version 0.1.161, the lock file, the schema snapshot's version stamp, the release note). The Verifier reran the three R15 cases at this head (3 passed) and checked the version commit's scope. Merge waits only for the hosted checks on this head, and goes after pull request 443.

### A hosted failure after the correction, and the ruling (25 November 2026, 20:16 EST)

At head `75bbb97bd` the hosted job "Test Rust workspace (1/4)" failed one test: `codex-router-host::integration runtime_status_retirement::registration_rebuild::changed_native_schema_closes_the_old_socket_and_registers_a_new_run_in_one_host`, "the fixture expected a link text frame". The Host crate uses the link and was not changed, so it was outside the five packages this plan's ending checks named. **That omission is the Lead's.**

Read by the Lead (`registration_rebuild/status_probe.rs:170-215`) and classified independently by the Verifier: the fixture injects an unknown typed call from central on an admitted, unregistered connection and waits for its reply, as a barrier proving the renewal before it was processed. Step 4 (W10) closes the connection on such a call and writes no reply. **Ruling: a fixture change only; W10 stands.** The barrier is replaced by an observation that needs no reply from the Mac before registration; the pre-registration renewal, the proof it was processed, the Registering, RegistrationFailed and AuthorityExpired observations and the later retry and acknowledgement assertions keep their meaning.

**Ending checks, corrected:** the whole `codex-router-host` integration target, and every other test target that drives a real or scripted central link, are run at the final head, with counts.

### Fixture correction accepted (20:36 EST)

Head `326358729c8976e7b9eb737380a29a6367d630ce`. Read by the Lead: three files, all in the Host's test tree; the unknown-call barrier is replaced by a checkpoint on the scripted transport that matches the exact renewal frame and observes the driver's next read after it, at frozen time; no assertion removed. The Verifier's own runs at this head: the failed test passes; the whole Host integration target 254 passed (one existing ignored child); native central's link target 196; the local Worker's machine link 206; the compiled CLI link upgrade 1; format and diff check clean. Merge waits only for the hosted checks on this head.
