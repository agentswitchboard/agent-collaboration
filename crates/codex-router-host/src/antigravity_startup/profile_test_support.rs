//! Managed profile enrollment and CLI responses for isolated Host fixtures.
use super::ExternalProviderLaunchBinding;
pub(super) struct EnrolledFixture(pub(super) String);
impl acp_provider_adapters::antigravity_profile_adapter::AntigravityCliPort for EnrolledFixture {
    fn status<'a>(
        &'a self,
        _: &'a std::path::Path,
    ) -> acp_provider_adapters::antigravity_profile_adapter::Probe<'a, Option<String>> {
        Box::pin(async move { Ok(Some(self.0.clone())) })
    }
    fn usage<'a>(
        &'a self,
        _: &'a std::path::Path,
    ) -> acp_provider_adapters::antigravity_profile_adapter::Probe<
        'a,
        acp_provider_adapters::antigravity_profile_adapter::Usage,
    > {
        Box::pin(async {
            Ok(acp_provider_adapters::antigravity_profile_adapter::Usage {
                gemini: None,
                third_party: None,
            })
        })
    }
}

impl ExternalProviderLaunchBinding {
    pub async fn register_fixture_profile(
        &mut self,
        root: &std::path::Path,
        id: uuid::Uuid,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use codex_router_state::antigravity_accounts::{
            AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome,
            EnrolledPrincipal,
        };
        let store = codex_router_state::sqlite::AsyncSqliteStateStore::open(
            &codex_router_state::provider_proxy_database_path(root),
        )
        .await?;
        let profile = root.join("fixture-profile");
        codex_router_antigravity_pool::profile_lock::private_directory(&profile)?;
        let identity = "fixture";
        let instant = chrono::DateTime::from_timestamp(100, 0).ok_or("invalid fixture time")?;
        store
            .register_antigravity_account(
                AntigravityAccountId::try_from(id)?,
                &AntigravityAccountLabel::parse("fixture")?,
                &AntigravityProfileHome::parse(&profile)?,
                &EnrolledPrincipal::from_status(identity)?,
                instant,
            )
            .await?;
        store.close().await?;
        self.antigravity_root = Some(root.to_path_buf());
        self.fixture_principal = Some(identity.into());
        Ok(())
    }
}
