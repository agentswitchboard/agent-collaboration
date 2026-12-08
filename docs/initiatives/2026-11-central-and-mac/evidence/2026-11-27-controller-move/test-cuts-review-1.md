🔬 Checker B · controller test cuts · NOT READY

I reviewed f4da836b29dbee230311e80304d12bb1c1d56a43 against 6d72014860aed6ce77fd33a04d82299bfdeda109. The independent signed Host and both architecture runs passed. The runtime lookup is isolated by binding identity. Two findings remain against the brief’s after condition and no-weakening rule.

### Findings

1. **The ACP prompt-refusal test remains a test dependency of moving code.** external_provider_supervisor/provider_operation_failure.rs:444–446 declares the new prompt_refusal_projection_test.rs as its own cfg(test) child. That child uses the Host’s external_provider_runtime::prompt_refusal and acp-client-runtime’s ExternalProviderRuntimeError and ProviderError (:1–5, :42, :67, :93). The evidence identifies this exact test as a Host knot (tests-homes-full-table.md:1183). The body was preserved, but the declaration still compiles it when testing the module that contains the controller’s failure projection. The old mixed coded-failure test has been made neutral, yet this sibling declaration leaves a Host/ACP edge in the same moving source. The Host should own the declaration as well as the body, with any neutral assertion helper reached through the Host test boundary. The builder’s file-list scan did not include this newly added child. The branch can pass Host tests because both sides are still in the same crate.
2. **The retention split moves a distinct-source assertion off the composed Host.** The base subscribes to the actual started worker’s supervisor and reopened store after the initial prune (collaboration_runtime/provider_retention_startup_test.rs:149–152), checks the publication result and opposite-watch unchanged at :154–167, then checks the terminal row and the inverse watch observation at :173–200. Candidate Host code still proves the real worker wakes and prunes after each action (:148–182). It now ignores the publication result and has no source-specific observations on those same actions. retention_signals_test.rs:8–51 preserves each comparison, using Operations::open and a supervisor with no bindings, a distinct store, and a free row that has not gone through the startup prune (retention_fixture.rs:63–80). **Inference:** both halves can pass if a Host-only path wakes the worker through a cross-signal or changes the publication result while the neutral fixture behaves correctly. The original combination would have caught that on the composed Host. The numeric and literal expectations survived. The comparison target and same-instance proof changed. Keep those assertions on the Host action as well, or explicitly accept the narrower proof.

### Test inventory and removed bodies

I independently ran cargo nextest list on both exact commits. **867 → 869** listed cases, 609 → 611 unit and 258 integration on each side. Both inventories retain the same four ignored cases. There are five one-to-one module-path moves, no unmatched removed test, and no changed nextest metadata on common or moved cases. The only two additions are coded_host_load_projection_preserves_the_attempted_result and held_result_publication_and_store_commit_signal_distinct_sources.

I reopened these bodies on both commits. “Same assertions” below allows only import/lookup path substitutions, qualification, and formatting.

| Before | After | Comparison |
| --- | --- | --- |
| owner_fixture_failures_test.rs:7, module external_provider_supervisor::owner_fixture_failures::tests | Same file and body at :7, module provider_test_support::acp_failures::tests | Identical test body. |
| operation_failure_cause_test.rs:193, cause_tests | prompt_refusal_projection_test.rs:12, prompt_refusal_tests | Identical test body. New imports give it the same Host translation and controller projection. See finding 1 for the module home. |
| provider_operation_failure_test.rs:8 | owner_fixture_failures_test.rs:68 | runtime_failure alias becomes explicit legacy_runtime_failure. Both wire-error inputs and assertions on operation, target, kind, stage, effect, and before-provider-load wording are unchanged. |
| provider_settings_control_test.rs:7 | owner_fixture_failures_test.rs:43 | serde_json::json import now local. The two error inputs and all five assertions are unchanged. |
| tests/restore_recovery_test.rs:322 | tests/restore_recovery/restore_readback_test.rs:284 | Same paused old load, release and new activation. The lookup becomes fixture_runtime_for. SessionReleased is fully qualified, and the replacement must still be Idle. |
| session_owner_registry.rs:235–268 | session_owner_registry_test.rs:31–64 | Removed item is a test helper. Same replace_failed_with, revocation, snapshot closure, and returned settlement fields. It remains under the registry’s cfg(test) module, with its callers still at registry_test :513 and :529. |
| collaboration_runtime/provider_retention_test.rs:1–139 | external_provider_supervisor/retention_fixture.rs:1–135 | Extracted fixed time, binding, Operations setup and dispatched/settled/holds helpers. Remaining retention tests keep their calls and checks. No test case was in the removed helper block. |

The other changed test hunks preserve inputs and assertions. I checked the renamed slot field in create_activation_recovery, lifecycle_attempt and lifecycle_ending, all three direct binding-runtime reads in shutdown_drain, and the ordinary runtime lookups in admission, steer, settings, prompt, delivery and restore. The receiver endpoint and owning supervisor are preserved at those sites. The restore test’s changed formatting and the helper moves account for the large removals in restore_recovery_test.rs, operation_failure_cause_test.rs, provider_operation_failure_test.rs, provider_settings_control_test.rs, session_owner_registry.rs and provider_retention_test.rs.

### Split assertion inventory

**Coded restore.** Base operation_failure_cause_test.rs:50–132 and candidate coded_restore_failure_cases.rs:23–105 have the same nine literal rows after indentation normalization. Both keep code −32017 and the same UUID. The base test called the Host and controller mappers independently with the same wire failure. It did not feed the output of one mapper into the other.

| Base assertion | Candidate location |
| --- | --- |
| :145, exact base kind, stage, effect, provider code and message | operation_failure_cause_test.rs:38–48 |
| :150, parse correlation reference on rejected rows | provider_acp_session_loading_test.rs:272–274 |
| :162, Attempted rejection with exact reason variant, code and reference, four rows | provider_acp_session_loading_test.rs:275–292 |
| :176, Attempted unavailable with exact text, ACP code and reference, five rows | provider_acp_session_loading_test.rs:294–303 |
| :186, exact restored kind, stage, effect, code, and text including the correct code prefix | operation_failure_cause_test.rs:50–58 |
| :187–188, exact target and operation | operation_failure_cause_test.rs:59–60 |

**Retention startup.** All original comparisons have a destination. Finding 2 describes the observation context that did not carry over.

| Base startup test | Candidate |
| --- | --- |
| :24 successful retained-row inspection, :33–45 actual pending/parked worker, exact sleep counts, no deadline, asleep, no signal | Host startup test :13–45, :148, :158, :180 |
| :54 private fixture root, :62 held terminal row, :68 and :72 exclusive store and close, :79 configured endpoint | Host :51–78 |
| :88, :94, :97 parses bind, owner and proxy endpoint, :110 callback holds custody, :116 actual startup | Host :79–115 |
| :124, :129 actual composed store and supervisor, :136 worker spawned, :140 real observation | Host :116–139 |
| :145 configured 30-day pruning, :150 held row exact | Host :140–149 |
| :154 successful publish, :162–167 completion changes and store does not | Neutral retention_signals_test.rs:17–26 |
| :158 actual completion wakes worker, :169 held row pruned | Host :150–159 |
| :185 third terminal write succeeds | Host :160–172 and neutral :30–42 |
| :189 actual store commit wakes worker | Host :173–179 |
| :193–195 exact terminal ID, stage and timestamp, :196–200 store changes and completion does not | Neutral :43–51 |
| :203 third row pruned, :204 clock unchanged, :208 Host shuts down | Host :180–186 |

### Product lines, lookup and visibility

- The non-test behavior hunks are the contract import substitutions and visibility changes. The settings comparison still uses the same AUTO_PERMISSION_MODE; provider owner delivery/prompt transport keys, settings outcomes and permission mode types keep their underlying contract definitions. I checked the re-export chain at acp-client-runtime/src/transport_run.rs:5, acp_transport.rs:36, provider_session_settings.rs:5–8 and provider-session-machines/src/harness_lifecycle.rs:15–29. I found no change to admission, wire messages, store behavior or error mapping. The Host command-port lookup remains cfg(test) at provider_session_command_port.rs:387–401. Its pre-existing test-support Runtime-error mapping changes module path only (:730–737).
- The neutral runtime_failure body at provider_operation_failure.rs:168 and settings setting_outcome_unknown and failure at provider_settings_control.rs:388 and :406 widen to pub(crate) in their definitions, including normal compilation. The new supervisor reexports for runtime_failure and the two settings helpers are test-only (external_provider_supervisor.rs:56–60, :89–90). The existing pub(crate) provider_create_failure receives a test/test-support reexport (:41–42). The supervisor’s failure fixture builder itself widens under cfg(test) (:931–936). The coded/retention fixture modules and the shared assert_failure helper are test-only. ACP failure translation now sits at provider_test_support.rs:3–4, with test-only helpers retaining their individual cfgs and the same feature-enabled Host mapping. I compared the removed settings assembly to the reused production assembly. It sets the same fields and values.
- Source confirms look up → build if absent → remember under the test slot branch (external_provider_supervisor.rs:429–459). The build closure still attaches ingress before returning. The runtime allocates the neutral slot at construction, clones it into HarnessConnectionTestSupport, then registers that exact slot with the Arc backing the connection before returning the binding (external_provider_runtime.rs:101–110, :126–151, :287, :325, :368, :423). This leaves a strong runtime owner through the trait-object connection. The registry keeps Weak for both the slot and runtime. Selection first resolves the endpoint in the *provided supervisor*, then matches the slot by Weak::ptr_eq and upgrades the runtime (provider_test_support.rs:25–58, external_provider_supervisor.rs:219–227, :522–528). Two separately built fixtures can share an endpoint string and still have different slot allocations. A stale register entry cannot match a live unrelated slot by endpoint. I verified this by reading allocation and lookup, without claiming a separately forced same-endpoint runtime test.
- The slot alias, stored slot, lookup, registration and public Host test-support module are behind cfg(any(test, feature = "test-support")) (harness_connection.rs:69–80, external_provider_supervisor.rs:170–175, :219–227, lib.rs:36–37). Cargo.toml:9–22 does not make test-support a default feature. The default constructor still calls build_door directly. Feature-only builds now take the slot branch, and an ordinary first binding has a fresh empty slot. No normal default-binary slot or weak registry is introduced.
- I counted 37 old .runtime_for call sites and 40 new lookups, plus the new function declaration. The extra three are the old direct binding.runtime reads in shutdown_drain_test.rs:9, :74, :150. No old .runtime_for calls remain. I searched Rust consumers throughout the pinned workspace outside the Host for the moved/re-exported helpers, registry types and both fixture modules. I found no calls outside the Host. The new lookup is public only through the gated Host test-support module.

### Independent after-condition search

I built the search set from the full evidence’s Controller/Mixed classifications, applied the later Host-home rulings for command port and cache warming, and added the new or moved test/fixture files. I searched 132 existing candidate files without evaluating cfg. The pattern covered the concrete runtime/error and ACP crate path, AcpTransport, owner_fixture, and indirect Host fixture calls such as provider_test_support::fixture_runtime_for and acp_failures. The whole-file pass also sees known staying test knots, for example the restore admission race, the shutdown-drain cases and the registry fixture helper. I checked their classification before attributing a hit to moving code. The non-test direct ACP references in the moving source I checked use the expressly allowed session_owner_task path. The newly attached prompt_refusal test is the remaining cfg(test) reach-back described above. The raw scope and hits are in the receipt directory. A zero result from the builder’s narrower direct-token scan does not settle that module dependency.

provider-session-machines/src/harness_lifecycle.rs:15–29 is the only changed file outside the Host. I token-compared the re-export list: exactly AppliedProviderSetting and NotAppliedProviderSetting were inserted, the existing names are in the same order, and the rest of the source is byte-identical. No manifest, lockfile or architecture policy changed.

### Independent runs

- Signed macOS cargo nextest run -p codex-router-host on f4da836b2 with file-watch access — **865 passed, 0 failed, 4 skipped, exit 0**.
- Standard cargo nextest run -p workspace-architecture-check — **125 passed, 0 failed, 1 skipped, exit 0**.
- Ignored-only architecture ratchet with cargo-modules 0.28.0 — **1 passed, 0 failed, 125 filtered, exit 0** (290.232 seconds).
- I ran with authorized local access and saw no file-watch failures. I did not reproduce the builder’s first sandboxed run. All commands used this verifier’s normal Cargo target. Receipts: /private/tmp/pr472-checker.l3Bl8NcE. The original detached checkout was restored with a clean diff.

**Unchecked.** I did not run the base suite, only enumerate its test IDs and metadata. I did not force two simultaneous same-endpoint supervisors, rebuild the future extracted crate, rerun the builder’s separate no-default-features/Clippy/format gates, or check hosted PR/CI state.

**Follow-up from the Lead.** The Lead reported that hosted Test Rust workspace (4/4) failed at f4da836b2. My signed local Host run passed 865 of 865 selected tests, so it produced no failing test to name. I did not inspect hosted logs or establish the cause.
