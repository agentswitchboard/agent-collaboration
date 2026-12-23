# Codex account adapter tests

Run `cargo nextest run -p codex-account-adapter`. The integration target uses private fixture directories and synthetic identities. No installed Router, live account or provider login is needed.

- `home_safety` exercises disk permissions, links, lock contention and removal boundaries.
- `adoption` checks file rotation against a scripted native status and verifies the Central field set.
- `native_door` runs a WebSocket peer on a real Unix socket for account calls, launch arguments and restart fencing. The test drives lifecycle callbacks explicitly.
- `simulated_door` varies notification order and drops a reply under Turmoil. The injected clock drives timeout and recovery.

Sibling Rust unit tests own socket naming, quota conversions, envelope validation and token-injection refusal. The Hegel campaigns print reach counts with `--success-output immediate`.
