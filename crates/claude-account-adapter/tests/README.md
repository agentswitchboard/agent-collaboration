# Claude account adapter tests

Run `cargo gc nextest run -j 2 -p claude-account-adapter`. Every case uses
private temporary directories, synthetic identities and an injected manual clock.
No installed Router, live Claude login, real macOS Keychain or provider network is
used. Integration tests use `SealedFileCustodyBackend` in a temporary directory.

`integration/main.rs` gathers these modules:

- `home_safety` prepares, locks, probes and launches two isolated profiles and
  proves a fixture default `~/.claude` is byte-for-byte and mtime unchanged, and
  that a router root nested in the default home is refused. It checks mode and link
  safety of the optional profile login file.
- `usage_probe` checks the two control requests, isolated profile, experimental responses, and injected timeout.
- `native_cli` drives `NativeClaudeCli` against a stand-in `claude` script that
  records the child environment. Stored login uses the isolated directory alone.
  A setup token or API key adds one credential and enables host management.
  All three retain user tool settings and remove the twelve conflicting names
  before applying profile values.
  A directory mismatch, malformed output, a missing executable and a hung probe
  bounded by the injected clock are refused. One case re-runs this binary
  (`native_cli::ambient_child`, selected from `module_path!`) with ambient
  conflicts in a synthetic environment. The parent requires the child's own
  success line after checking both the native probe and the worker environment.
- `profile_compiler` checks that explicit sync and automatic launch refresh
  settings, personal links, trust and MCP servers under the same lock. It
  checks that credentials and live state survive, a decomposed path gets
  one NFC spelling, and workspace plugins stay outside the profile and
  are selected by full workspace ID.
- `setup_token_restart` seals, reopens, rotates and corrupts both setup tokens
  and API keys on disk. The adapter must refuse a damaged record.

Sibling unit tests (`src/*_test.rs`) cover private directories, locks, login
and usage parsing, launch policy, custody, matching onboarding methods, owner
checks, mixed-method exhaustion and the Hegel lifecycle campaign. The campaign
(`lifecycle_test`, 300 cases, zero `assume`) prints its reach counts with
`--success-output immediate`.
