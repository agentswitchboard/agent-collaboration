#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use collaboration_central_conformance::{ConformanceResult as Result, remote_create_scenarios::*};

#[tokio::test]
async fn workerd_remote_create_grant_roundtrip_replay_and_endpoint_parity() -> Result<()> {
    super::run(async |fixture| {
        remote_create_grant_roundtrip_replay_and_endpoint_parity(fixture).await
    })
    .await
}

#[tokio::test]
async fn workerd_remote_session_operations_on_one_link() -> Result<()> {
    use super::super::fixture::{ConnectedLink, Fixture, MACHINE_ID};
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        remote_session_operations_on_one_link(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            async |socket| {
                interrupt_control_on_another_link(&fixture, socket).await?;
                Ok(None)
            },
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}
