# Third-party notices and source provenance

## CometixTUI (MIT)

The terminal UI adapts parts of [Haleclipse/CometixTUI](https://github.com/Haleclipse/CometixTUI/tree/ec7c06155482815a4b4a99be5ad4c62675a632a1)
at commit ec7c06155482815a4b4a99be5ad4c62675a632a1.

- `crates/agent-collaboration-tui/src/foundation/key_chord.rs` adapts the key
  parser from use_keybinding.rs, lines 1–153.
- `crates/agent-collaboration-tui/src/surfaces/focus_model.rs` adapts focus
  traversal from focus.rs, lines 121–435, and scroll calculations from
  components/scroll_view.rs, lines 440–459.

`crates/agent-collaboration-tui/tests/README.md` describes the adaptations.
The checked-in MIT text in `crates/agent-collaboration-tui/COMETIX-LICENSE-MIT`
omits the upstream Copyright (c) holder line. The text remains unchanged
pending verification of the holder with upstream.

## sqlx-cloudflare-do fork (MIT)

Copyright (c) 2026 sqlx-contrib

Both forked crates retain the MIT license, as declared in
`crates/sqlx-durable-object-core/Cargo.toml` and
`crates/sqlx-durable-object/Cargo.toml`. The license text is in
`crates/sqlx-durable-object-core/LICENSE.sqlx-cloudflare`.

## Bundled Zod (MIT)

Copyright (c) 2025 Colin McDonnell

The Claude SDK bridge build bundles zod@4.6.7 from
`providers/claude-sdk/package.json`. Lines 1–24 of
`crates/claude-sdk-harness/src/claude_sdk_bridge.mjs` preserve the MIT notice.

## Agent Client Protocol (ACP) Schema (Apache-2.0)

The release archive includes the pinned ACP schema and its upstream license
from `protocol-schemas/acp-protocol/upstream-license.txt`.
`protocol-schemas/schema-packaging.md` describes how the CLI output schemas
use these definitions.

## Switchboard contract fixtures

These fixtures come from the owner's project, agentswitchboard/switchboard
(Shravan Sunder, doing business as AskLuna).

- `crates/switchboard-machine-enrollment/tests/fixtures/sign-in-c5/README.md`
  records the device-login fixtures copied from
  [packages/sign-in-core/contract-fixtures/machine-device-login/](https://github.com/agentswitchboard/switchboard/tree/a7fbe13aef30e9309a5af13a8fd7c56527b08e32/packages/sign-in-core/contract-fixtures/machine-device-login/)
  at commit a7fbe13aef30e9309a5af13a8fd7c56527b08e32.
- `crates/collaboration-central-core/tests/integration/authorization_revision_contracts.rs`
  uses the policy digest copied from commit b1c9f6f616f5f77fbc87eaec877120ac06f4b1d3.
