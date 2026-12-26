# Codex account adapter tests

Run `cargo gc nextest run -j 2 -p codex-account-adapter`. The integration target uses private fixture directories and synthetic identities. No installed Router, live account or provider login is needed.

- `codex_compiler` exercises linked plugins and user instructions, copied rules and hooks, config path rewriting, private state preservation, and repeat sync under the profile lock.
- `skill_projection` drives all five launch paths, verifies Central’s digest, and checks that the three primary adapters consume local workspace revisions, preserve manual files, and prune independently. Its `profile_contention` cases hold all three file locks in a separate process and check that create and restore succeed on release at 59 seconds and return the account label after a minute.
- `home_safety` exercises managed directories, parent aliases, Codex-owned contents, private credential files, link refusal, profile lock contention and removal boundaries.
- `adoption` checks file rotation against a scripted native status and verifies the Central field set.
- `native_door` runs a WebSocket peer on a real Unix socket for account calls, launch arguments and restart fencing. The peer simulates Codex file writes for API-key login. Tests require an `apiKey` acknowledgement and a matching private file, and explicitly drive lifecycle callbacks. Live Codex authentication needs separate verification.
- `simulated_door` varies notification order, checks sign-out retention and drops a reply under Turmoil. The injected clock drives timeout and recovery.

Sibling Rust unit tests own socket naming, environment filtering, quota conversions, envelope validation and token-injection refusal. The lifecycle model compares pin ownership and liveness across generated crashes, clean stops, backoff and restores against different homes. The Hegel campaigns print reach counts with `--success-output immediate`.
