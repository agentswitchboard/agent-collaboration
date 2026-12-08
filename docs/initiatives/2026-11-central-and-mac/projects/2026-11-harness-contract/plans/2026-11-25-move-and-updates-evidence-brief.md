# Evidence brief · the controller's move out of the Host, and what an update does today

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:17 EST. Exact steps: collect and table what the code says. Do not judge the design, propose one, or edit product code. Source reading only at product main `6f6e1684da7a1bf5f15e1d8c4af34ee97abbfcab`: no build, no test, no new build folder. Every cell cites file and line. Where you could not find something, say where you looked.

Write one file: `tmp/2026-11-25-harness-part-2/move-and-updates-inventory.md` in your worktree. Then one message to the Lead with its path and the row counts.

## Part 1 · the files that would move

1. **Table 1, one row per file or folder** under `crates/codex-router-host/src` whose name starts `session_owner`, `provider_`, `external_provider`, `session_store_lane`, or that your table 4 of the earlier inventory named. Columns: path; lines; what it is responsible for, in one sentence from its own code; which of these it is: *controller logic* (decides or carries out session work and names no harness beyond the contract), *one harness's own* (which), *composition that stays in the Host* (builds and wires), or *mixed*; for a mixed file, which items are which (function or type names with lines); every import from `acp_client_runtime`, `acp_provider_adapters`, `codex_*` crates, by name.
2. **Table 2, what the Host would import back.** For each *controller logic* or *mixed* file: which other Host modules it uses that are not in table 1 (name and what for), and which Host modules outside table 1 use it.
3. **Table 3, the crate rules.** From `crates/workspace-architecture-check/tests/integration/crate_layer_policy.rs` (`LAYER_POLICY`), `crate_layers.rs` and `workspace_boundaries.rs`: the layer and allowed edges today for `codex-router-host`, `acp-client-runtime`, `provider-session-machines`, `switchboard-harness-contracts`, `switchboard-harness-shared-mechanics`, `switchboard-session-store`, `session-event-model`; and every crate table 1's controller files depend on, with its layer. Quote the entries.
4. **Table 4, the unmerged branch `feat/harness-controller-crate`.** One row per commit (`git log --oneline main..feat/harness-controller-crate`, then each commit's files): what it does, and whether the same change is already on main, still applies, or conflicts (say with what).
5. **The task loop.** `crates/acp-client-runtime/src/session_owner_task.rs`: every import it has, and every place outside that crate that names one of its types.

## Part 2 · what an update does today

6. **Every way the running Host is replaced by a new version.** Start at `crates/codex-router-host/src/lifecycle_owner/update_activation.rs` and `lifecycle_convergence.rs`. For each path: what starts it (a command, a signal, a check on a timer, Homebrew, a file appearing), what it checks first, what it does to each child process (Codex's app-server, each ACP adapter), in what order, and what it does last (exec, exit). Quote the lines.
7. **What is known about running work at that moment.** Which component can answer "is any turn running, in any session, on any harness" inside the Host process today, and through what call. If none, say which pieces each know part of it.
8. **What a session is told.** At an update or an orderly stop: what each running turn, each queued input and each waiting approval gets (an event, a saved row, nothing). Your earlier Question 2 covered start-up; this is the stop side.
9. **How a session comes back.** After a restart, for an ACP session and for a Codex session: which call loads or resumes it, what triggers that call today, and what the caller must supply.
10. **Version and command surface.** Where the installed version is compared with the running one, and every command or tool a person or an agent can use today to update, restart or stop the Router. Do not run any of them.
