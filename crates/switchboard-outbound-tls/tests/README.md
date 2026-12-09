# switchboard-outbound-tls tests

One target, `integration` (`tests/integration/main.rs`). nextest runs every test
in its own process, so each starts with no rustls provider installed; the owner's
`OnceLock` and rustls's process default are both per process.

| Module | Contract |
| --- | --- |
| `reqwest_first_startup` | Proof (i): after the owner runs, a reqwest client built without a crate-selected provider connects and selects `X25519MLKEM768` on its first flight; the installed provider's group order is hybrid, `X25519`, `secp256r1`, `secp384r1` and it is not FIPS. |
| `repeated_entry` | Proof (ii): a second entrypoint's call succeeds and the installed provider is not replaced. |
| `foreign_provider_preinstalled` | Proof (iii): a provider installed before the owner (aws-lc-rs with the hybrid group and fewer suites) is refused with `PreinstalledProviderConflict` on every call and stays installed. The one file outside `src/outbound_tls_provider.rs` allowed to call `install_default`. |
| `key_exchange_preference` | A server accepting hybrid and `X25519` selects the hybrid group in production order; a client reordered to `X25519` first selects `X25519` and fails the preference check; a P-256-only server is reached by one HelloRetryRequest on one connection; a reused client skips the retry, completes, and fails the retry witness. |

Peers come from `outbound-tls-peer-test-support` (local TLS 1.3, no tickets, no
session cache).
