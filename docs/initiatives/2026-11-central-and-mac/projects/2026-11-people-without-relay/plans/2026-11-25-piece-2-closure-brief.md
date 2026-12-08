# People piece 2 · evidence brief · what the signed approval routes own alone

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 19:46 EST. Role: Operator, exact collection. You read and report; you change nothing in the repository and draw no design conclusion.

## Why

Central still serves three private signed HTTP routes for a person's approvals (`/organization-admin/v1/approval-list`, `approval-read`, `approval-decide`). The person's websocket now carries the same three operations (`central-link-protocol/src/person_link_rpc.rs:271-321`). The routes are to be deleted. What the Lead has read at main `ca31f9ca504cff6d0b4a223ff34f6481ae759f53`:

- `collaboration-central-core/src/organization_signin_http.rs:62-81` mounts the three routes and calls `person_approval_http::forward`.
- `fleet-signin/src/approval_person_wire.rs` holds the route enum, the three request records, `ApprovalPersonOperation`, `ApprovalIntent` with its canonical form and digest, and re-exports the reply types from `approval-request-protocol`.
- The websocket path is **not** separate from these: `central-person-link/src/lib.rs:82` imports `ApprovalDecideRequest`, `ApprovalListRequest`, `ApprovalPersonOperation`, `ApprovalReadRequest`, and `fleet-signin` exports `admit_person_link_approval` beside the signed admission.

So the cut is not "delete these files". The Lead needs to know, item by item, what only the HTTP routes use.

## Read at

Product main `ca31f9ca504cff6d0b4a223ff34f6481ae759f53`, with `git show` and `git grep` against that commit (your worktree may be on another branch; do not check anything out).

## Table 1 · every item on the signed path

One row for each of: every public item of `fleet-signin/src/approval_person_wire.rs` and `fleet-signin/src/approval_person_admission.rs`; `collaboration-central-core/src/person_approval_http.rs` (each public item) and `person_approval_application.rs`; the port method(s) of `OrganizationSignInPort` the approval routes call, and each implementation of them; `fleet-approvals/src/approval_store_signed_person.rs` (each function); the Cloudflare allowlist and preflight in `collaboration-central-cloudflare/src/organization_signin_link.rs`; anything in `fleet-signin/src/organization_authority/sign_in_verification.rs` and `person_proof*.rs` that the approval routes reach.

Columns: item (file:line) · what it does in one line · **used by**: the HTTP routes only / the websocket path only / both / something else (name it), each with the file:line of every caller outside tests · the same for callers inside tests and the conformance crate.

## Table 2 · the generated contract and fixtures

- Every root the exporter registers that belongs to the signed approval family (`collaboration-central-core/src/signin_wire_export_test.rs` and whatever it calls): root name, where registered, whether any other registered root still reaches the same Rust type.
- Every generated or committed artifact that carries them: `collaboration-central-core/contracts/central-sign-in.ts`, `approval-person-results.md`, intent vectors, schema or specimen files; path and what in it belongs to the signed approval family.
- Every test and conformance fixture that drives the three HTTP routes (`collaboration-central-conformance/src/signin_fixtures/approval_routes/`, `approval_preflight.rs`, `signin_approval_wire_specimens_test.rs`, and any other): path, what it asserts in one line, and whether the same behaviour is also asserted through the websocket (name the websocket test, file:line) or only through HTTP.
- CI: any workflow step that names these tests or artifacts.

## Table 3 · anything else that names the routes

`git grep` for the three paths, `ApprovalPersonRoute`, `ApprovalIntent`, `approval-intent`, across the whole tree including `verification/`, docs and scripts. One row per hit not already in tables 1 and 2.

## Rules

- Every row cites file and line at the commit above. "Not found" is an answer; say where you looked.
- Do not judge what should be deleted, kept or renamed. Where a use is ambiguous (for example a type the websocket path constructs only to call shared code), describe exactly what the code does.
- No builds, no tests, no network, no edits outside your output file.

## Output

One file: `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-25-people-piece-2/signed-approval-closure.md`. One line back to the Lead (`agent-collaboration message send --endpoint claude-local --session 2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`) with the path and the count of rows in each table.
