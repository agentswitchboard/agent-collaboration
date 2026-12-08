# Spike brief · the Cursor SDK against the harness traits we designed

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 05:51 EST. A spike: an experiment that answers a question. Nothing from it is committed to the product.

## Why

The owner, this morning, with spelling fixed: "can we spike and see how hard it is to use the SDK with the traits that we have designed?" He wants the Router to control Cursor's sign-in and not depend on the global login. Research found that T3 Code does this through Cursor's SDK (`@cursor/sdk`, which T3 pins at 1.0.38) and not through `cursor-agent` over ACP (`../../../evidence/2026-11-27-agent-sign-in.md`). His standing direction for the harness contract: core, then traits, then per-agent implementations; the abstraction must not assume ACP; when a call cannot be done, refuse and say why and what the valid moves are, never do something else quietly.

## The question

**How hard is a Cursor harness built on the SDK, behind the traits as they are on main, and where do the traits not fit?** A page of honest "fits / needs an adapter / the trait assumes ACP here / the SDK cannot do this" is the result. A working harness is not.

## Role

You are the Implementer of a throwaway experiment. TypeScript only (the SDK's language); no Python. Everything lives under `tmp/2026-11-27-cursor-sdk-spike/` in your worktree, with its own `package.json`; nothing tracked changes; nothing is committed or pushed. Pin `@cursor/sdk` to the version T3 Code pins.

## Part 1 · on paper, no sign-in needed (do this first and send it)

Read, at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`:

- the supervisor's port, `crates/codex-router-host/src/external_provider_supervisor/harness_connection.rs` (`HarnessConnection`, `PromptRefusal`);
- the contracts crate, `crates/switchboard-harness-contracts/src/` (`harness_lifecycle.rs`, `lifecycle_opening.rs`, `lifecycle_settings.rs`, `lifecycle_facts.rs`, `harness_dispatch.rs`, `harness_reply_ports.rs`, `harness_request_policy.rs`, `harness_owner_recovery.rs`);
- how the one existing implementation meets them: `crates/acp-client-runtime` and `crates/acp-provider-adapters/src/cursor_behavior.rs`.

Read the SDK's own type declarations (from the installed package) and T3 Code's driver as a worked example (`~/code/opensource/agent-workspaces/t3code/packages/provider-cursor/src/server/`, name the commit).

Then one table, one row for every method and every fact of the traits: what the trait asks; the SDK call or event that would meet it (name and signature); and one of **fits**, **needs an adapter** (say what it adapts), **the trait assumes ACP here** (quote the part that does), **the SDK cannot do this** (say what a caller would be told). Cover at least: opening a session and what comes back; a prompt and its turn's ending; a steer during a running turn; cancel; each setting (model, effort, mode) and whether it is confirmed or read back; an agent's request for permission and its answer; a question to the user; close; load or resume of a saved session and whether history is replayed; what a tool call's events carry (the command, its output and exit code, a file's path and change); usage; and what happens to a running turn when the connection to the SDK process is lost.

## Part 2 · live, needs the owner once

The owner allows Cursor on **Grok 4.6 at low effort**, always; nothing else. Cursor's model traffic goes to Cursor's own service and he knows it.

- **Sign-in is his act.** Use the SDK's own login with a credential store in a private directory inside your spike folder (mode 0700), never the global Cursor login: do not read, change or log out the login `cursor-agent` has on this Mac. When the SDK gives you the sign-in link, **stop and send it to me**; he opens it. Never print or log the credential; remove the store when the spike ends and say you did.
- Then the smallest script that: starts a session in a throwaway folder; reads the model back as Grok 4.6 low before any prompt (stop if it is anything else); sends three one-line prompts (a shell command that succeeds, one that exits 3 with text on standard error, create a file then change one line); answers a permission request once if one is raised; cancels a fourth prompt mid-turn; closes. Record every event the SDK emits, whole, to a private file.
- From the recording: where the command, working folder, output, standard error, exit code, file path, old and new text and line number are, by exact path, as the ACP capture did for `cursor-agent` (`codex-router.verify-person-approvals-cli/tmp/2026-11-26-step-b-frames/cursor-live.Q0Efk2/cursor-report.md`), so the two can be laid side by side.

## What to send

1. After part 1: the table, the count by verdict, and the three hardest rows with why.
2. When the link is ready: the link, and nothing else, for the owner.
3. At the end: `tmp/2026-11-27-cursor-sdk-spike/report.md` with the table corrected by what the live run showed, the event paths, what a Rust harness would need beside it (the SDK is TypeScript: a Node process the Router starts and talks to; say over what, and what T3 does), a size estimate in files and days with what it leans on, and everything you could not establish.

## Stop and tell the Lead when

- Anything asks for a password, a passkey or a second factor from you, or the SDK would touch the global Cursor login.
- The model read back is not Grok 4.6 at low effort.
- The SDK's licence or terms, as shipped in the package, forbid this use.
- Free disk falls under 20 GiB.

No message is a reply the owner sees; I relay. Confirm each message shows as delivered.
