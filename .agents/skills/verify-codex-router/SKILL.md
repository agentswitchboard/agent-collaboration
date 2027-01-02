---
name: verify-codex-router
description: "Use when checking that a feature of the Codex Router really works, before a merge, on staging or after a release: tools in an agent's chat, sessions and helpers on every Mac, approvals, wakes and schedules, the board, data kept by an upgrade. Also holds the checks of single components. Not for delivery acceptance or review."
---

# Verify Codex Router

A feature check uses the Router the way a person does. It starts real agent programs, asks them in plain words, and looks at the effect: the message arrived, the command ran, the old data is still there. What an agent says about its own work decides nothing.

[VERIFICATION.md](../../../VERIFICATION.md) says which features a change needs. [RELEASE.md](../../../RELEASE.md#39-feature-checks-with-real-agent-programs) says which ones a release needs. This skill says how to run them.

## Debug binary signing

On macOS, after every `cargo build`, run `scripts/cargo_debug_signing_runner.sh --sign-only <executable>...` before launching debug binaries directly or through another process. `cargo run`, `cargo test` and `cargo nextest` use the configured runner. On developer Macs, `codex-router`, `agent-collaboration`, `agent-sessions` and `board-debug-runtime` use `SecCodeCopySelf` to check their own Developer ID signature under `dev.shravansunder.<executable>.debug` and refuse linker-signed builds. Sign before recording hashes.

## Features

| Feature | What must be true | Page |
| --- | --- | --- |
| `tools` | A new session finds the Router's tools by itself, and the first one it tries works | [Tools](references/feature-tools.md) |
| `sessions` | A session of every program starts on every Mac, remembers, starts a helper of its own, and closes | [Sessions](references/feature-sessions.md) |
| `approvals` | A session asks, whoever started it answers, and exactly that happens | [Approvals](references/feature-approvals.md) |
| `time` | A wake and a schedule arrive at their time and are acted on | [Time](references/feature-time.md) |
| `board` | A post is found again, by thread and by its words | [Board](references/feature-board.md) |
| `upgrade` | What was there before an upgrade is there after it | [Upgrade](references/feature-upgrade.md) |

Load [Running feature checks](references/feature-checks.md) once for the target file and the command, then only the pages of the features you check.

## Other routes

- One component, such as query cost, Central on both hosts, wakes, schedules or the terminal screens: [Checks of one component](references/component-checks.md).
- A debug Router with its own root, for a component check that needs one: [A debug Router with its own root](references/owned-debug-router.md).
- What has no working route yet: [Routes that do not run](references/open-routes.md). A result never comes from there.

## Report

Name the commit or version, the target, the command, its exit code and the report file. Give every row as passed, failed or not run. A fault in the script and a fault in the product are different findings; say which one you saw and how you know. Results go into the task's evidence, never into this skill.
