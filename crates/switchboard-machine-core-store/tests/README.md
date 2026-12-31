# Machine core store tests

Unit tests live beside the store modules. They exercise new database creation
and reopen and machine identity persistence, concurrent initialization and
rejection of damaged identity rows through real SQLite connections in temporary
directories.

Inbox tests exercise durable receipt decisions and handoff state through
SQLite, including an insert failure, generated duplicate and reconnect
sequences, retention, and rejection of corrupt rows.

The unseen-messages upgrade fills a store with the migrations 0.1.255 shipped and a
message in every handover state, upgrades it, and reads the inbox: messages no notice
reached in time are read again, a refused one stays hidden, and no row changes.

The outbox tests exercise queued and claimed writes, caller-scoped views,
replay, deadlines, and terminal rows through SQLite. The storage contract
cases run against the production adapter. The Hegel model checks status,
waiting order, pending and outgoing views, and terminal payload removal.

The integration target starts two independent identity loaders against one
fresh root, releases both through process pipes, and verifies that both
returned the UUIDv7 read from the reopened database.

The workspace defaults integration case migrates an empty database, verifies Mac and folder scopes, rejects a failed update, reopens the store, and checks damaged rows.

Pending session admission integration tests exercise rollback when replacing an
approval, durability across reopen, both deletion keys, expiry, and rejection
of invalid writes and damaged rows. Generated histories compare the store
with a model of the pending work visible after each operation.

The damaged-row integration cases reopen populated stores and check isolation of wrong SQLite storage classes and invalid domain data.
