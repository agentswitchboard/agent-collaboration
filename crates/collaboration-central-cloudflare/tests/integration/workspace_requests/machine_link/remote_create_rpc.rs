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
