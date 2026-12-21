# Verification tooling

Run from the repository root with the Node and pnpm versions pinned in
`verification/package.json`:

```sh
pnpm --dir verification install --frozen-lockfile
pnpm --dir verification run check
pnpm --dir verification run lint
pnpm --dir verification run format:check
pnpm --dir verification test
```

`tooling/` owns release formula generation, CI checks, SQLx preparation and proof
receipt validation. `fixtures/` supplies synthetic executable stand-ins for Rust
tests. `observations/` owns declared-runtime observation, process identity and
cleanup, metadata, callbacks, and Tailnet peer/readback apparatus. Their original
input/output comparisons are permanent tests; they supply apparatus evidence,
not installed-provider, hosted, release or delivery acceptance.

The isolated Tailnet Host driver is entirely Rust. Build and check
`codex-router-tailnet-verification-host` as described in its
[runbook](../crates/tailnet-verification-host/README.md). The TypeScript Tailnet
peer and readback commands remain under `observations/tailnet/`.

Within `observations/`, choose the journey family: `central/` for D1 central and
mail, `tailnet/` for cross-machine peer/readback, `runtime/` for process lifecycle
and native correlation, `providers/acp/` and `providers/claude/` for provider
observations, `callbacks/` for typed interactions, `configuration/` for config
section comparisons, and `harness/` for evidence reports. `shared/` holds common
observation contracts. Tests and their original baselines live with each family.

Current entries for local Central and Host verification:

| Surface                               | Current source and entry                                                                                                                                                                     |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Owned local debug Host startup        | [agent-collaboration e2e target](../crates/agent-collaboration/tests/README.md) with `board-debug-runtime`                                                                                   |
| Native Central storage and alarms     | [Tokio test targets](../crates/collaboration-central-tokio/tests/README.md), with `conformance` where required                                                                               |
| Local Worker storage and link         | `targets/workerd-central-storage.test.ts` for storage O1 and the [Cloudflare integration target](../crates/collaboration-central-cloudflare/tests/README.md) for compiled machine-link cases |
| Two-machine Tokio, workerd or staging | `node verification/run.ts` exits 2. The Mac core and message tools must land before the two-Mac proof.                                                                                       |

The Rust local process suites require the CI local-end-to-end job's prebuilt
entry points and owned runtime roots. The TypeScript runtime entries require
private declarations, qualified artifacts and an explicit execution commission.
Do not run them against production or infer authorization from this README.
Mapped cases determine coverage. Missing mappings remain open; a replacement
entry does not establish every historical obligation. Full Fleet cost, mail
replay and custody, and Host registration remain open. Board obligations still
open include public records, role and subject behavior, owning-store reopen,
BC01–BC04/BC06 replication, holder, archive, forwarding and lease behavior,
public unanswered records, and OB2/OB3.
`targets/` runs worker-build bundles under the pinned Miniflare and workerd with real
SQLite-backed Durable Objects (`workerd-storage.ts`). Its cases are permanent
integration tests, run with `pnpm --dir verification run test:workerd` after building
the central Worker's test-support bundle:

```sh
worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --features test-support
```

CI builds this bundle (and `build-link-test-support`) with `CARGO_PROFILE_DEV_OPT_LEVEL=1`:
each workerd test compiles the test wasm at boot, and the smaller optimized bundle
roughly halves the suite's time. Prefix the same variable locally for the same effect.

`test:workerd` also runs `targets/workerd-production-bundle-smoke.test.ts`.
Before running the suite, build and optimize both production bundles (`build/`
and `build-link/`) with Binaryen as described in the
[Central Worker README](../crates/collaboration-central-cloudflare/README.md).

`workerd-central-storage.test.ts` covers the storage boundary on the Cloudflare host
(Verification O1): batch atomicity, constraint kinds with foreign keys enforced,
`SetFromQuery` alarms, in-transaction migrations, clock-minted id order,
`call_store`, the pause seam with a simulated crash, and every scenario of the
moved SQLx Durable Object driver (`/test-support/driver/`).

Release formula generation is
`node verification/tooling/update-homebrew-formula.ts --help`. The local tap
publisher named in `AGENTS.md` performs external publication and installation;
its unit tests substitute those external commands. Running tests authorizes no
tap push, tag, Homebrew operation or production process replacement.

The quota and compiled TUI apparatus under `scripts/verification/` is assigned
to PR #161 and remains outside this migration's ownership.
