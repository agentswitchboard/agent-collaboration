# Antigravity account adapter tests

Run `cargo nextest run -p antigravity-account-adapter --all-targets` from the repository root.
The tests use temporary profiles, synthetic identities and an injected manual clock.
The native CLI fixture records arguments and environment through a stand-in shell script.
These cases do not verify a live provider, OAuth refresh or the Host's ACP transport.

## Integration coverage

- `home_safety` checks the two profiles use separate `gemini/app-data` trees and
  leave a fixture user's Gemini directory untouched.
- `profile_compiler` covers the migration marker, personal links, JSON merges,
  profile overrides and untouched credentials and runtime files across syncs.
  Two workspaces with same-millisecond IDs verify independent pruning, full
  names in both the folder and YAML header, and helper script permissions.
- `native_cli` exercises login status, quota parsing, failed processes and the
  manual clock timeout. A self-reexec case plants all seven conflicting variables
  and requires the child's own success signal. The probes keep the original
  `HOME` and unrelated environment settings. Only non-interactive API-key probes
  receive the sealed key as `GEMINI_API_KEY`.
- `api_key_restart` checks the key serialized in ACP `authenticate` parameters
  after reopening file custody and rotating the key. Damaged records and missing
  data keys must prevent launch.
- `oauth_refusal` checks credential-file permissions, links, mixed auth state and
  preservation of the CLI's token bytes across launch preparation and probes.
- `principal_binding` supplies the first probe's digest on a reloaded profile
  and checks that a changed OAuth login reports a mismatch.

Sibling unit tests cover argument and environment policy, ACP `_meta.apiKey`
serialization and redaction, owner and onboarding checks, custody, directory
locking, settings and cache hygiene, and parsing. The Hegel campaigns exercise
timestamps and door histories, including crash, backoff, sibling isolation,
pinned restores and stale confirmations.
