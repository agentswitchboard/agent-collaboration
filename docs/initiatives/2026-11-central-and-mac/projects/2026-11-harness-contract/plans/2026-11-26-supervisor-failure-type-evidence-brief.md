# Evidence brief · every place the supervisor's code touches ACP's error, as a path from a neutral answer to what a caller sees

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 20:27 EST.

**Why.** Your last table shows 208 product uses of `acp-client-runtime`'s `provider_client_contract.rs` from the controller's and the mixed files, 147 of them in three files. I have read `provider_operation_failure.rs` in full, `provider_create_result.rs` in full and the two conversion places in `provider_owner_prompt.rs` and `provider_owner_operations.rs`. What I see: the session's controller answers in neutral types (`ProviderWireFailure`, `OwnerCreateFailure`, `OpeningFailure`, the machines' `RestoreFailure`, `SessionOwnerReply`), the supervisor turns each into a variant of ACP's `ExternalProviderRuntimeError`, and `runtime_failure` then looks that variant up in one table of (kind, stage, effect, text). ACP's error is used as the key of the supervisor's own table. I am designing a failure type of the supervisor's own to be that key, built straight from the neutral answers, so the controller's files stop naming ACP's error. To write it I need every path, not a sample.

**Role.** You read and tabulate. Do not design the type, do not propose names, do not change a file. Same worktree, same branch, same index; no new analyzer run unless a table needs it; no Python; results under `tmp/2026-11-26-controller-move/failure-paths/`.

## Table 1 · every product use, as one row

For each of the 208 uses (every one; the count must add up, and say so if it does not): the file and line; the function it is in; and one of these four kinds, with its columns.

- **Builds a variant.** Which variant; from what value (the neutral type and variant, or a literal, or another error); and where that function's result goes next (the next function, by name).
- **Matches a variant.** Which variants each arm names, wildcard arms included; what the arm produces: for a caller's failure, the exact kind, stage, effect and text; otherwise what it returns or does.
- **Passes it along.** The signature it appears in (parameter, return, field), and who calls or reads it.
- **Formats it.** Any `Display`, `to_string`, `{}` or `{:?}` of the error or of a value holding it, and where that text ends up: a caller's message, a log line, a trace field, a test only.

## Table 2 · every text a caller can receive that comes from this error

One row per distinct text: the exact string (or its format with the variable parts named), the variant or variants that lead to it, the function that produces it, and the caller-visible field it lands in. Include texts that come from the error's own `Display` (for example `&error.to_string()` in `runtime_failure`) and from `load_error_reason` and `closed_restore_reason` in `provider_acp_session_loading.rs`: for those two functions give every arm.

## Table 3 · which variants can actually arrive, in a product build

For each of the 41 variants: can a value of it reach a controller or mixed product function in a build without `cfg(test)` and without the `test-support` feature? Answer from the paths in table 1 and from what the seam returns (`HarnessConnection::prepare_prompt` and the others in `external_provider_supervisor/harness_connection.rs`): "built here" with the place, "returned through the seam" with the method, "converted from a neutral failure" with the conversion, or "not reachable found" with what you searched. A variant that only a fixture builds is "not reachable found", with the fixture named.

## Table 4 · the tests that feed this error into the supervisor's functions

Every test in the controller's and mixed test files that builds a variant and passes it to one of the functions in table 1: file, test name, the variant, the function, and what it asserts (the kind, stage, effect or text). These are the tests that need a new way to say the same thing.

## Checks before you send

1. Table 1 has 208 rows, or you say exactly which uses you added or dropped and why.
2. Three texts from table 2, of your choice, found again by a plain text search of the workspace, with the count of places each appears.
3. For three variants you mark "not reachable found", name the search you ran.

## What you return

`tmp/2026-11-26-controller-move/failure-paths/failure-paths.md` with the four tables and the checks, and one message to the Lead with the path, the row counts, and how many of the 41 variants can arrive.
