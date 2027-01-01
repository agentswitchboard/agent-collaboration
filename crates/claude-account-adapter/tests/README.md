# Claude account adapter tests

Run `cargo nextest run -p claude-account-adapter --all-targets`. Every case uses
private temporary directories, synthetic identities and an injected manual clock.
The suite uses a temporary sealed-file store or a controlled custody backend.
It requires no installed Router, live Claude login, macOS Keychain or provider network.

`integration/main.rs` gathers these modules:

- `home_safety` prepares, locks, probes and launches two isolated profiles and
  proves a fixture default `~/.claude` is byte-for-byte and mtime unchanged, and
  that a router root nested in the default home is refused.
- `keychain_timeout` holds the credential read open and checks that managed
  startup returns the typed timeout at exactly five seconds on the injected clock.
- `native_cli` drives `NativeClaudeCli` against a stand-in `claude` script that
  records its real environment: only allowlisted variables, the isolated
  `CLAUDE_CONFIG_DIR` and a sealed `CLAUDE_CODE_OAUTH_TOKEN` reach the child.
  A directory-mismatch, malformed output, a missing executable and a hung probe
  bounded by the injected clock are refused. One case re-runs this binary
  (`native_cli::ambient_child`, selected from `module_path!`) with ambient
  `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` set, and
  requires the child's own success line, so the ambient values exist for real
  and still never reach a Claude child or a commercial fallback.
- `setup_token_restart` seals a setup token, restarts the adapter on the same
  sealed-file custody, rotates the token and then damages the record: the launch
  fails closed instead of silently launching without the token.

Sibling unit tests (`src/*_test.rs`) own directory modes, ancestor links and
default-home overlap, the per-profile lock, JSON and usage parsing, the launch
environment policy, setup-token sealing, onboarding, credential-class refusals,
all three commercial deliveries and the Hegel lifecycle campaign. The campaign
(`lifecycle_test`, 300 cases, zero `assume`) prints its reach counts with
`--success-output immediate`.
