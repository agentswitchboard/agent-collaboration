# collaboration-mcp test contracts

Unit tests stay colocated with their implementation in `src/` and keep their
Cargo/nextest identity.

## `integration` (`tests/integration/main.rs`)

The public `/mcp/session` session command tools (`mac-cutover/DEL-16`) on a real
loopback listener, built only from the package's public API: a real ticket
authority feed and release gate, tickets signed with a real ML-DSA-65 key, real
local owner proofs, a real token registry for agents' `Bearer` sessions, one
session's real log, and the Router's real command owner over it. Only the agent
behind the session (always mid-turn) and Central's title list are stand-ins.

- `session_command_http`: the catalog on `/mcp/session` only; every command
  tool's typed refusal for no credential, an agent session and a refused ticket;
  the typed unavailable answer when the authority cannot check a ticket; a
  read-only ticket refused a command and admitted a body range; the local owner
  driving a session bound to no workspace through all seven tools.
- `session_command_drive_and_release`: a read-and-write ticket driving a
  workspace session; stored body bytes handed over only while the reader's
  ticket holds, and the refusal instead when a revocation lands between the
  reply's preparation and its hand-over; store failures answered as unavailable,
  never as a missing body or a refusal.
- `mcp_preload_http`: initialize and catalog discovery while a Hop 1 token is
  pending, session read and command refusals, tool dispatch with the bound actor,
  and standard and RE2 tool schemas selected over stateless HTTP.

## `support/`

Fixtures shared by the unit tests and the integration aggregate, each declared
once per aggregate:

- `read_ticket_fixture.rs`: the synced (or unsynced) feed and signed tickets.
- `command_owner_fixture.rs`: the real command owner over a session, with the
  stand-in agent and Central title list.
