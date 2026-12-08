# SS-DEL-11 paired verifier recheck

**The recheck supports closure of all three review findings.** Finding 1 is cleared at the pinned Router commit. Finding 2 is cleared for Rust, plain JSON Schema within its declared limits, and the isolated generated consumer. Finding 3 is cleared for the commissioned fixture route through the reusable TUI projection and compiled OpenCode. Stage 1 Gateway integration and live Router serving remain unverified.

## Target and record

Observed Router `session-m3` at **`13fe723d18b8cde5dba5898daf7707eab42c7b4b`**, against base `2d6b420ec4afe29cf85dc3a1723be8ffd8c371c4`. HEAD and status matched before and after. The tracked worktree diff from HEAD was empty both times. Eleven local untracked plan files were present at both checks. The TUI was an archive of `2c09749b3bf4462eb837c8a36bc8dc1520d028bc` with the read-only OpenCode vendor at the archive's gitlink `521ceac004e59fbbfca0929596107cd8430f2b26`. The local vendor tracked diff was empty. The copied export was checksummed and rechecked. [Router pin](recheck-receipts/head.after) · [Router status](recheck-receipts/status.after) · [OpenCode pin](recheck-receipts/vendor-pin.txt) · [Contract checksums](recheck-receipts/contracts-r2.recheck.log)

Delivery observation by the commissioned 🔬 Verifier `codex-local / 01a2506a-ae6c-7d50-92fd-f2572bd714a0`, paired with the Claude-lineage 🐒 Implementer named in the review report. The oracle was the recheck commission, original R26/M14, R27/M13 and V12 design rows, and the three review findings. The shell-only commission supplies no board thread or work-trail address. This report and the linked receipts are the local checkpoint. [Commission](../../m3-commissions/SS-DEL-11-VERIFIER-RECHECK.md) · [Independent review and provenance](../../m3-review/ss-del-11/REVIEW-REPORT.md)

## Finding 1 · Host assembly-only

The exact Host diff was empty, exit 0. The corrected commit moves both fallback files byte-for-byte out of Host and exports the policy from `switchboard-session-read-version`. The new crate depends on the payload crate and Serde JSON. Its tests exercised the actual assembler and recording sink, including an unsupported requested version with zero publications, preservation during downgrade, and unchanged delivery at the introduced version. The Host source has no new fallback wiring at this target. [Empty Host diff](recheck-receipts/host-diff.log) · [Domain crate dependencies](../../../crates/switchboard-session-read-version/Cargo.toml) · [Assembler](../../../crates/switchboard-session-read-version/src/session_item_version_fallback.rs#L179) · [Refusal and downgrade tests](../../../crates/switchboard-session-read-version/src/session_item_version_fallback_test.rs#L122)

Rust gates ran from the Router root in the verifier-owned `tmp/m3-verification/ss-del-11/cargo-target`. Nextest used the repository’s macOS signing runner and the verified cargo-modules 0.28.0. The architecture default run skipped the ratchet, which passed in its named separate run.

| Command | Pass / fail | Exit and receipt |
| --- | ---: | --- |
| `git diff --exit-code 2d6b420ec4afe29cf85dc3a1723be8ffd8c371c4..13fe723d18b8cde5dba5898daf7707eab42c7b4b -- crates/codex-router-host` | Empty diff | 0 · [log](recheck-receipts/host-diff.log) |
| `cargo nextest run --locked -p switchboard-session-read-version` | 6 / 0 | 0 · [log](recheck-receipts/rust-version.log) |
| `cargo nextest run --locked -p switchboard-session-payloads` | 62 / 0 | 0 · [log](recheck-receipts/rust-payloads.log) |
| `cargo nextest run --locked -p switchboard-session-calls` | 6 / 0 | 0 · [log](recheck-receipts/rust-calls.log) |
| `cargo nextest run --locked -p workspace-architecture-check` | 131 / 0 | 0 · [log](recheck-receipts/architecture.log) |
| `cargo nextest run --locked -p workspace-architecture-check --run-ignored only` | 1 / 0 | 0 · [log](recheck-receipts/module-cycle.log) |
| `cargo clippy --locked -p switchboard-session-payloads -p switchboard-session-read-version -p codex-router-host --all-targets -- -D warnings` | Completed | 0 · [log](recheck-receipts/clippy.log) |
| `cargo fmt --check` | Completed | 0 · [log](recheck-receipts/fmt.log) |

The command logs retain Cargo diagnostics about the existing workers-rs template manifests. The commands reached their requested stages and completed with the exit codes above.

## Finding 2 · Event formatVersion parity

The exported schema explicitly caps `formatVersion` at `4294967295`. The manifest revision is `session-read-contract-v1-r2` and declares `event-format-version-integer-token`. The signed Rust test exercised literal wire text and a plain validator at zero, the maximum and just above it, a negative number, a fractional number, and two lexically noninteger forms of 1. The artifact check exercised the exported refusal fixtures and byte-for-byte regeneration. [Event schema](../../../crates/switchboard-session-payloads/contracts/SessionEventRecord.schema.json#L1355) · [Manifest](../../../crates/switchboard-session-payloads/contracts/session-read-contract.json) · [Rust range and token oracles](../../../crates/switchboard-session-payloads/tests/integration/reserved_seams.rs#L139)

The isolated Bun 1.4.4 verifier generated the client against the four r2 schemas and checked **55/55 positives, 22/22 negative refusals, and 86/86 total assertions**, exit 0. Plain AJV rejected **17/22** negatives. Its five accepted cases are attributable to the manifest's four limitations, including two fixtures for the inherited UTF-8 byte-limit keyword. This round preserved the raw `1.0` lexeme from the published negative fixture for the generated decoder check.

| Wire token in the event envelope | Rust | Plain AJV | Generated consumer from raw JSON |
| --- | --- | --- | --- |
| `4294967295` | Accepted | Accepted | Accepted |
| `4294967296` | Refused | Refused | Refused |
| `1.0` | Refused | Accepted under the declared limitation | Refused with the integer-token error |
| `1e0` | Refused | Accepted under the declared limitation | Refused with the integer-token error |

[Consumer assertions and counts](recheck-receipts/consumer.log) · [Published refusal rows](../../../crates/switchboard-session-payloads/contracts/SessionEventRecord.negatives.json#L4) · [Consumer token check](tui-consumer/r2-pinned-tui/packages/agentstudio-gateway-client/src/contract/session-read-schema-probe.ts#L62)

## Finding 3 · Reusable projection and compiled renderer

The r2 fixture driver supplies **zero prebuilt transcript entries** and three decoded Items to the snapshot returned by the attachment port. Those independent examples share an id in the export, so the driver assigns each a distinct fixture UUIDv7 before decoding. The exact, unmodified examples were already exercised in Finding 2. `renderAttachment` constructs the TUI's `SessionProjection` from that snapshot. Its reusable item projection builds transcript tool data. The normal history request passes that data through `createOpenCodeShim`, which builds the OpenCode tool parts and validates them with the pinned vendor's `AssistantTool` schema. The probe driver does no item-to-tool-part conversion. [Fixture input](tui-consumer/r2-pinned-tui/apps/agentswitchboard-tui/src/session-read-render-probe.ts#L15) · [SessionProjection](tui-consumer/r2-pinned-tui/apps/agentswitchboard-tui/src/session/session-projection.ts#L18) · [Item projection](tui-consumer/r2-pinned-tui/apps/agentswitchboard-tui/src/session/session-read-projection.ts#L44) · [Shim page](tui-consumer/r2-pinned-tui/apps/agentswitchboard-tui/src/opencode/open-code-shim.ts#L245)

The compiled process ran in the isolated **130×44** terminal. The trace observed three decoded Items, three projected tools, each part's type/state at the shim, and HTTP 200 from the message route. The visible terminal output showed `$ cd /work && pwd` and `/work`, a `notes.txt` patch from `before` to `after`, and the failed tool's `failure` message. **3/3 screen assertions passed**, exit 0. The existing text attachment and shim regression tests also passed **3/3**, exit 0. [Runtime trace](recheck-receipts/render-runtime.log) · [Terminal geometry](recheck-receipts/render-terminal.txt) · [Screen capture](recheck-receipts/render-expanded-details.txt) · [Screen asserts](recheck-receipts/render-screen-check.log) · [Regression tests](recheck-receipts/tui-baseline-tests.log)

### Scratch reproduction

Commands below use the Router root with `S=$PWD/tmp/m3-verification/ss-del-11`, `X=$S/tui-consumer` and `T=$X/r2-pinned-tui`. The earlier compiled command ran before its shell wrapper failed to save the result using zsh's reserved `status` variable. The repeated command captured exit 0 and SHA-256 of the compiled probe.

```sh
bun "$T/packages/agentstudio-gateway-client/scripts/generate-contract.ts" --contract-dir "$X/contracts-r2" "$T/packages/agentstudio-gateway-client/src/contract/generated-session-read-contract.ts"
bun "$T/verify-session-read-contract.ts" "$X/contracts-r2"
TMPDIR="$S/recheck-runtime-tmp" bun "$T/apps/agentswitchboard-tui/build.ts" "$X/agstui-r2-render-probe"
tmux -f /dev/null -S "$S/t2.sock" new-session -d -s del11-r2 -x 130 -y 44 \
  "env TERM=xterm-256color TMPDIR='$S/recheck-runtime-tmp' '$X/agstui-r2-render-probe' '$X/contracts-r2' 2>'$S/recheck-receipts/render-runtime.log'"
tmux -S "$S/t2.sock" send-keys -t del11-r2 -l $'\x1b[<0;8;3M\x1b[<0;8;3m'
tmux -S "$S/t2.sock" send-keys -t del11-r2 -l $'\x1b[<0;8;13M\x1b[<0;8;13m'
tmux -S "$S/t2.sock" send-keys -t del11-r2 -l $'\x1b[<0;8;22M\x1b[<0;8;22m'
tmux -S "$S/t2.sock" capture-pane -p -t del11-r2 > "$S/recheck-receipts/render-expanded-details.txt"
bun "$T/verify-projection-screen.ts" "$S/recheck-receipts/render-expanded-details.txt" "$S/recheck-receipts/render-runtime.log"
tmux -S "$S/t2.sock" send-keys -t del11-r2 C-c
```

Each terminal interaction used the preceding observed frame to locate its row. The terminal closed its attachment and had no server after Ctrl-C. The prior r1 artifacts and the r2 adaptation, executable, checksums and receipts are retained for the Lead and `gw/DEL-01`. The signed Cargo cache is the pre-existing verifier cache and remains in place. [Binary digest](recheck-receipts/render-binary.sha256) · [Terminal closure](recheck-receipts/render-terminal-after.log)

The scratch route proves snapshot projection and history rendering for the three named tool cases. The Stage 1 production generator, Gateway stream, live tool updates, saved-log version handling and installed UI remain unverified here. Adoption into the real consumer remains with `gw/DEL-01`. No DEL-11 repair is indicated by the three rechecked findings.
