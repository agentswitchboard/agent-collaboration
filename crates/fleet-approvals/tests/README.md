# Fleet approvals tests

The integration aggregate runs fixed histories and a separately written model for requests, authority, and holder delivery. The sibling unit test checks row successors and typed refusals against the declared edge table.

The store cases call the public applying service with the shipped statements on SQLite. They reopen the database, check route derivation and replay, inject transaction failures, and measure indexed deadline lookup and retirement at capacity. The sibling SQLx witness checks the owner deadline reference query against the migrated schema.

The same service and migrations run on Workerd in `verification/targets/workerd-approval-store.test.ts`. The test-only authority facts stand in for the separate machine-login and session owners.

The store review cases exercise commit and recipient binding, hidden corruption, deadline observations through replay or reoffer, and Owed recovery. Workerd reopens its persistent directory after each injected rollback before comparing the unchanged snapshot.

`approval_crash_cuts` kills the process that owns the store file with OS `SIGKILL`, for raise, decide, deadline, stop marker, erasure and run retirement. The test re-executes itself as a child selected from `module_path!`. The child attaches to the parent's store and applies the family's command through the applying service. It holds either inside the open `BEGIN IMMEDIATE` with every write applied, or after `COMMIT` with the reply withheld. The first read after the kill is a separate `sqlite3 .dump` under `PRAGMA query_only = ON`, taken before any retry. Before commit it must equal the same store's pre-image byte for byte. After commit it must equal an uncut byte copy that applied the same command, where only the engine-minted due entry key is masked and checked as UUIDv7. A retry must then reach that image with the control's write count (or zero after commit), and a replay must write nothing. These cuts complement the injected rollbacks above; they do not replace them.

The `guard_witness_sql_*` modules are the guard map's single-term SQL read witnesses. Each seeds rows straight into a migrated database through `guard_witness_sql_seed` and runs one shipped query file alone, beside a row that differs only in what one WHERE term checks, so removing that term changes what the query reads.
The `guard_witness_sql_request_writes` and `guard_witness_sql_run_writes` modules do the same for the approval writes: the row a write names differs from its plan in one compared column, or belongs to another organization, and the write must change no row.
