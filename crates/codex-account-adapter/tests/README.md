# Codex account adapter tests

Run `cargo nextest run -p codex-account-adapter`. The integration target uses private fixture directories and synthetic identities. No installed Router, live account or provider login is needed.

- `skill_projection` drives all five home managers against real files, verifies Central’s digest and exercises hostile bundle refusals.
- `home_safety` exercises managed directories, parent aliases, Codex-owned contents, link refusal, Host lock contention and removal boundaries.
- `adoption` checks file rotation against a scripted native status and verifies the Central field set.
- `native_door` runs a WebSocket peer on a real Unix socket for account calls, launch arguments and restart fencing. The test drives lifecycle callbacks explicitly.
- `simulated_door` varies notification order, checks sign-out retention and drops a reply under Turmoil. The injected clock drives timeout and recovery.

Sibling Rust unit tests own socket naming, quota conversions, envelope validation and token-injection refusal. The lifecycle model compares pin ownership and liveness across generated crashes, clean stops, backoff and restores against different homes. The Hegel campaigns print reach counts with `--success-output immediate`.
