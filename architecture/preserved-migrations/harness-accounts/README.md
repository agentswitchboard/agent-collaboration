# Preserved harness account migrations

These three SQL files are verbatim copies of the migrations shipped in
`v0.1.279` (Git tree `bccb817fdaf1c6b0669c29f7d951866ec57de025`).
Step 3 must retain the original versions and bytes so that SQLx can verify
existing `_sqlx_migrations` checksums. Add future changes as new migrations.
