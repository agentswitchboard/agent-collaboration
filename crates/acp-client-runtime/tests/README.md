# ACP client runtime tests

Run with the feature set enabled in workspace CI:

```sh
cargo nextest run --locked --profile ci -p acp-client-runtime --features test-observation
```

The adapter integration suite owns the Cursor-specific approval round trips. The integration target here retains the ACP-only approval bridge, settings contract and idle transport cases. Cross-layer cases involving the session controller, including the Turmoil races, live in the Host integration aggregate under `acp_owner_fixture`. The ACP test-support feature supplies the shared wire peer and provider behaviors.

A former binary `<root>` and test `<case>` becomes binary `integration` and
test `<root>::<case>`. Library test identities do not change. Nextest preserves
one process per case and the existing scheduling and deadline rules.
