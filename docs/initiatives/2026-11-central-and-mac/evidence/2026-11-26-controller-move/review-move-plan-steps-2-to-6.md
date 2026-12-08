# Independent review of DEL-06 controller-move steps 2–6

**NOT READY. Eight findings.** The three ACP wrapper gates and already-decided local splits can proceed as bounded step-2 work. The full split and steps 3a–5 still leave the builder to decide crate enforcement, public interfaces and test ownership.

Reviewed the 15:40 rewrite at product `0029bdf5b6d152e495905376056bffca510e6292`. I compared the step-1 branch head `fbd233113ecb6e13cc3da637e2baded9e5ebff7e` where the rewrite relies on that work. Product line references are at `0029bdf5b` unless a different pin is named. [Plan](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-harness-contract/plans/2026-11-25-the-controller-leaves-the-host.md:137) · [Inventory](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-11-26-controller-move/controller-move-inventory.md:1) · [DEL-06 design](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-mac-side/del-06-controller-crate.html:14) · [Typed deliverable](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-harness-contract/deliverables/del-06-controller-out-of-the-host.ts:3)

## Findings

### 1. The comparator cannot enforce ACP's feature-only edge

**Blocking.** Decision 1's stop condition is met. Cargo can express an optional dependency activated only through ACP's `test-support = [..., "dep:switchboard-session-task"]`. When activated it is still a Cargo normal dependency. The general comparator cannot distinguish this authorization from an ordinary normal edge.

- `crates/workspace-architecture-check/tests/integration/crate_layers.rs:63–72` deserializes kind, features and default-feature use, omitting `optional`. The features on a dependency declaration target that dependency. They do not say which source feature activates it.
- At lines 126–143 it does `match kind.kind.unwrap_or(DependencyKind::Normal)` and inserts `(dependency.pkg.clone(), kind)`. Lines 159–175 only test destinations named in the general layer list. The all-feature pass at lines 264–274 gives an activated graph without its activation provenance.
- The closed helper at `workspace_boundaries.rs:562–603` covers all workspace destinations but still decides `if !allowed.contains(&destination)` after forming the normal/build adjacency. It also cannot prove test-only activation.
- The existing `central_link_features.rs:264–294,301–325` combines declaration checks with rooted Cargo trees, explicitly separating shipping from fixture activation because workspace metadata unifies dev features. This is a usable precedent, not an already-installed rule for the new task edge.

**Close it.** The Lead must choose the enforcement before 3a. Define the optional declaration and exclusive activation, the four relevant root classes (ACP, adapter, Host/CLI shipping and fixture), closed inbound/outbound lists and exact check placement. Each new member needs its enforcement in the creation commit. Step 4 can add negative tests, or specify the final policy already enforced by 3a/3b. Test a non-optional ACP edge and activation in a shipping root as negatives. Test the intended fixture edge as positive. The two named forbidden controller edges also need to fail for the intended edge, including when the target lacks a general-layer entry.

### 2. The ten references do not close the Host-facing API

**Blocking.** Table 5 counts ten selected product references, including two uses of `OwnerApprovalScope`. Its denominator excludes retained in-family product consumers. Table 5 also lists five type/trait references separately and explicitly places the pruning worker outside the ten.

- Startup constructs `ExternalProviderBinding`, calls `new_with_session_tokens` and `set_work_roots` (`provider_startup_composition.rs:289–291,314–331`). The step-1 branch adds the scratch-preparer input to that constructor. Startup casts the supervisor to the existing `ProviderConversationBackend` port (`collaboration_runtime/startup_composition.rs:230–233`). The port is a useful existing seam.
- Retained delivery calls queue/owner operations and `submit_evidenced_delivery` (`provider_acp_delivery_route.rs:65–94,142,384–420`). `provider_acp_session_loading.rs:103–176,209–268` reads runtime and snapshots and calls owner loading methods. The content, active-turn cancel and route-claim paths also consume this boundary.
- Host retention queries `live_operation_ids` and subscribes to `subscribe_completions` before its first pass and on later passes (`collaboration_runtime/provider_retention.rs:27,73–85,126)). The design deliberately leaves that worker in the Host.
- `runtime_for` exposes an `Arc<ExternalProviderRuntime>` (`external_provider_supervisor.rs:195–203`). The startup call only needs availability (`startup_composition.rs:389`). Exposing the runtime would require the moved controller to name ACP or a Host-owned type. `owner_session_snapshot` exposes the entire reducer snapshot (`external_provider_supervisor.rs:232–243`). Recipient inventory only needs Live/Loading presence before its existing store fallback (`recipient_session_inventory.rs:56–76`). Delivery needs a separate exact run/turn and queue read. Decide these narrower contracts rather than publishing arbitrary state or leaving a duplicate admission policy in the Host.
- `host_request_policy.rs:17–21,78–99` uses scope in its cancellation contract and context. Specify that exact neutral scope/context seam rather than counting each struct literal as an API. Finding 4 addresses the lane calls.
- `codex-router-host/src/lib.rs:39–79` already exposes Rust entries and re-exports for the door, supervisor, runtime and other moved types. Inventory which paths are preserved by Host façades and which consumers deliberately change.

**Close it.** Name each remaining Host consumer, owning crate, complete signature and conversion side for construction, legacy commands, delivery, retention, shutdown, policy and test support. Decide where the inherent methods on the supervisor live. Splitting an inherent impl into files leaves it in the same crate. The host cannot add those methods to a foreign type. Tie the narrow R16 claim to these actual retained bodies and callers.

### 3. Step 2's mixed-file labels leave undecided seams

**Blocking.** Ten samples from the 56 mixed files. The labels describe responsibilities but do not generally establish a movable cut. Paths below are relative to the Host source tree.

| Mixed file | Source check |
| --- | --- |
| `external_provider_runtime.rs` | Host owns ACP construction, door assembly and callback attachment at lines 201–248. Its controller-labelled `session_setup` at 469 returns the concrete binding setup. Choose which neutral binding, setup and hooks cross. |
| `external_provider_supervisor.rs` | Controller/index ownership fits. `ExternalProviderBinding.runtime`, `RuntimeBinding.runtime` and construction at 83–101,151–155,348–374 still join the concrete runtime and door. Choose how construction/shutdown are composed and how a moved supervisor holds them. |
| `external_provider_supervisor/provider_owner_prompt.rs` | `SessionQueuePlan` names `TransportRun` via ACP at 15,35–49. The underlying type is already neutral in ACP's `transport_run.rs:5`, so this import is mechanically fixable. The controller-labelled paths still consume the mixed request, call runtime prompt preparation and read the ACP refusal at 58–75,208–223,363–399. Choose preparation and settlement evidence seams. |
| `external_provider_supervisor/provider_owner_delivery.rs` | The same import applies to `ExactTurnSteer` at 21,43–46. The supposedly split intake accepts the mixed prompt, evidence and exact notice handover at 138–180. Decide which neutral prepared request and writer-time fact cross. |
| `external_provider_supervisor/provider_settings_control.rs` | Controller-labelled `set` calls `apply` and matches `SettingControlFailure` directly at 18–54. The proposed retained side combines controller authorization/policy and command-error translation, and the command adapter also calls it at 60–65,509–540. Split by typed application and projection together. |
| `provider_cache_warm.rs` | Moving scheduling fits, but the inventory puts `compose_provider_cache_warm`, `for_provider` and `WarmPromptSubmitter` on the Host side while Decision 2 exports composition and the warmer stores that submitter (49,92–117,137–156). Its concrete submitter builds ACP `ProviderTurnInput` (`provider_cache_warm/supervisor_submitter.rs:34–64`). Choose the constructor/trait home and the prompt-preparation side. |
| `provider_session_command_port.rs` | Host adapter placement fits. Its constructor takes concrete Host `ProviderAcpDeliveryRoute` (108–120), so the listed constructor cannot be exported by the controller as shown. Its named-steer path reads the full snapshot and builds an ACP-path run (59–104). Specify narrow command calls and preserve exact named-turn sampling. |
| `provider_session_setup.rs` | The controller-labelled `restore_setup` takes Host `ProviderWorkRoots` and calls the hook helper (8,106–143,149–174). Choose the configured value and rendering boundary. |
| `session_owner_publication.rs` | This can move substantially whole. The ACP import is the task-loop path (3). `publish` and `adapt_fact` use the neutral hub inbox and canonical facts (14–18,35–59,114–159). The inventory's separate ACP sink designation is stale here. |
| `session_owner_registry.rs` | Registry and replacement policy can move. The inventory labels `replace_failed_session` controller, but its test-only signature and revocation are ACP-specific (238–260). Moving the raw snapshot helper alone leaves its ACP test edge. Assign the raw control to ACP/Host or preserve its oracle behind a named neutral seam. |

Two adjacent facts show why file splitting is insufficient. `provider_prompt_contents.rs:27–34,38–55` embeds ACP `ProviderTurnInput` in the common request. `provider_operation_failure.rs:133–149` labels a function controller whose input is `ExternalProviderRuntimeError`. The permitted collaboration-contracts edge can carry `ProviderAcpRouteEvidence` (`native_delivery_result.rs:112,203`). The managed notice path directly uses `switchboard_message_custody::handover_notice::ClaimedNotice` (`session_owner_notice.rs:11,34–46`). These are real type boundaries, including where a crate import happens to be allowed.

**Close it.** Add an item-and-signature cut sheet with callers, type homes, converted results and test seams. Use neutral paths for already-neutral types. Choose the disposition of actual ACP values and the message-custody edge or neutral evidence port. The builder should neither invent these ports nor get told to move the items until the compiler stops complaining.

### 4. Lane custody and the three reach-backs are not fully assigned

**Blocking.** Decision 2 asks whether lane mark/undo belong in the Host. Their role, and the evidence they require, put them on the controller's operation-record side.

- **Binding uncertainty** names protocol identity, store records and its reducer/callback lookups, with no ACP or Codex-specific type at the direct boundary (`binding_dispatch_permit.rs:3–25`). The child lane dispatch path writes binding state and custody (`session_store_dispatch.rs:189–209,231–244)), outside the inventory's file-family denominator.
- **Operation record and custody**: the pure record machine uses the state machine and UUID (`operation_machines/operation_record_machine.rs:1–13`). Custody names `collaboration_protocol::CodexGeneration` in `LatePromptRepairAuthority` and its constructor (`provider_operation_custody.rs:10,66–70,139–152`). That is the existing protocol name for a generic managed backend incarnation, defined as service epoch and generation (`collaboration-protocol/src/backend_generation.rs:24–30`). No Codex crate edge follows. Say whether the generic type satisfies the plan's literal stop before a builder renames or replaces it. The production lane and index are writers, including lane-projection preparation and cancelled-prompt identity (`session_store_lane.rs:427–440`).
- **Close evidence** is a pure projection over neutral `CloseOutcome`, store and protocol values (`session_close_evidence.rs:1–26`). The inspected callers consume it. I found no separate shipping writer of this classification.
- Mark/undo project the accepted durable transition into the matching in-memory record under the same fence (`provider_operation_custody.rs:181–219`, `session_store_dispatch.rs:205–244`). `session_store_lane.rs:25–28` includes that dispatch file as its child. Treating it as an outside Host caller mistakes a file-family omission for a real ownership boundary.

**Close it.** Move the lane child with its moving parent and keep these methods private to the controller's lane/custody collaboration. If the Lead chooses to leave the lane in the Host, pass the exact accepted durable receipt under the existing attempt/permit fence and retain the transition with controller custody. Name the actual machine, lane-child and associated test files. Explicitly settle the generic protocol-generation name and verify its existing serialization remains stable.

### 5. The test placement instructions stop at the files that cross the cut

**High.** The 167 are caller references across 26 files in Table 5, not 167 individually classified cases. The mixed files also include tests inside the planned families that Table 5 excludes. The design requires actual names and unchanged scheduling.

- Real ACP approval, activation handoff, lifecycle-ending, runtime and raw registry controls need actual writer/route evidence, original provider fixtures or ACP-private helpers. They cannot move wholesale into a harness-neutral controller test suite.
- Host route integration families include loaded-only, FIFO, steering, close, persistence overlay, content, queue and send races. The delivery-route integration file imports concrete Host runtime/supervisor/route and the collaboration-runtime endpoint directory (11–29). The direct send-race rig also holds a concrete supervisor and delivery route (`provider_send_races/direct_supervisor.rs:10–32`). Real recovery and mixed legacy-command/Host cases have the same issue. Choose their test homes and ports at case level.
- The retention-startup test reads supervisor/store through the real Host and needs private test holds (`provider_retention_startup_test.rs:50,111,154)). If it stays, name those exact cross-crate hooks and test-only owner.
- The neutral scripted harness can move with the real executors. Its only direct ACP import is task-loop items (`session_owner_scripted_harness_test.rs:1–12)); it still needs its real lane/storage fixtures. Compile the new target with a closure that excludes harness crates, rather than only checking a source import.
- ACP's `owner_wire_test.rs:2–4,23–29` consumes the task loop directly. It is not one of the tests that moves with the loop and does not use one of the three wrapper calls.

**Close it.** Add an old-to-new case ledger with exact test names, retained fixture homes and allowed test-support signatures. Carry forward ignores, priority, process reservations, zero-match assertions and deadline semantics at the commit where each test moves. Keep the verifier witness equivalent where a raw fixture is split.

### 6. Step 5 needs a concrete compatibility inventory

**High.** Its Rust-only rule is correct. The builder still has to infer which names are visible and which uses of “owner” mean a controller.

| Surface | Deciding anchors |
| --- | --- |
| Shared Rust identity and reducer vocabulary | `switchboard-harness-contracts/src/harness_identity.rs:62–74` defines `OwnerIncarnation` and `OwnerAddress`. `provider-session-machines/src/session_owner/owner_ports.rs:452` exposes the in-memory `SessionSnapshot`. These declarations have no serde/schema derive. Enumerate their Rust consumers and compatibility exports. Native actor/approver owner is a different concept. |
| Caller-facing literals and derived text | `session_owner_task.rs:21–35`, `session_owner_door.rs:47,52` and `provider_acp_session_loading.rs:128,171,176` contain owner wording. The door and create fallback interpolate `Debug` on rejection (`session_owner_door.rs:47`, `session_owner_door_creation.rs:173`), so a derived variant rename can change public text without changing its format string. Keep log strings such as `session_owner_door_recovery.rs:36` and the hub inbox's owner-incarnation diagnostic at `provider_session_event_hub_inbox.rs:78`. |
| Stored operation and public schemas | No controller `owner` SQL column appeared in the session-store migration search. `202611170001_provider_session_resume_inputs.sql:2` is an owner-decision comment. Preserve SQL, stored operation/binding/generation vocabulary and projected snapshots. The shared generation type has serde/schema derives at `backend_generation.rs:24–30`. Published actor ownership elsewhere must keep its meaning. |
| Published events, wire and witness | Preserve canonical hub output (`session_owner_publication.rs:114–149)). `acp-client-runtime/src/work_call_observation.rs:18–56,166–185` defines filenames, event tags/keys and the fixed authorization fingerprint array, with the owner incarnation in position two. Preserve array order, hash inputs, method names and written bytes. |

**Close it.** Freeze a rename ledger containing exact Rust identifiers, modules, re-exports and compatibility strings, with rendered failure cases in addition to successful snapshots. Compare storage/public JSON, affected schema exports and debug witness bytes before and after the rename. Do not rename domain-owner words outside the commissioned concept.

### 7. The moves are missing synchronized manifest, selector and source-ledger work

**High.** The rewrite promises each crate is born with a rule but writes the closed comparison in step 4. It defers stored anchors and the scheduling rule to step 6 while promising every intermediate commit preserves proof. Its source inventory predates the step-1 branch.

- At `fbd233113` the scratch preparation is a port (`external_provider_supervisor/provider_session_scratch.rs:5–17`) and the saved record is a private store leaf re-exported under the same name. The branch diff also changes the supervisor and schema-audit aggregators. Freeze the actual post-step-1 base and rerun the affected inventory rows.
- Explicitly name workspace members and dependency entries, both manifests and `Cargo.lock`, lint inheritance, `autotests = false`, applicable aggregate test targets and their README files. Resolve the outdated governing HTML and typed DEL-06 record with the two-crate change before builders make these choices. The design still places the task move in DEL-07 and carries the controller's temporary ACP edge.
- The same FIFO selector is present twice in `.config/nextest.toml:64–69,110–112`: process-group/thread reservation and priority. Update both if the test moves, or explicitly retain both. Check the rest of the selected move for package/test-bound gates.
- Schema-audit uses three separate homes: `verification/tooling/schema-audit/ledger-base-files/part-2.ts:15–24`, `source-coverage-ledger/codex-router-host-2.ts:70–119`, and `definition-inventory/codex-router-host.ts:157–322`, with aggregators and tests. Update those paths and definitions with the move, including the old-door surfaces, and carry the source anchors into the relevant verification and design documentation. Run the ignored module-cycle check at each structural move. The pinned baseline search found no directly named moved-path entry. Preserve the ratchet and only update a baseline under its shrink rule.
- Approve the final real journeys against their exact entry points and receipts, including the named restart and the Host calling the moved executor. A neutral scripted harness and new dependency edges alone do not establish that path.

**Close it.** Put manifest, boundary checks, selectors and evidence path edits in the first commit whose changes require them. Finalize step 6 as proof of the actual final executable, preserving the earlier source and test gates.

### 8. The task manifest and wrapper gates need smaller corrections

**Bounded.** Extracting the loop is technically coherent. The file is ACP-independent. It also uses `tokio-util::CancellationToken` and `thiserror` derives beyond the plan's literal dependency list (`session_owner_task.rs:3–35`). Its two moved tests use UUID and `router-clock/test-support`; the carrier test also uses `session-event-model` and `chrono` (`session_owner_task_test.rs:1–8`, `session_owner_carrier_test.rs:1–17`). Name these as dev dependencies and record the staying ACP unit consumer from finding 5.

Opened the six ACP fixture modules. Table 4's 53 distinct spellings include helpers internal to those files. The linked primary definitions yield 55 file/line/symbol records, of which **six** are outside the six-file fixture set: `AcpRequestPolicy`, `policy_operation_id`, `router_auto_grant_for_test`, `route_for_session`, `observe_malformed_approval_offers`, `observe_cancellation` (`interaction_port.rs:21,68`, `agent_session_client.rs:110,115`, `owner_wire.rs:428,493`). Moving all six bodies unchanged would cross these six private ACP boundaries, not require publication of all 53 names. That is the direct linked-symbol count, not a claim about the minimum API of a rewritten fixture. A fixture rebuilt solely on the public binding is a different proof undertaking. The smaller step-2 change is keeping the fixture and gating or relocating its three narrow adapters within ACP.

Repo-wide use search confirms the three wrappers' actual callers at `acp_owner_fixture_ports.rs:120,355,587`. The same verb in the Host registry test and ACP transport tests is the distinct `AcpTransport::enqueue_close`. Gate the `OwnerStreamCompletions` struct and implementation, wrapper-related imports and carrier types as well as the functions. The ACP self-dev dependency and adapter dev dependency already enable ACP `test-support`. The Host's `test-support` forwards ACP `test-observation`, a distinct feature. No normal Host or adapter call to the wrappers was found. This supports source plausibility only.

**Close it.** Correct the manifest, name all task importers and add bounded cfg proof for default Host, Host test-support and observation variants, ACP and adapter normal and fixture builds. The feature enforcement stop in finding 1 still applies before 3a.

## The six earlier findings

| Earlier finding | Current answer |
| --- | --- |
| Crate created once with rule | Step 1 creates neither. Creation points named, but effective enforcement timing and the optional rule remain unresolved (1, 7). |
| Re-apply by purpose | Answered in step-1 source. Current constructor receives scratch preparation and the projector sits beside the saved record without a new manifest edge. Use that actual baseline (7). |
| Close source boundary before moving | Wrapper claims hold in source. Task feature/cfg, actual mixed cuts and reach-back/test ownership still block the complete move (1, 3–5, 8). |
| Close dependency list from source | The pre-split import inventory supplies evidence. It does not decide the post-split ports or establish a closed feature-aware comparison (1, 3, 7). |
| R16 only as shown | The rewrite narrows this claim. The selected ten-reference boundary still omits actual Host calls and leaves ownership open (2). |
| Internal Rust-only rename | Preservation rule holds. The on-wire, stored, debug and public-compatibility ledger and readbacks are missing (6). |

## Coverage and limits

Read the commissioned rewrite, earlier finding summary, the DEL-06 design and typed record, and the seven inventory sections for their relevant counts, membership, call and edge claims. Independently inspected the task, six fixture files, wrapper calls, ten mixed-file samples, remaining Host call sites, reach-back definitions, selected test families, rename anchors, and the current comparator. Compared relevant step-1 changes at its named branch head. No builder receipt was treated as an independent runtime observation.

I did not inspect all 182 file bodies, resolve every method edge behind the 782 file/crate pairs, classify every test behind the 167 references, regenerate actual schemas, or enumerate every historic fixture/documentation anchor. No Cargo or Router process, published-site, production or staging check ran. No source or design file was edited. The source findings suffice for the scoped plan verdict.
