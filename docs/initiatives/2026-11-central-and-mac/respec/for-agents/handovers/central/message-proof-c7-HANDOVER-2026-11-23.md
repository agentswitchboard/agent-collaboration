## 1. WHAT I WAS BUILDING

C7 lets a Router send a direct message as an authenticated Central session and recover the result later through its existing request-status query.

## 2. STATE

`feat/central-message-session-proof` is parked and clean at `ed1cde882aa18c3607046295e063b937771be79c`, based on `5675aa0a2a688438813efe3cbb4d02d3fb26cb1f`. The types commit `f5f588a44e8ab608fa1a24be4d38b40cae2f3637` was handed back. Both commits are local. No PR exists for this branch, and neither commit is on main.

## 3. WHAT WORKS, AND HOW I KNOW

- The direct-send decoder requires one closed proof variant, and the generated TypeScript agrees with Rust. `cargo nextest run --locked -p central-link-protocol -p workspace-model -p fleet-identity-protocol --features central-link-protocol/wire-export` passed 130 tests at the types commit. Its affected-package run passed 276.
- The Tokio and workerd socket cases proved that bad proofs leave the link open and write nothing, a known active recipient gets an offer, and the sender can recover a stored refusal or success through the existing status query. Both proof variants stored the same sender bytes for the same session. `cargo nextest run --locked -p collaboration-central-tokio --features test-support --no-fail-fast` passed all 672. The workerd C7 case passed in the interrupted full suite. The existing same-Mac custody witness passed 1.
- Final scoped package tests passed 350 with the CI-pinned SQLite scan shell. The command was `cargo nextest run --locked -p central-link-protocol -p workspace-model -p fleet-identity-protocol -p fleet-actor-identity -p fleet-mail -p collaboration-central-core -p switchboard-machine-core-store --features central-link-protocol/wire-export --no-tests fail --no-fail-fast --test-threads 4`. `cargo test --locked -p fleet-mail --doc` passed 14. Formatting, check, Clippy, native and wasm, crate layers, and the unblessed cycle ratchet exited 0. The handback links each receipt and its command.
- `pnpm --dir verification run test --test-concurrency=2` passed 1,463 with process inspection enabled. `pnpm --dir verification run test:workerd --test-concurrency=2` passed 59. The sign-in TypeScript matched the commissioned base byte for byte.

## 4. WHAT IS NOT BUILT OR NOT VERIFIED

- `notYet` still trusts the admitted machine. The Mac outbox stamps it in `crates/switchboard-message-custody/src/outbox_wire.rs`. Mac secret lookup and proven submission were outside this assignment.
- The full Rust workerd run stopped at 530 passed, two interrupted, and 128 not run due to interruption. Nextest exited 100. READY is pending. Independent verification, staging, two-Mac delivery, and release were not run. No SQLx metadata run was needed for this change because it introduced no SQL or migration.
- The cross-mode replay case was not run. Since the proof is outside the content digest, a proven retry can return a result first stored under `notYet` without applying today's recipient check again. The new spec should say whether the first stored result governs that case.

## 5. WHAT I WOULD RIP OUT OR SIMPLIFY

- **Shrink the sender authority chain.** `crates/fleet-mail/src/direct_send_admission.rs` and `crates/fleet-mail/src/direct_sender_authority.rs` make a simple send pass through five named values before the writer gets an actor ID. Keep the unforgeable admitted sender. Fold the actor lookup and resolution into the one write flow that needs them. `ProvenDirectSender` also carries the recipient decision. Its name hides half the job.
- **Stop passing the whole proof through the hosts.** `crates/collaboration-central-tokio/src/object_storage_direct_mail.rs` and `crates/collaboration-central-cloudflare/src/workspace_direct_mail.rs` each receive a command carrying the secret, verify the same organization loan, and translate the same error. Let each host supply its checked transaction and let the shared code own the proof and error mapping.
- **Give the send payload one Rust shape.** `crates/workspace-model/src/central_mail.rs` makes the whole mail operation generic for a field used only by direct send. `crates/collaboration-central-core/src/direct_send_requests.rs` then declares the same content fields again just to hash the old shape. Put the proof on a link-owned send envelope around one content type and derive the digest and TypeScript from those types. Existing TypeScript exports the proof and refusal, while the full request shape is only in Rust.
- **Cut unreachable public-link branches if the replacement keeps the same entry.** `crates/collaboration-central-core/src/workspace_caller.rs` already rejects person callers and mismatched machines. `crates/fleet-mail/src/direct_send_admission.rs` repeats the machine check and has a person branch. Pass the checked session caller through, after accounting for internal callers of `WorkspaceCaller::new`. I found no change added solely to answer an impossible review case.
- **Make the persisted decision visible in the machine.** `crates/fleet-mail/src/direct_message.rs` and `crates/fleet-actor-identity/src/session_machine.rs` already declare transitions through `central-engine-model`, which uses `state-machine-core`. The direct-send request's replay, alarm repair, and fresh-write decisions are still spread through branches in `crates/collaboration-central-core/src/direct_send_requests.rs` and `crates/fleet-mail/src/direct_store_writes.rs`. If that request lifecycle needs more states, put their transitions in the owning machine and keep the effects at the edge. Also fix the naming leak where `DirectRecipientRefusal::UnknownMachine` is returned as `unknownSession` in `crates/fleet-mail/src/direct_store_port.rs`.

## 6. WHERE THINGS ARE

- [Brief and initial scope](/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/brief-message-session-proof.md)
- [Contract with Amendments A and B](/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/contract-c7-message-calls-carry-session-proof.md)
- [Bound sender ruling](router://0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89/push/01a20b61-fccf-7f60-b114-c80eddca7222) and [owner stop relayed by the Central Lead](router://0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89/push/01a20b8b-21cc-74e2-9551-a976ef6e742b)
- [Parked state and exact resume command](/Users/shravansunder/code/projects/codex-router.feat-central-message-session-proof/tmp/PARKED.md)
- [Handback, gate index, and assertion notes](/Users/shravansunder/code/projects/codex-router.feat-central-message-session-proof/tmp/2026-11-23-c7-message-proof/handback.md)
- [Raw receipts, gate scripts, PR title and body, and Mac file inventory](/Users/shravansunder/code/projects/codex-router.feat-central-message-session-proof/tmp/2026-11-23-c7-message-proof/)
- [Shared socket scenario](/Users/shravansunder/code/projects/codex-router.feat-central-message-session-proof/crates/collaboration-central-conformance/src/direct_session_proof_cases.rs)

## 7. RESIDUE

- Worktree `/Users/shravansunder/code/projects/codex-router.feat-central-message-session-proof`. Its `target/` remains, but `target/debug` is absent. `verification/node_modules` and the generated Worker bundles `crates/collaboration-central-cloudflare/build-test-support` and `build-link-test-support` remain.
- Draft source mirror `/private/tmp/router-c7-ready.ecvXgs` and SQLite scan shell folder `/private/tmp/router-c7-sqlite.9yEQq4` remain.
- The workerd run exited after interruption, no C7 test or workerd process matched the process check, and the self-wake was cancelled.
