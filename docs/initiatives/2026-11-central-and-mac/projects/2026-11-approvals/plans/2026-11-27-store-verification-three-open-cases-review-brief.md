# Review brief · three open cases of the store's verification (pull request 469)

From the Lead, 27 November 2026, 13:31 EST. You review as a Checker; you did not build this. Read-only on the branch; your own worktree's normal `target` for any run; **never a new cargo build folder and never a clone with its own target**; `CC=/usr/bin/clang CXX=/usr/bin/clang++`.

- **What was asked:** `2026-11-27-store-verification-three-open-cases-brief.md`, beside this file. Cases 6, 8 and 9 of check V3 (`../design.ts`, line 444).
- **What was built:** branch `test/approval-store-open-verification-cases` at `0c24f226ca34e9cd26d3500d84b14ef178dc0695` on `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`; draft pull request 469; ten files, tests and the Workerd witness's `corrupt` command only. The builder's receipts: `tmp/2026-11-27-approval-store-open-verification-cases/receipts.md` in its worktree.
- **What I read myself:** the whole diff. I saw nothing wrong; that is not a review.

## Answer these

1. **Does each new test prove its case as V3 words it, on both hosts?** For each of the three, quote the case and say what the test observes and what it does not. In particular case 8: the two hosts lose the tick differently (Tokio clears the physical alarm and re-arms on the next Welcome; Workerd leaves the platform alarm undispatched and dispatches it at the next mark). Is each an honest "the cleanup due at that mark did not run", and is the recovery the product's own?
2. **Would each new assertion fail on a wrong product?** The builder reports five wrong builds. Repeat two of your choice yourself (scratch copy, restore, `git diff` clean) and say what you saw.
3. **Consumers of every changed file.** For each of the ten files, who else includes, imports or runs it (the Workerd witness's command enum and any schema or exhaustive match over it; the shared scenario modules; `assert_corrupt_read`'s callers). Say which you checked. The shared `approval_store_snapshot.sql` must be untouched; confirm.
4. **Nothing weakened.** `assert_corrupt_read` gained a parameter: are the existing callers' assertions exactly what they were? Is any existing test or scenario leg changed?
5. **Rules:** no source-scan test, no wall-clock dependence (the Tokio case jumps the injected clock: is anything waiting on real time?), no new seam in product code beyond the three `corrupt` values, files under 1,000 lines.
6. Run: `cargo nextest run -p fleet-approvals`; the two new link tests on each host by name. Counts and exit codes.

One message: READY or NOT READY, every finding with file and line, and **what you did not check**. Add a line confirming it shows as delivered.
