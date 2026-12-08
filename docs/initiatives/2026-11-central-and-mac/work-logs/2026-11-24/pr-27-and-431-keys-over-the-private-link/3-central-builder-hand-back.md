# Central keys over the private Cloudflare link

Commit `2e42d0083cd68c7206d083c03be4175482e203fa` on base `f3fc1bb1876a21e338ce12a1407eacb48787d2f4`. [Draft PR #431](https://github.com/agentswitchboard/agent-collaboration/pull/431)

## Changed

- The storage Worker requires `SIGN_IN_KEYS` when Sign-in trust is configured. Its adapter sends a fixed `GET /api/auth/jwks` to the named `SignInJwks` entrypoint with manual redirects. Binding resolution and fetch failures use the existing unavailable response. The Cloudflare URL setting and network fetch branch are removed.
- The adapter supplies the existing verifier with response bytes and Cache-Control. Its source identity is the binding name. Cloudflare's host settings contain no URL field. The existing machine-audience validator now has a value-taking entry point shared with the native settings method.
- Sign-in's entrypoint deploys first. The storage declaration gains the named binding. The draft PR names the self-hosted limit. Tokio retains its current fetch until both native Unix socket ends can be built and exercised together.
- The change totals 19 files, 552 insertions and 257 deletions. The largest changed file has 782 lines. The first estimate was 12–14 files. The final scope includes the route and cache proof, existing fixture-plan call sites, the template proof and the old-to-new trust settings move. [Per-file additions and deletions](file-delta.tsv) · [Per-file final line counts](file-lines.txt)

## Workerd evidence

- A cold organization verified a stamp using the private-only key. One private GET covered the cold stamp and stayed at one through the machine upgrade, its renewal and the person upgrade. The unknown key raised the count to two. The injected clock held it at two one second before expiration and raised it to three at expiration. Every observation showed zero unexpected private requests and zero global outbound calls.
- On a fresh cache, the unavailable private publisher produced one private GET and HTTP 503. A missing binding produced no private GET and HTTP 503. Both had zero global outbound calls while the trap held the key for the outage stamp.
- The unmodified base Worker failed `private_keys_admission_and_cache_rejects_public_url_build` at the global outbound counter with observed 1 and expected 0. The mutated fallback Worker failed `cold_private_keys_outage_rejects_public_fallback_build` at the same assertion with observed 1 and expected 0. Each selected one test and exited 100. The old URL is supplied to the fixture only during those explicit counterfactual runs. [Counterfactual procedure](counterfactuals-final.sh)

## Check receipts

Rust jobs set `CC=/opt/homebrew/opt/llvm@22/bin/clang` and `CXX=/opt/homebrew/opt/llvm@22/bin/clang++`. Nextest reported the repository's debug signing runner for native tests.

| Command | Result |
| --- | --- |
| `pnpm --dir verification install --frozen-lockfile` | 143 dependency packages installed, exit 0 |
| `pnpm --dir verification run check` | Both TypeScript checks passed, exit 0. [Receipt](verification-check-final.log) |
| `pnpm --dir verification run lint` | Zero warnings and errors, exit 0. [Receipt](verification-lint-final.log) |
| `pnpm --dir verification run format:check` | 802 files checked, exit 0. [Receipt](verification-format-final.log) |
| `pnpm --dir verification run test` | 1,459 passed, 0 failed, exit 0 with local process inspection authorized. [Receipt](verification-test-unsandboxed.log) |
| `pnpm --dir verification run test:workerd` | 60 passed, 0 failed, exit 0. [Receipt](verification-test-workerd.log) |
| `node --test crates/collaboration-central-cloudflare/tests/public-template.test.mjs` | 2 passed, 0 failed, exit 0. [Receipt](template-test-final.log) |
| `cargo fmt --all -- --check` | Exit 0. [Receipt](cargo-format-final.log) |
| `cargo clippy --locked -p collaboration-central-core -p collaboration-central-cloudflare --all-targets --features collaboration-central-cloudflare/test-support -- -D warnings` | Exit 0. [Receipt](clippy-native-final.log) |
| `cargo clippy --locked -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib --features test-support -- -D warnings` | Exit 0. [Receipt](clippy-wasm.log) |
| `cargo clippy --locked -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib --no-default-features --features link -- -D warnings` | Exit 0. [Receipt](clippy-wasm-link.log) |
| `cargo nextest run -p workspace-architecture-check --run-ignored only` | `cargo-modules` 0.28.0, 1 passed, 122 skipped, exit 0. [Receipt](module-cycle.log) |
| `cargo nextest run --locked -p collaboration-central-core -E 'test(sign_in_trust_settings::)'` | 1 passed, 77 skipped, exit 0. [Receipt](nextest-trust-settings.log) |
| `pnpm --dir verification run test:workerd` on rebuilt commit bundles | 60 passed, 0 failed, exit 0. [Receipt](verification-test-workerd-final.log) |
| `worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-keys-final-storage -- --locked --features test-support` | Storage Wasm and JS emitted, exit 0. [Receipt](build-storage-final.log) |
| `worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-keys-final-link -- --locked --features link,test-support` | Private ingress Wasm and JS emitted, exit 0. [Receipt](build-link-final.log) |
| `cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration -E 'test(machine_link::private_keys::)'` on rebuilt commit bundles | 3 passed, 593 skipped, exit 0. [Receipt](nextest-probes-final.log) |
| `bash tmp/2026-11-24-central-private-keys/counterfactuals-final.sh` | Both independent wrong bundles built with exit 0. Each selected test ran once and failed on the intended assertion with exit 100. Procedure exit 0. [Old URL run](wrong-final-legacy.log) · [Fallback run](wrong-final-fallback.log) |
| `git diff --check f3fc1bb18 HEAD` | Exit 0 |

The broader signed integration command used the committed test executable and the earlier local bundles. It selected 369 cases, passed all 369, filtered out 227 and exited 0.

```sh
cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast -E 'test(machine_link::) | test(organization_signin::)'
```

The rebuilt committed artifacts have identical JavaScript and Wasm code sections to the broader run's artifacts. The Wasm data sections differ. The focused three-case proof and the 60-test Workerd driver run above used the rebuilt artifacts. [Broad run](nextest-signin-unsandboxed.log) · [Broad bundle SHA-256](broad-bundle-sha256.txt) · [Rebuilt bundle SHA-256](focused-bundle-sha256.txt) · [Wasm section comparison](wasm-section-comparison.txt) · [Signed test executable SHA-256](committed-candidate-sha256.txt) · [Workerd SHA-256](workerd-sha256.txt)

The first sandboxed verification-package run had 1,432 passes and 24 failures including process-inspection EPERM. The first sandboxed broad Rust run had 243 passes and stopped at process-inspection EPERM in the launcher lifecycle case. Both scope-equivalent reruns with authorization passed. The initial native Clippy check flagged assertions in a Result-returning test. The updated test reports those failures as errors, and the final lint passed. [Early verification run](verification-test.log) · [Early Rust run](nextest-signin.log) · [Early Clippy](clippy-native.log)

## Delivery and proof limits

- The feature branch and draft head both resolve to the commit above. The branch is tracking its matching upstream. GitHub returned draft status for PR #431 with base main. At the check snapshot, 11 checks were pending and one was skipped.
- The deployed service binding between the real Workers remains a staging proof. The named Workerd publisher is a local fixture. The private entry for the self-hosted pair stays with its paired socket work.
- Both isolated counterfactual checkouts were removed after their receipts were preserved. Free space rose from 163 GiB to 167 GiB. The worktree's normal rebuilt Worker bundles, signed test target, and earlier bundle receipts are retained for the Lead's recheck. The owner's moved-aside folder is present.
- The first identity lookup exposed the local machine label in tool output. Later identity and receipt output omitted it.
