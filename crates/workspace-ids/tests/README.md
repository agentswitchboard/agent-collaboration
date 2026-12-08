# Workspace id tests

Sibling unit tests cover canonical RFC UUIDv7 parsing and Serde decoding. This crate never mints ids. `session_read_address_test.rs` covers the attachment generation's `1..=2^53-1` bound and the strict three-part session read address. There are no integration or e2e targets.
