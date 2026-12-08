# People without relay · piece 1 · A person lists, reads and answers approvals from the command line, on their own link

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 19:42 EST. Base: product main `ca31f9ca504cff6d0b4a223ff34f6481ae759f53`.

## Governing sources (read these; they win over this plan where they differ)

- The owner's purpose for this project, 25 November: "Only the sign-in and authentication should go through the sign-in. And once the sign-in's happened and the WebSocket handoff is done, we shouldn't be going through that". And need N2 on `../index.html`: "the owner lists the requests waiting for him and answers them as himself, from the CLI on any Mac first."
- Approvals rule R10 (`../../2026-11-approvals/design.ts`, id R10): a person lists, reads and answers on their own websocket to central; each answer is a decide call carrying the request id, the complete answer and the operation's own id; nothing is signed per answer.
- Typed deliverables `../deliverables/del-09-person-websocket.ts` (central's three person approval calls are built, candidate `1e46aab2a`) and `../deliverables/del-18-a-command-line-client-for-a.ts`.
- Evidence, as input only: `../../../evidence/2026-11-25-reading-and-checks/people-without-relay-state.md`. Where it and the code differ, the code wins and you tell the Lead.

## What exists, read by the Lead on main

| Thing | Where | What it does today |
| --- | --- | --- |
| Central's three person approval calls | `crates/central-link-protocol/src/person_link_rpc.rs:271-321` | `ListPersonApprovals { filter, cursor }`, `ReadPersonApproval { request_id }`, `DecidePersonApproval { request_id, operation_id, answer }`, each addressed to the organization, with replies `ApprovalListReply`, `ApprovalReadReply`, `ApprovalDecideReply` |
| The replies | `crates/approval-request-protocol/src/person_approval_replies.rs` | List: `Page { items, next }`. Read: `Request { view }` or `NotVisible`. Decide: `SavedDecision`, `AlreadyDecided { by, at }`, `TooLate`, `Invalid { reason }`, `NotVisible`, `OperationConflict` |
| The answer | `crates/approval-request-protocol/src/approval_answers.rs:31` | `Approval { option_id }`, `Question { answer }`, `UnprovenCall { decision }` (allow or decline) |
| Central replays a repeated decide | `crates/fleet-approvals/src/approval_decision_log.rs:73`, `approval_store_person_decide.rs:36` | The same operation id with the same answer returns the saved outcome again; with a different answer, `OperationConflict` |
| The person's client | `crates/central-person-link-client/src/` | Login with its own Keychain item; one sequential connection through sign-in's upgrade; **one call only**: `PersonWorkspaceClient::list_workspaces` |
| Its connection machine | `connection_machine.rs` | A declared state machine (connecting, connected idle or awaiting a reply, closed by lifetime, reconnecting, refused). It is **typed to the workspace list**: the pending call is `Envelope<OrganizationId, ListOrganizationWorkspaces>` and its finish effect is a workspace page. After a "reconnect" close it retires the socket, upgrades again and sends the pending call again |
| The socket code | `person_socket.rs` | `send_read` builds the frame with `ListOrganizationWorkspacesRpc::request`; `receive_event` is already call-neutral |
| The CLI | `crates/codex-router-cli/src/central_command/` | `codex-router central login`, `central workspaces`; `workspace_directory.rs` builds the client from the target file |
| Its tests | `crates/central-person-link-client/tests/integration/` | A local TLS issuer and sign-in stand-in that forwards the upgrade to **real Tokio central**; its relay (`fixture_signin.rs:308-323`) ends the connection on any call other than the workspace list, and records each list call as evidence |

## What this piece is, in one paragraph

Today the only way a person answers an approval without the old signed HTTP path is central's own tests. This piece gives the person's existing client the three approval calls and the CLI three commands, so the owner (and later an agent acting for a staging person, Focus 2b) can list, read and answer from a terminal over the person link. Nothing in central or in sign-in changes. Central's three signed approval routes are deleted in piece 2, after this lands.

## Assignment

- Task guidance: **Designed Outcome**. Span: **Cross-domain** (the person client crate and the CLI, against central's fixed contract).
- Write only under `crates/central-person-link-client/` and `crates/codex-router-cli/`, plus `Cargo.lock` if a dependency edge changes. No change to `central-link-protocol`, `approval-request-protocol`, `fleet-approvals`, any central crate, or the sign-in repository. If the piece seems to need one, stop.

## The design

1. **One machine, any person call.** In existing `connection_machine.rs`, replace the workspace-only pending call with a closed enum of the person calls this client makes (workspace list, approval list, approval read, approval decide), and the workspace-only finish effect with a closed enum of their answers. The reply arm takes the reply with the call's own Rpc type; a reply of another call's type is a protocol error, as a mismatched target is today. States and edges do not change. Rename what the wider meaning makes untrue: `ReadAttempt`, the `Read` event and its tag, `WorkspaceRead`, `send_read`, `PersonLinkError::WorkspaceRefused` if it then carries approval refusals. A decide is not a read. Not a generic machine over an Rpc type: the client keeps one saved connection state across calls of different kinds, and a closed enum keeps that one type.
2. **The client.** `PersonWorkspaceClient` becomes `PersonLinkClient` (the type and its file), since it no longer speaks only of workspaces. It gains: list approvals for a filter, following `next` until it is absent and refusing a cursor that does not advance, as the workspace list does; read one approval; decide one approval with a caller-supplied operation id and answer.
3. **A decide whose reply is lost.** The machine already sends the pending call again after a lifetime close; for a decide that second send carries the same request id, operation id and answer, so central returns the saved outcome and nothing is decided twice. When the call fails outright (socket error, deadline), the client cannot know whether central saved it. It returns that as its own outcome, **unknown, with the operation id**, not as a plain error. Running the same decide again with that operation id asks central, which answers `SavedDecision`, `AlreadyDecided`, `TooLate` or `OperationConflict`. The client never invents a new operation id on a retry it makes itself.
4. **The commands.** In existing `central_command/arguments.rs` and a new file beside `workspace_directory.rs`:
   - `codex-router central approvals list --target <file> [--all] [--json]`: waiting requests by default, every request with `--all`.
   - `codex-router central approvals read --target <file> <request-id> [--json]`.
   - `codex-router central approvals decide --target <file> <request-id> (--option <option-id> | --allow | --decline) [--operation <operation-id>] [--json]`: `--option` answers a provider approval; `--allow` and `--decline` answer an unproven call. Without `--operation` the command makes one id and prints it before it sends.
   - `--target <file>` is the existing `FleetTargetArguments` of `login` and `workspaces`, reused.
   - `--json` prints the reply exactly as its wire type serializes, one document. Without it, plain lines a person can read; `read` must print every option id a decide could need. Every decide outcome has its own line and its own exit status class: saved, already decided (by whom, when), too late, invalid (why), not visible, operation conflict, unknown (with the operation id and the exact command to run again).
   - The builder of the client from a target file is shared by the two command files, not copied.
5. **Not in this piece:** answering a provider **question** (typed field values need an input syntax of their own; a question can be listed and read, and `decide` offers no flag for it). Linux login (the client's credential store is macOS only today). Any change to central.

## Proof (the Verifier challenges these before the build and observes them after)

All against **real Tokio central** through the existing integration fixture, extended so its relay passes the three approval calls and central holds a seeded waiting request of each kind needed. A scripted reply is used only where real central cannot be made to produce the event (a lost reply).

- **List.** Two pages of waiting requests arrive once each, in order; `--all` includes an ended one; a cursor that does not advance is refused.
- **Read.** A visible request prints its option ids; a request of another organization or an unknown id reads "not visible".
- **Decide, saved.** One decide on a waiting provider approval: central's record shows one decision by this person and the holder's ending once. The same for an unproven call with allow.
- **Decide, replayed after a lifetime close.** Central closes the connection for reconnect after the decide is sent and before its reply is read: the client upgrades again and sends the same operation id; the caller gets the saved decision; central's record shows one decision.
- **Decide, unknown.** The reply is lost and the call fails: the outcome is "unknown" with the operation id, and the command line prints that id. Run again with it: saved. Run again with it and a different answer: operation conflict. Run again with a new id: already decided.
- **Decide, the other endings**, each from real central: too late (an ended request), invalid (an option id the request does not offer), not visible.
- **The machine.** Its colocated model test covers the new call kinds in both directions of the transition table, with reconnects, stale replies and typed refusals, as it does for the workspace list today. A reply of another call's type is a protocol error.
- **The workspace list still passes** its existing journey unchanged in what it asserts.
- **The commands.** Each prints the lines and exit status above; `--json` output parses back into the reply type.
- **Wrong builds these must fail:** a retry that makes a new operation id (two decisions attempted; the second must show as already decided, and the test must see it); a lost reply reported as a plain failure with no id; a decide answered from a reply to a different call; a list that stops at the first page.

Not proven by this piece, and to be said so in the hand-back: the journey through the **deployed** sign-in and staging central. It needs a signed-in person, which is the owner's act today (Focus 2b).

## Ending checks

- `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` on both crates; `cargo nextest run` on both crates; the architecture check and the cycle ratchet. Counts and exit codes in the hand-back.
- No file over 1,000 lines. No source-scan test. No wall-clock waits in tests. No Python. No secret, account id, real hostname or home path in the repository: it is public.
- The hand-back lists what was not verified and where the Implementer looked.

## Stop and return to the Lead when

- a call needs a change outside the two crates, or central's replay of a repeated decide is not what the table above says;
- the fixture cannot seed a waiting approval in real central without a new test surface in a central crate;
- the rename of the client type reaches further than the two crates;
- an existing test's assertion would have to change.

## Release

New commands are user-facing: the workspace version, `Cargo.lock`, the release notes and the published schema's version stamp advance before merge. The Lead does that at merge and assigns the number then; nothing is released.

## Proof, sharpened by the Verifier's challenge before the build (accepted by the Lead, 25 November 2026, 19:51 EST)

The Verifier's challenge is in its entries file (`codex-router.verify-person-approvals-cli/tmp/2026-11-25-people-piece-1/entries-verifier.md`). Its points are accepted as below; where this section and the proof section above differ, this section wins. **The Implementer's hold on the machine change is lifted.**

1. **Seeding and the holder's ending.** One `TokioWorkspaceHost` serves both the holder and the person, with a consistent issuer and keys. Requests are raised through the existing production dispatch and the conformance helpers the Verifier names (register a run, held start, raise, require the receipt; `create_bound(..., None)` then a provider raise for an approval). The holder's ending is observed on that same holder socket and in the owning store. The fixture authority's claims gain `approval:decide` for the approval fixture only, and the person's credential carries no second factor. Existing workspace assertions are kept. If this needs a dependency edge the architecture check refuses, stop and tell the Lead; do not widen the policy.
2. **Unknown after commit.** Use central's existing operation-keyed hook that loses the reply after applying, with an explicit operation id: observe the saved row and the correlated close first, then run the retries: same id and answer, saved decision; same id and a different answer, operation conflict; a fresh id, already decided. For the case where the command makes the id itself, the fixture relay may instead swallow the real saved-decision frame and end the downstream; say which was used.
3. **Where the operation id is printed.** The command writes the operation id to **stderr**, flushed, before it sends the decide, in both output modes. **stdout carries the result only**, so `--json` stdout always parses. The "unknown" result also carries the id. The test observes the id on stderr before it releases the fault.
4. **The replayed decide is a real reconnect after commit**, not a lifetime expiry: hold central's existing pause after the person's approval commit, publish a newer active revision for the person so the old writer is cancelled, make the fixture's next upgrade mint the new claims, release. Central closes with "reconnect" without forwarding the first reply. Assert two correlated attempts on two sockets with the same request id, operation id and answer; one retained operation row; one holder ending and one receipt. A reconnect close that arrives **before** central applies the decide is a different path (the second send is the first apply): include it if the existing expiry test's path can be driven for a decide, and say so if it cannot.
5. **Smaller corrections.** Seed at least 101 visible waiting requests (the page size is 100, newest id first). "Too late" uses a cancelled or timed-out request; an already decided one answers "already decided". "Not visible" is a request id of another organization asked under the admitted organization; a foreign **target** is a different answer (a typed refusal for the wrong target) and gets its own case. A cursor that does not advance and a reply of another call's type need scripted responses, and only those two do.
6. **How the commands are proven, said plainly.** No test touches the user's Keychain or the system trust store. The proof is split in three:
   - the argument parser, by its own tests;
   - each command function, written over an already built client, run with a client built at the library seams (a fixture credential store and the fixture's trusted root) against real Tokio central, capturing stdout, stderr and the exit class;
   - the production builder (the Keychain item and system TLS) is **not** exercised for the approval commands. It is the same builder `login` and `workspaces` use. This is named unverified in the hand-back, with staging check V4.
7. **No lasting journey is added** to the project's verification skill in this piece. A person-approval journey on staging belongs with the staging proof (Focus 2b) and is listed in the hand-back as needed.

## Ruling during the build (25 November 2026, 20:08 EST)

`RequestView` keeps its offer private, and the plain-text `read` must print each option id. The Lead widened the write scope by this much and no more: read-only accessor methods on `RequestView` in `crates/approval-request-protocol`, returning borrowed existing types, with no change to any field, constructor, derive, Serde or schema attribute, wire-export derive or generated contract file; that crate's export check and tests pass unchanged. The command does not walk a serialized JSON value of a typed view it already holds. If an accessor cannot be added within those limits, the Implementer stops.

Main moved during the build: pull request 443 merged as `c253c97b4`. The branch merges main (a merge commit, no rebase) before the final gates.

## Ruling on the Verifier's finding at `e9d918f96` (25 November 2026, 20:28 EST)

The Verifier found that after a decide has been sent, a reply that does not decode is reported as a protocol error and is excluded from "unknown", so the caller gets a plain failure although central may have saved the decision. **Accepted, and my own plan was too narrow:** it named only a socket error and a deadline as "unknown", and called a reply of another call's type a protocol error without saying what that means for a decide.

**The rule.** For a decide, once the request may have been written to the socket, every ending without a decodable decide reply is **unknown, with the operation id and the cause**: a socket error, the deadline, a close that is not a reconnect, a reply that does not decode, and a correlated reply of another call's type. The cause is carried and shown (a protocol violation stays visible as one), and the connection machine may still end in its refused state so the connection is not reused. Only an ending **before** anything could have been written (no credential, the upgrade refused, encoding failed) is a plain error, and it says the decision was not sent. For list and read nothing changes: they have no effect, and a protocol error stays a protocol error.

**Proof added:** a committed decide answered with an undecodable frame, and one answered with a correlated reply of another call's type, each give "unknown" with the operation id and the cause, exit class "unknown", the retry command printed; the retry with the same id reads the saved decision. A decide refused at the upgrade gives the plain "not sent" error and no "unknown". **Wrong build:** any of those reported as a plain failure.

**The macOS-only Keychain tests** (not runnable in the pair's sandboxed sessions, and hosted checks run on Linux only): run by the Lead outside a sandbox at `e9d918f96` with a separate build folder: 2 passed, 3 skipped, exit 0 (`login_keychain::tests::using_the_node_service_would_read_and_change_the_node_item`, `…::keychain_update_that_ignores_the_expected_value_would_overwrite_a_newer_item`).

## Ruling on the architecture stop at `e9d918f96` (25 November 2026, 20:31 EST)

The layer policy (`crates/workspace-architecture-check/tests/integration/crate_layer_policy.rs:412-434`) lists what the CLI may depend on among the policy's crates, and `approval-request-protocol` is not in it; `workspace-ids` is not either. The architecture check fails on the CLI's new direct edge to `approval-request-protocol` (122 passed, 1 failed). **The plan's own design caused this: I did not read the policy before writing "the CLI builds an Answer and prints a RequestView". My miss, the same one as on 24 November.**

**Ruling: the policy is not changed.** The CLI's two new direct edges (`approval-request-protocol`, `workspace-ids`) are removed. The person client is the CLI's seam to a person's link, so the client re-exports the types its own public methods take and return, and the CLI names them through the client:

- re-export by name, in one module of the client (for example `central_person_link_client::approvals`): only the types that appear in the signatures of the client's approval methods and in what they return (the list filter, the request id, the answer and the parts a command must build, the three replies and what the commands read from them, the operation id). No glob re-export, no re-export of anything the commands do not use;
- the client's dependency on `approval-request-protocol` stays; if the policy refuses **that** edge too, stop again;
- the architecture check and the cycle ratchet pass with the policy file untouched.

## Finding from the Lead's acceptance read at `05c60975d` (25 November 2026, 20:51 EST)

Read whole by the Lead: `central-person-link-client/src/person_link_client.rs` and `codex-router-cli/src/central_command/approvals.rs`.

**A typed refusal of a decide is reported as "unknown". It is a definite answer.** In `connection_machine.rs:222-224` a `TypedCallResult::Refused { reason }` becomes `PersonLinkError::CallRefused(reason)`; in `person_link_client.rs` the call returns it through `CallFailure::from_progress(error, send_attempted)` with `send_attempted` true, so `decide_approval` returns `Unknown { cause: CallRefused(..) }` and the command prints "Outcome unknown" with a retry. But every `LinkCallRefusal` (`central-link-protocol/src/link_typed_calls.rs:25-37`: unknown call, wrong target, not permitted, authority lapsed, session proof not accepted, central fault "rolled back or declined to apply") is central saying the call was **not applied**. Before the last correction this case was excluded from "unknown"; my ruling's wording ("every ending without a decodable decide reply") swept it in. **The wording was mine; the rule is corrected here.**

**The rule, complete.** A decide ends one of four ways:

1. **A decide reply** from central (saved, already decided, too late, invalid, not visible, operation conflict): shown as today.
2. **Refused by central** (a typed refusal of the call): definite, the decision was not applied. Its own outcome carrying the refusal's reason, its own line ("Central refused the request: <reason>. The decision was not applied."), its own exit class, and no retry command printed as if the outcome were in doubt.
3. **Unknown**, with the operation id and the cause: the request may have been written and neither a decide reply nor a typed refusal was read (socket error, deadline, a close that is not a reconnect, an undecodable reply, a correlated reply of another call's type).
4. **Not sent**: nothing could have been written.

**Proof added:** against real Tokio central, a decide by a person whose claims lack the approval permission (or another refusal real central gives) ends "refused" with the reason, not "unknown"; the approval and the operation log are unchanged; exit class "refused". **Wrong build:** the refusal reported as "unknown", and the refusal reported as a plain failure with no reason.

## Lead acceptance · pull request 446 at `1b7294639f8bacbf753971c22763b2c3bba43f86` (25 November 2026 21:07 EST)

Written by the Lead before the independent delivery review. It accepts the implementation scope below; it does not merge. Each condition names what I opened myself.

| Condition | What I opened | Judgment |
| --- | --- | --- |
| The scoped outcome matches the owner's intent | Need N2 on the project page ("the owner lists the requests waiting for him and answers them as himself, from the CLI on any Mac first"); approvals rule R10 | A signed-in person lists, reads and answers from `codex-router central approvals` over their own link; nothing goes through sign-in after the upgrade. Met |
| The implementation respects the agreed ownership and contracts | `central-person-link-client/src/person_link_client.rs` and `codex-router-cli/src/central_command/approvals.rs`, each whole; the diffs of `connection_machine.rs`, `person_socket.rs`, `error.rs`, the client's `lib.rs` and `approvals.rs` (re-exports), the CLI's `mod.rs`, `lib.rs`, `token.rs` and both manifests; the three accessors added to `RequestView`; the layer policy entry for the CLI | One machine carries a closed set of four person calls; its states and edges are unchanged. A decide ends one of four ways: a reply; refused by central with its reason (definite); unknown with the operation id and its cause, once anything may have been written; not sent. The operation id goes to stderr before the send; stdout carries the result only. The CLI has no direct edge to the approvals protocol crate; the layer policy is untouched; the client re-exports by name. Central, the link protocol and sign-in are unchanged; the protocol crate gained three read-only accessors and nothing else. Met |
| Deciding evidence proves the required behaviour on the declared target | The Verifier's final report at this head and the Implementer's hand-back; my own runs outside a sandbox at this head: the two Keychain tests (2 passed) and the CLI set of 13 (the two sandbox-exec login tests, the two-Serve cleanup test, every `central_command` test), exit 0 | Against real local Tokio central: paging across 101 requests, read, a saved decision with the holder's ending and receipt, a reconnect before the apply and after the commit with the same operation id, a committed decide whose reply is lost or undecodable or of the wrong kind (unknown, then recovered by the same id), a refusal at the upgrade (not sent), a typed refusal for a person without the permission (refused, nothing changed), too late, invalid, not visible, wrong target. Wrong builds red: a new id on retry, a lost reply as a plain failure, a wrong-kind reply accepted, a list that stops at one page, a refusal as unknown, a refusal with no reason. Architecture 123 and the cycle check pass. **Hosted checks were running when this was written; merging waits for them.** Met for acceptance |
| The workstreams work together | The branch contains main `295dc6f10` (link piece 2, version 0.1.161) by a merge commit | Met |
| No prerequisite, proof gap or hold remains without a decision | See limits | Met for the scope accepted |

**Limits, named, for the reviewer to weigh:**

- I did not read `arguments.rs` beyond its diff's shape, the test files (about 1,900 lines), or the test-support stand-in for sign-in that moved into the client crate behind its `test-support` feature (`src/test_support/`, about 700 lines). Whether that feature can reach a shipping build is asked of the reviewer.
- The production builder for these commands (the login Keychain item and system TLS) is not exercised by any test; it is the builder `login` and `workspaces` already use.
- Pull request checks run on Linux only. The macOS-only and sandbox-limited tests were run by me, not by the pair and not by hosted checks.
- Nothing has run against a deployed sign-in or staging central (checks V4 and V8). That needs a signed-in person.
- Answering a provider question from the command line is not built.
- Three corrections during the build came from my own plan: "unknown" was first too narrow, then too broad (a typed refusal is definite), and the CLI's direct dependency on the protocol crate broke the layer policy.

**Not accepted here:** merging; the version (user-facing; the Lead assigns the number at merge).

## Ruling on the reviewer's first finding at `1b7294639` (25 November 2026, 21:11 EST)

Raised by the reviewer (codex-local `01a21354-f3b3-7b62-b539-88d589422092`) while reviewing, and **accepted**: `person_link_client.rs:225-226` returns the definite "refused" for **every** typed refusal read after a write. But the machine replays a decide after a reconnect close. If the first attempt committed at central and its reply was lost, and the replayed attempt is then refused (for example a central fault while it reads the saved decision, `person_link_admission.rs:242-247`), the command would say "the decision was not applied" when it was. My four-way rule did not separate the first attempt from a replay. **My miss again.**

**The rule, corrected.** A typed refusal is definite only for the attempt it answers.

- Refused on the **first** attempt of this call (nothing of it was written before): **refused**, definite, with the reason.
- Refused on a **replayed** attempt (an earlier attempt of the same call may have been written and was not answered): **unknown**, with the operation id and the cause "refused on replay: <reason>", and the retry command. Never "not applied".

The client keeps, for the call in progress, whether an earlier attempt may have been written; that fact, not only "something was written", decides between the two.

**Proof added:** the first decide commits; the old socket closes with "reconnect" without its reply (the existing revision-after-commit case); the replayed decide gets a correlated typed refusal. If no existing failpoint in real central produces that refusal in that order, a one-shot substitution of the second reply in the fixture relay is enough, with the first commit real. Expect "unknown" with the id and the cause, exit class "unknown", the retry printed, and the first operation row and the holder's ending still there; then the retry with the same id reads the saved decision. The first-attempt refusal case stays "refused". **Wrong build:** the replayed refusal reported as "refused".

## Independent delivery review and the Lead's disposition (25 November 2026, 21:14 EST)

Review of pull request 446 at `1b7294639` by codex-local `01a21354-f3b3-7b62-b539-88d589422092` (OpenAI Sol, high; the same lineage as the pair, a different lineage from the Lead; no other reviewer was seated; it reviewed from source and receipts and ran no build, on the Lead's ruling against new build folders): **accept with fixes**. Report: `evidence/2026-11-25-reading-and-checks/review-people-piece-1-code.md`.

| Finding | Lead's ruling | Why |
| --- | --- | --- |
| 1 (P2, new). A refusal of a **replayed** decide is reported as "not applied" although the first attempt may have committed | **Accepted**, ruled in the section above | `person_link_client.rs:225-226`; the client keeps one flag that says only that something was written |
| 2 (P2, inherited from the workspace reader, newly matters for a decide). When the write fails, the client reads once more; if what it reads is the matching reply, it is thrown away and the call ends "unknown" | **Accepted.** | Read by the Lead in `send_attempt`: on a write error the event read next is kept only if it is the reconnect close; every other event, a correlated reply included, is replaced by the write error. A decide that central answered would be reported unknown; a stale reply read there also ends the recovery |
| 3 (P3, new). The plain `read` output prints an option's id and label and hides the option's typed effect and how long it lasts | **Accepted.** | Approvals rule R20: the effect and the lifetime are properties of the choice itself, and nothing is inferred from a label. Two options with the same label and different lifetimes look the same in the plain output; `--json` has the fields |

**The corrections, for the Implementer.**

1. Finding 1 as ruled above: refused on the first attempt is definite; refused on a replay is "unknown" with the operation id, the cause and the retry.
2. Finding 2: after a failed write, an event read from the socket goes through the machine like any other: a reply for the pending correlation and target is the call's answer (a decide reply, or a typed refusal, classed by rule 1); a stale reply is ignored and the read continues within the deadline; the reconnect close replays; only a failed or timed-out read ends the call with the write's error. Prove it with a transport that returns a write error while the peer's matching reply is readable: the decide reports the reply, not "unknown"; and with a stale reply read first: it is ignored.
3. Finding 3: on each option line of the plain `read` output, print the option's typed effect and its lifetime as the protocol states them, including where an answer is stored or lasting and the case the protocol marks unverified. Use the protocol's own fields through the accessors; add a read-only accessor only if one is missing, within the limits already ruled. A fixture with two options that share a label and differ in lifetime must print two different lines.

No version commit yet (the Lead asks for 0.1.163 after pull request 445 is on main). Tell the Lead the new head; the Lead pushes if your host refuses. **The Verifier** rechecks the three at that head. The Lead reruns the macOS batch there.

### Corrections accepted (21:28 EST)

Head `0b661f1e99587d77db8d9c3ba929c51b417d1af9`. Read by the Lead: write progress is one of unwritten, first attempt, replay; a typed refusal after the first write is "refused" and after a replay is "unknown" with the cause "replay refused"; an event read after a failed write goes through the machine and the write's error is only the fallback; the plain `read` prints each option's effect and lifetime, including where it is kept and "not verified"; the failed-write socket exists only under `cfg(test)`. Run by the Lead at this head, in the Implementer's worktree and its normal build folder: the two Keychain tests; the CLI set of 14 (the two sandbox-exec login tests, the two-Serve cleanup test, every `central_command` test); and the Verifier's two selections (client 5, CLI 3). All passed. The Verifier's final report supports the three corrections from source, the fault set-up and those runs; it executed nothing itself at this head because its build folder was gone and a cold rebuild is against the owner's rule of this evening. The reviewer rechecked from source: findings 1 to 3 closed.

**Remaining before merge:** hosted checks on this head; then, after pull request 445 is on main, the Implementer merges main and makes the version commit, 0.1.163.

### The version step (21:34 EST)

Pull request 445 is on main as `3c8dd21f1620c25b78f4c8f4de67593f070e6c83` (version 0.1.162). **For the Implementer, on the Lead's word** (the owner's of 25 November covers merging and the version; nothing is released): merge `origin/main` into the branch (a merge commit, no rebase), then advance the workspace version to `0.1.163` (`Cargo.toml`), update `Cargo.lock` with `cargo update --workspace --offline`, re-bless the published schema snapshot (`BLESS_PROVIDER_OBSERVATION_SCHEMA=1 cargo nextest run -p collaboration-mcp published_schema_matches_the_rust_types`), and add a `RELEASE_NOTES.md` entry in the form of the 0.1.162 entry, in plain words: a signed-in person can list, read and answer approval requests from the command line (`codex-router central approvals list`, `read`, `decide`) over their own connection to Central; a decision whose outcome is not known is reported as unknown with its operation id and the command to run again, and nothing is decided twice. One commit for the version. Build only in your worktree's normal build folder. Run the architecture check and the two crates' tests after the merge of main, since main's Central changed under the fixture. Tell the Lead the head; the Lead pushes if your host refuses. **The Verifier** confirms the version commit touches only the version, the lock file, the schema stamp and the release notes, from source.
