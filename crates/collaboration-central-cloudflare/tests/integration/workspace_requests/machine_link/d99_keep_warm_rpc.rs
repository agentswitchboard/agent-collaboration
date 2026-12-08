#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use collaboration_central_conformance::{
    ConformanceResult as Result, d99_keep_warm_amendment_scenarios::*,
    d99_keep_warm_rpc_scenarios::*,
};

#[tokio::test]
async fn workerd_keep_warm_precedence_and_clear_reversion() -> Result<()> {
    super::run(async |fixture| keep_warm_precedence_and_clear_reversion(fixture).await).await
}

#[tokio::test]
async fn workerd_keep_warm_list_pagination_and_validation() -> Result<()> {
    super::run(async |fixture| keep_warm_list_pagination_and_validation(fixture).await).await
}

#[tokio::test]
async fn workerd_keep_warm_cross_organization_scope_is_refused() -> Result<()> {
    super::run(async |fixture| keep_warm_cross_organization_scope_is_refused(fixture).await).await
}

#[tokio::test]
async fn workerd_keep_warm_antigravity_default_and_cursor_model_override() -> Result<()> {
    super::run(async |fixture| {
        keep_warm_antigravity_default_and_cursor_model_override(fixture).await
    })
    .await
}

#[tokio::test]
async fn workerd_keep_warm_model_toggle_matches_the_runtime_lookup() -> Result<()> {
    super::run(async |fixture| keep_warm_model_toggle_matches_the_runtime_lookup(fixture).await)
        .await
}

#[tokio::test]
async fn workerd_keep_warm_session_toggle_is_capped_by_owner_disable() -> Result<()> {
    super::run(async |fixture| keep_warm_session_toggle_is_capped_by_owner_disable(fixture).await)
        .await
}
