# ACP provider adapter tests

`integration/main.rs` groups the provider launch contracts; the real TypeScript
metadata producer decoded by the Rust adapter, including the N12 node taps (D0), which
record that real output as N12 hands it to N6; `support/model-reasoning-zod-verdict.ts` runs the
owning Zod schema on a recorded value for those taps. The Host integration module `acp_owner_fixture::permission_mode_admission` drives the auto permission-mode plan through the real ACP runtime and controller. Unit tests remain beside their
implementation.

The approval_bridge_wire module drives the Cursor question codec against a live ACP test connection. The connection_auth_status module checks that only the declared adapter accepts the extension and that private account fields are discarded.

Run `cargo nextest run --locked -p acp-provider-adapters`.
