#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use collaboration_central_conformance::{ConformanceResult as Result, remote_create_scenarios::*};

#[tokio::test]
async fn tokio_remote_create_grant_roundtrip_replay_and_endpoint_parity() -> Result<()> {
    super::run(async |fixture| {
        remote_create_grant_roundtrip_replay_and_endpoint_parity(fixture).await
    })
    .await
}

#[tokio::test]
async fn tokio_remote_session_operations_on_one_link() -> Result<()> {
    let fixture = collaboration_central_tokio::test_support::start_session_link_fixture(
        crate::workspace_link::fixture::signed_clock()?,
    )
    .await?;
    let observed = async {
        let mut socket = crate::workspace_link::typed_calls::connect(&fixture).await?;
        remote_session_operations_on_one_link(
            &mut socket,
            &fixture.organization_id,
            crate::workspace_link::fixture::INSTALLATION.parse()?,
            async |_| Ok(Some(fixture.mint_machine_token().await?)),
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}
