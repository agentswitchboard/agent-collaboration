# Typed provider callbacks

**Legacy joined route unavailable on this tree.** The old driver still calls `question_list`, `approval_list`, `question_answer` and `approval_decide`, which the current MCP catalog's retirement check excludes. The expected proof remains; the historical plan and commands below are for interpreting retained evidence, not for driving a current Host.

Expected: genuine Question/Approval emission → actual Session test decision → provider callback/tool/turn settlement → typed SQLite terminal/revisions → identical owning-Host reopen. Automated test decisions are not Human decisions. The final portable parameterized cold entry and Cursor route remain draft until driven.

Shipped replacements own the new approval path: approvals DEL-12 (Mac approval custody, ACP translation and handover), DEL-15 (parent approvals) and DEL-17 (`sessionId` on `RequestSummary` and the `session_id` filter on person approval lists), plus session-stream DEL-13 (durable session log and approval custody) and DEL-14 (the read calls, including `waiting_approvals`). Their own tests cover custody and readback; none of them is a mapped joined substitute for this journey's emission, offered-option, actor, callback/tool/turn and owning-reopen obligations.

For current source inspection, ACP forms enter `ProviderFormElicitationHandler` in `crates/acp-client-runtime/src/agent_session_client/provider_form_elicitation.rs`. Permission requests enter `crates/acp-client-runtime/src/agent_session_client/external_approval_dispatch.rs`. Both can hand translated asks to the bound custody scope in `crates/acp-client-runtime/src/approval_bridge/attachment.rs`. This is not evidence that the old broker, decision route or owning-Host reopen survives. The historical Claude adapter added an optional `question_0_custom` field next to the single-choice field; answering an offered option could omit it.

Cursor's `cursor/ask_question` enters `ProviderExtensionQuestionHandler` in `crates/acp-client-runtime/src/agent_session_client/provider_extension_question.rs`. `cursor/create_plan` and `cursor/update_todos` are not offered (D83). Each is answered with JSON-RPC error `-32601` and creates no approval, plan item or to-do. Treat an accepted one as a regression.

The historical broker ordering was Question response before persistence and Approval persistence before response. See [R4 and R7 of the interaction SQLite specification](../../../../docs/specs/2026-10-04-interaction-sqlite/specification.md) for that oracle. A public acknowledgement or terminal SQLite row alone does not prove callback consumption. Do not infer the old ordering or the governing actor/target ruling from today's custody code.

## Bind a real Approver

Use a genuine Router-owned provider Session on this same debug Host as the test Approver. Retain its returned exact SessionRef and current binding. Configure a harmless no-tools response to notices through supported provider operations. The test driver acts explicitly as that actual Session. Do not relabel a production native Session ID with this debug service: the first such route produced a real Question immediately cancelled `approverUnreachable`. Native session inspection does not establish notice reachability.

The retired typed notice module is not a current source anchor. `crates/codex-router-host/src/session_message_route_composition.rs` assembles the generic provider ACP message route; that wiring is not a replacement proof for delivery of the old typed notices. No product repair or new transport follows from this recipe.

## One fresh requester journey

Read `JourneyPlan` in `verification/observations/callbacks/provider-journey-plan.ts`: qualified `cli`, fresh `evidence` subdirectory, explicit `service_directory`, actual `caller_session_id`, explicit `endpoint_id`, and `settings` mapping. `approver` is the returned exact real provider SessionRef for the requester. `tools` holds qualified `question_tool`, `execution_tool`, `question_method`, `evidence_path` and SHA256. There are no implicit Claude tool/model defaults. The supported question methods are existing `elicitation/create` and `cursor/ask_question`; protocol names are not guesses at provider tool names. Provenance hashes do not themselves prove tool support; the operator must inspect the actual source/catalog witness. Set `JOURNEY_PLAN` to this private JSON file. Its evidence subdirectory sits beside lifecycle `workspace`.

First create the Approver, qualify its returned actual catalog/settings and initialize it with the `initialize-approver` action: one harmless no-tools instruction. Confirm exact completion, idle state and no tool/interaction events. Then create the distinct requester using that real returned SessionRef as `approver`. The requester driver re-inspects both actual Sessions before its one model input. Never remap a native production Session ID into this debug service.

```sh
node verification/observations/callbacks/interaction-journey.ts create "$JOURNEY_PLAN"
```

One create with explicit selected settings and write-restricted access; verify its actual endpoint generation, returned catalog, Router elicitation-route capability, operation and auth status. `settings: {}` is metadata-only and blocks model input until settings are qualified. CLI validates requested advertised choices. The Host supplies its Router-owned Claude route/token without exporting credentials. Stop unsupported settings or Question capability before model input. A create decoding failure authorizes only `inspect` of the retained operation, never another create.

```sh
node verification/observations/callbacks/interaction-journey.ts drive "$JOURNEY_PLAN"
```

One prompt requests actual AskUserQuestion first, exactly Blue/Green. The driver answers the real Blue option ID under its declared Session actor. It then validates the actual Execute request's reviewed exact private marker command and selects only an offered allow/once option without a persistent target. Unexpected actions/options/order stop without a grant. No retry, fallback model, permission-as-Question substitution or persistent/session grant.

The independent observer understands JSON and SSE, retaining typed interactions/tool/turn facts and omitting thoughts/provider bodies. Await its original bounded call; an unrelated short future-wait deadline must not truncate it. Read-only `observe` can recover retained evidence after a harness error; `verify-retained` applies corrected oracles and reads current scoped rows without repeating the prompt. It never replays input. The provider protocol unconditionally reports `continuationGap: true`; retain it without claiming uninterrupted global continuity. Reject resync/oversize markers, wrong target/binding, duplicate/reordered sequences or missing scoped facts. Ordinary prompts emit `TurnStarted(inputId)`; `InputAccepted` is emitted for steering. Public operation `inputId` is optional. Record operation/input/turn as distinct identities; when its direct public join is absent, attribute only the exact fresh requester, single actual started/ended turn, sole retained prompt intent and exact typed callback/tool facts. A success requires terminal/applied/confirmed operation, both resolutions, exactly the intended completed tools, ended turn, exact marker bytes and answered/decided SQLite rows. These counts do not establish other source/full-body/order obligations.

After all callers and the turn settle, `close` closes only this owned Session and waits for its operation. Then follow the main skill's Host A→B procedure and exact public/SQLite readback. Cancelled-history reopen remains negative evidence. Return failed route/IDs to the Implementer/Lead; do not rewrite expectations or repair product code.
