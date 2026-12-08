# Link project · piece 1 · The run registers on every connection, and status tells the truth

Plan by the Lead, 25 November 2026. Product main `97b37e636`. Design commit `aaf81141e` (design tree, local only, never pushed).

## Governing sources (read these; they win over this plan where they differ)

- Design: `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-link-calls/{specification,program-design,verification}.html`. Rules built here: **R2, R12, R16, and R9 for registration.** Program design sections `#registration`, `#gates`, `#verdicts`, `#trace`.
- Owner's rule and check: R45 and V13 in `.../projects/2026-11-mac-side/design.ts` (search `"id": "R45"`).
- The reviewer's plan notes, accepted: `.../evidence/2026-11-25-reading-and-checks/review-link-4.md`, section "For the plan". Each step below that comes from it says so.
- Repository rules: `AGENTS.md` at the worktree root. Read it whole.

## Assignment

- **Task guidance:** Designed Outcome. **Span:** Cross-domain (driver, rules crate, a new gate crate, the approval-holder crate, the lease crate, the message system's status, the architecture check).
- **Worktree and branch (Implementer writes here, nowhere else):** `/Users/shravansunder/code/projects/codex-router.feat-link-run-registration`, branch `feat/link-run-registration`, at main `97b37e636`.
- **Pair:** Implementer and Verifier addresses are in `plans/2026-11-25-piece-1-pair.md` beside this file. They talk to each other directly for reproductions, repairs and rechecks. Blockers and design contradictions come to the Lead: claude-local session `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`.
- **Not in this piece:** message custody (it keeps reading the admitted signal; that is piece 2); the call lane on branch `feat/mac-call-lane` (piece 3); any handler for calls from central (piece 4); central's code; any wire-format change; any stored-data change; a version bump; a release.

## Grants and limits

- Allowed: edit files in the worktree; `cargo check -p <crate>`, `cargo test -p <crate> <test>`, `cargo nextest run -p <crate>`, `cargo clippy -p <crate> --all-targets -- -D warnings`, `cargo fmt`; the architecture check as `AGENTS.md` says; commit on the branch with `--no-gpg-sign` (never `--no-verify`, never `--amend`); push the branch; open a **draft** pull request against `main`.
- Not allowed: merging; pushing to `main`; force flags; `reset --hard`; deleting branches; stopping, restarting or replacing any running Router; touching `$HOME/.codex*` or `$HOME/.codex-router*`; any sign-in as a person; staging or production deploys; printing secrets. This repository is **public**: no secret, account id, machine id, real hostname or home path in code, tests, commit messages or the pull request.
- Local Apple Silicon `cargo run` and `cargo test` go through the signing runner as `AGENTS.md` says. Do not `cargo install`.
- No Python. No wall-clock tests: drive time with the injected clock. No source-scan tests. Files stay under 1,000 lines; split by responsibility before 900.
- SQLite: this piece adds no table and no column.

## Steps (each is a step of the deliverable; do them in this order)

1. **The run gate moves to its own crate.** New crate `switchboard-run-gate`, holding `run_gate.rs` and its tests from `crates/switchboard-approval-holder/src/`, unchanged in behaviour. `switchboard-approval-holder` depends on it and keeps compiling. Make public exactly what the holder needs across the crate line and no more (from review-link-4: the admission query `admit_link` and its result; a narrowly scoped constructor for `MatchedRunRefusal` that keeps the holder's matching fence; `Phase` and `current_link` stay private). Record the new crate and its two incoming arrows (driver, approval holder) in **both** pinned policy files: `crates/workspace-architecture-check/tests/integration/central_link_dependency_policy.rs` (`DRIVER_NORMAL`) and `crate_layer_policy.rs`. The gate's 200-case property test, its refusal test and its transition-matrix test pass unchanged.
2. **The enrollment port names the organisation.** `LeaseSource<Binding>` (`crates/switchboard-central-link/src/lease_source.rs:32-41`) gains one method that returns the registration target for the exact binding as the protocol's own `ApprovalServiceTarget`. The live adapter in `switchboard-link-lease` projects it from the exact `EnrollmentKey` it already holds, through the existing validated conversion. No new dependency from the driver on the enrollment crate; no token parsing; no "whatever is active now" lookup.
3. **The matcher returns what happened.** In `central-link-client` `ready_lane.rs`, `PendingRunRegistration` keeps making evidence only from the exact frame as written and its fitting answer, and keeps leaving a non-fitting reply pending. Change: it returns one decision that carries the matched body or the framed refusal's reason (today it returns only optional success and drops the reason), and it holds the registration's time limit. No result from an expired, withdrawn or replaced attempt can produce evidence.
4. **The registration exchange in the driver's per-binding scope.** In `switchboard-central-link`, inside `run_binding`'s scope (`link_driver.rs:219-246`), beside renewal (`666-712`): a run gate state created with `RunAuthority { enrollment: the binding, router_run: a new RouterRunId }` when the scope starts. Feed the gate (from review-link-4): `DialStarted` where the dial starts; `Welcome` with that authority after the capability write has completed for the admitted attempt; `PublishRegistration` only for the attempt selected to write; `RegistrationReply` for a matched body; `RegistrationFailed` for a classified failure or the elapsed limit; `ConnectionLost` on **every** retired attempt, including failed dials before a welcome and address-change interruptions; `AuthenticatedEnrollmentEnded` only for rule R3's evidence on the matching binding. Carry out the gate's effects: `Register` (write `CallCentral { RegisterRun }` with a fresh correlation through the driver's own control write, keep the exact frame in the matcher); `RetireConnection` (close exactly that attempt); the terminal effect (see step 6). Outcomes and timing exactly as the Program design's `#registration` table, including the three writer cases: `Flushed` then no fitting answer by the limit, or `Untouched` on a usable connection → same connection, new correlation, after a wait that grows; `DiscardUntouched` or `PossiblyWritten` → close that connection at once, write nothing more on it, same run after a fresh dial. An `AuthorityLapsed` refusal does not close locally; the typed close that follows decides. The wait grows across failed registrations and starts over only on `Registered`.
5. **"Registered" is set.** On the matcher's evidence, the driver publishes `RegisteredConnection` on the lane's existing registered watch (`link_lane.rs:44`, today `_registered`). It is cleared on every exit of the owning attempt. Nothing from an earlier connection or an earlier binding can set it.
6. **A retired run is parked, not ended.** `RunRetired`, and central's application answer `EnrollmentEnded`, end the gate. The driver closes and makes no further dial for that binding, including on same-key address updates, **without** calling `lease_source.end` and without stopping the whole driver as a failed unit (from review-link-4: neither `OpenExit::Final` nor `Resume` has this effect today; add a distinct disposition). A new binding or a rebuilt driver starts a new run.
7. **Status tells the truth.** The driver's `LinkStatus` gains: registering; registration failed, with which reason; run retired. `Connected` is produced only from the registered evidence (today `LinkState::status()` never produces it). Keep the welcomed phase's renewal, expiry and backoff behaviour. A renewal tick or an ordinary close must not overwrite a terminal run status or republish a stale connected. In `switchboard-message-system` `status.rs:44-49`, stop reporting welcomed as connected; carry the new reasons; for an ended enrollment project the stored cause for the exact binding (today the interpreter erases it at its metadata conversion: extend that read). Update the Host and CLI consumers of the status shape in the same change.

## Proof (the Verifier challenges these before the build and observes them after)

All in the existing crate that joins the real driver, message system and custody to real native central, `crates/switchboard-central-link-test`, with the injected clock and central's pause points, unless a row says otherwise. Each row is the Verification page's row "U1 U5 · R12 R16" or "U3 · R2 R11"; that page's wording decides.

- One case per row of the Specification's table "How 'register this run' can end": what follows, when the next try happens, the exact status, and the status again after a socket loss.
- Central receives one `RegisterRun` per try, and never two for one try.
- Central applied the registration and its answer was lost without the connection closing: the second try on the same connection is answered `Registered`; central shows one run.
- The connection already carries another run: exactly that connection is closed and no other.
- A wrong reply, then the right one before the limit: registered on the first try. A wrong reply, then the limit: failed, then tried again.
- The three writer cases, each with the test holding the writer: held before staging (`Untouched`: reuse, new correlation, gate stays closed on that try); held after staging with zero bytes (`DiscardUntouched`: closed at once, nothing flushed in teardown, gate closed, same run with a new correlation after redial); failure after the first byte (`PossiblyWritten`: as the second).
- `AuthorityLapsed` with each of revoked, inactive and expired, in both orders of refusal and close: the Mac does not close first; the close decides.
- Same run id after a cut. A different run id after the binding is replaced in place with no rebuild of the message system; evidence from the old binding sets nothing.
- A Host test: the native schema digest changes, the runtime is rebuilt in the same process, and a scripted central receives a different run id.
- The architecture check passes with the two new arrows and fails with one made-up third.
- Wrong builds that must fail: today's status (connected at the welcome); a build that retries every failure on the same connection; a build in which a second part can write `RegisterRun`; a build that makes a run id per dial.

Not proven by this piece, and say so in the handback: R1 and R15 (custody still writes at the welcome); anything against the Worker (its answers are covered by the Worker's own tests; the driver first meets the Worker on staging in piece 5).

## Ending checks

- `cargo fmt --check`, `cargo clippy` with `-D warnings` and tests for every touched crate; the architecture check; the module-cycle ratchet as `AGENTS.md` says. Commands, pass and fail counts, and exit codes in the handback.
- A draft pull request against `main` whose description says what changed, the proof with commands and counts, and what is not proven. It ends with: `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.
- The Verifier's report on the integrated branch head, by row of the proof above: observed, or not observed with why.

## Stop and return to the Lead when

- A step cannot be done without changing agreed behaviour, a wire format, stored data, or a dependency arrow other than the two named.
- The design and the code disagree in a way this plan did not name.
- Anything would touch custody's reading of the admitted signal, the call lane, or central.

## Proof, sharpened by the Verifier's challenge before the build (accepted by the Lead, 25 November)

These replace the looser wording above where they overlap.

1. **A reply that does not fit (R9).** A matrix: wrong correlation; same correlation with a wrong known reply kind; same correlation with a wrong target. For each: status stays "registering", no registered evidence, the mismatch is recorded; then two separate branches, a fitting answer before the limit (registers on that try) and the limit without one (fails, then retries). Also: a fitting answer and the limit both ready at the same instant (the limit wins, as V13 says); and an old correlation's answer arriving while the retry is pending on the same socket (it settles nothing). Malformed and wrong-direction frames keep the codec's separate policy.
2. **Timing and parking (R16).** No write just before each due tick and exactly one at it, across two failures of different classes and a redial before any success; then a failure after `Registered` to show the wait started over. All four long-wait refusals. Each `AuthorityLapsed` cause, with both orders of refusal and close, and the refusal with no close at all (retry after the wait). For both parked answers: advance the clock, and change only the address of the same key; require zero further dials and writes, the exact status kept, and no enrollment end. Then a genuinely new binding registers a new run.
3. **Exact attempt (R2).** On the Host rebuild observe both the old socket closing and a different run. After an ordinary cut: the same run registers on a different socket, with stale work for the old attempt held and released at its fence. A failed dial before any welcome, and a same-key address change while registering: each is followed by a replacement attempt that can register (this is what catches a missing `ConnectionLost`). Old-binding evidence stays its own case.
4. **Status (R12).** A status collector started before the welcome; with the acknowledgement held, "registering" and no "connected" on the driver's watch **and** on the message system's and the Host's projection. Exact reasons read at the public boundary, including the stored cause for the binding, through a renewal and through teardown. Writer cases carry evidence from before staging, staged with zero bytes, and after the first byte, with the exact socket's identity and no flush during teardown; a clean server transcript alone does not prove zero late bytes. Real native central for every outcome it can produce; a scripted peer driving the same product driver only for orders central cannot produce. The packet shim groups registration under "other" today: give it a registration classifier or use an existing seam.
5. **One emitter (R16).** Count by physical socket, fresh correlation and due slot with a reply held, and drive every production entry point that could write a second `RegisterRun`. Close the rest structurally. The architecture work in step 1 also includes `approval_holder_policy.rs` (its normal list and closure check), beside the two policy files named there. The made-up third arrow must fail naming that exact edge.
6. **Saved messages (R11), as far as this piece goes.** After a cut, the message central had saved is offered again and kept, exactly as on main today; this piece must not change it. Rules R1 and R15, the Worker, and staging stay unproven here and are said so in the handback.

## Amendment 1 (Lead, 25 November): a third, test-only arrow

The Implementer found an existing consumer the plan missed: `workspace-architecture-check` has a dev-dependency on the approval holder, and two of its tests (`approval_port_alignment.rs`, `holder_refusal_cleanup.rs`) construct and step the run gate directly. **Authorized:** one more arrow, `workspace-architecture-check` → `switchboard-run-gate`, under `[dev-dependencies]` only. Those two tests import the gate from its new crate. No re-export of the old path is left behind (hard cutover). The production arrows stay exactly two (driver, approval holder), and the made-up-arrow test must show an unapproved **production** edge failing by name.

## Amendment 2 (Lead, 25 November): the Host's operator snapshot

The "no wire-format change" stop means the **central link's** wire. The local operator snapshot between the Host and the CLI (`HostSnapshot.message_system_status`, pinned by `crates/codex-router-host/tests/integration/operator_transport_contract.rs:168-188`, decoded by the CLI's `host_command/mod.rs:41-55`) **may change**, jointly with the CLI, in this piece, because rule R12 needs it. Conditions:

- A released CLI can meet a Host that is still running from before the change (installing a binary never replaces the running Router). So the new CLI must still decode a snapshot produced by a Host at main `97b37e636`, and say plainly that this Host does not report a reason. Add that case to the contract test with the old shape as a fixture.
- Keep `message_system_status` a snake_case string with the same spelling for every value that exists today; add the new values. Carry the reason in its own typed field as a closed enum, not as free text and not as an optional field with two meanings: absent means "not reported by this Host", which the CLI shows as such.
- Update the pinned contract test in the same change. No secret, token, account id or hostname in any reason.

## Amendment 3 (Lead, 25 November): a dev-only fixture in the Host for the rebuild case

The owner's check names this case directly: the approval-holding part of the Host replaced inside one process registers a new run. It must be observed through the real Host lifecycle, not composed from two halves. **Authorized, for the Host's dev build only:**

- `codex-router-host` `[dev-dependencies]`: `switchboard-central-link` with `test-support`, `switchboard-link-lease`, `switchboard-machine-enrollment`, `switchboard-machine-enrollment-store` with `test-support`; and `switchboard-message-system/test-support` enabled for the Host's dev build only.
- The architecture policy names exactly these dev-only edges for the Host, beside the existing allowance for `switchboard-central-link-test`. It must still fail, by name, any **normal** (shipping) edge of the same kind, and the existing check that no test support reaches the shipping graph must still pass. Add the expected-red case for one such normal edge.
- The test-only factory feeds a real message system and driver to the existing Host lifecycle. The Host retires and rebuilds its real owners when the native schema digest changes; the test changes the digest and reads the run ids a scripted central received, and sees the old socket close.

If any of this cannot be done without a normal edge or without test support in the shipping graph, stop and return; I would rather record the case as unproven than weaken that rule.

## Amendment 4 (Lead, 25 November): three fixes from the independent delivery review, all accepted

The review of pull request 442 at `22bee197f` says ACCEPT WITH FIXES (kept at `evidence/2026-11-25-reading-and-checks/review-link-piece-1-code.md`). All three are within rule R12 or Amendment 2 and are required before I accept.

1. **An address not yet discovered is not "the central address is invalid".** When an enrollment first appears or a binding is replaced, the settings source publishes the new key before discovery answers; and with no cached address a temporary sign-in outage looks the same. The driver labels both `Fault(MalformedAddress)`; main masked that as "connecting", and this change now shows it to the operator as an invalid address. Distinguish three things at the operator boundary: discovery pending; discovery temporarily unavailable; an address that was received and rejected. Keep withdrawing the old carrier at once. Prove it with discovery held and the Host polled during the hold, and with discovery failing and no cached address.
2. **A confirmed enrollment ending keeps its reason while the Host drains.** After a successful read of a revoked enrollment, a later failed read during `Quiescing` clears the stored ending and the public reason falls back from the real cause to "ending pending". Keep the confirmed cause keyed to the ending it describes through a failed read; withdraw or replace it only on an authoritative, incompatible observation. Prove it by forcing that failed read in the live Host ending test.
3. **The "older Host" compatibility test must use the older Host's bytes.** Both cases today build the snapshot with the candidate's own encoder, so a new required field would pass them and fail against a running Host. Feed the decoder and the compiled CLI a frozen response captured from, or literally pinned to, a Host at main `97b37e636`. Keep the current encoder only for the case that tests the new reason field.

Hosted checks: workspace shard 2 failed once on a provider-native-skills fixture that received "provider session is busy" after the previous turn's completion. This change touches neither that code nor that fixture, the reviewer's exact local rerun passed, and it is the fault pull request 424 describes. Rerun that shard; if it fails again, stop and tell the Lead.
