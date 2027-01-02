# ACP provider adapter tests

The Unix integration module `chat_migration` checks staged SQLite backup, repeated chat moves, historical links, rollback and preflight refusals in temporary managed homes.

`topology_a_merge` checks the shared-profile merge on real temporary trees, including WAL recovery, history, private files, permissions, relocated skills, active holders and collision refusals.

`integration/main.rs` exercises the session profile metadata codec through the edge checker on valid and rejected session results. The Host integration module `acp_owner_fixture::permission_mode_admission` drives the auto permission-mode plan through the real ACP runtime and controller. Unit tests remain beside their
implementation.

Run `cargo nextest run --locked -p acp-provider-adapters`.
