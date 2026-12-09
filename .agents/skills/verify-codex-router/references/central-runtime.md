# Central runtime

For central-storage-reset D1, use [D1 central mail](d1-central-mail.md). Its three-Router/two-project topology and Push controls are not supplied by this page.

Fleet owns sessions, admission, lease state and mail outbox custody; Copy owns project storage. Legacy test/selector names and logical envelope facets may retain `registry`, but there is no separate object or store for that role.

## Current source routes

These entries are available in source, not newly observed. Match the claim to a registered case, report the exact selection and nonzero counts, and keep owning readback and lifecycle obligations open unless the case actually reaches them.

| Claim at the current boundary | Case and existing entry |
| --- | --- |
| Tokio storage batch guards and alarm selection | The `integration` target with `test-support` registers [`central_object_batches`](../../../../crates/collaboration-central-tokio/tests/integration/central_object_batches.rs). Its cases include rollback on a later guard failure and the batch's `SetFromQuery` alarm update/clear. Use the documented `cargo nextest run --profile ci -p collaboration-central-tokio --features test-support` entry in the [Tokio test runbook](../../../../crates/collaboration-central-tokio/tests/README.md). This is not the retired process-reopen or Fleet mail suite. |
| workerd storage batch guards, alarm selection and integer edges | [`workerd-central-storage.test.ts`](../../../../verification/targets/workerd-central-storage.test.ts) drives the corresponding storage boundary in a Durable Object, including rollback, alarm update/clear and exact safe integers. The Worker bundle job in [CI](../../../../.github/workflows/ci.yml) builds the test bundles before `pnpm --dir verification run test:workerd`. |
| Compiled Worker link hibernation | The `collaboration-central-cloudflare` `integration` target with `test-support` registers the single and batch cases under [`workspace_requests::machine_link`](../../../../crates/collaboration-central-cloudflare/tests/integration/workspace_requests/machine_link.rs). The [local Worker test runbook](../../../../crates/collaboration-central-cloudflare/tests/README.md) gives `cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration` after bundle setup; CI archives this same target. Use the declared [C2 entries](durable-object-hibernation.md#compiled-centralobject-c2-entries) for the exact semantic receipts. This is not natural-idle, hosted or general one-core proof. |

Worker-specific coverage obligations from the retired runs are kept in [local Worker conformance obligations](central-runtime-workerd.md).

## Retired wrapper

The one-core Central wrapper retired in 0.1.102, and C1 removed `collaboration-central-tokio`'s `conformance` feature, its `e2e` target and its workerd examples. Its flags (`--source-archive`, `--purpose`, `--test-target`, `--test-name`, `--workerd-mode`), the former `collaboration-service` cost/count, directory-refusal and registration targets, the old Fleet mail module selections and the former Host `board_composition` component cases have no current entry. Do not reconstruct them from history. Report any obligation without a current route as unavailable; neither a current component pass nor a different mail test replaces it.

The two-Mac `verification/run.ts` harness is unavailable until deliverable C; ordinary invocation refuses with exit 2 before declaration access or setup.

## Open obligations from the retired runs

The adopted oracle is the one-core Program Design §13 and the board Verification Design OB6, OB8, OB9 and §5c–§5d at the commissioning design revision; the commission supplies those artifacts when they are absent from this checkout. Take expectations from those sources, not test output. The retired runs covered only their selected scenarios; the rows below remain open until a current route reaches them.

| Adopted outcome | Remaining obligation |
| --- | --- |
| Commit and rollback | G18 panic rollback and store usability are not established by the retired hook |
| Exact scalar transport | NULL, text/blob, wide rowid, other boundaries and corrupt stored-value refusal |
| Bootstrap and admission | Normal routing/admission, Copy apply and Fleet Push/recipient inbox custody |
| Access and status behavior | Hosted Access and complete status/body parity; local crypto does not establish them |
| Clock, rollback, lost answer and dispatch hold | Physical eviction, real IO failure and blocking fsync |
| Session and holder replacements | Eviction/hibernation and hosted parity |
| Caller refusal | DAG/caller-refusal replacements; selected session/carryover modes do not substitute |
| Sender delivery controls | Payload release and Delivered publication from Worker senders, Typed Submitter, D1 expiry and Router/model delivery |
| Worker HTTP upload completion | Hosted or worker-release proof, chunked uploads, abort behavior and memory peak |
| Creation and registration | Positive imported Claim, physical server/writer recovery, Router startup and full legacy-row equivalence |
| Configured delivery relay | Missing/invalid deployment bindings, Router delivery-call closure and mismatch refusal, peer refresh and physical restart |
| Fleet notice production | Worker faults/reopen, real Fleet archive projections, physical/automatic server restart and full rows 27–28 equivalence |
| Owner Copy operations | Full Worker diagnostic/recovery/populated-page parity and row 16 equivalence |
| Owner Fleet and retirement | D1b HTTP import, new process restart, live sign-in/whole CLI path and broader readiness |
| One core, one owner | Per-target graphs, visibility, lint inheritance, checked-SQL freshness and compiler gate (OB8); no behavioral journey substitutes |

Check each offered test for the wrong behavior its assertion must reject, at the real boundary it claims. A callback error rejected before any write cannot prove rollback after a write. A restart that explicitly calls all alarms cannot prove automatic wake recovery. Bring such gaps to the Implementer.

## Evidence and cleanup

Return the source identity, exact command and selection, exits and nonzero pass/fail/ignored counts for each current route. Missing or zero-test execution is never green; a build failure is setup evidence, not a product scenario failure. Build only in the worktree's normal `target/`, keep receipts and logs outside it, and do not open a live store file externally: use owning APIs or settle, stop, then reopen. Return each outcome as supported, unsupported or unknown with its route.
