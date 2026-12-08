# workspace-capability-ticket test contracts

This package is a pure, sans-IO, `wasm32-unknown-unknown`-compatible codec and
verifier with no integration or end-to-end targets (`autotests = false`).

Unit and Hegel property tests are colocated beside their owning implementation
modules in `src/*_test.rs`:

- `src/identifiers_test.rs`: UUIDv7 version/variant and canonical text
  validation, plus `WorkspacePermissions` bitmask boundaries.
- `src/ticket_test.rs`: Track 1 §1.1 fixed-width wire layout, worst-case
  160-workspace size, `TicketBody` construction invariants, and canonical
  signed-message construction.
- `src/key_set_test.rs`: Track 1 §1.3 atomic key-set validation (duplicate
  `kid`, non-ML-DSA-65 entry, unvalidated key, wrong public-key length) and
  downgrade-fence state/purpose rules.
- `src/verify_test.rs`: Track 1 §1.2–§1.3 decoding order, single-rule violation
  table with a zero-call counting verification seam, independent org/person/machine
  authority binding across Router member-lookup and daemon exact-person contexts,
  time skew/TTL/overflow boundaries, and Hegel property tests with campaign
  reachability assertions.

Dual-host interop conformance with real Tokio (`aws-lc-rs`) and Cloudflare
(`workerd` WebCrypto) ML-DSA-65 adapters lives in
`crates/collaboration-central-conformance` and each host's `tests/integration`.
