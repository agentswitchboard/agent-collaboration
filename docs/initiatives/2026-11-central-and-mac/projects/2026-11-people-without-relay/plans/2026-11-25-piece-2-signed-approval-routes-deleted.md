# People without relay · piece 2 · Central stops serving a person's approvals over signed HTTP

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 19:58 EST. Base: product main at the time the build starts (today `ca31f9ca5`; pieces in flight touch other crates).

## Governing sources (read these; they win over this plan where they differ)

- The owner, 25 November: "Only the sign-in and authentication should go through the sign-in. And once the sign-in's happened and the WebSocket handoff is done, we shouldn't be going through that." His decision D30 of 23 November ("rip out the types").
- Typed deliverable `../deliverables/del-09-person-websocket.ts`, task "signed-approval-route-and-its-generated-types-deleted".
- The closure inventory at `ca31f9ca5`: `../../../evidence/2026-11-25-reading-and-checks/signed-approval-closure.md` (185, 82 and 8 rows). It is a helper's collection. Where it and the code differ, the code wins and you tell the Lead.

## What the Lead read himself

- `collaboration-central-core/src/organization_signin_http.rs`, whole: lines 62-81 mount the three routes (`ApprovalPersonRoute::ALL`) and call `person_approval_http::forward`. The five administration routes and the five internal routes beside them are not part of this piece.
- `fleet-signin/src/approval_person_wire.rs`, whole: the route enum; the three request records; `ApprovalPersonOperation`; `ApprovalIntent` with its canonical text and digest.
- `central-person-link/src/lib.rs:82`: the websocket path builds those same request records and `ApprovalPersonOperation`. They are central's internal commands now, whatever the module is called.
- `fleet-approvals/src/approval_store_person_decide.rs:36-125`: **the decide intent's digest is stored.** A new decision saves it as the operation's content digest; a repeated operation is replayed only when the digest matches the stored one, and is an operation conflict otherwise. The websocket path uses it too.

## What this piece is, in one paragraph

Delete what only the three signed HTTP routes use. Keep, untouched in behaviour, everything the person's websocket uses, including the stored decide digest and the stored reply forms. Then make the names true: types that are no longer a "sign-in wire" stop saying they are. Central's other signed routes (workspaces, change records, revoking a Mac) stay until their callers move; that is a later piece.

## Assignment

- Task guidance: **Designed Outcome**. Span: **Cross-domain** (central's core, the Cloudflare entry, sign-in verification, the approvals store, the conformance fixtures, the generated contract).
- Product repository only. No change to the sign-in repository: its copied contract is older and holds no approval family.

## The cut

1. **Delete, HTTP only** (closure table 1, rows marked "HTTP only"): the three routes and their mount; `person_approval_http.rs` (`forward`, `respond`, the preflight and its refusal); `ApprovalPersonRoute` and its methods; `ApprovalPersonVerificationInput`, `VerifiedApprovalPersonRequest`, `PersonRequestVerifier::verify_approval`, `SignInVerification::verify_person_approval` and its implementation; `OrganizationSignInPort::person_approval` and both implementations; `WorkspaceRuntime::apply_person_approval_request`; `PersonApprovalApplication::from_signed_request`; the Cloudflare entry's approval allowlist and preflight branch (`organization_signin_link.rs`); `ApprovalListIntentParams` and `EmptyApprovalIntentParams` with the list and read arms of `ApprovalIntent`, once nothing builds them.
2. **Keep, used by the websocket:** the three request records, `ApprovalPersonOperation`, the admission types, `admit_person_link_approval`, the application and store path, and the **decide arm of the intent with its canonical text and digest, byte for byte**. Drop from the kept records only what the HTTP body needed (their named-map deserializers and the wire-export derives), if nothing else uses them.
3. **Keep, shared with the other signed routes:** the person proof verifier, the used-proof table and its queries. Do not touch them.
4. **Names.** `fleet-signin/src/approval_person_wire.rs` is described as "the private sign-in wire for a person's approval requests and replies". After the cut it holds central's internal approval commands and the decide digest. Rename the module and fix its documentation so a reader is not told there is a wire. Do not rename the types unless their name states HTTP or signing; say what you renamed and why.
5. **The generated contract.** Remove the export roots of the signed approval family (the three request records, the three reply unions as sign-in roots, `ApprovalIntent` and its descendants); `FleetPermission` stays, since the person's claims still reach it. Regenerate `collaboration-central-core/contracts/central-sign-in.ts` with the repository's own generator, never by hand. Remove the TypeScript specimens for the family. Rewrite or delete `contracts/approval-person-results.md` so it describes only what central still serves, and fix `contracts/README.md`.
6. **The pins that must survive.** Two stored forms are pinned today by fixtures that also serve the HTTP specimens: the decide intent's canonical text and digest (`approval-intent-vector.json`), and the closed reply strings that retained answers are stored as (`approval-person-reply-vectors.json`). Keep a Rust test that pins the **decide** vector and the reply vectors to their present bytes. The list and read intent vectors go with their arms.

## Tests: delete only what tests a deleted thing

The conformance suites run named cases through a "signed" wrapper (HTTP) and a "socket" wrapper. For each signed case in closure table 2:

- **A case about the HTTP request itself is deleted:** method and header preflight, missing, bad, replayed or expired proof, tampering with a signed field, the request-time watermark, address parsing.
- **A case about central's behaviour that also has a socket case keeps the socket case.**
- **A case about central's behaviour with no socket counterpart is moved to the socket before its HTTP form is deleted.** The inventory names at least these: exact fractional times stored and replied on list, read and decide (`stored_milliseconds_round_trip_on_all_routes`); an ended request hidden at the retention cutoff across list, read and decide (`ended_person_approval_is_hidden_at_the_retention_cutoff`, both hosts); a committed decision whose publication fails, where the holder still gets its ending and a retry reads the retained answer (`tokio_releases_committed_person_ending_when_alarm_publication_fails`); the applying deadline crossed during a hold; an inactive person; a missing or outdated authorization floor. Check each against the socket cases first; where the socket already proves the same behaviour, say which case does.
- The mixed case that decides over HTTP and replays over the socket becomes socket only.
- Write the disposition of **every** signed case in the hand-back: deleted (why), kept as socket case (which), or moved (new name).

## Proof (the Verifier challenges these before the build and observes them after)

- **Gone.** On both hosts, a request to each of the three paths gets what any unknown private path gets. The Cloudflare entry no longer treats them specially.
- **Nothing a person's websocket does changed.** Every socket case passes with its assertions unchanged.
- **The stored digest did not move.** The decide vector's canonical text and digest are byte-identical before and after; a decision saved by the base revision is replayed by the candidate (a row written with the old code, read with the new, in one test), and the same operation id with a changed answer is still a conflict.
- **The retained replies did not move.** The reply vectors are byte-identical.
- **The contract.** The generator's output is committed and its drift check passes; no approval request, reply or intent type remains in `central-sign-in.ts`; the remaining roots are unchanged byte for byte.
- **The other signed routes still work:** their existing cases pass unchanged.
- **Wrong builds these must fail:** the decide canonical text changed by one field order; a reply variant renamed; a socket case that silently fell back to HTTP (the wrapper must have no HTTP path left to fall back to).

## Ending checks

- `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` and `cargo nextest run` on each touched crate and the conformance suites on both hosts as the repository runs them; the contract checks named in CI; the architecture check and the cycle ratchet. Counts and exit codes in the hand-back.
- No file over 1,000 lines. No source-scan test. No wall-clock waits. No Python. No new table, column, CHECK or trigger. The repository is public.

## Stop and return to the Lead when

- anything in the "keep" lists would have to change behaviour, or a stored form (the decide digest, a retained reply, a table) would change;
- a signed case tests central behaviour that cannot be driven over the socket;
- the generated contract loses a root outside the approval family, or the sign-in repository would need a change;
- the rename reaches a crate outside central's own.

## Release and deploy

Central only; the Router's commands are unaffected. Whether the workspace version advances is decided by the Lead at merge (the routes have no caller on sign-in's main). Deploying central's staging Worker afterwards is a separate step the Lead commissions; nothing touches production.

## What changed after the plan review, and why (25 November 2026, 20:06 EST)

Plan review by codex-local `01a20e65-83b7-7711-a1c6-587889edf97d` (source only): **ready with changes**. Report, to be read whole by the pair, with its file and line references: `../../../evidence/2026-11-25-reading-and-checks/review-people-piece-2-plan.md`. All six changes are accepted by the Lead and are part of this plan. Where they and the text above differ, they win. In short:

1. **The stored answer is pinned by the real writer, not only by vectors.** The decide vector stays as the digest pin (operation tag, version 1, organization, target, operation id, complete answer). When the list and read arms go, both callers of the decide digest (a new decide, and a replay after permission loss) use one decide-only entry point. The reply vectors pin canonical shapes, but the log stores the answer with a direct serialization, so they would not catch a change in what is written. Add raw store evidence: a committed fixture of the approval, actor and operation-log rows as the **base revision's writer** wrote them, with where they came from; the candidate replays them over the socket without rewriting them (same answer; a changed answer is a conflict; exact recovery after the permission is lost); and a **fresh write by the candidate** is compared byte for byte with the base's stored answer and digest, so a writer-only change fails. The wrong build changes an emitted canonical field or the ordering algorithm; reordering Rust fields alone is not a wrong build, because the keys are sorted. The used-proof table, its SQL and its existing rows are not touched or purged; the three routes simply stop writing to it.
2. **The test cut, case by case**, is the table in the review's section 2. Approval calls in the fixtures require a socket; the optional HTTP fallback in `SignedRequest::send`, `post_after_verification` and the transport-dependent proof-count adapter are removed, while private HTTP stays for fixture setup and for the authorization-revision route. The statement "every socket case passes with its assertions unchanged" has one named exception: the mixed case now makes its first call over the socket too, and its signed-proof count goes from one to zero. Missing or outdated floor and an inactive person are proven at the socket's admission (empty 401) and, for standing lost on an open connection, by a reconnect with no approval change; the old signed bodies for those are gone with their transport.
3. **More dead leaves, and live ones with similar names.** Also delete: the signed-only `reserve_approval_proof` adapter and the reservation plumbing it fed, `decide_retained_approval_admission`, the `ApprovalInput::Signed` branch, `PersonApprovalAnswer::Unauthenticated`, and the public re-exports of the HTTP preflight. Keep: `VerifiedApprovalDecideRetry`, `RetainedDecisionRequest`, `apply_person_command`, `commit_person_approval`, the socket's expired and refresh-required reconnects, the shared named-map decoder and the socket's strict Serde implementations. This corrects "the cut" item 2 above: do not drop the named-map decoding from the kept records.
4. **The contract, exactly.** Seven roots go: the three requests, the three replies, `ApprovalIntent`, with what only they reach. `FleetPermission` stays as an explicit root with its positive and negative specimens. Also remove the two `ApprovalListReply` entries in the separate negative specimen generator, which CI runs by name. Keep the Rust test that rejects a reply with its continuation missing, and leave the approval-request and Mac capability contract checks alone.
5. **"Gone" is proven at the real private entries.** A formerly valid POST to each path gets 404 with an empty body: on Workerd through the sign-in origin with the private entry's own marker (so a gateway's or the object's 404 cannot pass); on Tokio through the real private Unix listener. Each host also shows one remaining private operation still answering.
6. **More stops.** Return to the Lead if the build base changed any inventoried boundary without the closure being checked again; if the base writer's real rows cannot be obtained for the replay proof; if keeping an invariant would change what the socket refuses, commits or delivers to the holder; if a fixture loses the ability to observe something an old test observed; or if the approval-request or Mac capability artifact changes. A replay proven only against the candidate's own writes, an HTTP-shaped helper kept for convenience, or a gateway 404 does not close these.

**Base for the build:** product main `c253c97b4b9d41c26feb6b320eb474e940bddb1b` (pull request 443 merged after the closure was taken at `ca31f9ca5`). That merge touched the ACP runtime, the Host and the harness contracts crate, none of the files in the closure; the Implementer confirms this with `git diff --stat ca31f9ca5 c253c97b4` against the closure's file list before starting, and says so.

## Proof, sharpened by the Verifier's challenge before the build (accepted by the Lead, 25 November 2026, 20:11 EST)

Both of the Verifier's conditions are accepted as written (its entries file: `codex-router.verify-central-signed-approvals-removed/tmp/2026-11-25-people-piece-2/entries-verifier.md`). **The Implementer's hold on the deletions is lifted once the capture below is committed.**

1. **The base writer's rows.** Captured at unmodified main `c253c97b4` from the existing mixed case's first successful signed decide through the real Tokio Unix listener, snapshotting the owning rows before the floor changes. The same approval and operation go from waiting with no log row to ended with exactly one. The committed fixture holds the raw answer text and the digest, the linked approval, the actor identity and its person mapping, and the people destination or the exact setup that recreates it. Its provenance is recorded beside it: the base commit, the capture-only harness change (kept as a receipt under `tmp/`, **not** committed to the branch), the test, its counts and exit code, and the fixture's hash. The fixture carries test identities only; this repository is public. On the candidate, over the socket and against those rows: a permitted exact replay, a permitted changed answer (conflict), then exact recovery after the permission is lost; afterwards the same raw rows are read back unchanged. In a separate fresh fixture, a matching write by the candidate is compared with the base's raw answer and digest.
2. **Gone, at the private entries.** On both hosts: each formerly valid bounded POST, the same answer as an unknown private path (404, empty body), and one remaining private operation that still succeeds. On Workerd through `signin_origin()`, requiring the entry's marker header; the marker shows the request went through the entry, not that the entry produced the 404, so each removed path is **also** probed with a bounded malformed address and proof headers present, expecting a marked empty 404. A build that leaves a path on the allowlist answers 400 there, and that wrong build must be shown red. On Tokio through the fixture client on the dedicated private Unix socket, reading raw bytes.

## Lead acceptance · pull request 445 at `3d3f1c62fceaaff2993891775f59d586185ab369` (25 November 2026 20:52 EST)

Written by the Lead before the independent delivery review. It accepts the implementation scope below; it does not merge. Each condition names what I opened myself.

| Condition | What I opened | Judgment |
| --- | --- | --- |
| The scoped outcome matches the owner's intent | The owner's words of 25 November and D30; the plan's cut | Central no longer serves a person's approvals over signed HTTP; the websocket path is the only one. Met |
| The implementation respects the agreed ownership and contracts | The new module `fleet-signin/src/approval_person_commands.rs`, whole; the diffs of `fleet-signin/src/lib.rs`, `person_proof.rs`, `person_proof/admission.rs`, `person_proof_store.rs`; the diffs of central's `organization_signin_http.rs`, `person_approval_application.rs`, `person_link_admission.rs`, `workspace_host.rs`, `lib.rs`; the Cloudflare entry `organization_signin_link.rs`; the pin test `approval_person_commands_test.rs` | The three routes, their mount, the preflight, the signed verification input and the signed branch of the application are gone. The module is now named for what it holds, "central approval commands and the retained decision fingerprint". The decide digest is computed by one decide-only entry point over the same keys (operation, v, organization, target, operationId, params.answer), pinned by the kept vector. In the shared proof code only the approval-only adapter and the admission variant with no permission were removed; `decide_admission` for the other signed routes is the same check with its permission always required. The private entry's allowlist lost only the three paths. Met |
| Deciding evidence proves the required behaviour on the declared target | The Verifier's final report at this head; the Implementer's final result; my own run of the five process-lifecycle tests outside a sandbox (5 passed, run `a0e64f34`) | Verifier's own runs: Tokio 163, Workerd 165 plus the holder delivery case, contract and vector 11, all passed. Both private entries answer an empty 404 for formerly valid requests and for the malformed-address probe; a signed workspace list still succeeds. Both hosts replay the base writer's captured rows, conflict on a changed answer, recover after the permission is lost and leave the rows identical; a fresh write matches the base's raw answer and digest. The contract lost seven roots and 97 dependent declarations; the 118 kept ones are byte-identical. Four wrong builds rejected. Implementer: 830 native, architecture 123, the cycle check. **One hosted job timed out in an unrelated Host test (`provider_cache_warm::cache_warm_runs_through_host_composition`, 60 s); it is being rerun. Merging waits for a clean hosted run.** Met for acceptance |
| The workstreams work together | The branch is two commits on main `c253c97b4`; main has since gained pull request 444 (link and custody crates, no overlap with this change's files) | Met; the branch merges main before the merge |
| No prerequisite, proof gap or hold remains without a decision | See limits | Met for the scope accepted |

**Limits, named, for the reviewer to weigh:**

- I read the new module and the diffs listed above. I did not read `fleet-signin/src/approval_person_admission.rs` whole (192 lines removed, the websocket admission kept), `organization_signin_port.rs` (99 removed), the `fleet-approvals` renames, or any conformance test file (about 835 added and 1,100 removed lines of tests).
- The disposition of the 25 signed test cases was checked by the Verifier, not by me.
- The Verifier's wider verification package run had 23 failures it attributes to its sandbox and to two unrelated file-watch limits; not part of this proof, not rerun by me.
- Nothing was deployed. Central's staging Worker still serves the three routes until it is redeployed.

**Not accepted here:** merging; the version. My reading: the removed routes are served by `codex-router central serve` in the released binary, so this is a change to what the shipped program does, and the version advances at merge even though sign-in's main never called them. The reviewer is asked.

## Independent delivery review and the Lead's disposition (25 November 2026, 21:02 EST)

Review of pull request 445 at `3d3f1c62f` by codex-local `01a20e65-83b7-7711-a1c6-587889edf97d` (OpenAI Sol, high; the same lineage as the pair, a different lineage from the Lead; no other reviewer was seated): **accept with fixes**. Report: `evidence/2026-11-25-reading-and-checks/review-people-piece-2-code.md`. It found no product regression, ran 110 tests of its own, and agrees the version advances at merge.

| Finding | Lead's ruling | Why |
| --- | --- | --- |
| 1 (P3, new). `contracts/approval-person-results.md` says applying a call rechecks the upgrade bearer, and that an invalid upgrade always answers an empty 401 | **Accepted.** | The bearer is checked once, at the upgrade; an open connection is judged by its admitted session expiry, its authorization snapshot's expiry and the live floors, at each approval transaction. A request with no upgrade headers gets 426 on Cloudflare. A wrong contract document would lead a client to rebuild a good connection, or a maintainer to add a check that should not exist. |
| Coverage limit it names, not a finding: the kept decide vector exercises an unproven call, and the captured rows an offered option; no fixed bytes cover a **question** answer | **Accepted as a small addition.** | The digest is stored for question decisions too. One more vector closes it while the base writer can still produce it. |

**The correction, for the Implementer.**

1. In `crates/collaboration-central-core/contracts/approval-person-results.md`: say that the bearer is verified at the upgrade only; that after the upgrade the connection's admitted session expiry and authorization snapshot expiry apply, with the live floors checked in each approval transaction; that an empty 401 is the answer to a refused bearer or standing on a well-formed upgrade request; and that a request without upgrade headers is answered as the host answers any non-upgrade request (426 on Cloudflare; say what Tokio answers, from the code).
2. Add a second decide intent vector for a **question** answer that carries each value kind (selected options, text, number, boolean) and one for a declined question, with canonical text and digest produced by the **base** code at `c253c97b4` (the capture-only route you used for the rows; keep the receipt under `tmp/`, do not commit the capture change). The existing pin test asserts them. If the base cannot produce them without more than the capture-only change, stop and say so; the piece is not held for this.
3. Then, on the Lead's word (the owner's of 25 November covers merging and the version; nothing is released): merge `origin/main` into the branch (a merge commit, no rebase; main is at `295dc6f10`, version 0.1.161), advance the workspace version to `0.1.162` (`Cargo.toml`), update `Cargo.lock` with `cargo update --workspace --offline`, re-bless the published schema snapshot (`BLESS_PROVIDER_OBSERVATION_SCHEMA=1 cargo nextest run -p collaboration-mcp published_schema_matches_the_rust_types`), and add a `RELEASE_NOTES.md` entry in the form of the 0.1.161 entry: central no longer serves a person's approval list, read and decide over signed HTTP; a person's own connection to central carries them. Separate commits for the document, the vectors and the version. No tag, no release.

**The Verifier** checks the document against the code it describes, reruns the pin test, and confirms the version commit touches only the version, the lock file, the schema snapshot's stamp and the release notes.

**After that** the Lead merges once hosted checks pass on that head. If pull request 446 merges first it takes 0.1.162 and this one takes the next number; the Lead says which before the version commit is made.

### Correction read by the Lead (21:13 EST)

Head `801d7d781fc41f785a6999bf3e6a63fbfa683a40`. Read by the Lead: `797e8d558` rewrites the contract document's paragraph (the bearer is verified only at the upgrade; a refused bearer or standing on a well-formed upgrade gets an empty 401; a plain GET gets 426 on Cloudflare and 400 on Tokio; each approval transaction checks the admitted session expiry, the snapshot expiry and the live floors). `26cd364e1` replaces the single decide vector with a file of vectors that adds a question answered with four value kinds and a declined question, produced by the base writer at `c253c97b4` in this worktree's normal build folder. `40775d20b` merges main `295dc6f10`. `801d7d781` is the version, 0.1.162: the manifest, the lock file, the schema stamp and the release note only. Merge waits for the Verifier's check of these and the hosted checks on this head. Pull request 446 takes the next number, 0.1.163.
