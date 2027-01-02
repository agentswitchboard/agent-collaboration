# Router CLI tests

On macOS, `integration/debug_signing/mod.rs` checks debug executable identities before version output and the GitHub Actions exception.

Run with the feature set used by the main workspace CI job:

```sh
cargo nextest run --locked --profile ci -p codex-router-cli --features keychain-test-support
```

`integration/main.rs` covers Claude SDK discovery through doctor with real Node and a fixture SDK,
account and recovery commands, debug isolation and
logging, compiled enrollment help, argument refusal and read-only status with an open WAL,
compiled Host lifecycle and proxy overload, and the compiled `central workspace`
membership subcommands (help, role refusal, target read before any call). The retired
root-updater guard and its dedicated journeys were removed. `e2e/main.rs` covers
one-off root conversion with real encrypted OpenAI and Claude credentials,
production proxy credential resolution and a signed compiled account-list smoke
check. It also retains the ignored default-port cutover case selected by its
separate CI job. Ordinary package runs keep that case ignored. Library and binary
unit tests remain colocated.

The colocated Central approvals and workspace membership tests exercise argument
parsing, then run the command functions with an isolated TLS issuer and real Tokio Central. They
capture text, wire JSON, exit classes and the operation ID flushed to stderr
before a reply is lost. The workspace directory tests also hold the save of a rotated
login past a command's deadline and check when the command returns and that
the next one gets the same successor. The login tests check that gateways are told of a
saved login before the owner is, and that a missing or unsafe broker directory never fails
the login. The marker tests write into real temporary directories: a private broker directory
gets one owner-only file holding a UUIDv7 from the injected clock, a missing one is not created,
and one that is shared or a symlink is refused. They also check each logged outcome. These tests use an in-memory credential store and a fixture TLS root.

Case expansions and fixture data retain their existing directories. The
compiled Host child selector derives from `module_path!()`. The enrollment
producer journey and its Host and native child selectors were removed with
`fleet enroll` and the old central edge.

Compiled Host installation fixtures sign and verify copied Router binaries before
launch. Their directory owner kills only processes rooted in that fixture (and
its recorded native children) on failure or drop. A real two-Serve regression
checks that failed-proof cleanup stops its child and preserves the neighboring
fixture's process.

A former binary `<root>` and test `<case>` becomes binary `integration` or
`e2e` and test `<root>::<case>`. Unit-test identities do not change. Nextest
preserves one process per case, existing thread reservations and deadlines,
and the separate ignored-cutover job's original selection and profile.

The Claude parser unit uses `claude_acceptance_fixture` inside its retained
test root to avoid a repeated module name. Its body and leaf case name are
unchanged; the case mapping records that one namespace adjustment.

`e2e/antigravity_multi_account_e2e.rs` exercises native Antigravity enrollment, reauthentication and child lock custody through the compiled CLI. It checks when Topology A provisioning waits for legacy profiles and covers `merge-shared` preview, apply and refusal paths.

The `d136_admission` process case drops the acknowledgement on a private operator socket after a successful selection. It checks the exact workspace and recovery command emitted by the compiled CLI. The Host integration suite owns the joined test Mac and Central journey.

The integration target exercises the compiled harness-account CLI against a private profile store, including floor readback and refusal.
