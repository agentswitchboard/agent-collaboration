# Wake tests

Colocated tests cover the reducer, state-only finisher and due-list SQL. The existing native and Worker host integration suites retain the transaction, replay, timer firing and registered discard journeys.

The S4a wake tests run the wake service against the real migrated Central SQLite schema: every operation, operation-receipt replay and conflict, caller authority, delivery reconcile and discard from stored evidence, first-fire observation, and strict decoding of corrupt stored rows. Hegel properties cover receipt replay against conflict and ascending UUIDv7 keyset pages over drawn wake and delivery sets.
