use super::test_fixtures::{MANAGER, QUINN, W, World, at, person, workspace};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, McpPersonOp, McpPersonRefusal, McpPersonReply,
};
use central_storage::StoreFailure;
use fleet_identity_protocol::UnixSeconds;
use fleet_signin::mcp_connect_grant_token::VerifiedMcpConnectGrant;
use fleet_workspace_access::ActorIdentityPlan;
use workspace_model::mcp_control_plane::McpConnectorId;

const OP: &str = "019f0000-0000-7000-8000-00000000ca01";
const OTHER_OP: &str = "019f0000-0000-7000-8000-00000000ca02";
const JTI: &str = "019f0000-0000-7000-8000-00000000ca03";
const INVALID: McpPersonReply = McpPersonReply::Refused {
    reason: McpPersonRefusal::InvalidConnectGrant,
};

fn request(connector: &McpConnectorId, operation: &str) -> McpPersonOp {
    McpPersonOp::StartAccountConnect {
        operation_id: operation.parse().unwrap(),
        connector_id: connector.clone(),
        ownership: AccountOwnership::OrgShared {},
        reconnect_account_id: None,
        connect_grant_token: "synthetic-grant".into(),
    }
}

async fn start(
    world: &World,
    connector: &McpConnectorId,
    operation: &str,
    scope: Option<&str>,
    elapsed_ms: i64,
) -> Result<McpPersonReply, StoreFailure> {
    let proof = VerifiedMcpConnectGrant::for_test(
        JTI.parse().unwrap(),
        person(QUINN),
        world.organization.clone(),
        scope.map(workspace),
        UnixSeconds(at(0).timestamp() + 60),
    );
    let actor = ActorIdentityPlan {
        actor: "019f0000-0000-7000-8000-0000000ac701".parse().unwrap(),
        statements: Vec::new(),
    };
    world
        .plane()
        .execute_person_write(
            &person(QUINN),
            MANAGER,
            request(connector, operation),
            actor,
            at(elapsed_ms),
            Some(Ok(proof)),
        )
        .await
}

async fn assert_counts(world: &World, n: i64) {
    for sql in [
        "SELECT count(*) FROM mcp_connect_grant_redemptions",
        "SELECT count(*) FROM mcp_connected_accounts",
        "SELECT count(*) FROM runtime_request_log",
    ] {
        assert_eq!(world.store.count(sql).await, n, "{sql}");
    }
}

#[tokio::test]
async fn connect_grant_is_required_even_for_direct_dispatch() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let operation = request(&connector, OP);
    let mut wire = serde_json::to_value(&operation).unwrap();
    assert_eq!(
        wire.as_object_mut()
            .unwrap()
            .remove("connectGrantToken")
            .unwrap(),
        "synthetic-grant"
    );
    assert!(serde_json::from_value::<McpPersonOp>(wire).is_err());
    assert_eq!(
        world
            .plane()
            .execute_person_op(&person(QUINN), MANAGER, operation, at(0))
            .await
            .unwrap(),
        INVALID
    );
    assert_counts(&world, 0).await;
}

#[tokio::test]
async fn connect_grant_scope_and_in_turn_expiry_precede_redemption() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    assert_eq!(
        start(&world, &connector, OP, Some(W), 0).await.unwrap(),
        INVALID
    );
    assert_eq!(
        start(&world, &connector, OP, None, 60_000).await.unwrap(),
        INVALID
    );
    assert_counts(&world, 0).await;
    assert!(matches!(
        start(&world, &connector, OP, None, 59_999).await.unwrap(),
        McpPersonReply::CeremonyPrepared { .. }
    ));
    assert_counts(&world, 1).await;
}

#[tokio::test]
async fn connect_grant_rollback_lost_answer_and_new_operation_replay() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    world.store.fail_next_before_commit();
    assert_eq!(
        start(&world, &connector, OP, None, 0).await,
        Err(StoreFailure::Unavailable)
    );
    assert_counts(&world, 0).await;
    world.store.lose_next_answer_after_commit();
    assert_eq!(
        start(&world, &connector, OP, None, 1).await,
        Err(StoreFailure::AnswerLost)
    );
    assert_counts(&world, 1).await;
    assert_eq!(
        start(&world, &connector, OTHER_OP, None, 2).await.unwrap(),
        INVALID
    );
    let McpPersonReply::CeremonyPrepared { ceremony } =
        start(&world, &connector, OP, None, 60_000).await.unwrap()
    else {
        panic!("lost answer not recovered")
    };
    assert_eq!(
        world
            .store
            .text("SELECT ceremony_id FROM mcp_connect_grant_redemptions")
            .await,
        ceremony.ceremony_id.to_string()
    );
    assert_eq!(
        world
            .store
            .text("SELECT pending_ceremony_id FROM mcp_connected_accounts")
            .await,
        ceremony.ceremony_id.to_string()
    );
    assert_counts(&world, 1).await;
}

#[tokio::test]
async fn connect_grant_racing_redemption_rolls_back_the_loser() {
    let world = World::new().await;
    let connector = world.org_connector().await;
    let loser = Box::pin(
        world
            .store
            .interleaved(start(&world, &connector, OP, None, 1), async {
                assert!(matches!(
                    start(&world, &connector, OTHER_OP, None, 2).await.unwrap(),
                    McpPersonReply::CeremonyPrepared { .. }
                ));
            }),
    )
    .await
    .unwrap();
    assert_eq!(loser, INVALID);
    assert_eq!(
        world
            .store
            .text("SELECT operation_id FROM mcp_connect_grant_redemptions")
            .await,
        OTHER_OP
    );
    assert_counts(&world, 1).await;
}
