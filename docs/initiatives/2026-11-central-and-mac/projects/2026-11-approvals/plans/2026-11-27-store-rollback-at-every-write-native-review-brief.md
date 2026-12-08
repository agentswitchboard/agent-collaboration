# Review brief · a failure at every write, native store (pull request 470)

From the Lead, 27 November 2026, 13:38 EST. You review as a Checker; you did not build this. Read-only on the branch; your own worktree's normal `target` for any run; **never a new cargo build folder and never a clone with its own target**; `CC=/usr/bin/clang CXX=/usr/bin/clang++`.

- **What was asked:** `2026-11-27-store-rollback-at-every-write-native-brief.md`, beside this file, with one ruling during the build (change 44 and any change whose production entry is above the crate are held out). V3 case 4 (`../design.ts`, line 444).
- **What was built:** branch `test/approval-store-rollback-at-every-write` at `49fc80ed13cad6f90f29b3a640ab9aad11339faa` on `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`; draft pull request 470; 14 files, all under `crates/fleet-approvals/tests`. The builder's hand-back, with its table of 25 changes: `../evidence/2026-11-27-rollback-at-every-write-native-handback.md`. Its receipts are in its worktree, named there.
- **What I read myself:** the changes to the existing files (`approval_store_atomicity.rs`, `approval_store_cases.rs`, `main.rs`, `native_approval_store.rs`, `native_approval_store_commit.rs`, `approval_retention_boundary.rs`) and the two new fixture files. **I did not read the five new test files or `native_session_approval_fixture.rs`.** That is yours.

## Answer these

1. **Each of the 27 cases against its change in the guard map** (`../evidence/2026-11-27-central-approval-guard-map.md`, the "Changes" table): does the test arrange exactly that change, call the entry production uses for it (or say truthfully why not), and cut every write of it? The hand-back says where a write is "upstream" of the store entry (the applying-time floor, the first-time actor rows, the engine's attempt accounting): for each such claim, is it true in the code, and is anything else left uncut that it does not say?
2. **The shared fixture changed** (`commit_on_loan`, `apply_on_loan`, the commit owner now generic, `read_native_statement` extracted, a sampled time on the transaction). Is every existing test's behaviour the same? One thing I noticed: before, `store.finish_effects()` ran whatever the command returned; now it runs only on success. Does any existing test depend on that?
3. **The helper now also asserts the write prefix** of each interrupted run and prints the write set. Sound? Any test where the successful run legitimately makes different writes than an interrupted one?
4. **The native snapshot** now reads nine tables through `native_approval_store_snapshot.sql`. Is anything a covered change writes still not read by either snapshot statement? Confirm the shared `approval_store_snapshot.sql` is byte-identical to main and name who includes each fixture file.
5. **Would the cases fail on a wrong product?** The builder shows three. Repeat one and make one of your own choosing in a different group (scratch copy, restore, `git diff` clean).
6. **Rules:** tests only; no source-scan test; no wall-clock dependence; no seam in product code; files under 1,000 lines.
7. Run `cargo nextest run -p fleet-approvals`: counts and exit code.

One message: READY or NOT READY, every finding with file and line, and **what you did not check**. Add a line confirming it shows as delivered.
