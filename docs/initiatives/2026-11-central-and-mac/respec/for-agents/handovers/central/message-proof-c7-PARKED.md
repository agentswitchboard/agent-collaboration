# C7 parked

The Central Lead relayed the owner's instruction to stop implementation while the specification is revisited. The branch and evidence are preserved locally.

- Branch `feat/central-message-session-proof`
- Head `ed1cde882aa18c3607046295e063b937771be79c`
- Base `5675aa0a2a688438813efe3cbb4d02d3fb26cb1f` (main specified in the commission)
- Types handback `f5f588a44e8ab608fa1a24be4d38b40cae2f3637`, delivered to the Central Lead
- [Handback and receipts](2026-11-23-c7-message-proof/handback.md) and [PR draft](2026-11-23-c7-message-proof/pr-body.md)

## Done and proven

The wire types require proof on direct send. Generated TypeScript covers the proof union and mail refusals. Central authenticates proven senders through the existing session service, compares their bound provider address to the request caller, and keeps the existing sender representation. Known active destinations are offered, and an enrolled machine's unknown or ended destination returns a typed refusal retained for the sender's existing status query. Invalid, wrong-address, reserved, and ended sender proofs received the normal correlated refusal without creating mail, an actor, or request status. Both local socket cases passed, including batch handling, link liveness, byte equality of stored sender representations, and status recovery after the sender ended.

| Check | Result | Receipt |
| --- | --- | --- |
| Types wire and affected packages | 130 + 276 passed, exit 0 each | [Wire](2026-11-23-c7-message-proof/types-final-wire.log), [affected](2026-11-23-c7-message-proof/types-final-affected-tests.log) |
| Final scoped package tests and authority doctests | 350 + 14 passed, exit 0 each | [Packages](2026-11-23-c7-message-proof/ready-affected-tests-retry.log), [doctests](2026-11-23-c7-message-proof/ready-admitted-authority-doctest.log) |
| Full Tokio and existing same-Mac witness | 672 + 1 passed, exit 0 each | [Tokio](2026-11-23-c7-message-proof/ready-native-host.log), [witness](2026-11-23-c7-message-proof/ready-conformance-witness.log) |
| Full verification TypeScript and TypeScript workerd targets | 1,463 + 59 passed, exit 0 each | [Verification](2026-11-23-c7-message-proof/ready-verification-typescript-retry.log), [workerd](2026-11-23-c7-message-proof/ready-typescript-workerd.log) |
| Final architecture, fmt, clippy, native and wasm checks | Passed, exit 0 each | [Gate index](2026-11-23-c7-message-proof/handback.md) |
| C7 workerd machine-link case | Passed in the full workerd run | [Worker suite log](2026-11-23-c7-message-proof/ready-worker-host.log) |

The sign-in TypeScript has the same bytes as the commissioned base. The scope changed no product SQL, migration, or SQLx metadata.

## Half done

The full Rust workerd suite was interrupted as directed. The last summary shows 530 passed, two cases stopped by SIGINT, and 128 not run due to interruption. Three cases were skipped by the runner. This is an incomplete gate. The READY handback remains pending.

## Not started

Independent verification and any release or deployment work remain unstarted. Neither commit was pushed.

## Known issues

No product failure was identified at the parked head. The earlier scoped SQLite and TypeScript failures passed on rerun with the required host setup. See the handback for their original receipts. The workerd suite interruption leaves its remaining coverage open.

## Resume

After the Central Lead authorizes resumption against the applicable specification, rerun the interrupted suite from this worktree. The harness needs process inspection for its child-process tests.

```sh
cd /Users/shravansunder/code/projects/codex-router.feat-central-message-session-proof
test "$(git rev-parse HEAD)" = ed1cde882aa18c3607046295e063b937771be79c
export CC=/opt/homebrew/opt/llvm@22/bin/clang CXX=/opt/homebrew/opt/llvm@22/bin/clang++
export CARGO_BUILD_JOBS=3 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 TMPDIR=/private/tmp
cargo nextest run --locked --profile worker-ci -p collaboration-central-cloudflare --features test-support --no-fail-fast
```

The built Worker bundles are in `crates/collaboration-central-cloudflare/build-test-support` and `crates/collaboration-central-cloudflare/build-link-test-support`. If they are unavailable, `zsh tmp/2026-11-23-c7-message-proof/run-ready-gates.zsh worker` rebuilds both before running the same suite.
