# Antigravity account adapter tests

Run `cargo nextest run -p antigravity-account-adapter --all-targets`. Every case uses
private temporary directories, synthetic identities and an injected manual clock seen
through the crate's chrono-free `AntigravityClock` port. No installed Router, live
`agy` login, real macOS Keychain or provider network is used; custody runs on
`SealedFileCustodyBackend` in a temporary directory.

`integration/main.rs` gathers these modules:

- `home_safety` prepares, locks, probes and launches two isolated profiles and proves
  a fixture default `~/.gemini` (holding a canary OAuth file) is byte-for-byte and
  mtime unchanged, that each profile gets its own `read_url(*)` ACP settings, and that
  a router root nested in the default directory is refused.
- `native_cli` drives `NativeAntigravityCli` against a stand-in `agy` script that
  records its real environment: only allowlisted variables, the pinned profile `HOME`,
  `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` and a sealed `GEMINI_API_KEY` reach the child.
  It parses a native `agy usage --json` envelope, refuses an out-of-range fraction, a
  crash on exit 1 (`Error: unknown flag`), unknown output, a principal reported on a
  failed exit, a missing executable and a hung probe bounded by the injected clock.
  One case re-runs this binary (`native_cli::ambient_child`, selected from
  `module_path!`) with ambient `GEMINI_API_KEY`, `GOOGLE_API_KEY`,
  `GOOGLE_APPLICATION_CREDENTIALS`, `GOOGLE_CLOUD_PROJECT`, `VERTEX_PROJECT` and
  `VERTEX_LOCATION` set and requires the child's own success line, so the ambient
  values exist for real and still never reach an `agy` child, a personal OAuth launch
  or a commercial fallback (`HeldVaultSeamUnavailable`).
- `api_key_restart` seals a personal Gemini API key, restarts the adapter on the same
  sealed-file custody, rotates the key, then damages the record or removes the core
  data key: the launch fails closed instead of silently launching without the key.
- `oauth_refusal` proves `extract_oauth_tokens_for_proxy` refuses every profile with
  `OAuthTokenExtractionForbidden`, that a canary OAuth file inside the profile never
  reaches a launch, its environment or a probe, and that no production source names an
  OAuth token file or field.

Sibling unit tests (`src/*_test.rs`) own directory modes, ancestor links and
default-directory overlap, the per-profile lock, ACP settings hygiene and MCP cache
pruning, the pure RFC 3339 parser (offsets, Gregorian leap years and a 300-case Hegel
oracle), `agy login --status` and all three `agy usage --json` shapes (disabled and
empty buckets block, a sliver of headroom does not), the launch environment policy,
API-key sealing, onboarding, credential-class refusals, expired and protected-variable
leases, all three commercial deliveries and the Hegel lifecycle campaign. The campaign
(`lifecycle_test`, 300 cases, zero `assume`) prints its reach counts with
`--success-output immediate`.
