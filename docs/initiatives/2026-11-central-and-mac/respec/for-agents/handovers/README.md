# Handovers, 23 November 2026

The owner, 23 November: "collect all the handovers and let's make sure it is all written down for all agents: what works, the state, what we need to rip out."

Every agent that held work wrote one file in the format of `HANDOVER-FORMAT.md`: what it was building, state, what works and how it knows, what is not built or verified, what it would rip out or simplify, where things are, residue. The files are copied here unchanged; the source path is in each row.

Building is stopped. Nothing here is to be continued until the owner has ruled on the re-specification.

## Mac side (`mac/`)

| File | From | About | Source |
| --- | --- | --- | --- |
| `enroll-command.md` | codex-local `01a20b0d-bda4-71c3-99cc-2037c4f82902` | enroll a Mac from the command line; pull request 410 | `codex-router.feat-enroll-command/tmp/HANDOVER-2026-11-23.md` |
| `router-starts-the-link-once.md` | codex-local `01a20b5a-86a2-7312-b4f0-293ee347deda` | the Router starts the link at startup when enrolled | `codex-router.feat-host-starts-link-once/tmp/HANDOVER-2026-11-23.md` |
| `send-and-status-tools.md` | codex-local `01a20660-d5e1-7873-9595-4d1b28c4b59f` | an agent sends a message and asks what happened | `codex-router.feat-message-custody/tmp/HANDOVER-2026-11-23.md` |
| `mac-calls-central-on-the-link.md` | codex-local `01a201b1-88bd-7c92-a5ea-578ce0fafe10` | ordinary calls from a Mac to central on the link | `codex-router.trial-harness-contract-types/tmp/HANDOVER-2026-11-23.md` |
| `schema-and-harness-connections-handover.md` | codex-local `01a1edc4-00d4-70b3-99e3-ed5ab2304333`, was the Schema Lead | schema and the Router's connections to Codex, Claude, Cursor | `codex-router.feat-codex-app-server-contract/tmp/2026-11-23-phase-1-schema-handoff.md` |
| not yet received | codex-local `01a20828-6f95-72a3-ac4f-02ade3cbd0c2` | notice to the agent for a kept message; pull request 411; the outbox reading task | `codex-router.feat-message-network-tests/tmp/HANDOVER-2026-11-23.md` |
| not yet received | codex-local `01a20795-376c-7ee1-aa78-7ba4597ffd36` | token asked for at session creation; the paused executor | `codex-router.feat-session-start-machine/tmp/HANDOVER-2026-11-23.md` |

The Mac Lead's own handover is the two inventory files: `../inventory/mac-as-it-is.md` and `../inventory/mac-open-work.md`.

## What the builders would rip out or simplify, collected

Each line is one builder's opinion with the file it names. The Mac Lead's own list is `../inventory/mac-as-it-is.md` section 8. None of it is decided.

**Lifecycles that are not explicit state machines on the library** (five builders name one each):
- the outbox row and the flush (Mac Lead);
- the link lease's seals, cutoff and worker exit, `crates/switchboard-link-lease/src/lib.rs`, `lease_worker.rs` (call-lane builder);
- the enrollment store's worker, Running / Exited / Reported, `crates/switchboard-machine-enrollment-store/src/worker_lifecycle.rs` (tools builder, enroll builder);
- the device sign-in flow, `crates/switchboard-machine-enrollment/src/device_state.rs` (enroll builder);
- call admission on the socket, `crates/switchboard-central-link/src/central_call_lane.rs` (call-lane builder);
- the unit's start and stop, `crates/switchboard-message-unit/src/message_runtime.rs`, `unit_shutdown.rs` (unit builder: drive the parts from the existing state machine and delete these).

**Code kept only because a review asked, for a case that cannot happen:**
- the `Arc::try_unwrap` failure arm and `OwnershipUnconfirmed` in the enrollment store's worker (tools builder).

**Duplication:**
- send fields declared twice and decoded twice, `crates/collaboration-protocol/src/message_tools.rs`, `crates/collaboration-mcp/src/mcp_server/message_tools.rs` (tools builder);
- two places decide whether a command is an active message command, `crates/agent-collaboration/src/main.rs`, `retired_command_groups.rs` (tools builder);
- a queue bound of eight and a semaphore of eight for the same thing in the call lane (call-lane builder);
- two native connections asking Codex the same "which sessions are loaded" question (was-Schema Lead, item 2);
- a second local way into the same Codex app-server, the opaque relay (was-Schema Lead, item 1).

**Names that hide the job:**
- "custody" (Mac Lead); `MessageRuntime`, which is a one-shot start, not a runtime (unit builder); `MessageBindings` (tools builder); "Written" in the call policy, which means the first byte went out (call-lane builder).

**Wrong owner:**
- Codex wire replies built inside the shared event model, `crates/session-event-model/src/managed_interaction_refusal.rs` (was-Schema Lead, item 3);
- a link-status watch the Router creates and nothing reads, `crates/codex-router-host/src/collaboration_runtime/message_startup.rs` (unit builder).
