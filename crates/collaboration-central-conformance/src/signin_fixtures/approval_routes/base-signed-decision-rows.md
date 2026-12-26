# Stored rows from a signed person decision

Captured at `c253c97b4b9d41c26feb6b320eb474e940bddb1b` by the Tokio Central integration test `organization_signin::person_approval_routes::socket_replays_the_exact_signed_answer_after_permission_loss`. It seeded one waiting approval and made the first Decide over the private Unix listener. Before the authorization floor changed, a test-only readback observed the same approval ended and one operation-log entry, up from zero. The actor, person mapping and people destination were read in the same fixture. The test then recovered the same answer over the socket with the grant removed.

The row readback was the only harness change. Its private receipt is `tmp/2026-11-25-people-piece-2/base-capture-only.patch` (SHA-256 `70dde8b87d8fb9472f680eb2324d3b17aacd8468c810518a39a6a9171b5c539b`). The production writer was unchanged. Cargo nextest, through the repository signing runner, reported 1 passed, 0 failed, 621 skipped, exit 0. The fixture uses synthetic identities and a controlled clock.

Original `base-signed-decision-rows.json` SHA-256 `3354298b740d814c416b60cd40e5c245b331a834ef5f5baf447041be1c6fa6e1`. Nested JSON strings preserve the SQLite TEXT representation.

PQ2-DEL-07 recomputes the Raise contents digest (including its copy in the ending) and Decide intent digest over the same canonical inputs. The fixture now describes the SHA-512 writer. Its SHA-512 is `0fd822c86dad73578a30a5a32264c4f8b21ff5845ee740e7086f84d380e192dfef532f0688c41e4717280aac0c9d41a74f548aa5be20e9d6f89d3a91ea2004e9`.
