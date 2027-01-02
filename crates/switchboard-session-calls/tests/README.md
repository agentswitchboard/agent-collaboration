# Session call tests

The integration target checks the public read-call types against literal JSON written by hand, exercises exact checked-constructor errors, and uses Hegel for properties. There is no runtime or end-to-end target.

- `read_endings_wire` pins the shared endings: every authorized ending carries the full read address, a refusal has no field that could name the session, a machine-wide ending names only the machine, and a refusal is the same bytes for every session-targeted call.
- `read_calls_wire` pins inspect, page, search and waiting-approvals requests and bodies, including page cursors as item places and the authority's approval list kept apart from the log.
- `account_wire` pins the version three switch request and distinguishes retry state from a command reply.
- `follow_wire` pins follow starts, frames and ends, saved-history versus in-memory positions, and that a follow refusal cannot carry a position.
- `read_properties` checks exact position round trips, refusals that admit no extra field, and constructors that agree with the wire reader.
- `position_wire` and `watch_wire` pin the decimal position and frame-ordinal readers and the earlier watch start.
- `contract_export` writes this crate's read-call roots (schema, examples, refusals) into `switchboard-session-payloads/contracts`, after reading each example back with its Rust type and checking each refusal against its strict reader. `read_call_examples` builds those examples from the types. The payloads crate validates the files against their schemas.
