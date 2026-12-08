# Person WebSocket carrier hand-back

Draft [PR #430](https://github.com/agentswitchboard/agent-collaboration/pull/430) at `6e37f3356da132f3dbf5d40ee96e5de00d90197a`. GitHub and the remote branch both report that commit. Central base was `42df582208cf39974f1a9d255715512abcf582ae`. The forwarded sign-in request was read at `4b772cff3a7ab969aceebfb41483899593e41eb9`. The Lead accepted step zero before edits and owns the independent Verifier assignment.

## Changes

| File | Lines at HEAD | Added | Removed | Behavior |
| --- | ---: | ---: | ---: | --- |
| `crates/collaboration-central-cloudflare/src/lib.rs` | 59 | 2 | 3 | The carrier forwards both recognized link routes through the existing organization address and upgrade handling. |
| `crates/collaboration-central-cloudflare/src/organization_signin_link.rs` | 185 | 2 | 11 | Removed the person-upgrade special case and imports. The private HTTP dispatcher gives its ordinary empty 404 for the old route. |
| `crates/collaboration-central-cloudflare/tests/integration/workspace_requests/machine_link/person_admission.rs` | 121 | 48 | 37 | Runs the existing person admission and workspace-call journeys on the carrier. Covers empty 401 without a bearer and empty 404 on the private URL, with and without a bearer header. |
| `verification/targets/workerd-storage.ts` | 483 | 15 | 2 | Replays sign-in's GET to `http://central.invalid/v1/organizations/<org>/person-link` through the gateway's `CENTRAL_LINK` service binding to the same carrier target as Mac requests. Uses manual redirects and copies Authorization and the four optional WebSocket handshake headers onto a fresh request with Connection and Upgrade. |

Central still verifies the person credential in the organization object with the existing issuer, audience, token profile, 60-second upgrade lifetime and live standing before each call. The machine route still uses its existing dispatcher and request handling. The change introduces no persisted data, configuration, feature flags, crates or dependencies.

## Regression controls

The same three test assertions ran against the pre-change and post-change Worker bundles. The local Miniflare gateway calls the compiled Workers and the real Durable Object. Sign-in JWTs, the JWKS endpoint and the issuer path use the existing controlled fixtures. The runs used the repository debug signing runner through nextest and LLVM 22 for CC/CXX.

| Test | Wrong build and observed pre-change result | Post-change result |
| --- | --- | --- |
| `workerd_person_upgrade_and_lifetime_rejects_machine_only_carrier` | Machine-only carrier returns 404 to the wrong-audience bearer where the object should return 401. | Signed admission, refusal matrix, lifetime and live-authority effects work through the carrier, which gives an empty 401 without a bearer. The Mac also sends its existing Welcome and answers ping. |
| `workerd_person_workspace_call_rejects_machine_only_carrier` | Machine-only carrier returns HTTP 404 to the otherwise valid person handshake. | The person socket opens, returns workspaces through the typed call and exercises the existing person-call controls. |
| `workerd_private_person_link_404_rejects_leftover_upgrade_route` | The old private upgrade route returns 401 where its normal dispatcher should return 404. | Empty 404 with and without a bearer header. |

```sh
export CC=/opt/homebrew/opt/llvm@22/bin/clang
export CXX=/opt/homebrew/opt/llvm@22/bin/clang++
export CARGO_PROFILE_DEV_OPT_LEVEL=1
worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --no-default-features --features test-support
worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --no-default-features --features link,test-support
unset CARGO_PROFILE_DEV_OPT_LEVEL
cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast -E 'test(machine_link::person_admission::)'
```

The pre-change run had **0 passed, 3 failed, 590 skipped, exit 100**. The post-change run had **3 passed, 0 failed, 590 skipped, exit 0**. Both sets of builds exited 0. Logs and before/after bundle hashes are in this directory.

## Completion checks

- `pnpm --dir verification install --frozen-lockfile` exited 0. The subsequent `pnpm --dir verification run check`, `pnpm --dir verification run lint`, and `pnpm --dir verification run format:check` each exited 0.
- `pnpm --dir verification run test:workerd` passed 59, failed 0, skipped 0, exit 0.
- `pnpm --dir verification test` first passed 1,437 and failed 23, exit 1. macOS denied process inspection and two watcher fixtures reported `EMFILE`. A process-enabled retry with `--test-concurrency=2` passed 1,462 and failed 1, exit 1, on an unrelated native fixture timeout. `pnpm --dir verification exec node --test fixtures/native-executables.test.ts` then passed 12, failed 0, skipped 0, exit 0. The equivalent serial suite passed 1,463, failed 0, skipped 0, exit 0. Both concurrency-controlled commands used this package's test file selection.
- `cargo nextest run -p workspace-architecture-check --run-ignored only` passed 1, failed 0, skipped 122, exit 0, with cargo-modules 0.28.0 and the signing runner. The passed test took 255 seconds.
- `cargo fmt --manifest-path crates/collaboration-central-cloudflare/Cargo.toml -- --check` and `git diff HEAD^ HEAD --check` exited 0.
- `cargo check --locked -p collaboration-central-cloudflare --target wasm32-unknown-unknown --no-default-features` exited 0.
- `cargo clippy --locked -p collaboration-central-cloudflare --target wasm32-unknown-unknown --no-default-features --features test-support -- -D warnings` exited 0.
- `cargo clippy --locked -p collaboration-central-cloudflare --target wasm32-unknown-unknown --all-features -- -D warnings` exited 0.
- `cargo clippy --locked -p collaboration-central-cloudflare --features test-support --test integration -- -D warnings` exited 0.
- The production builds and artifact guards below each exited 0. The first carrier invocation passed `--locked` twice and exited 1 before compiling. The corrected invocation was the one used for artifact verification.

```sh
pnpm --dir verification exec node --test --test-concurrency=1 '*.test.ts' 'tooling/**/*.test.ts' 'fixtures/**/*.test.ts' 'observations/**/*.test.ts' 'access/**/*.test.ts' 'clients/**/*.test.ts' 'machines/**/*.test.ts'
worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt -- --locked --no-default-features
node verification/tooling/check-central-worker-bundle.ts production
worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt --out-dir build-link -- --locked --no-default-features --features link
node verification/tooling/check-central-worker-bundle.ts production --bundle-directory crates/collaboration-central-cloudflare/build-link
```

The related Rust workerd selection ran **366 cases** with **364 passed, 2 failed, 227 skipped, exit 100** in the sandbox. A lifecycle fixture's child-process inspection was denied, and the other lifecycle fixture exited before its readiness marker. The exact two cases passed with process inspection enabled, with **2 passed, 0 failed, 591 skipped, exit 0**. The two runs together cover all 366 selected cases.

```sh
cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast -E 'test(machine_link::) | test(organization_signin::)'
cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast -E 'test(launcher_command_error_settles_real_bridge_before_returning) | test(launcher_panic_disposes_real_workerd)'
pnpm --dir verification exec node --test --test-concurrency=2 '*.test.ts' 'tooling/**/*.test.ts' 'fixtures/**/*.test.ts' 'observations/**/*.test.ts' 'access/**/*.test.ts' 'clients/**/*.test.ts' 'machines/**/*.test.ts'
```

## Delivery and limits

The commit was made with `--no-gpg-sign` and pushed without rewriting history. Git confirmed the remote ref, although the sandbox blocked the optional local upstream tracking update. The worktree's tracked state is clean. GitHub reports an open draft at the expected commit, with CI underway. The PR remains unmerged.

Local workerd covered the real central Worker and organization object, driven by a gateway that replays the pinned sign-in request shape at its binding. The live sign-in Worker in front of the live central Worker on staging remains for the Lead to arrange. The self-hosted sign-in Node upgrade gap is outside this slice.

The test and production bundles, their SHA-256 receipts, and the local test artifacts are retained for the forthcoming independent verification. No deployment, Cloudflare resource change, release, or production Router operation was performed. The moved-aside directory was left in place.
