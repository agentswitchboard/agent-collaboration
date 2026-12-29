# switchboard-credentials-store tests

- `tests/integration/main.rs`: end-to-end integration tests for `credentials.sqlite`
  (`0600` permissions, machine identity, enrollment rows, universal `session_credentials`,
  and one-time lossless rescue from legacy `machine_local.sqlite` and `provider-operations.sqlite`).
- Unit tests live beside their modules in `src/*_test.rs`.

The damaged-row integration cases reopen populated stores and check isolation of wrong SQLite storage classes and invalid domain data.
