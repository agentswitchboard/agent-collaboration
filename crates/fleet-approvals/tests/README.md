# Fleet approvals tests

The integration aggregate runs fixed histories and a separately written model for requests, authority, and holder delivery. The sibling unit test checks row successors and typed refusals against the declared edge table.

The store cases call the public applying service with the shipped statements on SQLite. They reopen the database, check route derivation and replay, inject transaction failures, and measure indexed deadline lookup and retirement at capacity. The sibling SQLx witness checks the owner deadline reference query against the migrated schema.

The same service and migrations run on Workerd in `verification/targets/workerd-approval-store.test.ts`. The test-only authority facts stand in for the separate machine-login and session owners.

The store review cases exercise commit and recipient binding, hidden corruption, deadline observations through replay or reoffer, and Owed recovery. Workerd reopens its persistent directory after each injected rollback before comparing the unchanged snapshot.

The `guard_witness_sql_*` modules are the guard map's single-term SQL read witnesses. Each seeds rows straight into a migrated database through `guard_witness_sql_seed` and runs one shipped query file alone, beside a row that differs only in what one WHERE term checks, so removing that term changes what the query reads.
The `guard_witness_sql_request_writes` and `guard_witness_sql_run_writes` modules do the same for the approval writes: the row a write names differs from its plan in one compared column, or belongs to another organization, and the write must change no row.
