# Reader C · Joined checks on current main

Pinned and run at `97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84` in this detached worktree. Typed cases were read from the re-cut design worktree at `e28eeb1dad6a51ffaa34b6de506f61131dfcfef7`. The commission covers three Sessions V checks and Link and Mac Core V1, the two storage cases of its V4, and Mac Side V10/V12. Native and workerd used temporary local test fixtures, with no staging or production calls.

**Case totals.** 2 passed joined, 1 failed, 43 part only, 13 no matching test, and 0 needs staging, across 59 typed cases. “No matching test” includes missing product pieces. A passing test can support several cases. A case that calls for both hosts and additional conditions receives part-only credit when only some of those conditions were exercised. “Joined” for a type-only or storage-only check refers to all boundaries that case actually asks to join.

**Execution totals.** On the complete native selection, 81 passed and 0 failed. The four real workerd cases passed. The custody and architecture selection added three passes. The standalone identifier export build failed with `E0277`, while the actual Central export configuration passed. No product or test source was edited.

## Commands and retained output

Commands ran from the repository root. Shared build environment for N, W, X, T and E was:

```sh
export CC=/opt/homebrew/opt/llvm@22/bin/clang
export CXX=/opt/homebrew/opt/llvm@22/bin/clang++
export CARGO_TARGET_DIR="$PWD/target/reader-c-checks"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
```

Nextest used the repository's configured Apple Silicon signing runner. The preflight saw 179 GiB available, above the 40 GiB stop threshold. The completed work left 167 GiB available.

**N — Native subset and real Tokio link.** **81 passed, 0 failed, 848 filtered, exit 0.** Full list of executed tests in the raw log. [N raw log](logs/native-rerun.log)

```sh
export SESSION_SQLITE_SCAN_CLI="$PWD/target/reader-c-sqlite-scan/sqlite3"
cargo nextest run --locked --no-fail-fast --color never \
  -p fleet-actor-identity -p collaboration-central-tokio \
  -p switchboard-session-calls -p switchboard-session-payloads -p workspace-ids \
  -p workspace-architecture-check -p switchboard-machine-core-store -p switchboard-central-link-test \
  -E '(package(fleet-actor-identity) | (package(collaboration-central-tokio) & test(session_calls::)) | package(switchboard-session-calls) | package(switchboard-session-payloads) | package(workspace-ids) | (package(workspace-architecture-check) & test(/private_read|workspace_package_tree/)) | (package(switchboard-machine-core-store) & test(/machine_identity|machine_local_store|identity_race/)) | (package(switchboard-central-link-test) & test(/custody_journey|first_message_local|simulated_link/)))'
```

The first attempt used the same filter with default fail-fast behavior and the default `sqlite3`: 26 passed, 1 failed, 54 selected not run, exit 100. Its first failure was `query_budgets::service_dispatches_bounded_reads_at_twenty_and_ten_thousand_rows` at the shell exit assertion (`query_budgets.rs:102`, empty stderr in the retained test output). The local default shell did not support the required scan-status invocation. I built the CI-pinned SQLite shell with `SQLITE_ENABLE_STMT_SCANSTATUS` and `SQLITE_ENABLE_STAT4`, verified the archive digest, signed the shell via the repository runner and verified its signature before execution. The same test then passed in N. [First log](logs/native.log) · [Signed SQLite setup](logs/sqlite-scan-setup.log) · [CI recipe](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/.github/workflows/ci.yml#L387-L402)

**W — Real workerd link.** **4 passed, 0 failed, 610 filtered, exit 0.** Runs both locally compiled workers bound inside workerd, with fixture-injected clock and owning SQLite Durable Object storage. [W raw log](logs/workerd-tests.log)

```sh
pnpm --dir verification install --frozen-lockfile
CARGO_TARGET_DIR="$PWD/target/reader-c-worker" CARGO_PROFILE_DEV_OPT_LEVEL=1 \
  worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support
CARGO_TARGET_DIR="$PWD/target/reader-c-worker" CARGO_PROFILE_DEV_OPT_LEVEL=1 \
  worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --no-default-features --features link,test-support
cargo nextest run --locked --no-fail-fast --color never --profile worker-ci \
  -p collaboration-central-cloudflare --features test-support --test integration -E 'test(session_calls::)'
```

All three setup commands exited 0. [Dependency install](logs/workerd-pnpm.log) · [Storage Worker build](logs/workerd-build.log) · [Private entry Worker build](logs/workerd-link-build.log)

**X — Recipient refusal and real dependency graph.** **3 passed, 0 failed, 250 filtered, exit 0.** [X raw log](logs/extra-native.log)

```sh
cargo nextest run --locked --color never -p switchboard-message-custody -p workspace-architecture-check \
  -E '(package(switchboard-message-custody) & test(/unknown_ambiguous|real_directory_drives_durable/)) | (package(workspace-architecture-check) & test(=crate_layers::collaboration_crate_layers_point_downward))'
```

**T — Native, wasm and isolated identifier export.** Host and wasm builds exited 0. The isolated export build exited 101. These are compile checks and run no tests. [T raw log](logs/types-matrix.log)

```sh
cargo check --locked -p switchboard-session-payloads -p switchboard-session-calls -p workspace-ids
cargo check --locked -p switchboard-session-payloads -p switchboard-session-calls -p workspace-ids --target wasm32-unknown-unknown
cargo check --locked -p workspace-ids --features wire-export
```

**E — Actual Central export configuration.** Exit 0. Both feature-tree reads also exited 0. [E raw log](logs/central-export.log) · [Feature-tree commands and output](logs/export-features.log)

```sh
cargo check --locked -p collaboration-central-core --features wire-export
cargo tree --locked -p workspace-ids --features wire-export -e features --prefix none
cargo tree --locked -p collaboration-central-core --features wire-export -e features --prefix none
```

**First cause for V12.3.** The first isolated export compiler error is at `workspace-ids/src/lib.rs:20`, where the enabled Specta derive requires `String: specta::Type`. The isolated graph selects only Specta `derive`. The actual Central export graph also selects `std` through feature unification. The isolated export failure remains. [Source derive](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/workspace-ids/src/lib.rs#L13-L20) · [Identifier feature](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/workspace-ids/Cargo.toml#L9-L27) · [Compiler error](logs/types-matrix.log#L123) · [Feature-tree output](logs/export-features.log)

## Test names used in the tables

| Ref | Main test and scope |
|---|---|
| L1 | `repeated_create_and_bind_reopen_one_immutable_identity`, real SQLite actor store. |
| L2 | `end_by_operation_requires_the_same_reservation_and_bound_addresses_are_never_released`, real SQLite. |
| L3 | `authenticated_creator_is_checked_before_replay_and_only_that_session_can_be_the_parent`, real SQLite. |
| L4 | `noncurrent_enrollment_and_corrupt_rows_fail_closed`, real SQLite. |
| M0 | `histories_match_the_independent_start_ledger` and `samples_witness_each_declared_transition_and_only_declared_transitions`, independent model/reducer. |
| M1 | `reservation_attempts_rotate_only_the_current_secret` and `exact_deadline_wins_tied_enrollment_end_and_persisted_settlement_survives_rollback`, reducer. |
| E1 | `all_terminal_enrollment_endings_settle_bound_sessions_at_the_stored_time`, real SQLite. |
| E2 | `settlement_uses_deadline_on_a_tie_and_does_not_escape_a_failed_write`, real SQLite. |
| S2 | `a_delegate_insert_failure_rolls_back_both_preceding_rows`, real SQLite. |
| Q1 | `service_dispatches_bounded_reads_at_twenty_and_ten_thousand_rows`, real SQLite service and native scan-status shell. |
| H1 | `production_link_routes_session_lifecycle_to_tokio_organization_store` and `production_link_routes_session_lifecycle_to_workerd_organization_store`. |
| H2 | `production_link_refuses_all_session_calls_on_tokios_retained_revoked_socket` and `production_link_refuses_all_session_calls_on_workerds_retained_revoked_socket`. |
| H3 | `rechecks_session_authority_after_outer_restore_on_tokio` and `rechecks_session_authority_after_outer_restore_on_workerd`. |
| H4 | `tokio_central_fault_rolls_back_create_and_keeps_the_link_open` and `workerd_central_fault_rolls_back_create_and_keeps_the_link_open`. |
| H5 | `tokio_wrong_target_refuses_before_the_failing_lender`. |
| I1 | `first_start_mints_and_restart_reuses_the_id_without_touching_old_files`, actual owner store. |
| I2 | `two_processes_initialize_one_fresh_machine_identity`, two child processes and actual owner store. |
| I3 | `opening_and_reopening_the_core_file_keeps_the_three_store_tables`, actual migrated store and SQLite metadata read. |
| C1 | `real_central_accepts_and_receipts_same_mac_delivery_and_refuses_an_unknown_machine`, real Tokio Central, link, outbox and inbox with fixture recipient inventory. |
| D1 | `unknown_ambiguous_and_unavailable_lookup_have_distinct_custody_results`, real inbox and scripted inventory. |
| D2 | `real_directory_drives_durable_refusals_and_deferred_lookup_distinctly`, real combined directory and SQLite with fixture inventory sources. |
| T1 | `a_session_ref_is_the_machine_and_the_provider_session_with_no_endpoint` and `session_operation_id_reads_only_canonical_uuid_v7`. |
| T2 | `continuation_uses_exact_position_text`, `the_frame_ordinal_is_positive_and_cannot_wrap`, `position_getters_preserve_the_full_u64_range` and `decimal_wire_numbers_have_one_canonical_spelling`. |
| T3 | `load_request_uses_exact_private_wire_shape`, `load_query_uses_exact_private_wire_shape` and `load_refuses_positional_objects`. |
| T4 | `watch_start_has_one_target_and_a_closed_kind` and `watch_refuses_positional_objects`. |
| A1 | `collaboration_crate_layers_point_downward`, actual declared/resolved package graph and target policies. |
| A2 | `private_read_resolved_graph_rejects_a_logic_edge_from_either_crate`, `private_read_declarations_reject_an_inactive_logic_edge_by_kind`, `private_read_declarations_check_workspace_ids_feature_settings`, `private_read_package_trees_reject_resolved_wire_export` and `private_read_resolved_dev_edges_reject_logic_dependencies`. |


## Sessions V1 · The lifecycle on both hosts, against an independently written description

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-sessions/design.ts:343)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V1.1.** a second machine in the same organization sending a bind, an end and a reconcile that name the first machine's sessions, bound and reserved.<br>**Expected.** each answers as for a session that does not exist and nothing changes. | L3, L4, H1/H2 | N, W | Named tests passed. SQLite foreign-machine service scope and real-link wrong-organization/revoked-socket controls. Needs a second admitted machine using the other machine's bound and reserved IDs through Bind, End and Reconcile. Reconcile is absent. | part only |
| **V1.2.** two reservations with the same attempt number, each presenting the other's secret at bind; and two bound sessions each presenting the other's secret on a request.<br>**Expected.** refused as a wrong secret each time, and each admitted with its own. | L1, L3, M1 | N | Named tests passed. Old secret rejection and owner proof cases run on SQLite or reducer. Needs two distinct reservations with equal attempt numbers and crossed bind/live proofs through both hosts. | part only |
| **V1.3.** a bind accepted just before the reservation's time, its answer lost, and the same bind sent again after the time.<br>**Expected.** Active with the same address. | L1 | N | Named tests passed. Same bind after expiry returns Active on reopened storage. Needs a link that drops the just-before-expiry Bind answer on each host. | part only |
| **V1.4.** a delegate asked for by a session that is not its parent, and any create asked for by a delegate.<br>**Expected.** both refused. | L3 | N | Named tests passed. Real SQLite covers wrong parent and delegate-as-caller refusal. Needs those branches through admitted caller fixtures on both hosts. | part only |
| **V1.5.** at the service: a request with no secret, an unknown address, a Reserved session's address, an ended session, another enrollment, a wrong secret, and the same request made rightly.<br>**Expected.** each refusal in that order with its own reason, a reservation answering no such session; the right request admitted. | L3, L4, H3 | N, W | Named tests passed. Actor-store authentication and recheck cases cover some authority states. Needs the full ordered refusal matrix against both serving hosts. | part only |
| **V1.6.** a create with different contents under an operation id that already has a record.<br>**Expected.** a conflict, and the existing record unchanged whatever the refused start does next. | L2, L3, M0 | N | Named tests passed. Some content-mismatch/reservation/replay decisions are covered on real SQLite and by the independent model. Needs one both-host fixture comparing the retained row. | part only |
| **V1.7.** a create, then the same bind twice.<br>**Expected.** the second bind gets the same answer and the address is unchanged. | L1, H1 | N, W | Named tests passed. L1 repeats Bind and reopens the row, and H1 drives the full real chain but binds once. Needs a second wire Bind and identical returned address on both hosts. | part only |
| **V1.8.** a bind with the wrong secret, alone and together with a taken address.<br>**Expected.** refused as a wrong secret both times; the session stays Reserved. | L1, L2, M0 | N | Named tests passed. Old secret and address conflict are covered separately. Needs wrong-secret precedence with an already-taken address, same test on both hosts. | part only |
| **V1.9.** a bind with a secret that a later create attempt replaced.<br>**Expected.** refused as a wrong secret. | L1, M1 | N | Named tests passed. Rotated-out secret refusal is observed at the actor store. Needs the old-secret Bind over both real links. | part only |
| **V1.10.** a bind after the reservation's enrollment was replaced, over the new enrollment's link.<br>**Expected.** answered with the reservation's settlement, cause machine revoked. | L4, E1, H2/H3 | N, W | Named tests passed. Separate enrollment replacement/settlement and revoked old-link observations. Needs Bind on the newly enrolled link and the original reservation’s machine-revoked settlement. | part only |
| **V1.11.** a final answer given by create, bind, end and Reconcile for a row stored otherwise, then central restarted with its clock set earlier, on each host.<br>**Expected.** the row already holds that state, cause and time, and every later answer repeats them. | E1, E2, H3 | N, W | Named tests passed. SQLite has an earlier-clock read after persisted settlement. Host tests verify authority recheck, not final-answer durability across restart. Needs Reconcile and four-operation crash/restart sequence. | part only |
| **V1.12.** a reservation past its time that nobody has asked about, central restarted with its clock set earlier, then a first bind with the right secret.<br>**Expected.** bound; no earlier answer is contradicted. | E2, M0 | N | Named tests passed. E2 drives a failed persistence attempt then an earlier timestamp. It does not stand up either Central again with an unobserved expiry. Needs restart and backwards-clock fixture on both hosts. | part only |
| **V1.13.** a refused, a conflicting and another machine's request against a row that reads final but is stored otherwise.<br>**Expected.** the row is unchanged. | L2, L3, L4, H2/H3 | N, W | Named tests passed. Existing refused/conflicting/foreign paths and owning-row before/after checks are separate. Needs the three requests against an effective-final but physically unsettled row on each host. | part only |
| **V1.14.** the storing transaction of a final answer held open, then rolled back, then committed with the answer lost, on each host.<br>**Expected.** no answer while it is open; none given and the row unchanged after the rollback; the repeat gets the same state, cause and time after the commit. | E2, H3/H4 | N, W | Named tests passed. Holding a transaction boundary and fault rollback are exercised, but with different conditions. Needs held final settlement, rollback and committed answer loss with replay of same cause/time on both hosts. | part only |
| **V1.15.** a Reconcile of several ids of which more than one reads final but is stored otherwise.<br>**Expected.** each of them is stored before the one answer leaves. | none | — | Unrun. Needs a multi-ID reconcile request and read-back of every settlement on both hosts. | needs product piece: Reconcile operation |
| **V1.16.** a create repeated by a session that has since ended, after its first reply was lost.<br>**Expected.** refused as the creator's own refusal before any kept result is shown; the reservation is not given a new secret. | L3 | N | Named tests passed. The service rejects the ended creator before replay. Needs lost first reply and both hosted link paths. | part only |
| **V1.17.** a revoke stored with a time earlier than an expiry already given for the same reservation.<br>**Expected.** the expiry stands. | E2, M0 | N | Named tests passed. SQLite tests expiry/revocation ordering and persisted timestamp. Needs an already-observed expiry followed by an earlier-dated revoke through each host and unchanged reopened row. | part only |
| **V1.18.** an end by operation id with different contents against a Reserved, an Active and a settled record, and with the same contents against an Active one.<br>**Expected.** not yours to end each time, and the record unchanged. | L2 | N | Named tests passed. SQLite covers active reservation/end restrictions and some wrong body paths. Needs cross-product state/body matrix through both owning hosts. | part only |
| **V1.19.** a bind with an id another session on that machine already holds.<br>**Expected.** a conflict, and the session stays Reserved. | L2, M0 | N | Named tests passed. Real SQLite verifies conflict on reuse and ownership is retained. Needs explicit Reserved row and conflict reply as observed on both links. | part only |
| **V1.20.** a bind at the reservation's time with the alarm held back.<br>**Expected.** refused as expired, and the session reads Abandoned. | E2, M1 | N | Named tests passed. Expiry wins at tied time on storage/machine tests. Needs exact-cutoff bind over each link with alarms held and Abandoned read-back. | part only |
| **V1.21.** the same create again while Reserved, with a higher attempt.<br>**Expected.** the same session id, a fresh secret, the old secret no longer binds, the time unchanged. | L1, M1 | N | Named tests passed. SQLite exercises same ID, new secret, older secret refusal and persisted row. Needs equivalent same-deadline attempt rotation through both serving hosts. | part only |
| **V1.22.** a reservation whose time passes and whose machine is revoked, in both orders and at the same clock value, read before and after the background work.<br>**Expected.** the same state, cause and time on every read. | E1, E2, M0 | N | Named tests passed. Storage/machine tests cover selected ordering and a tie. Needs both-host time-order permutations around background work. | part only |
| **V1.23.** the same create id with different contents, in every state.<br>**Expected.** a conflict and no change. | L2, L3, M0 | N | Named tests passed. Partial conflict/replay coverage. Needs the identical changed operation under each state on both real hosts and unchanged rows. | part only |
| **V1.24.** the same create again once Active, Ended or Abandoned.<br>**Expected.** that state is reported and no secret is returned. | L1, E1, M0 | N | Named tests passed. Active/ended replay and modeled outcomes are exercised. Needs three settled/active cases asserting no secret in both real host replies. | part only |
| **V1.25.** the owner revokes a machine, then a request and a message are put to central before any batch has run.<br>**Expected.** both refused; an Active session reads Ended and a Reserved one reads Abandoned. | E1, H2/H3 | N, W | Named tests passed. Old socket refuses session operations with no row mutations, and separate storage tests cover enrollment ending. Needs both request and mail before the batch plus Active/Reserved read-back. Mail uses the older admission path. | part only |
| **V1.26.** a disconnect and a Router restart.<br>**Expected.** the session still reads Active. | L1, H1 | N, W | Named tests passed. Store reopen preserves identity, and live links create a session. Needs disconnect and real Router restart with Active read-back before any End. | part only |
| **V1.27.** a delegate created with no parent, an ended parent, a parent in another organization, and a delegate as parent.<br>**Expected.** four refusals. | L3, S2 | N | Named tests passed. Partial parent/missing/foreign/delegate ownership and rollback coverage. Needs all four refusal permutations through both serving hosts. | part only |
| **V1.28.** two organizations: a look-up, a list, a bind and an end that reach for the other's session.<br>**Expected.** no such session each time and nothing changes there. | L3, H1/H5 | N, W | Named tests passed. Wrong-target Create is refused before store use. Needs cross-organization lookup/list/bind/end on a previously stored session. Session list is absent. | part only |
| **V1.29.** each rule and each bind guard removed once.<br>**Expected.** a named permanent test fails on real storage on each host. | none | — | Unrun. This assignment prohibits source or test edits. Existing fixture rollback tests are separate. Needs retained per-guard wrong-build receipts or sanctioned prebuilt counterfactuals and real-store assertions on both hosts. | no test |

## Sessions V2 · What each query reads, on both hosts

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-sessions/design.ts:479)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V2.1.** each query of the ceilings table on a store of 10,000 actors.<br>**Expected.** rows read stay within that query's own ceiling. | Q1 | N | Named tests passed. Real SQLite covers a selected ceiling set at 20 and 10,000 rows. Needs the entire ceilings table, both-host query witnesses and missing paging/read operations. | part only |
| **V2.2.** a walk of every page with many sessions bound at one instant.<br>**Expected.** each session bound before the first page is returned exactly once. | none | — | Unrun. Needs a bound-at-tie page walk against both hosts. | needs product piece: session list and paging |
| **V2.3.** a session reserved before the first page and bound during the walk at the same clock value.<br>**Expected.** it appears at most once. | none | — | Unrun. Needs a reservation bound during the walk at one injected timestamp. | needs product piece: session list and paging |
| **V2.4.** a session bound 31 days ago.<br>**Expected.** absent from the default list and present in all. | none | — | Unrun. Needs a 31-day saved row and both list flavors. | needs product piece: default and all session list |
| **V2.5.** a Reserved and an Abandoned record.<br>**Expected.** in neither list. | none | — | Unrun. Needs Reserved/Abandoned fixtures and proof they are excluded on both hosts. | needs product piece: session list |
| **V2.6.** an index dropped.<br>**Expected.** the ceiling test for its query fails. | Q1 | N | Named tests passed. The positive ceiling executes. Needs an authorized per-index wrong build or kept counterfactual showing the particular query ceiling fails. | part only |

## Sessions V3 · The four requests on a real link

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-sessions/design.ts:515)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V3.1.** a create reply dropped, then the same create sent again with a higher attempt.<br>**Expected.** one record, and the reply to the latest attempt carries the working secret. | L1, H1 | N, W | Named tests passed. Existing expiry/attempt rotation on SQLite and an ordinary real link. Needs first Create reply dropped after commit and retry over the link. | part only |
| **V3.2.** an older create attempt delivered after a newer one.<br>**Expected.** answered superseded; the working secret is unchanged. | L1, H1 | N, W | Named tests passed. SQLite rejects the lower attempt. Needs deliberate network order against real links with secret read-back. | part only |
| **V3.3.** a first create reply that arrives after the second.<br>**Expected.** the Router discards the older reply and binds with the newer secret; a bind deliberately presented with the older secret is refused as a wrong secret. | none | — | Unrun. Needs Mac late-reply selection, network reordering and wrong-old-secret verification. | needs product piece: Mac session Create/Bind caller |
| **V3.4.** a bind reply dropped, then the same bind sent again.<br>**Expected.** the same answer, one Active session. | L1, H1 | N, W | Named tests passed. Repeated Bind is observed on SQLite. Needs drop after real link Bind commit and retry. | part only |
| **V3.5.** a session revoked while its Mac is connected, with the hint dropped.<br>**Expected.** the next reconcile returns its settlement with cause and time. | none | — | Unrun. Needs a connected peer with a discarded hint and later reconcile against Central. | needs product piece: session reconciliation and revocation hint consumer |
| **V3.6.** a reconcile that lists a bind in flight and a session of an earlier enrollment.<br>**Expected.** each is answered with its state as read; a live answer leads to no offer. | none | — | Unrun. Needs bind-in-flight and old enrollment IDs in the same call plus no offer on a live answer. | needs product piece: session reconciliation |
| **V3.7.** the machine revoked.<br>**Expected.** the link closes as revoked and every session of that enrollment reads settled. | E1, H2/H3 | N, W | Named tests passed. Retained revoked links close/refuse and the real actor store separately settles enrollment-bound rows. Needs all affected session read-backs from the same revoke journey. | part only |
| **V3.8.** an end whose reply is dropped, then sent again.<br>**Expected.** already settled, with the same state, cause and time. | L2, H1 | N, W | Named tests passed. SQLite repeats End and H1 ends over the live link. Needs reply drop and repeat preserving cause/time over both hosts. | part only |
| **V3.9.** an end by operation id before central's id is known, then the delayed create arrives.<br>**Expected.** no such start; the late create only reserves, and the reservation runs out. | L2, M0 | N | Named tests passed. Existing end-by-operation and reservation lifetime fragments. Needs End before any Central ID, delayed Create, and expiry over the real link. | part only |

## Link and Mac Core V1 · Identity and addressing

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-link-and-mac-core/design.ts:293)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V1.1.** rule R1: One machine id per Router install.<br>**Expected.** Every surface that shows an install's id shows the same value across a restart; no surface shows a second id or a v4. | I1/I2 | N | Named tests passed. Real store reopens the same canonical UUIDv7 and two independent processes converge on one row. Needs all current identity surfaces across actual Router restart; current whoami exposes a service identity. | part only |
| **V1.2.** rule R2: A new Router mints its id and reads no old identity.<br>**Expected.** Start a Router beside old identity files: its id is new and the old files are unread and unchanged. | I1 | N | Named tests passed. Real SQLite init beside old files rejects their identity and leaves the bytes intact. Needs full fresh Router startup, including evidence that no startup surface reads those files; the current Host still has older identity homes. | part only |
| **V1.3.** rule R3: An address is a machine id plus a session id.<br>**Expected.** A send to (machine, session) and a send to (local, session) on the same Mac reach the same session. | C1, T1 | N | Named tests passed. Exact machine/session form takes the real link to a same-Mac inbox. The serving Send arguments require the pair; a local alias plus comparison is absent. | part only |
| **V1.4.** rule R4: An unknown or doubly-known session is refused for good.<br>**Expected.** A send to an unknown session and a send to a doubly-known session each end as refused with the matching reason. | D1/D2 | X | Named tests passed. Real combined directory, inbox and SQLite show durable reason and replay, with fixture inventory sources. Needs a joined sender→Central→recipient→sender refusal for both cases. | part only |

## Link and Mac Core V4 · The connection and what the Mac stores

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-link-and-mac-core/design.ts:426)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V4.4.** rule R24: Four database files on a Mac after the cutover.<br>**Expected.** List the Router's data directory on a fresh install after every tool has run. | none | — | Unrun. Needs a fresh full install, all tools exercised, then a directory inventory proving all and only the four files. The core-file test is adjacent evidence only. | needs product piece: cutover install |
| **V4.5.** rule R25: Every core table is prefixed with its concern.<br>**Expected.** Read the table list. | I3 | N | Pass. Creates and reopens the actual migrated SQLite database, then enumerates all three owned tables by exact prefix. The migration bookkeeping table is included in exact read-back. | joined |

## Mac Side V10 · The Phase 2 client opens and watches a freshly registered session through the new types

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-mac-side/design.ts:1164)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V10.1.** the Phase 2 client, on a debug Router, attaching to a freshly registered Claude session (Haiku) that has one earlier exchange, then one new prompt sent from the command line.<br>**Expected.** the earlier exchange before exactly one end-of-history marker, the new exchange after it, each record once and in order, every record valid against the published schema. | none | — | Unrun. Needs the joined debug journey using new typed event results and published schema. | needs product piece: registered-session serving path and Phase 2 client |
| **V10.2.** the same client detaching and attaching again with its last position, then with a position from before a Host restart, then with a position for another session.<br>**Expected.** the first resumes with no record repeated or lost; the second and third are each answered with one start-again record and no session record; no session is created by any of the three. | none | — | Unrun. Needs the Phase 2 client and the new endpoint with continuation and start-again results. | needs product piece: served watch continuation and restart contract |
| **V10.3.** inspect and watch on a session that is saved but not loaded, and then a load request followed by a watch.<br>**Expected.** inspect and the first watch report saved but not loaded and the agent program is not started; after the load the watch delivers history and the marker. | none | — | Unrun. Needs one saved-unloaded session and the real controller/harness activation boundary. | needs product piece: new inspect/load/watch serving path |
| **V10.4.** a caller that is not admitted for the session, and a request that names a session by the three-part form, including the form nested inside a position.<br>**Expected.** the first gets a refusal that carries no session view, setting or event; each of the others is refused as an unknown shape before any lookup. | T3/T4 | N | Named tests passed. Strict codecs reject three-part/positional forms, including nested positions. Needs the new endpoint verifying refusal before lookup and no view for an unadmitted caller. | part only |
| **V10.5.** a small crate outside the workspace graph that depends on exactly the three types crates, built for the host and for wasm32-unknown-unknown; and the dependency comparison with a runtime, a database library, the MCP server and a harness crate added to each of the three in turn.<br>**Expected.** the small crate builds both ways, and each made-up graph is refused with the edge named. | A1/A2 + host and wasm checks | N, X, T | Available tests and host/wasm checks passed. Actual workspace graph, synthetic bad edges and in-workspace host/wasm types build. Needs the separately built isolated consumer and the complete prohibited-edge matrix for all three crates. | part only |
| **V10.6.** every example in the published schema decoded by the Rust types and written back, and every Rust-serialized example validated by the published schema, including a position larger than 2 to the power 53.<br>**Expected.** each round trip is byte-identical and the large position is read as the same number on both sides. | T2/T3/T4 | N | Named tests passed. Literal Rust-wire round trips include max u64. Needs public response schemas and two-way validation of every published example. | part only |

## Mac Side V12 · The private identifier, load request and position types read and write exactly, and depend on nothing with logic

[Typed cases](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-mac-side/design.ts:1258)

| Case and expected result | Main test | Command | Observed result and smallest gap | Coverage |
|---|---|---|---|---|
| **V12.1.** fixed literal JSON texts for the pair, an operation id, a load request, a load query, a position and a fresh and a resumed watch start, written by hand and not produced by the types.<br>**Expected.** each reads to the expected value and writes back to the same text, byte for byte. | T1/T2/T3/T4 | N | Pass. Handwritten literal pair, operation ID, load request/query, position and both watch starts exercise the actual checked types plus their JSON codecs. | joined |
| **V12.2.** the same texts with: a three-part address, an extra field at the top and nested, an operation id in upper case, of UUID version 4 and of the wrong variant, a position or epoch as a JSON number, with a leading zero, empty, and one above the largest value, a frame ordinal of zero and one above its bound, a session id of 4096 and of 4097 bytes.<br>**Expected.** the boundary values that are allowed read. A bad value (id, position, epoch, ordinal, session id) is refused by its checked constructor with the exact typed error variant named in the test, and the same text on the wire is refused carrying that error. A bad shape (extra, missing or three-part) is refused by the strict reader, naming the field. A reader weakened to accept any one of them fails its test at an assertion. | T1/T2/T3/T4 | N | Named tests passed. Boundary and malformed inputs exercise real constructors and strict readers. No per-guard mutation launches in this read-only commission. Needs kept assertion-level counterfactuals for the full matrix. | part only |
| **V12.3.** each crate added, and central's identifier crate, with their declared and resolved dependencies listed by kind for the native, wasm and schema-generating builds, and one made-up edge to a crate with logic.<br>**Expected.** only the allowed edges; the made-up edge is refused naming it; central's own native, wasm and export builds and its identifier tests pass unchanged. | A1/A2 + host, wasm and export Cargo checks | N, X, T, E | Compile failed, exit 101. Real graph and synthetic refusals execute. The standalone workspace-ids export fails at the String specta::Type derive. See exact log and actual Central export context below. | failed |

## Source evidence for gaps

- No session Reconcile/EndedSince, Register, or session-list wire request appears in the current session lifecycle RPC and the production dispatch chain. The before/after tests exercised the existing Create/Bind/End route on both hosts. [Wire RPCs](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/central-link-protocol/src/session_lifecycle_rpc.rs#L25-L104) · [Dispatch](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/central-link-call-composition/src/organization_dispatch.rs#L301-L383) · [Joined fixture](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/collaboration-central-conformance/src/session_link_scenarios.rs#L39-L108)
- Current `whoami` assigns its reported `machineId` from the service ID, and Host startup still invokes both older identity loaders. The core store’s reopen proof is valid only for the core path. The serving send parser requires the explicit typed JSON address. [whoami](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/agent-collaboration/src/whoami_command.rs#L106-L128) · [Host](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/codex-router-host/src/collaboration_runtime/startup_composition.rs#L135-L139) · [Message CLI](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/agent-collaboration/src/message_commands.rs#L78-L92)
- The read crates currently expose checked load input and watch start/continuation types. The MCP service still serves the existing inspect paths, with no served Phase 2 result from the new types in this commission. [Load](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/switchboard-session-payloads/src/lib.rs#L12-L26) · [Watch](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/switchboard-session-calls/src/lib.rs#L17-L62) · [Current MCP](https://github.com/agentswitchboard/agent-collaboration/blob/97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84/crates/collaboration-mcp/src/mcp_server/session_tools.rs#L77-L100)
