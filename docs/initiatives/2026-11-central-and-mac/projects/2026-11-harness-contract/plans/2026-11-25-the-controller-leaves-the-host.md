# Harness project · The controller leaves the Host (DEL-06, piece 5)

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:39 EST. A plan with its file list. Step 1 can be seated as soon as a pair is free; steps 2 to 6 start when part two of the contract has merged.

## Governing sources

- The design of this deliverable: `../../2026-11-mac-side/del-06-controller-crate.html` (fifth revision, 21 November; an independent reviewer found it ready for planning). What moves, what stays in the Host and what it calls, and the five places where the moving code reaches back, are decided there. This plan does not repeat them.
- The Program Design, piece 5, and rules R1 (only through the contract) and R16 (the Host holds no session logic).
- The owner, 21 November: the per-session "owner" is named **HarnessSessionController** ("owner is not a good name"; "ok controller is good"), as one mechanical commit in the pull request that makes the controller's crate.
- The owner, 25 November, on this move: "it's good hygiene to move 19k [lines] out of host".
- The typed record: `../deliverables/del-06-controller-out-of-the-host.ts`. Three of its ten tasks are done on main (pull request 355, `ba7cfec35`): one injected clock; the model-list types in the contracts crate; the route-spanning tests owned by the Host.

## The file list

It is the evidence file `../../../evidence/2026-11-25-reading-and-checks/move-and-updates-inventory.md`, part 1, read by a helper at main `6f6e1684d`: one row for each file with its lines, its job, its class, the items of a mixed file by name and line, and every import from ACP and Codex crates. The Lead read its totals and its tables 4 and 5, not each of its 150 rows.

| Class | Files | Lines, tests included | What happens to them |
| --- | --- | --- | --- |
| Controller logic | 49 | 11,920 | Move as they are |
| Mixed | 61 | 21,110 | Split by the items the table names, then the controller's half moves |
| One harness's own (ACP) | 21 | | Stay with the harness side; they do not enter the controller's crate |
| One harness's own (Claude on ACP) | 2 | | The same |
| Composition | 20 | | Stay in the Host |

**The table must be made again at the commit where part two merges.** Part two takes the ACP harness types out of the executors and their neighbours, so many "mixed" files become controller logic and their item lists change. Step 2 starts from the new table, not this one.

The task loop, `acp-client-runtime/src/session_owner_task.rs`, moves too. It imports nothing of ACP (the session machine, the clock, the contract's reply types, the shared reply carrier, Tokio). Its types are named in nine Host files and three of ACP's; table 5 of the evidence lists every place.

## What the unmerged branch still gives

`feat/harness-controller-crate` has nine commits of its own. Six are on main in substance. Three still apply as changes and are step 1:

| Commit | What it does | The record's task |
| --- | --- | --- |
| `857140260` | The Host prepares a session's scratch folder and hands that in; the controller stops reaching for it | scratch-folder-preparation-given-to-the-controller-by-the-host |
| `74c9cb9ca` | The function that projects a saved request moves beside the record it reads | request-snapshot-function-moved-beside-the-record |
| `924585c9b` | The cache-warming setting's type is owned by the controller | cache-warming-setting-type-owned-by-the-controller |

They are read and re-applied on today's main, not merged: the branch is 84 commits behind and its manifest and lock file have moved.

## The independent review, 25 November, 22:46 EST: not ready, six findings, all accepted

The review is `../../../evidence/2026-11-25-reading-and-checks/review-move-and-updates-plans.md`, plan 1. **This plan is not to be seated as written.** Step 1's two changes that do not create a crate can be seated when a pair is free; the rest is revised at part two's merge commit, when the file table is made again. What changes:

1. **The crate is created once, with its rule.** `924585c9b` (the cache-warming setting) already creates the workspace member, its manifest and the Host's edge. So either it moves out of step 1 into the commit that creates the crate, or the crate and its restrictive rule land with it. The Lead's choice: it leaves step 1. Step 1 is the scratch-folder change and the request-projection change only. Where `provider-session-machines` lives is decided before the first manifest is written, not after.
2. **Each branch commit is re-applied by its purpose, on today's composition.** The scratch change goes through today's `new_with_session_tokens` entry, which the branch's hunk misses, and its caller is in Track A's files: it waits for Track A. The projection change moves today's projector and keeps its JSON and its timestamp errors. No old fixture is re-applied because the evidence said "present in substance".
3. **The source boundary is closed before files move.** ACP's wire still imports the task loop's completion type and builds a close fact with it; deleting the old module would break ACP, and letting ACP depend on the controller would undo the layering. So part two must leave only the contract's reserved and event ports on the adapter side (close, settings, open and work results), and this plan then names every caller of the old loop and its new home. The binding-uncertainty machine, the operation record and custody machines and the close-evidence classification are reach-backs outside the file table and get their own rows. The table's classes add to 153, not 150: the count is of unlike units and is redone as unique files after part two.
4. **The edge list is closed from the sources after the split**, with test-only edges listed apart and the Host's inbound edge declared. Today's controller files also use `session-event-model` and `collaboration-protocol`, and some reach `message-board`, `agent-automation` and the message-custody notice; each is listed or replaced by a neutral port. `collaboration-contracts` exposes ACP routing evidence (`ProviderAcpRouteEvidence`), so an allowed edge is not proof of neutrality there. The check must be a closed one over the crate's normal and build edges: today's comparator only compares named destinations and would miss an edge to an unlisted crate such as `codex-native-integration`. Both refused graphs must fail for the edge they name.
5. **R16 is claimed only as far as it is shown.** Edges and the ratchet stay green with a copy of admission or restore scheduling still running in the Host. So the remaining Host bodies and their real callers are read against the four wiring entries the design page allows, and the journeys show the Host starting and calling the moved executor. What the design page leaves to DEL-04 and DEL-05 is said to be left.
6. **The rename is of Rust identifiers and internal references only.** Serialized field and variant names, schema component names, the stored operation vocabulary, log and probe strings and public help text keep their words; saved and public snapshots and the debug witness are compared before and after. The design page's diagram, its whole-file move of `external_provider_runtime.rs`, its temporary ACP edge and its rule against moving the loop early predate part two and are replaced, in the page, when this plan is revised.

## Order of work

1. **The three changes above, each as its own commit, while everything is still in the Host.** No folder moves. Each changes no answer a caller gets. Its own pull request. The files it touches (`external_provider_supervisor.rs`, `provider_conversation_backend.rs`, `provider_session_scratch.rs`, `provider_startup_composition.rs`, `provider_settings_section.rs`, the conversation operation projector in `collaboration-service`) are checked against part two's two tracks when it is seated; where one overlaps, that change waits for part two.
2. **Make the file table again** at part two's merge commit (an evidence job), and split the files that are still mixed, in the Host, by the table's items. No folder moves yet. Behaviour unchanged.
3. **Make the crate `switchboard-harness-controller` and move** the controller files, the controller half of the split files, both executors, and the task loop. Only folders, import paths and what is public change. What is public is what the Host's four callers need (the design page lists them) and no more.
4. **The build rule.** The new crate is added to the layer policy (`crates/workspace-architecture-check/tests/integration/crate_layer_policy.rs`) with the edges it needs: the contracts crate and its shared mechanics, `provider-session-machines`, the session store and session events crates, `router-clock`, `state-machine-core`, and the interfaces crate the design page names. It has **no edge to `acp-client-runtime`, `acp-provider-adapters` or any Codex crate**, and the check is shown to refuse one (the record's "closed comparison with two refused graphs"). This is rule R1 made mechanical. For rule R16 the Lead's decision is that the proof is these edges and the cycle ratchet, not a list of file names the Host may contain: a test that reads source file names is a source scan, which the owner has ruled out.
5. **The rename**, as one mechanical commit: the per-session "owner" becomes HarnessSessionController in the controller's crate, the session machines and the Host's callers. Nothing else in that commit.
6. **The journeys and the restart check on the final build**, and the stored anchors and the scheduling rule pointed at the new crate (the record's last two tasks).

Steps 3 to 5 are one pull request with three commits a reviewer can read one at a time: the move, the rule, the rename. Step 6 is its proof.

## Proof

- Every existing suite passes with assertions unchanged after each step; the move changes paths only.
- The architecture check refuses an added edge from the controller's crate to an ACP crate, and one to a Codex crate (two wrong builds).
- The scripted harness from part two drives the controller's executors from a test that depends on the controller's crate and on no harness crate. That it compiles is the proof part two could not give.
- The Host's journeys (`verify-codex-router`): start, a session created and restored, a prompt, a restart with a saved session loaded again.

## Stop and return to the Lead when

- a file the table calls controller logic needs an ACP or Codex type after part two;
- the move would change what a caller sees, a stored value, or a published schema;
- the new crate needs an edge that is not on the list in step 4;
- a cycle appears that the ratchet did not have.

## Not decided here

Whether `provider-session-machines` joins the controller's crate or stays its own (the design page left it to this stage). The Lead's leaning: it stays; it is pure and has its own build rule. Decided when step 3 is planned in detail.

## Revised at main `0029bdf5b`, 26 November 2026, 15:02 EST

Part two of the contract is on main as `0029bdf5b6d152e495905376056bffca510e6292` (0.1.166). The Lead read main for the three things this plan waited on. Each fact below is from `git show` or `git grep` at that commit.

### Step 1 starts now, as two commits

Track A is on main, so neither change waits. Both are re-applied by their purpose, not cherry-picked.

1. **The Host prepares the scratch folder and hands the preparation in.**
   - Today: `crates/codex-router-host/src/external_provider_supervisor/provider_session_scratch.rs` mints the folder's id with `collaboration_runtime::new_service_uuid` and calls `codex_native_integration::prepare_scratch_scope_used_at` (line 26). It is given `scratch_root: Option<PathBuf>`, which travels `provider_startup_composition.rs:320` → `ExternalProviderSupervisor::new_with_session_tokens` (`external_provider_supervisor.rs:348`, argument at 352) → the field at 109 and 468 → the use at `provider_conversation_backend.rs:188-192`. `new_with_hub` (331) forwards the same argument.
   - Change: a Host module outside the supervisor builds one preparation function from the scratch root and the clock; the supervisor holds `Option<that function>` in place of the path and calls it. The folder's name, its preparation and the three error texts stay exactly as they are. The tests of the folder's preparation move with the function that now does it.
   - The branch's commit `857140260` shows the shape. It predates `new_with_session_tokens`, so its hunks do not apply.
2. **The function that turns a saved request into its public form moves beside the record it reads.**
   - Today: `crates/collaboration-service/src/conversation_operation_projection.rs` (`conversation_operation_snapshot`, 32 lines). It reads one `ProviderOperationRecord` and builds a `collaboration_protocol::ConversationOperationSnapshot`. Two callers: `external_provider_supervisor.rs:66` and `collaboration_application/conversation_operations.rs:680`.
   - Change: the file moves to `switchboard-session-store`, which owns the record and already depends on `collaboration-protocol` and `chrono`. The two callers import it from there. The JSON it produces and its timestamp error are unchanged. The schema-audit files that name its path (`verification/tooling/schema-audit/ledger-base-files/part-3.ts:209`, `source-coverage-ledger/collaboration-service-1.ts:114`, `definition-inventory/codex-router-host-2.ts:195`) are brought in line.
   - The branch's commit `74c9cb9ca` shows the shape.

What step 1 gives the move: the supervisor has one use fewer of `codex-native-integration`, of `collaboration-runtime` and of `collaboration-service`. Whether each was the last is a column of the table below. No caller sees a difference, so there is no version change.

### What holds the task loop inside ACP's crate (finding 3)

- `crates/acp-client-runtime/src/session_owner_task.rs` is 473 lines and imports nothing of ACP: the session machine, the clock, the contract's reply types, the shared reply carrier, Tokio.
- ACP's product code names it in two files: `owner_wire.rs:38` (`OwnerCompletion`) and `owner_wire/owner_session_stream.rs:15` (`OwnerCompletionPort`). That is three entries: `OwnerAcpWire::reapply_setting` (547), `OwnerAcpWire::enqueue_close` (680) and `OwnerStreamTarget::new` (92, with `OwnerStreamCompletions` at 172). Each is a short wrapper over an entry that already takes the contract's types (`reapply_lifecycle_setting`, `enqueue_lifecycle_close`, `for_lifecycle`).
- The only caller of all three is ACP's own test fixture, `test_support/acp_owner_fixture_ports.rs` (lines 120, 355, 587). The Host calls the contract-typed entries.
- That fixture is compiled into ACP's library under its `test-support` feature. Thirty test files in `acp-client-runtime/tests` and one in `acp-provider-adapters/tests` use it.
- The Host names the task loop in 17 files, 12 of them product code.

So ACP's product code does not need the task loop. ACP's test fixture does: it runs a real session task over ACP's wire. This is the debt the part-two pull request named.

**The Lead's choice.** The fixture, the three wrappers and the tests that use them leave ACP's library for a test-only crate that depends on ACP and on the controller. The repository already has crates of that kind (`switchboard-central-link-test`, `collaboration-central-conformance`). ACP gets no edge to the controller's crate, optional or dev. The choice is confirmed when the evidence below lists which of ACP's crate-private items the fixture uses. If ACP would have to publish its internals for a test crate, the builder stops and the Lead decides between that and moving those tests onto the public binding.

### The evidence job, running beside step 1

`2026-11-26-controller-move-evidence-brief.md`, beside this file. It remakes the file table at `0029bdf5b` as unique files, and adds the rows the review asked for: every caller of the task loop with its new home, the reach-backs outside the table, each controller file's edges with test-only edges apart, and the fixture's private uses.

### Order from here

| Step | What | Who | When |
| --- | --- | --- | --- |
| 1 | The two commits above, one pull request | The pair in `2026-11-26-controller-move-step-1-pair.md` | Now |
| 2a | The evidence job | One helper, reading only | Now, beside step 1 |
| 2b | The Lead rewrites steps 2 to 6 of this plan from the evidence and replaces the outdated diagram on the design page; an independent review of the plan | The Lead, then a reviewer | When 2a is back |
| 3 to 6 | As above, on the revised plan | The same pair | After 2b |

### Step 1, as built · 26 November 2026, 15:38 EST

Pull request 454, branch `feat/harness-controller-step-1`, three commits: `729e23916` (the Host's scratch preparation), `7d7840310` (the projection moved), `fbd233113` (the record's leaf module).

**One ruling on the way.** Moving the projector into `switchboard-session-store` as its own module added an edge into that crate's existing module cycle (`provider_operation_store` ↔ `provider_session_record`), and the ratchet refused it. The Lead read the baseline entry and the type, and ruled: the fields-only `ProviderOperationRecord` moves to a private leaf module, re-exported under the same public path; the store and the projector both import the leaf; the baseline is not blessed. The section above said the projection "moves beside the record it reads"; that is now literally a leaf holding the record, with the projector beside it.

**What the Lead read:** the whole diff against `0029bdf5b`. The supervisor's product files name none of `codex_native_integration`, `collaboration_runtime` or `collaboration_service` afterwards. No manifest changed.

**What the pair reported, not re-run by the Lead:** signed suite 2,350 passed, 0 failed, 13 skipped; module-cycle check passes with the baseline byte-identical; two wrong builds each fail at an existing assertion; the public JSON of one finished and one unfinished saved request is byte-identical before and after.

**The evidence job is back:** `/Users/shravansunder/code/projects/codex-router.feat-central-signed-approvals-removed/tmp/2026-11-26-controller-move/controller-move-inventory.md`: 182 unique files (68 controller, 56 mixed, 35 ACP's own, 4 Claude on ACP, 19 Host composition); 6 fixture files with 42 files using them. Not yet read by the Lead; step 2b starts from it.

## Steps 2 to 6, rewritten on the evidence · 26 November 2026, 15:40 EST

This section replaces "Order of work" steps 2 to 6 above and answers the six review findings. The evidence is `../../../evidence/2026-11-26-controller-move/controller-move-inventory.md`, read by a helper at main `0029bdf5b`. The Lead read its totals, its fixture table (4), its Host-caller table (5) by grouping, its reach-back table (6) and its crate-rule table (7); not each of the 182 file rows. Those rows are the builder's working list.

### What the evidence says

| | Count | What it means for the move |
| --- | --- | --- |
| Unique files in the families | 182 | The earlier 153 counted folders and files as unlike units |
| Controller logic | 68 | Move as they are |
| Mixed | 56 | Split first, in the Host, by the items the table names |
| ACP's own | 35, and 4 for Claude on ACP | Stay in the Host in this deliverable. Whether they belong in an adapter crate is left to the adapter deliverables, and said to be left |
| Host composition | 19 | Stay |
| Host product callers into the moving code, from files outside the table | 10 | The whole public surface the Host needs: see below |
| Host test callers into the moving code | 167 | Each test either moves with the code it tests or stays and calls the public surface |
| ACP test-fixture files | 6 (2,094 lines) | Between them they name 53 distinct items that are not public (some the fixture's own, the rest ACP's, such as `AcpRequestPolicy`, `route_for_session` and `policy_operation_id`) and six types of the task loop |
| Test files using that fixture | 42 | None uses a crate-private ACP item directly |

### Decision 1 · the task loop gets a small crate of its own

The earlier choice in this plan (move ACP's fixture and its tests to a test-only crate) is **withdrawn**. The fixture reaches into ACP's private items in two files of 933 and 819 lines; a fixture outside ACP would force those items public for a test. That is the stop condition this plan named.

Instead: `session_owner_task.rs` (473 lines, with its two test files) moves to a new crate, `switchboard-session-task`, whose one job is to run one session's state machine as a task: the mailbox, the deadlines, the completion carrier's session types and the ports trait an executor implements.

| | |
| --- | --- |
| **It may depend on** | `provider-session-machines`, `switchboard-harness-contracts`, `switchboard-harness-shared-mechanics`, `router-clock`, Tokio. Exactly what the file imports today |
| **Who depends on it** | The controller's crate (product). `acp-client-runtime` under its `test-support` feature only, for the fixture |
| **What it buys** | ACP gets no edge to the controller's crate, optional or dev. No ACP internal is published. No test file moves. The controller's crate holds executors and policy, and the loop is a part below it that a second harness's tests can also drive |
| **What it costs** | One more crate. An edge from a harness crate to the task crate that exists only in a test feature and has to be written into the closed comparison as such |
| **Why not `provider-session-machines`** | It is pure: no Tokio, no clock. The loop would end that |
| **Why not `switchboard-harness-shared-mechanics`** | That crate must not know the session's machine; the loop names it in every signature |

The three wrappers in ACP's wire that take the loop's types (`OwnerAcpWire::reapply_setting`, `OwnerAcpWire::enqueue_close`, `OwnerStreamTarget::new` with `OwnerStreamCompletions`) are called only by the fixture. They are put behind the same `test-support` feature, so ACP's product build names no type of the loop.

**Stop and return if** the architecture comparator cannot tell a feature-only edge from a normal one. The Lead then decides between teaching it and the withdrawn alternative.

### Decision 2 · what the Host calls, by name

The design page allowed four wiring entries. The evidence finds ten product calls from Host files outside the moving set, in six groups. This list is the controller crate's public surface for the Host, and nothing else is public:

| Group | Items | The design page's entry |
| --- | --- | --- |
| Start-up | `compose_provider_cache_warm`, `ExternalProviderSupervisor::runtime_for` | Start-up construction |
| Command port | `HostSessionCommandPort::new` | Command port |
| Shutdown | `ExternalProviderSupervisor::shutdown`, `ProviderCacheWarm::shutdown` | none: **added** |
| A session's snapshot for a reader | `ExternalProviderSupervisor::owner_session_snapshot` | none: **added** |
| Approval scope | `OwnerApprovalScope` (two places) | none: **added** |
| Lane write custody | `LaneWriteCustody::project_lane_mark`, `project_lane_undo` | none: **added**, and to be looked at in step 2: these are reach-backs, and may belong on the Host's side of a neutral port |

Rule R16 (the Host holds no session logic) is claimed for this deliverable only as far as this: after the move, the Host's product code reaches the controller through these ten calls and holds the 35 and 4 harness-specific files. It is not claimed that those files hold no logic.

### Decision 3 · the reach-backs

The binding-uncertainty machine, the operation record with its write custody, and the close-evidence classification are used by controller and mixed files and are not in the file families. Table 6 lists every pair. They move with the controller: they are the Router's own book-keeping about a session's operations, which is controller logic by this plan's definition. Step 2 confirms it file by file; a reach-back that names an ACP or Codex type stops the builder.

### The order

| Step | What | Commits | Changes behaviour? |
| --- | --- | --- | --- |
| **2** | In the Host, split the 56 mixed files by the table's items; put the three ACP wrappers behind `test-support`. No folder moves | One per family of files | No. Every suite passes with assertions untouched |
| **3a** | Create `switchboard-session-task` with its layer entry and its rule in the same commit; move the loop and its tests; every importer changes its path | One | No |
| **3b** | Create `switchboard-harness-controller` with its layer entry and its rule in the same commit; move the 68 files, the controller halves of the 56, both executors and the three reach-backs. The cache-warming setting's type (the branch's `924585c9b`) lands here. Public is the ten calls above | One | No |
| **4** | The closed comparison lists the new crates' normal and build edges, with test-only edges apart; two made-up graphs are refused, each for the edge it names: controller → an ACP crate, controller → a Codex crate | One | No |
| **5** | The rename: the per-session "owner" becomes HarnessSessionController, in Rust identifiers and internal references only. Serialized names, schema component names, stored vocabulary, log and probe strings and help text keep their words; saved and public snapshots are compared before and after | One, nothing else in it | No |
| **6** | The scripted second harness drives the controller from a test that depends on no harness crate; the journeys and the restart check on the final build; stored anchors and the scheduling rule pointed at the new crates | — | — |

Step 2 is one pull request. Steps 3a to 5 are one pull request with four commits a reviewer reads one at a time. Step 6 is its proof.

### What each finding of the review became

| Finding | Answer here |
| --- | --- |
| 1 · the crate is created once, with its rule | Steps 3a and 3b each create their crate and its rule in one commit. Step 1 created none |
| 2 · re-apply by purpose | Done in step 1 (pull request 454) |
| 3 · close the source boundary before files move | Decision 1, and the wrappers in step 2. Every caller of the loop and its new path is table 3 of the evidence |
| 4 · the edge list is closed from the sources | Table 2 of the evidence is the list; step 4 writes it into the comparison with test-only edges apart |
| 5 · R16 only as far as shown | Decision 2 |
| 6 · the rename is of Rust identifiers only | Step 5 |

### Not decided here

- Whether the 35 and 4 harness-specific files leave the Host. The adapter deliverables' question.
- The design page `../../2026-11-mac-side/del-06-controller-crate.html` still shows four wiring entries, a temporary ACP edge and the loop moving into the controller's crate. It is corrected to this section when the plan has been reviewed.

## After the plan review · 26 November 2026, 16:44 EST · what is done, what the evidence shows, what is not yet a plan

**The section "Steps 2 to 6, rewritten on the evidence" above is not to be seated.** Its independent review found it not ready, with eight findings (`../../../evidence/2026-11-26-controller-move/review-move-plan-steps-2-to-6.md`). The Lead accepts all eight.

### Done

- Step 1 is on main: `36626f6319f5f5346cf9cee0c20eea15c0a3135e` (pull request 454).
- The three wrapper gates the review cleared are on main: `104d1813974cbf8cd8913aa1a0607e0d4183dbd7` (pull request 455). ACP's product build names no item of the session task loop.

### What the item-level evidence shows

Three helpers read the tree after step 1 (`cut-sheet-part-1.md`, `-2.md`, `-3.md` beside the review). The Lead extracted `the-items-that-decide-the-cut.md` from part 1 and read the places named below in the code.

| Measured | Count | What it means |
| --- | --- | --- |
| Product items in the mixed and named files | 411 | |
| Of those, controller-labelled or unlabelled items whose signature names a harness, custody or Host type | 39, in 13 files | The signature-level cut is small |
| Distinct moving items used by product code that stays | 89, in 294 places | The earlier "ten calls" was wrong. Most are the supervisor's own methods and their argument types |
| Inherent methods of the ACP-side runtime (`ExternalProviderRuntime`) | 51 | |
| Of those, called from controller or mixed files | about 40 | **The supervisor calls the concrete ACP runtime directly in about forty places.** Part two put the session's lifecycle and work behind the harness contract. It did not put the supervisor's own calls there: settings control, session inspection, prompt preparation, the frame limit, and the rest |
| Test functions in the moving families | 404 | Each needs a home; 91 controller candidates and 81 unlabelled ones could not be resolved from source alone |
| Places the per-session "owner" is visible outside Rust identifiers | 72 | The rename's compatibility list |
| Mentions of a moving path outside `crates/` | 2,445 | Mostly the schema-audit ledgers |

**So the move is not a move yet.** Before files can leave, the supervisor's forty-odd calls on the ACP runtime need one of two things each: the method is controller logic that only lives in the runtime's file and moves with the supervisor, or it is a call into the harness and needs a place on a neutral interface. Deciding that, method by method, is the next piece of the Lead's design, and it is larger than the Lead's ruling D55 ("the controller moves out of the Host at once") assumed.

### Decisions the Lead has reached so far, from the code

| Group | What was read | Decision |
| --- | --- | --- |
| The error type `ExternalProviderRuntimeError` | Its whole definition (`acp-client-runtime/src/provider_client_contract.rs:176`): declared in ACP, with wording about ACP in several variants, but built and matched in fourteen Host product files as the session's own error vocabulary; it names `ProviderSettingKind` from `provider-session-machines` | It moves, as it is, to `provider-session-machines`, with the three small types it names (`ProviderError`, `AcpProtocolVersion`, `ProviderErrorCorrelationId`), and is re-exported from ACP so no caller's path changes. Not to the contracts crate, which cannot name `ProviderSettingKind`. Its texts do not change |
| Three small result types (`AutoRealization`, `ProviderSessionActivity`, `ExternalProviderApprovalRefusalReason`) | Their definitions: plain enums | The same: to `provider-session-machines`, re-exported from ACP |
| `ProviderWorkRoots` | Its definition (`codex-router-host/src/provider_work_roots.rs:19`): a list of paths and the state of a hook | The three data types move with the controller. The functions in that file that write the hook to disk stay in the Host |
| `ClaimedNotice` | `switchboard-message-custody` depends on the central link client and four more of our crates | Not an allowed edge for the controller as it stands. Needs a neutral value for "the notice being handed over"; not designed |
| The task loop and ACP's fixture | The review counted six private ACP items the fixture crosses, not fifty-three, and showed the comparator cannot express a feature-only edge | Leading option: the loop goes into the controller's crate; the fixture moves to a test-only crate that depends on ACP and the controller, with the six items public under ACP's `test-support`; ACP's tests reach it by a dev-dependency. Not yet checked against the comparator's test-only policy |
| Cache warming | Its machine types are Claude's | Stays in the Host with the Claude files. Not read further |
| `replace_failed_session` | Takes `AcpTransport`; test-only | Stays with ACP's or the Host's test support |
| The command port's maps of the Host's ACP delivery errors | Signatures only | The port stays in the Host |

### Not designed, and what it needs

1. **The supervisor's calls on the ACP runtime**, method by method (table C of part 1).
2. **The Host-facing surface** as complete signatures (finding 2): from table B's 89 items.
3. **A home for each of the 404 tests** (finding 5): from part 2.
4. **The rename's ledger** (finding 6): from part 3, tables F and G.
5. **Manifests, selectors, ledgers and the stale design page** (finding 7): from part 3, tables H and I.
6. **How the build check enforces the new crates' edges** (finding 1).

## The supervisor's seam with a harness connection · 26 November 2026, 17:05 EST

Read by the Lead at `2b65f1139` (the merged head of pull request 455; the Host's files are the same at main `104d18139`): the whole of `crates/codex-router-host/src/external_provider_runtime.rs`, every product call site named below, the binding and the supervisor's constructor, `SessionOwnerDoor::new`, `session_owner_ingress.rs`, the capability report and the client's `connection_capability_report`.

### Two corrections to the section above

1. **"About forty calls" was a count of test code.** The 51 inherent methods of `ExternalProviderRuntime` include its test fixture (`create_session`, `load_session`, `prompt`, `set_setting`, `steer_session` and the rest live in `external_provider_runtime/owner_fixture.rs`, compiled only under `#[cfg(test)]`, `external_provider_runtime.rs:555`) and its `test-support` controls. **In a product build the runtime has fourteen methods.** Three are used only by the Host's start-up (`initialize_with_mcp_http_and_hub`, `set_endpoint_id`, and `admission()` for the name, version and MCP flag). **Eleven are reached from the supervisor's product files, at 26 call sites.** The seam is small.
2. **The contracts crate does declare `ProviderSettingKind`** (`switchboard-harness-contracts/src/harness_settings.rs:7`); the reason given above for the error type's home was wrong. The home (`provider-session-machines`) stands for a different reason, in the last table of this section.

### The eleven methods, and what each becomes

| Today, on the concrete runtime | Product call sites in the supervisor's files | What it is | After |
| --- | --- | --- | --- |
| `owner_clock()` | `provider_notice_delivery.rs:95`, `provider_session_inspection.rs:21`, `provider_owner_delivery.rs:405` | The Host's clock: start-up gives the same `clock` to the runtime (`provider_startup_composition.rs:202`) and to the supervisor (`:323`) | **Gone.** The supervisor uses its own `clock` |
| `session_setup()` | `external_provider_supervisor.rs:169, 178, 217`; `provider_conversation_backend.rs:235, 290, 334`; `provider_session_inspection.rs:74` | The supervisor's own state (work roots, requested modes) stored inside the runtime | **Moves to its owner:** a field of the supervisor's `RuntimeBinding`. Not a call on the harness |
| `retirement()` | `external_provider_supervisor.rs:526, 637`; `provider_owner_delivery.rs:454`; `provider_owner_prompt.rs:301` | The connection's stop signal, a token | **A value** on the binding the Host hands in |
| `session_owner_door(store, hub)` | `external_provider_supervisor.rs:386` | The runtime building the supervisor's own session door around ACP's provider, and attaching its ingress to it | **The supervisor builds its door.** The connection gives the provider: `session_provider(tasks)`. The ingress comes in on the binding and the supervisor attaches it |
| `capability_report(session)` | `provider_session_lifecycle.rs:33, 109`; `provider_session_inspection.rs:42` | The connection's advertisement with the session's own negotiated values laid over it; the runtime reads those values out of the supervisor's door | `capabilities(observed)`: the supervisor passes the session's observed report, which it already holds (`owner_session_snapshot`, `:230`) |
| `admission().supports_load` | `provider_conversation_backend.rs:439` | The same advertisement (`load_session`; `provider_client_initialization.rs:25, 32`) | `capabilities(None).await.load` |
| `prepare_owner_prompt(session, input)` | `provider_owner_prompt.rs:221`; `provider_owner_delivery.rs:281` | The harness shaping and checking a caller's input | `prepare_prompt(input, observed)` |
| `take_permission_refusal(operation)` | `provider_owner_prompt.rs:369` | A call into the harness | The same, on the trait |
| `frame_limit_exceeded()` | `provider_owner_prompt.rs:489` | "The connection ended because a message from the harness was too large" | `ended_on_oversized_message()` |
| `can_reuse_setting_confirmation(kind)` | `provider_settings_control.rs:184` | A fact about the harness's behaviour | `reuses_setting_confirmation(kind)` |
| `shutdown()` and `shutdown_failed()` | `external_provider_supervisor.rs:643, 647` | Stop the connection; did its task fail to join. Today `shutdown` also stops the door | `shutdown()` returning `Stopped` or `OwnerFailedToJoin`. The supervisor stops its own door first |

```rust
/// One harness connection, as the supervisor uses it. The supervisor holds no concrete connection.
pub(crate) trait HarnessConnection: Send + Sync {
    /// The provider the supervisor's session door binds each session through.
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider>;
    /// What this connection advertised, with a session's own negotiated values laid over it when given.
    fn capabilities(&self, observed: Option<CapabilityReport>) -> RequestFuture<'_, CapabilityReport>;
    /// Shape and check a caller's input for this harness.
    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, ExternalProviderRuntimeError>>;
    fn take_permission_refusal(&self, operation: &OperationId) -> Option<ExternalProviderApprovalRefusalReason>;
    fn reuses_setting_confirmation(&self, kind: ProviderSettingKind) -> bool;
    fn ended_on_oversized_message(&self) -> bool;
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown>;
}

pub(crate) enum ConnectionShutdown { Stopped, OwnerFailedToJoin }

pub struct ExternalProviderBinding {
    pub identity: ProviderBindingIdentity,
    pub connection: Arc<dyn HarnessConnection>,
    /// The connection's own stop signal.
    pub retirement: CancellationToken,
    /// Carries the harness's callbacks into the door the supervisor builds.
    pub ingress: Arc<SessionOwnerIngress>,
}
```

Seven methods and two values. `ExternalProviderRuntime` stays a Host file and implements the trait over the ACP client; each method's body is today's body. `CapabilityReport` and `PreparedPrompt` are `session-event-model` types the supervisor already uses.

### The Host's ACP files that take the runtime out of the supervisor

`runtime_for` has nine product callers outside the supervisor. With the seam none of them needs the concrete runtime:

| Caller | What it does with the runtime | After |
| --- | --- | --- |
| `provider_acp_delivery_route/provider_content_commands.rs:163, 229, 290` | `capability_report`, then checks content against it | A supervisor method that returns the session's `CapabilityReport` by the one rule above; `unsupported_content_type` reads `prompt_content` |
| `provider_acp_session_loading.rs:103, 218` (and `:189, :458`) | The clock, and `capability_report().supports_load` | The supervisor's clock; the same method, `.load` |
| `provider_acp_delivery_route/session_delivery_route.rs:48` | Passes it to the loadability check | The parameter goes |
| `provider_acp_route_claim.rs:102`, `collaboration_runtime/startup_composition.rs:389` | Is there a binding | `has_binding(endpoint)` |
| `provider_session_command_port.rs:390` | A test hold, under `#[cfg(test)]` | Test-only access, below |

### What stays as it is in this step

- **Tests.** 36 test call sites in 18 files take the concrete runtime from the supervisor to drive the fixture. Under `#[cfg(test)]` the binding keeps the concrete runtime beside the trait object and `runtime_for` stays, test-only. That is a stand-in: it keeps the suite unchanged while the seam goes in, and it ends when the test ledger gives each of those tests a home.
- **The types the trait names from ACP's crate** (`ProviderTurnInput`, `ExternalProviderRuntimeError`, `ExternalProviderApprovalRefusalReason`) stay where they are while the trait lives in the Host. When the supervisor leaves the Host they move to `provider-session-machines`, re-exported from ACP: `ProviderTurnInput` wraps `session_event_model::ProviderSubmission`, and the trait also names `CapabilityReport` and `PreparedPrompt`, which the contracts crate cannot name because it does not depend on `session-event-model`.
- **`SessionOwnerIngress` and the request policy** (`session_owner_ingress.rs`, `host_request_policy.rs`). The ingress forwards into the door and nothing else; it implements one trait declared in the request policy's file. I read the ingress to line 60 and the policy to line 40. Their home is decided with the cut, not here.
- **The other ACP names in the supervisor's product files.** Besides the runtime, those files name ACP's crate directly in 22 places, for eight things: `ProviderTurnInput`, `InvalidSettingSessionDisposition`, `RestoreFailure` and `RestorePhase`, `ProviderError`, `ProviderErrorCorrelationId`, `provider_diagnostics`, `AUTO_PERMISSION_MODE`, and `acp_transport::TransportRun` (which is declared in the contracts crate, `harness_identity.rs:122`, and only reached through ACP's path). This step leaves them. They are plain values and one diagnostics function; each needs a neutral home before the supervisor can leave, and that list is the next piece of this design.
- **The work observer** (`external_provider_runtime.rs:244`, a debug-only feature) is handed in on the binding under the same `cfg`, so the supervisor does not name ACP's module for it.
- **No file leaves the Host, no crate is created, no manifest edge changes.** This step is a refactor inside one crate that the existing suite can prove, and after it the supervisor's product files name the ACP runtime nowhere.

### Why this comes first

Every later step of the move assumed the supervisor could leave. It could not while it held `Arc<ExternalProviderRuntime>`. This step removes that hold without deciding anything about crates, the task loop, the fixture or the tests, so it can be built now. Brief: `2026-11-26-controller-move-connection-seam-pair.md`.

### Rulings during the build of the seam · 26 November 2026, 17:10 EST

Both came from the Implementer's stops before any edit, and both were right to raise.

1. **When the session's observed capabilities are sampled.** Today the runtime reads the connection's report first (`provider_client_operations.rs:28-31` awaits the auth status lock) and the session's snapshot after (`external_provider_runtime.rs:437-448`, `:163-170`). With the seam the supervisor samples the snapshot first and passes it in. The fields that can differ are steering, modes and configuration options, when a session is activated or unloaded during that one lock read. **Ruled: sample before, as designed; no callback through the trait.** These reads are advisory checks before the session's controller makes the real decision; a publication or an unload can land just after either order; no caller holds anything across the call that makes the later sample more correct. It is recorded as the one named behaviour difference of this step, and the Verifier checks it is the only ordering change in the 26 call sites.
2. **`ExternalProviderBinding` is public and built by the Host's integration tests**, which compile the library without `cfg(test)`. **Ruled:** the trait `HarnessConnection` and `ConnectionShutdown` are `pub` (the Host will implement the trait from another crate once the supervisor leaves); the binding's fields become private; the supervisor's file has one crate-visible constructor; the runtime's file has the public conversion `ExternalProviderRuntime::into_binding(self, identity)`, which start-up and the integration tests call. The invariant is unchanged: the supervisor's product files do not name the runtime.

### The error the supervisor speaks: open, with what is known · 26 November 2026, 17:13 EST

The decision of 16:44 above ("the error type moves as it is to `provider-session-machines` with three small types") was made on too little reading. Read since:

- **The family is larger.** Its variants also name ACP's `InvalidSettingSessionDisposition`, and ACP's `RestoreFailure` and `RestorePhase` wrap it. The setting types its variants name are already in the contracts crate. Its inherent method and its `From<ProviderWireFailure>` (`provider_acp_error_mapping.rs:7, 60`) use only the machines crate's types and could move with it; the two functions that read the ACP library's error are free functions and stay.
- **The machines crate's policy.** `provider-session-machines` is the "deciding code" crate; its allowed workspace dependencies are `state-machine-core` and the contracts crate (`workspace-architecture-check/tests/integration/crate_layer_policy.rs:124`), and it has no `thiserror` dependency. Putting this error there adds a dependency and puts a vocabulary with ACP's words and codes into the crate of the machines.
- **Names would collide.** The machines crate has its own `RestoreFailure` (an enum) and a `RestorePhase` with the same two variants as ACP's.
- **A neutral failure vocabulary already exists** there: `ProviderWireFailure` and its kind, which the error already converts to and from.

So there are at least three ways, and I have not read enough to choose: move the family to the machines crate as it is; move it to the contracts crate with the setting-failure reason as a type parameter, as `FailedProviderSetting` already is; or stop the supervisor speaking this type, by having the connection's three calls return the neutral failure and keeping ACP's error on ACP's side. What decides it is where each variant is built and matched, and which reach the supervisor only through the seam. That is being collected: `2026-11-26-controller-move-error-vocabulary-evidence-brief.md`. Nothing is seated on this until it is read.

Two of the eight ACP names need no decision: `TransportRun` and `AUTO_PERMISSION_MODE` are declared in the contracts crate (`harness_identity.rs:122`, `lifecycle_settings.rs:12`) and only reached through ACP's path. And `"acp_client_runtime::provider_diagnostics"` in `provider_error_trace_capture.rs:13` is a tracing target string, not a Rust path.

### Three files that go with the controller · 26 November 2026, 17:20 EST

Read in outline, with every `use` line and every in-crate path: `session_owner_ingress.rs` (124 lines), `host_request_policy.rs` (113) and `external_provider_approval_context.rs` (24). None names a type of ACP's crate or of the ACP library; the only mention is the word in one comment. The ingress depends on the session door and nothing else of the Host. The policy implements the machines crate's `RequestPolicy` over the approval context. They are the controller's own code, handed to the ACP client when it is built because that client is generic over these payloads. **They move with the controller.** The Host's runtime file goes on naming them, from the controller's crate.

### The next measurement, after the seam is on main

The helper's table of "89 moving items used by code that stays" is matched by name and its first rows are wrong (it lists `LiveOperation::pending` as used by `auth_file_reload.rs`, which calls another `pending`). I will not size the Host-facing surface from it. The compiler can: on a throw-away branch, after the seam, create the crate, move the controller's files, and collect every error without fixing any. Unresolved paths from the moved files are what the controller still names of the Host and of ACP; privacy errors from the Host are the surface it needs. Brief to be written when the seam has merged, because the list is only true after it.

### The error the supervisor speaks: what the evidence shows · 26 November 2026, 17:25 EST

Evidence: `../../../evidence/2026-11-26-controller-move/error-vocabulary.md` (a helper's tables at main `104d18139`). Checked by me in the code: `provider_owner_prompt.rs:375-379`, `provider_create_result.rs:58-87`, `provider_owner_operations.rs:119-127`.

| Measured | Count |
| --- | --- |
| Variants of `ExternalProviderRuntimeError` | 41 |
| Variants the Host's product code matches by name | 34 |
| Variants the Host's product code can be handed or builds: 8 it builds itself, 9 that the conversion from the neutral failure can give, 2 that only the harness's prompt preparation gives | 19 |
| Host product files that name the type | 12 |
| Product places where the supervisor turns a neutral failure from the session's controller back into this type | 4 |

**What this means.** The session's controller already answers in neutral types (`ProviderWireFailure`, the machines crate's `RestoreFailure`, `OwnerCreateFailure`). The supervisor converts those answers into ACP's error, in four places, only to feed its own functions that turn an error into a caller's failure. So in the supervisor this type is not "what the harness said": it is the supervisor's own in-between vocabulary, kept in ACP's crate for history. About fifteen of the 34 arms it matches cannot be reached in a product build by anything I have found; the test fixture, which returns the ACP client's errors straight into those functions, is what still reaches them.

**Two ways, both real.**

| | Move the type as it is to `provider-session-machines` | Give the supervisor its own, smaller failure type, and leave ACP's error in ACP |
| --- | --- | --- |
| What changes | A move and re-exports; `thiserror` joins that crate | The supervisor's six projection functions take a type of about nineteen variants built straight from the neutral answers; the seam's `prepare_prompt` returns a small refusal; the four conversions go |
| Gains | Small, mechanical, no caller's text can change | The controller stops speaking ACP's words; no ACP name in a neutral crate; dead arms go |
| Costs | A vocabulary with ACP's texts and `AcpProtocolVersion` in the crate of the machines; two types named `RestoreFailure` there; if the second way is taken later, the type moves twice | Every caller-visible text must be shown unchanged; the tests that feed ACP's errors into the projections need a home first |
| Who pays | Whoever reads the neutral crate | The builder, and it waits on the test ledger |

**Not chosen yet, and why.** The compiler measurement after the seam will list exactly which ACP names the moved files still need; with that list the size of each way is known instead of estimated. I lean to the second, done inside the Host before the move, the same shape as the seam. Nothing is seated on either.

### What crosses the cut, from the module graph · 26 November 2026, 17:47 EST

Evidence: `../../../evidence/2026-11-26-controller-move/measure/what-crosses-the-cut.md` with its script, taken on the seam's head `ccc05d20b` with `cargo-modules` 0.28.0 (2,840 nodes, 9,993 use edges). I read its coverage notes and tables 1, 2 and 4.

**What the tool sees and does not.** It resolves the types in signatures and fields. It does not walk function bodies, so a call made inside a function is not in the graph. Its "product" graph also contains items that only exist with the test-support feature. **So this is the cut at the level of types, and nothing more.** 191 edges have an endpoint it could not place.

**Out of the controller, by type: 30 items.**

| Used from | Items | What they are | What follows |
| --- | --- | --- | --- |
| ACP's crate | 3 | The three types the seam's trait names | The error question, open above |
| ACP's crate | 7 | The task loop's types (`session_owner_task`): its handle, ports, completion and error | The known item: the loop has to live where the controller can name it |
| Files classed "Host" | 19 | `binding_dispatch_permit.rs` (4), `operation_machines/custody_machine.rs` (6), `operation_machines/operation_record_machine.rs` (5), `session_store_dispatch.rs` (3), `session_close_evidence.rs` (1) | **These are the controller's own.** They were classed "Host" only because the inventory did not list them. Reclassed as controller: the plan review's finding 4 said the same of two of them |
| A file classed Claude's | 1 | `ProviderWorkRoots` | Already decided: its data types move with the controller |

**Into the controller, by type: 29 items.** The ACP-side runtime uses exactly what the seam gave it (the trait, the binding, the shutdown answer, the ingress, the request policy and its payloads, the provider type, the approval context). The Host's ACP delivery files use three queue and acceptance types and four notice types. The rest are uses from the files reclassed above.

**With those five files reclassed, no type the controller's files name comes from a file that stays in the Host**, and one of the three two-way file pairs goes away (`session_store_lane.rs` with `session_store_dispatch.rs`). The other two pairs are inside the moving set.

**Still not measured:** calls made inside function bodies, in both directions. That is where the supervisor's methods called by the Host's own files are, and where the error type is built and matched. For those, a trial move on a throw-away branch is still the only measure I know, and it is worth doing only after the file classes above are corrected.

Checked by me in the five reclassed files at `ccc05d20b`: none names ACP's crates, the ACP library or the runtime, and what they use inside the Host is the controller's own (`provider_operation_custody`, `operation_machines`). The whole `operation_machines/` folder goes with them, its third machine `uncertainty_cell_machine.rs` included. Those three are declared machines sitting in the Host; whether they belong in the machines crate is a separate question, not part of this move.

### What crosses the cut inside function bodies · 26 November 2026, 20:06 EST

Evidence: `../../../evidence/2026-11-26-controller-move/body-measure/what-crosses-the-cut-in-bodies.md` with its scripts, taken at main `f12b3f853` from rust-analyzer 1.88's index of the workspace (5,047 documents, 267,359 reference results). The helper proved the index on three facts I named before using it: the three `pending` calls in `auth_file_reload.rs` resolve to the standard library's (an earlier name-matched table had them as `LiveOperation::pending`); three uniquely named methods have the same count in the index as in a text search; and a call through `Arc<dyn HarnessConnection>` resolves to the trait's method. Nine files that only exist in test or debug builds are not in the index. I read the checks, the counts and table 3, and grouped tables 1 and 4 by declaring file with a script of my own; I have not read the 400 rows one by one.

| Measured | Count | What it means |
| --- | --- | --- |
| Items the Host's own product code uses of the controller's files | 9 | The Host-facing surface is small: the approval context, the three names of the seam, one supervisor method (`session_model_catalog`), two queue types and their modules. The earlier "89 items" was name matching |
| Items the controller's files use that are declared elsewhere | 400 | 223 of them in files classed "mixed"; 367 are uses inside function bodies that the module graph could not see |
| Items of other files that use the controller's files | 304 | 281 from mixed files |
| Items in mixed files | 884 | 442 would move as they are, 393 are held, 49 not indexed. **The 393 is too high:** 120 product items are "held" only by the word `crate` at the root of a path, which is not a use. Being made again |

**Out of the pure controller files, in product code, the knots are few:**

| Declared in | Used by (product) | What it is |
| --- | --- | --- |
| `acp-client-runtime`'s task loop (`session_owner_task.rs`) | the session's registry and its neighbours | The known item: the loop has to live where the controller can name it |
| `acp-client-runtime`'s `provider_client_contract.rs` | `harness_connection.rs` (2), `provider_operation_admission.rs` (2) | The error the supervisor speaks |
| `acp-client-runtime`'s `ProviderTurnInput` | `harness_connection.rs` (1) | The seam's `prepare_prompt` takes ACP's input type |
| The Host's `ProviderWorkRoots` | three files of the session's creation, recovery and execution | Already decided: its data types move with the controller |
| The Host's ACP runtime | `harness_connection.rs` (1) | The place the runtime is turned into a binding |

**Two file classes were wrong** and are corrected for the next table: `provider_cache_warm/cache_warm_machine_test.rs` and `provider_cache_warm_test.rs` are Claude's, not the controller's. They are the only users of the 41 cache-warming items and of `CacheWarmSetting`, so the controller's product code names nothing of cache warming directly.

**In the mixed files' product code, what holds items back** (first count; the word-`crate` rows left out): ACP's error contract 19 items, the delivery route 13, the task loop 13, `ProviderWorkRoots` 12 (which moves), cache warming 9, `provider_behavior` 8, `provider_session_settings` 6, and ones and twos after that.

**What follows.**

1. **The error type is the largest single knot that is a decision and not a move:** about 19 held items in mixed files and 4 uses in the pure files. The second way (the supervisor's own smaller failure type, ACP's error staying in ACP) now has a size. Its design is next.
2. **The mixed files are the bulk of the work**, and it is splitting, not untangling: most items already "would move". The corrected table says how much per file.
3. **The Host-facing surface (the review's finding 2) is answered:** nine items.

### The corrected count, and the two knots that decide the move · 26 November 2026, 20:11 EST

Evidence: `../../../evidence/2026-11-26-controller-move/body-measure/what-holds-the-mixed-files.md`, from the same index, no new analyzer run. The helper confirmed on three source lines that `crate` and a crate's name at the root of a path are tokens of their own, and left them out as holders. I read its per-file table and grouped its table of `acp-client-runtime` uses by declaring and by using file with my own script; not each row.

| Measured in product code | Count |
| --- | --- |
| Items in the 17 mixed product files | 458: **304 would move as they are, 154 are held**, none unresolved |
| Mixed files where more is held than moves | `provider_prompt_contents.rs` (0 of 14 move), `provider_create_result.rs` (0 of 7), `provider_conversation_backend.rs` (2 of 14), `provider_owner_prompt.rs` (7 of 15) |
| Items of `acp-client-runtime` used by controller and mixed product code | 129 items, about 450 uses, in 25 files |

**Where those 450 uses are:**

| Declared in | Items | Uses | Where the uses are |
| --- | --- | --- | --- |
| The error contract, `provider_client_contract.rs` | 83 (the error and its variants are most of them) | 208 | `provider_operation_failure.rs` 78, `provider_create_result.rs` 35, `provider_settings_control.rs` 34, `provider_session_command_port.rs` 24, `provider_conversation_backend.rs` 15, the supervisor 9, five more places with 13 between them. The type's own name accounts for 75 |
| The task loop, `session_owner_task.rs` | 23 | 183 | The session's files: creation 57, execution 34, its lifecycle 18, storage 16, calls 15, and six more |
| `provider_behavior.rs` (`ProviderTurnInput`, `ProviderError`) | 8 | 27 | |
| `provider_session_settings.rs` | 4 | 14 | |
| `provider_restore_failure.rs` | 7 | 9 | |
| `permission_mode_plan.rs` (`AutoRealization`) | 4 | 8 | |

**So two decisions carry 391 of the 450 uses:** what error the supervisor speaks, and where the task loop lives. The other 58 are small types that go to the contracts or machines crate as earlier ones did.

**What this does to the error question.** Three files hold 147 of its 208 uses, and they are the functions that turn an error into a caller's failure. So the second way (the supervisor's own failure type) is a rewrite of those three files and edits in six more, not a change spread over the Host. That keeps my lean. It is still not chosen: every text a caller can see comes out of those three files, and I have not yet read them and section D of the error evidence in full. That reading is the next thing I do on this line, and the design follows it.

**What it does to the task loop.** 183 uses in eleven of the session's own files. The loop is not something the controller calls now and then; it is what the session's code is written against. It has to be nameable by the controller's crate without an edge to ACP, which is the earlier leading option (the loop goes into the controller's crate, ACP's fixture reaches it from a test-only crate). Not re-checked against the comparator tonight.

### The error the supervisor speaks: what it is used for · 26 November 2026, 20:28 EST

Read by me at main `f12b3f853`: all of `provider_operation_failure.rs` and `provider_create_result.rs`, the conversions at `provider_owner_prompt.rs:367-395` and `:482-498`, and `provider_owner_operations.rs:118-127`.

**What I found.** `runtime_failure` (`provider_operation_failure.rs:187`) is one table: an error variant in, and a caller's failure out, as a kind, a stage, an effect and a fixed text. Everything it does not name falls to one last row ("provider operation response was not available after dispatch"). The places that call it start from a neutral answer of the session's controller and build an ACP variant only to pick a row: `OwnerCreateFailure::TransportUnavailable` becomes `TransportFailure`; a completed prompt whose local cause is "compaction unconfirmed" becomes `CompactionUnconfirmed`; an oversized message becomes `FrameLimitExceeded`; a coded restore failure is wrapped as ACP's `RestoreFailure::attempted(coded.into())`.

**So ACP's error is the key of the supervisor's own table.** The second way is then narrower than "a new error vocabulary": a closed type of the supervisor's own whose variants are the rows it can actually reach, built straight from the neutral answers, with `runtime_failure` matching on it and every text unchanged. The nine coded rows are one variant holding the contract's `ProviderWireFailure`.

**Two things I have not read and will not guess:** the settings path (`provider_settings_control.rs`, 34 uses) and the command port (`provider_session_command_port.rs`, 24), and two functions of the Host's ACP loading file that make restore texts from ACP's error (`load_error_reason`, `closed_restore_reason`). Those two functions are ACP's words and may have to stay on ACP's side of the seam with a neutral value crossing it.

**Evidence commissioned** from the helper that holds the index: `2026-11-26-supervisor-failure-type-evidence-brief.md`. Every one of the 208 uses as a path; every text a caller can receive; which of the 41 variants can arrive in a product build; and the tests that feed ACP's error into these functions. The design is written when I have read it against the code.

**One earlier decision corrected.** "Three small result types are plain enums and move to a neutral crate" does not hold for one of them: `ExternalProviderApprovalRefusalReason` has a variant holding the session event model's `ManagedInteractionRefusal`, and the contracts crate may not depend on that crate. It is decided with the failure type, not before it.

### The error question is closed · 26 November 2026, 21:55 EST

Built and merged as pull request 459 (`30b864735`): the supervisor's failure table is keyed by its own `OperationFailureCause`; the seam's `prepare_prompt` returns a neutral `PromptRefusal`; ACP's error, its `RestoreFailure` and its `RestorePhase` are gone from the controller's and mixed product code. Brief, rulings, acceptance and merge: `2026-11-26-controller-move-piece-the-supervisors-failure-cause.md`. Of the 450 uses of the ACP runtime crate measured this evening, the 208 of the error contract are dealt with, except the three small sibling types in that file. **Next knot: the task loop's home (183 uses).**

## What still holds the move, measured at today's main · 27 November 2026, 10:45 EST

Evidence: `../../../evidence/2026-11-27-controller-move/what-still-holds.md` (a helper's re-run of last night's scripts at `874324e015fe7d3de16a137baea6ecee1f1ab760`, with a fresh index; its full tables are beside it). I read its per-file table, grouped its 137 held rows by holder with my own filter, read every row whose holder is something the moving code **names**, and opened these in the code: `provider_work_roots.rs` (whole), `external_provider_supervisor/provider_session_scratch.rs` (whole), `external_provider_supervisor.rs:100-170, 380-402`. I did not read the rows held only by a staying file or a test naming them.

| Measured in the 17 mixed product files | Last night | Today |
| --- | --- | --- |
| Items | 458 | 461 |
| Would move as written | 304 | 324 |
| Held | 154 | 137 |
| Items of ACP's crate named by controller and mixed product code | 129, in about 450 places | **23, in 183 places, all of them the task loop** |

**The 137 are two different things, and only one of them is in the way.**

| Kind | How many | What it means |
| --- | --- | --- |
| A moving item **names** something that stays | 58 rows, counted by the first thing each names, in the groups below | In the way unless a ruling takes its file out of the move |
| A staying file or a test **names** a moving item, and it names nothing that stays | 79 rows | Not in the way. This is the list of what the new crate must make public (the Host's ACP delivery route alone names 27 items), and of tests that either move with the code or call it from outside. It replaces "ten calls" in Decision 2: the real public list comes from these rows |

(My first version of this table said 46 and 91, and listed six groups. I had not counted; I had read the largest groups and stopped. The counts above are from the rows.)

**What the moving code still names, by group.**

| What it names | Rows | What I read | What happens to it |
| --- | --- | --- | --- |
| The task loop (`session_owner_task.rs` in ACP's crate) | 13, in the session's door, its publisher and its registry | The loop imports nothing of ACP | It moves to a crate both sides may name: Decision 1 stands |
| The Host's ACP delivery route (`provider_acp_delivery_route.rs` and two files under it) | 12, all from `provider_session_command_port.rs` | The rows only. They are the command port's own calls into the route and its maps of the route's errors | Ruled earlier and confirmed by these rows: the command port stays in the Host. It is not controller code; it is the Host's entry that calls both. Its rows stop counting. This withdraws the command-port entry from Decision 2 |
| `ProviderWorkRoots` and its hook types (`provider_work_roots.rs`) | 10 | The whole file: three plain data types, one pure function (`session_work_roots`) and one that formats a command line; two functions that write to disk | The file is split in the Host: the data types and the two pure functions go with the controller's files; `launch_node` and `install_work_roots_hook` stay. One small build piece, no behaviour change |
| The cache-warming machine (`provider_cache_warm/cache_warm_machine.rs`), and `CacheWarmSetting` | 9 and 1, all inside `provider_cache_warm.rs` | The rows only | Ruling: the whole cache-warming family stays in the Host with Claude's files and calls the controller from outside. Its rows stop counting. This withdraws the two cache-warming entries from Decision 2 |
| Test fixtures (`session_owner_preparation_fixture.rs`, `binding_store_fixture.rs`, `owner_fixture_failures.rs`) | 7, in the door and in `submit_owner_prompt` | The rows only | Test-only names inside product files. Settled with the tests' homes; to be read then |
| `PrepareProviderScratch` (`provider_session_scratch.rs`) | 3 | The whole file, 22 lines: the port's type and a helper that calls it | A classification error, not a hold: the file is the port, and it moves with the controller |
| `ExternalProviderRuntime` | 2 | `RuntimeBinding.runtime` is compiled only for tests; `new_with_session_tokens` names two fixture functions | Product code no longer holds the ACP runtime: the connection seam did its job. Test-only; settled with the tests' homes |
| `load_error_reason` in `provider_acp_session_loading.rs` | 1, from `restore_operation_failure` | The row only | **A real hold I have not read.** The controller's failure table still calls ACP's function for a restore's text. It needs a neutral value crossing the seam, as the other restore texts got in pull request 459. To read and brief with the work-roots split |

**So, in order, what is left of DEL-06:**

1. Split `provider_work_roots.rs` (a build piece, ready to brief; nothing waits on anyone).
2. The tests' homes: 31 product items are held only by tests, and last night's count was 404 test functions in the moving families. Each test moves with its code or calls the new crate from outside. To be listed from the full tables before the move, not during it.
3. The two crates, each with its row in the layer table, which is the owner's: the task loop's small crate, then the controller's. Built on a branch as with the shared crate (D80); merged on his yes. Their allowed lists are derived by the build and shown to him on the same crates picture.
4. The move itself, the rename, and the scripted second harness, as steps 3b to 6 above say.

**One thing I saw and am not settling here.** The controller's own set-up type holds `WorkRootsHook`, whose `Ready` variant is "the hook that makes Claude ask outside the roots". That is one harness's mechanism held by the code that must not know a harness. It moves as it is in this deliverable (the rule is "as they are"); it belongs on the list of harness-shaped spots to remove when Claude goes through its SDK.

## Two of the groups are gone · 27 November 2026, 11:36 EST

Pull request 467, squash-merged at `6d72014860aed6ce77fd33a04d82299bfdeda109` (hosted checks all passed; an independent byte audit found the moved definitions identical and the nine restore texts unchanged):

- **Work roots:** the three data types and the two pure functions are in `provider_session_setup/session_work_roots.rs`; the functions that write the hook stay in `provider_work_roots.rs`. The 10 rows are gone.
- **The restore failure text:** not moved as first briefed (the function went through types of the Host's loading file). Instead the coded projection is one small pure module beside the failure table, `external_provider_supervisor/restore_failure_text.rs`, used by the controller's table and wrapped by the Host's loading. The 1 row is gone, and `load_error_reason` with its unreachable arms is removed.

**What still stands between the controller's product code and its own crate:** the task loop's 13 rows (they go when the loop has a crate both sides may name), and rulings already made that need no build (the command port and cache warming stay in the Host; the scratch port file moves with the controller). After that: the tests' homes, the two crates with their rows in the owner's layer table, and the move.

## Where the tests go, measured · 27 November 2026, 13:25 EST

Evidence: `../../../evidence/2026-11-27-controller-move/tests-homes.md` and its full table (a helper's measurement at `6d72014860aed6ce77fd33a04d82299bfdeda109` with a fresh index; source reading, nothing built or run). I read the summary whole, grouped the full table's 434 knot rows by the cut each names with my own filter, and opened `external_provider_supervisor/supervisor_test.rs` (its fixtures) and `external_provider_runtime/acp_scripted_fixture.rs` in the code. The index missed 12 of the Host's 372 source files; 90 rows are marked provisional in the table.

| Of 1,313 test functions, fixtures and test-only items in the Host that touch moving code | Rows | Of these, test functions |
| --- | ---: | ---: |
| Go with their code | 766 | 82 |
| Stay in the Host and call only what staying product code also calls | 67 | 0 |
| **Knots** | 480 | **282** |

**Almost every knot is one thing.** 398 of the knot rows are tests and helpers that start a scripted ACP agent (`launch_fixture_agent`, a Node script speaking ACP) and drive the supervisor through it. They test the controller and the ACP runtime **together**. By D33 no harness depends on the controller and the controller on no harness, so the only crate that may see both is the Host. These tests cannot go with the controller, and they name 164 controller items that no staying product code uses (named pause points, held-result probes, private restore assertions).

**Ruling (a test seam, mine).** They stay in the Host, unchanged, as what they are: tests of the composition. The controller's crate gets a `test-support` feature, and the items those tests use that are `cfg(test)` today become `cfg(any(test, feature = "test-support"))` and public **under that feature only**; the Host enables it as a dev-dependency. This is the pattern ACP's crate already uses (`test-support`, `test-observation`). No test is rewritten, split or deleted to make the move, and no assertion changes.

- **What it costs:** a test surface of about 164 names on the new crate, behind a feature. The move lists them (the evidence's test-only list is the starting point) so the surface is known and can shrink later. The architecture check has to know the Host's dev edge to the controller with that feature, and the "install shape" job has to show the shipped binary is built without it.
- **What goes with the controller:** the 766 rows, including the scripted-harness tests and their support (`session_owner_scripted_harness_test_support.rs`), `session_owner_preparation_fixture.rs` and `binding_store_fixture.rs` as the controller's test support under the same feature (staying command-port tests use the latter two).
- **The real cuts, five places, each small:** (1) `owner_fixture_failures.rs` translates ACP failures beside neutral projections: the ACP translation stays in Host test support, the two neutral helpers go. (2) and (3) two `cfg(test)` fields that hold a concrete ACP runtime (`ExternalProviderBinding.runtime`, `RuntimeBinding.runtime`) and `runtime_for`'s return type: the concrete fixture lookup moves to Host test support, keyed by the binding. (4) the constructor's `cfg(test)` calls to `fixture_owner_door` and `remember_fixture_door`: the Host's fixture registers itself instead. (5) two tests that assert a Host value and a controller value in one table (`operation_failure_cause_test.rs`, `provider_retention_startup_test.rs`): each is split into its Host half and its controller half with the same inputs. These five are a build piece of their own **before** the move, in the Host, with no behaviour change.
- **Also listed:** 151 names staying product code uses. That is the new crate's public surface for the Host, replacing "ten calls" in Decision 2.

**So what is left of DEL-06, in order:** the five test cuts (briefable now); the task loop's crate and the controller's crate, each with its row in the owner's layer table, built on a branch and merged on his yes; the move with the two name lists; the rename; the scripted second harness.
