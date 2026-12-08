# Central private keys review correction

Commit `57ec24c9630da7a1168afbbc0d33e78fe4a67096` is one new commit on `2e42d0083cd68c7206d083c03be4175482e203fa`. [Draft PR #431](https://github.com/agentswitchboard/agent-collaboration/pull/431)

The Cloudflare trust loader now returns an exhaustive enum with three outcomes: unconfigured, ready, and configured but unavailable. The object installs the configured-but-unavailable verifier, which reports verification unavailable for person admission when its audience was configured. It retains the prior stamp, machine and signed-request failure mappings. The unconfigured outcome keeps the existing default verifier. Person admission and HTTP response handling still run through their established methods.

The signed-bearer regression `workerd_missing_keys_on_person_upgrade_rejects_unconfigured_verifier_build` drove the carrier in real Workerd with the person audience configured and the binding absent. The retained bundle from the previous PR head failed with actual 401 against expected 503, one test run and exit 100. On the rebuilt Worker, the valid bearer got an empty 503, the missing bearer got an empty 401, and neither request reached private keys or global outbound. [Red](review-fix-red.log) · [Green](review-fix-green.log) · [Previous bundle hashes](review-fix-base-bundle-sha256.txt) · [Rebuilt bundle hashes](review-fix-bundle-sha256.txt)

Four files changed, with 175 insertions and 54 deletions. [Per-file delta](review-fix-file-delta.tsv) · [Final file lengths](review-fix-file-lines.txt)

## Checks

Native Rust checks used the repository debug signing runner and the declared LLVM 22 CC and CXX.

- Built both test-support bundles with `worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support` and `worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --features link,test-support`. Each exited 0. [Storage build](review-fix-build-storage.log) · [Private ingress build](review-fix-build-link.log)
- `cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration -E 'test(machine_link::private_keys::) | test(machine_link::person_admission::) | test(organization_signin::provisioning::) | test(organization_signin::route_boundaries::)'` passed 16 of 16 with 581 filtered, exit 0. [Receipt](review-fix-green.log)
- `pnpm --dir verification run test:workerd` passed 60 of 60, exit 0. [Receipt](review-fix-workerd.log)
- `pnpm --dir verification run test` passed 1,459 of 1,459, exit 0 with the prior process-inspection access. [Receipt](review-fix-verification-test.log)
- `pnpm --dir verification run check`, `lint`, and `format:check` all passed, exit 0. [Receipt](review-fix-verification-static.log)
- `cargo clippy --locked -p collaboration-central-conformance -p collaboration-central-cloudflare --all-targets --features collaboration-central-cloudflare/test-support -- -D warnings` exited 0. [Receipt](review-fix-clippy.log)
- `cargo clippy --locked -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib --features test-support -- -D warnings` and its `--no-default-features --features link` variant both exited 0. [Storage lint](review-fix-clippy-wasm.log) · [Private ingress lint](review-fix-clippy-link.log)
- `cargo fmt --all -- --check` and `git diff --check 2e42d0083 HEAD` exited 0. [Format receipt](review-fix-fmt.log)
- `node --test crates/collaboration-central-cloudflare/tests/public-template.test.mjs` passed 2 of 2, exit 0. [Receipt](review-fix-template.log)

The real binding between the deployed Workers remains a staging proof.

- `cargo nextest run -p workspace-architecture-check --run-ignored only` passed 1 of 1, with 122 filtered, exit 0. [Receipt](review-fix-ratchet.log)
- The fast-forward push exited 0. GitHub confirmed draft PR #431 points to the correction commit and targets main. The local worktree is clean and its upstream points to the same commit.
