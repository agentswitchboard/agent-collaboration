# DEL-04 sensitivity and review-checks receipt

Head: `77c988a` (Remediation 4, F6 workspace-scoped cursor; unsigned after two
1Password signing failures). Remediation 3 is `7b2fb87a2`. The Remediation 4
rows below were observed against `77c988a` with a clean tree before each
mutation; after every restore `git diff --exit-code` exited 0.
Base for review checks: `fe73505628cf6fa0fd0bac088437e58c549d19f7`.
Recorded by the Implementer on 2026-12-07. Every row below is a deliberate
mutation of production (or client/CLI) code, an observed failing run, and a
restore checked with `git diff` before the commit. No mutation is in any commit.

## Sensitivity: observed red and restore

### Remediation 3 (this run, exact output observed)

| # | Guard class | Mutation | Test run | Observed red | Restore |
|---|---|---|---|---|---|
| R3-1 | F2 pair scope before request log, Tokio | `workspace_collaboration_requests.rs`: `if let Some(refusal) = self.collaboration_scope_refusal(..).await? && false` | `collaboration-central-tokio --test integration bilateral_lifecycle_governance_idempotency_non_person_and_reopen` | exit 100; `workspace_collaboration_support.rs:264`: outsider Accept under retained operation `…0c1f` (3103) answered `Refused { RequestIdReused }`, expected `Refused { CollaborationNotFound }` | guard restored; same filter 6/6 pass |
| R3-2 | F2 pair scope before request log, Workerd | same mutation, `test-support` Worker bundle rebuilt from the broken source | `collaboration-central-cloudflare --features test-support -E test(workspace_collaboration)` | exit 100; `workspace_collaboration_support.rs:250`: same `RequestIdReused` vs `CollaborationNotFound` under `…0c1f` | guard restored, bundle rebuilt from restored source; Workerd groups 19/19 and 45/45 pass |
| R3-3 | F8 migrated-null replay (V3), Tokio | `fleet-actor-identity/src/session_reattach_service.rs`: replay generation check gains `&& existing.authorized_membership_generation.is_some()` (a NULL incarnation stops refusing) | `collaboration-central-tokio owner_membership_fencing` | exit 100; `owner_membership_fencing.rs:195`: replay answered `Authorized { … }`, expected `Refused { NotPermitted }` | guard restored; `git diff` empty for the file; scenario passes on Tokio and Workerd |
| R3-4 | Mutual-removal race (V3): removed caller refused before target checks | `workspace_governance/membership_requests.rs`: `NotMember` / `NotWorkspaceManager` caller guards apply only when the caller has no row at all (`&& caller_row.is_none()`) | `collaboration-central-tokio workspace_membership_races` | exit 100; `workspace_membership_races.rs:112`: second entrant got `Refused { LastWorkspaceManager }`, expected `Refused { NotMember }`. Both entrants reached the guard; only the last-manager count stopped the second | guard restored; `git diff` empty; races 2/2 pass |
| R3-5 | F6 closed `membersPage` JSON contract | `workspace_members.rs`: `if json && false` on the one-page JSON branch | `codex-router-cli --features keychain-test-support membership_commands_walk` | exit 100; `workspace_members_test.rs:112`: printed output does not parse as `WorkspaceMembershipReply` (`expected value`) | restored; CLI 422/422 |
| R3-6 | Person creator wire (F1 fallout in CI) | none needed: PR #530 `Test Rust workspace (2/2)` already failed `eight_stalled_notices_…` and `fifty_six_stalled_other_calls_…` on the old `{"kind":"owner"}` fixture | `switchboard-central-link` | CI red (hosted) | fixture now names `{"kind":"person","personId":…}`; 87/87 |

### Remediation 2 (observed in that run; Tokio unless stated)

| # | Guard class | Mutation | Observed red | Restore |
|---|---|---|---|---|
| R2-1 | Client: replayed write under live-authority refusal stays `PossiblyApplied` | `membership_calls.rs`: `refuses_live_authority(..) && false` | `membership_calls_test` failed (refusal reported as a definite `Reply`) | restored; client 5/5 |
| R2-2 | CLI exit code for a refused write | `Refused` mapped to `Done` | CLI lifecycle failed on the exit-3 assertion | restored |
| R2-3 | Registration floor recheck (V3 floor-loss at same generation) | `session_owner_create.rs` `owner_witness_refusal`: `\|\| false && !self` | dispatcher case 4b answered `Registered`, expected `Refused { CreatorNotAllowed }` | restored |
| R2-4 | Last-manager guard under competing self-leave | `other_org_active_managers(..) + 1` | both managers `Left`; race test red | restored |
| R2-5 | Owner decision visibility after removal (V4) | `owner_sees_workspace` true for any membership row, removed included | red at the new removal step: replay answered `recorded`, expected `notFound` | restored |
| R2-6 | Three post-removal surfaces (collaboration, bot, allowance) and three V5 paging guards | one mutation per guard, by the delegated helper | each reported red on Tokio by the helper; I did not re-observe them | restored; `git diff` empty before commit `73ae2ffd1` |

### Remediation 4 (fresh, exact output observed; every row exit code 100 from nextest)

Commands are `env -u CC -u CXX cargo nextest run -p <package> --status-level fail --final-status-level fail -E "<filter>"`
(`codex-router-cli` adds `--features keychain-test-support`; Host and CLI runs
also unset `CODEX_ROUTER_HOST_INHERITED_LOCK`). Restore check for every row:
`git diff --exit-code --stat` printed nothing, exit 0.

| # | Guard class | Mutated `file:line` | Package / filter | Observed failure | Restore |
|---|---|---|---|---|---|
| R4-1 | F6 cursor keeps its own workspace | `codex-router-cli/src/central_command/workspace_members.rs:193-195`: `after` rebuilt as `MembershipCursor { workspace_id: <target --workspace-id>, membership_id: cursor.membership_id }` | `codex-router-cli` / `test(/workspace_members::tests::membership_commands_walk/)` | `workspace_members_test.rs:420`: Workspace A's cursor on Workspace B answered `(0, Done)` with B's page, expected `(3, Refused)` `invalidCursor` | restored before commit `77c988a`; CLI 5/5 |
| R4-2 | F7 withdraw ownership before retained conflict | `collaboration-central-core/src/workspace_governance/join_requests.rs:114`: `if !owned && false` | `collaboration-central-tokio` / `test(/workspace_join_request_guards/)` | `workspace_join_request_guards.rs:87`: outsider reusing a retained operation got `Refused { OperationConflict }`, expected `Refused { JoinRequestNotFound }` | clean |
| R4-3 | F3 visibility before `SessionEnded` | `fleet-actor-identity/src/session_reattach_service.rs:156`: inserted `if matches!(stored, SessionState::Ended { .. }) { return refuse(Refusal::SessionEnded {}); }` ahead of the membership check | `collaboration-central-tokio` / `test(/owner_membership_fencing/)` | `owner_membership_fencing.rs:132`: an ended session in the unjoined workspace answered `Refused { SessionEnded }`, expected `Refused { SessionNotFound }` | clean |
| R4-4 | F4 shared corrupt-row decoder (removal pair) | `workspace-model/src/workspace_membership/stored_membership.rs:91`: `_ => return Err(MembershipColumn::RemovalPair)` became `_ => None` | `fleet-actor-identity` + `fleet-approvals` / `test(/membership_decoding/)` | both red. `owner_create_membership_decoding.rs:85`: the damaged Owner row **registered a session** (`Ok(Answered(Registered { … }))`); `person_membership_decoding.rs:68` (`approval_workspace_scope` consumer): `workspace_members.removal_pair: Ok(())` instead of corrupt | clean |
| R4-5 | F5 `CreateWorkspace` answer loss stays unanswered | `collaboration-central-core/src/person_link_admission.rs:268`: `committed_write_reply::<CreateOrganizationWorkspaceRpc>(..)?` became `organization_read_reply::<CreateOrganizationWorkspaceRpc>(..)` | `collaboration-central-tokio` / `test(/organization_signin::setup::recovery/)` | `lost_create_answer_recovers_identical_result_after_reopen`: `createOrganizationWorkspace was answered instead of closed: … {"kind":"refused","reason":{"kind":"centralFault"}}` | clean |
| R4-6 | F1 final handoff recheck | `collaboration-central-core/src/person_link_admission/session_create.rs:138`: `if current != Some(created.membership_generation) && false` | `collaboration-central-tokio` / `test(/tokio_person_create_session_fencing/)` | `person_create_fencing.rs:197`: "OwnerLeaves after registration must not disclose the session"; got `Answered { … Created { … session_id: "owner-left-late" … } }`, expected `Refused { NotPermitted }` | clean |
| R4-7 | F1 Mac attribution | `switchboard-session-registration/src/remote_create_registration.rs:227`: `central-person:` label became `central-parent:` | `codex-router-host` / `test(/remote_created_sessions_enforce_d76_settings_authority/)` | `hardening_cases.rs:242`: stored creator `HumanId("central-parent:…d202")`, expected `HumanId("central-person:…d202")` | clean; case 1/1 green after restore |
| R4-8 | V3 three surfaces (representative: collaboration write gate) | `collaboration-central-core/src/person_link_admission/workspace_content.rs:142`: membership condition gained `&& is_read`, so writes skip it | `collaboration-central-tokio` / `test(/tokio_removed_manager_write_refusals/)` | removed manager's fresh Propose answered `Done { Proposed … }` and the retained one replayed `Proposed`, both expected `Refused { NotPermitted }`; "tables changed by the refusals: `workspace_collaborations`, `runtime_request_log`" | clean |
| R4-9 | V5 machine page: hidden allowances chosen before limit and budget | `collaboration-central-core/src/person_link_admission/machine_management.rs:53`: scope condition gained `\|\| true` (every caller sees every workspace's allowances) | `collaboration-central-tokio` / `test(/joined_machine_page/)` | the Member's page carried the hidden 512-allowance machines (`fb01 x512 … fb08 x512`) and stopped at `next fb08` | clean |
| R4-10 | V3 serialization: the organization turn | `collaboration-central-core/src/workspace_governance.rs:148`: removed `let _turn = self.execution.take_central_turn().await;` from `execute_workspace_membership` (no yield needed: the store reads already yield) | `collaboration-central-tokio` / `test(/workspace_membership_races/)` | both red. Competing self-leave: **both** managers `Left` (zero remain), expected one `Left` and one `LastWorkspaceManager`. Mutual removal: **both** `Removed`, expected one `Removed` and one `NotMember` | clean |

After all ten restores on the clean tree:
`-p collaboration-central-tokio -p fleet-actor-identity -p fleet-approvals -p workspace-model` 1289/1289,
Host F1 case 1/1, CLI 5/5.

### Approval guard witness groups (G13, G18, G21, G22, G23, G40, G47, G64)

The default guard manifest names these witnesses, as printed by
`node verification/tooling/verify-approval-guards.ts --list` (exit 0):

| Group | Witness tests |
|---|---|
| G13 provider route admission | `fleet-approvals::approval_store_guards::an_ended_parent_remains_destination_but_cannot_act` |
| G18 stopped marker digest | `fleet-approvals::lifecycle::stop_marker_binds_contents_and_deadline_wins_a_matching_waiting_stop` |
| G21 stopped marker replay | same as G18 |
| G22 waiting stop digest family and clock | `fleet-approvals::guard_witness_reducer::a_stop_with_other_contents_neither_ends_a_waiting_request_nor_closes_an_owed_ending`; G18's witness |
| G23 ended stop digest family and owed | G22's reducer witness; `fleet-approvals::delivery::a_standing_stop_closes_only_unpaid_delivery_and_keeps_the_original_ending` |
| G40 session decisions that need a person | `fleet-approvals::guard_witness_session_reads::a_late_decision_needing_a_person_times_out_instead`; `collaboration-central-tokio::…::parent_approval_calls::decide_requires_person` |
| G47 forward current parent and deadline | `fleet-approvals::approval_atomicity_session::a_fresh_late_pass_on_rolls_back_its_timeout_and_reply`; `collaboration-central-tokio::…::parent_approval_calls::ended_next_parent_retains_the_pass` |
| G64 authority ending state and precedence | `fleet-approvals::guard_witness_authority::a_run_retirement_leaves_a_received_delivery_alone`; `fleet-approvals::scope::ending_one_session_settles_its_whole_batch_and_rejects_an_unavailable_first_raise` |

Observed:

- All ten witnesses on the unmodified tree:
  `env -u CC -u CXX cargo nextest run -p fleet-approvals -p collaboration-central-tokio -E "test(an_ended_parent_remains_destination_but_cannot_act) | test(stop_marker_binds_…) | … | test(ending_one_session_settles_…)"`
  gave **10 passed**, 1117 skipped, exit 0.
- The manifest and removal tooling's own tests: `env -u CC -u CXX pnpm --dir verification test`
  gave **1566 pass, 0 fail**, exit 0. These include manifest validation (duplicates,
  disorder, unchanged anchors), `--all` refusing an unwitnessed group, zero-match
  selectors, "only a compiled run failing the sole named test with its own signal
  is proven", and mutation applied then restored even when the run throws.
### Approval guard removal proof (scratch worktree at `77c988ab1`, overlay empty)

The tool takes one comma-separated `--guard` list (a repeated `--guard` is
refused). Its default scratch root is `target/guard-witness`, which it builds
into `target/guard-witness/target`; it refuses the live `target`. I warmed that
directory first (dependency graph only, not workspace-crate artifacts the
removals touch):
`env -u CC -u CXX CARGO_TARGET_DIR=target/guard-witness/target cargo build --tests -p fleet-approvals -p collaboration-central-tokio -p central-link-call-composition`
finished in 45.7 s.

| Batch | Command | Exit | Receipt |
|---|---|---|---|
| 1 | `env -u CC -u CXX node verification/tooling/verify-approval-guards.ts --guard G13,G18,G21,G22 --receipt tmp/del04-approval-guards-batch1.json` | **1** | groups `proven 3, wrong_signal 1`; removals `proven 4, wrong_signal 1` |
| 2 | `env -u CC -u CXX node verification/tooling/verify-approval-guards.ts --guard G23,G40,G47,G64 --receipt tmp/del04-approval-guards-batch2.json` | **0** | groups `proven 4`; removals `proven 8` |

All 13 removals:

| Group | Site | Status |
|---|---|---|
| G13 | provider session ended | **proven** (12.1 s) at `d3a5e2a`, reducer witness (below); `wrong_signal` (27.5 s) in batch 1 with the old store-level witness |
| G18 | marker raise digest | proven (10.3 s) |
| G21 | marker stop digest | proven (4.8 s) |
| G22 | waiting stop digest | proven (10.6 s) |
| G22 | waiting stop deadline | proven (5.1 s) |
| G23 | ended stop digest | proven (9.5 s) |
| G23 | owed stop closes delivery | proven (10.1 s) |
| G40 | a person is required only before the deadline | proven (11.1 s) |
| G40 | waiting request needs person | proven (66.9 s) |
| G47 | pass-on deadline | proven (9.9 s) |
| G47 | pass-on current parent | proven (53.0 s) |
| G64 | authority end closes only owed delivery | proven (9.4 s) |
| G64 | deadline wins over authority end | proven (9.4 s) |

**G13: 13/13 removals now proven.** Commit `d3a5e2a` (unsigned after two
1Password failures) points G13 at the reducer-level witness
`fleet-approvals::scope::ending_one_session_settles_its_whole_batch_and_rejects_an_unavailable_first_raise`,
which feeds `ProviderSessionAvailability::NotAvailable` directly. Its assertion
at `tests/integration/scope.rs:91` now carries the signal "a first raise from an
unavailable provider session was not refused as session ended", which is also the
manifest's `expectedFailureSignal`. Gates at `d3a5e2a`: fmt clean, `fleet-approvals`
Clippy `-D warnings` clean, `fleet-approvals` nextest 329/329,
`pnpm --dir verification run check` exit 0, `pnpm --dir verification test`
1566/1566 exit 0.

`env -u CC -u CXX node verification/tooling/verify-approval-guards.ts --guard G13 --receipt tmp/del04-approval-guards-g13.json`
exited **0**: `G13 provider session ended: proven (12.1s)`, groups `proven 1`,
removals `proven 1`, source commit `d3a5e2a5f46475f17f3717693ea0b01030f57f17`,
empty overlay. The removal's own failure: `scope.rs:91:9` "a first raise from an
unavailable provider session was not refused as session ended";
`left: Raise(Receipt { … })`, `right: Raise(SessionEnded)`.

Why the store-level witness could not prove it (kept for the record). The manifest removes
`ProviderSessionAvailability::NotAvailable => return … SessionEnded` in
`fleet-approvals/src/approval_lifecycle.rs` and expects the witness
`approval_store_guards::an_ended_parent_remains_destination_but_cannot_act` to
fail with "a raise routed to an ended parent was not refused as session ended".
The witness did fail, and its baseline passed, but earlier and differently:
the raise now goes on to the save, which refuses it as
`Store(Corrupt { reason: BadValue { column: "approval_requests.workspace_id" } })`.
The fixture's `outcome.unwrap()` at `approval_store_fixture_support.rs:88`
panics before the test's own assertion at `approval_store_guards.rs:212`.
So with the route guard gone the raise still fails closed (nothing is saved),
but through the workspace-provenance decode rather than through `SessionEnded`.
This PR changed that path (`approval_store_holder_commands.rs` +69/−,
`approval_store_writes.rs`, new `approval_workspace_scope.rs`), so DEL-04 most
likely moved this failure ahead of the named assertion (not confirmed at the
base commit). A fixture fix cannot reach that assertion either:
`resolve_first_raise` (`approval_store_holder_commands.rs:350-404`) decides
availability from the requester's workspace, so `NotAvailable` always arrives with
no workspace, and the save's provenance check (`approval_store_writes.rs:100`)
refuses it whenever G13 is gone.

### Remediation 5 receipts (fresh; exit 100 each; `git diff --exit-code` 0 after each)

| # | Guard class | Mutated `file:line` | Package / filter | Observed failure |
|---|---|---|---|---|
| R5-1 | V3 bot write gate | `collaboration-central-core/src/person_link_admission/workspace_content.rs:202`: `_ if true => {}` as the first arm of the `gate_bot_write` match (every caller proceeds) | `collaboration-central-tokio` / `test(/tokio_removed_manager_write_refusals/)` | removed manager's fresh RegisterBot answered `Registered`, the retained one replayed `Registered`, both expected `Refused { NotPermitted }`; revoke of A's bot answered `Revoked`, expected `BotNotFound`; tables changed: `actor_workspace_bots`, `actor_identities`, `runtime_request_log` |
| R5-2 | V3 machine-allowance write gate (D8) | `collaboration-central-core/src/person_link_admission/machine_management.rs:130`: `&& false` added to the Active-allowance membership condition | same | fresh and retained allow into A both answered `Applied { … }`, expected `Refused { NotPermitted }`; tables changed: `login_machine_allowances`, `signin_change_records` |
| R5-3 | V5 directory mid-walk membership scoping | `collaboration-central-core/src/person_link_admission/organization_workspaces.rs:156`: `\|\| true` on the discover-all branch | `collaboration-central-tokio` / `test(/directory_walk_drops/)` | `native_directory_walk_drops_a_workspace_removed_mid_walk`: the Member's first page listed "Directory walk never joined" (`notMember`, `next …0003`), expected the two joined workspaces (`next …0004`) |

After the three restores: the same two filters 2/2 green.

### Not observed

- Workerd red for every row except R3-2: source mutations reach Workerd only
  through a rebuilt bundle, and only R3-2 was rebuilt broken.
- G13 at the store level (above). It is proven at the reducer instead, and
  the store-level path is covered by the workspace-provenance check.

### Scratch residue held

`target/guard-witness/` (the tool's scratch worktree and its build directory)
is kept for later runs: the tool only refreshes a scratch worktree it owns. It
sits under the ignored `target/`, so `git status` is unaffected.

## Review checks (`R001`–`R004`)

Command (after `pnpm --dir review install --frozen-lockfile`, clean tree at `7b2fb87a2`,
no `OPENROUTER_API_KEY` in the environment, as REVIEW.md requires for candidate tooling):

```
node review/src/review-checks.ts --base fe73505628cf6fa0fd0bac088437e58c549d19f7
```

Exit status **1**. Output:

```
Checking 324 changed Rust files in fe73505628cf6fa0fd0bac088437e58c549d19f7...HEAD
crates/codex-router-host/src/external_provider_supervisor/managed_workspace_assertions.rs:1  review.crate.file_within_stated_job  unavailable (credential_unavailable)
crates/codex-router-host/src/external_provider_supervisor/provider_remote_create.rs:1  review.crate.file_within_stated_job  unavailable (credential_unavailable)
2 pieces or files listed above were not evaluated. ...
2 pieces selected, 0 evaluated, 2 unavailable, 0 incomplete, 0 findings, 0 uncertain, 0 model requests
The review run is incomplete: 2 unavailable.
```

R001–R003 selected no piece in the 324 files. Both selected pieces are R004
(Host crate) and need a model key; the credential boundary is the only reason
for exit 1. This PR changes no `review/**` or `REVIEW.md`, so the candidate
runner is the right one.

Manual dispositions for the two unevaluated R004 pieces:

| File | Disposition |
|---|---|
| `codex-router-host/src/external_provider_supervisor/managed_workspace_assertions.rs` | Not production. Compiled only in tests: `provider_conversation_backend.rs:562` declares `#[cfg(test)] #[path = "managed_workspace_test.rs"]`, which includes this file through `#[path]` at line 500. Its SQL is fixture assertions and one seed. No R004 breach. |
| `codex-router-host/src/external_provider_supervisor/provider_remote_create.rs` | The PR's only change removes three lines: the Host-side `owner_human_id` lookup in `RemoteCreateRuntimeTarget` (F1: the Person creator comes from Central). That removes logic from the Host. No R004 breach. The pre-existing `map_local_failure` message matching is not changed by this PR. |

## Gates at `7b2fb87a2` (all foreground)

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | clean (after `cargo fmt --all`) |
| `node verification/tooling/prepare-sqlx.ts --check` | exit 0, `.sqlx` unchanged |
| Clippy `-D warnings`: native touched crates (all targets), CLI (`keychain-test-support`), Cloudflare `--features test-support --all-targets`, Cloudflare `wasm32-unknown-unknown --lib` | clean |
| nextest: Tokio, core, conformance, client, dispatcher, `switchboard-central-link`, `fleet-actor-identity` | 1116/1116 |
| nextest: `codex-router-cli` | 422/422 (3 skipped) |
| nextest: Workerd (rebuilt `build-test-support` and `build-link-test-support`) | 19/19 collaboration/membership/join, 45/45 portable sessions/person-link/owner decision |
| `workspace-architecture-check --run-ignored all` | 132/132 |
| Largest touched Rust file | 594 lines (`collaboration-central-tokio/tests/integration/workspace_requests/workspace_collaboration.rs`) |
| `target/debug/central_sign_in_launcher` | rebuilt, signed, `codesign --verify` valid, sha256 `07f4c5b73bca33e49652784c9954ae602212882d43d0d6c7721ff23d930bea06` |

The full Workerd suite (747 tests) runs past the 600-second foreground limit;
it was stopped rather than left in the background. The two groups above cover
every Workerd file this remediation changed.
