use crate::{CursorAdapterError as Error, CursorProfileHome};
use router_clock::RuntimeClock;
use std::fmt;
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountProfile, AccountProfileId,
    CommercialCredentialDelivery as Delivery, CommercialLeaseOutcome, CredentialClass, DoorEpoch,
    LaunchMode, PersonId,
};
use zeroize::Zeroizing;

pub struct CursorLaunchEnvironment(Zeroizing<Vec<(String, String)>>);
impl fmt::Debug for CursorLaunchEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClearAndAllowlist([redacted])")
    }
}
impl CursorLaunchEnvironment {
    pub fn entries(&self) -> &[(String, String)] {
        &self.0
    }
    pub(crate) fn set_personal_key(&mut self, key: &str) -> Result<(), Error> {
        if key.trim().is_empty() || key.chars().any(char::is_control) {
            return Err(Error::InvalidDelivery);
        }
        self.0.push(("CURSOR_API_KEY".into(), key.into()));
        Ok(())
    }
    pub(crate) fn isolated(home: &CursorProfileHome) -> Result<Self, Error> {
        let mut entries = Zeroizing::new(vec![
            (
                "PATH".into(),
                "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin".into(),
            ),
            ("LANG".into(), "C".into()),
            ("LC_ALL".into(), "C".into()),
            ("NO_OPEN_BROWSER".into(), "1".into()),
        ]);
        for (name, path) in [
            ("HOME", home.root().to_owned()),
            ("XDG_CONFIG_HOME", home.xdg_config()),
            ("XDG_DATA_HOME", home.xdg_data()),
        ] {
            entries.push((
                name.to_owned(),
                path.into_os_string()
                    .into_string()
                    .map_err(|_| Error::UnsafeDirectory)?,
            ));
        }
        Ok(Self(entries))
    }

    fn apply_delivery(&mut self, delivery: Delivery) -> Result<(), Error> {
        let vars = match delivery {
            Delivery::GatewayBearerLease {
                endpoint_url,
                bearer_token,
                ..
            } => {
                let url = url::Url::parse(&endpoint_url).map_err(|_| Error::InvalidDelivery)?;
                if url.scheme() != "https"
                    || url.host_str().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.fragment().is_some()
                    || url.query().is_some()
                    || bearer_token.trim().is_empty()
                    || bearer_token.chars().any(char::is_control)
                {
                    return Err(Error::InvalidDelivery);
                }
                self.0.push(("CURSOR_API_ENDPOINT".into(), endpoint_url));
                self.0
                    .push(("CURSOR_API_KEY".into(), bearer_token.to_string()));
                return Ok(());
            }
            Delivery::DirectApiKeyLease { env_vars } => {
                if env_vars.len() != 1
                    || !env_vars
                        .iter()
                        .all(|(k, _)| matches!(k.as_str(), "CURSOR_API_KEY"))
                {
                    return Err(Error::InvalidDelivery);
                }
                env_vars
            }
            Delivery::ShortLivedCloudStsLease { env_vars, .. } => {
                if !env_vars.iter().all(|(k, _)| {
                    matches!(
                        k.as_str(),
                        "AWS_ACCESS_KEY_ID"
                            | "AWS_SECRET_ACCESS_KEY"
                            | "AWS_SESSION_TOKEN"
                            | "AWS_REGION"
                            | "AWS_DEFAULT_REGION"
                            | "CURSOR_API_KEY"
                    )
                }) {
                    return Err(Error::InvalidDelivery);
                }
                env_vars
            }
        };
        if vars.is_empty() {
            return Err(Error::InvalidDelivery);
        }
        for (key, value) in vars.iter() {
            if value.trim().is_empty()
                || value.chars().any(char::is_control)
                || self.0.iter().any(|(k, _)| k == key)
            {
                return Err(Error::InvalidDelivery);
            }
            self.0.push((key.clone(), value.clone()));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct CursorLaunchSpec {
    pub home: CursorProfileHome,
    pub arguments: Vec<String>,
    pub environment: CursorLaunchEnvironment,
    pub mode: LaunchMode,
    pub door_epoch: DoorEpoch,
    pub(crate) expires_at_ms: Option<i64>,
    pub(crate) session: Option<workspace_ids::SessionRef>,
}
impl CursorLaunchSpec {
    pub fn profile_id(&self) -> AccountProfileId {
        self.home.profile_id()
    }
    pub(crate) async fn prepare(
        home: CursorProfileHome,
        profile: &AccountProfile,
        requester: Option<&PersonId>,
        epoch: DoorEpoch,
        mode: LaunchMode,
        vault: &(impl AccountCredentialCustodyPort + Sync),
        clock: &dyn RuntimeClock,
    ) -> Result<Self, Error> {
        let mut environment = CursorLaunchEnvironment::isolated(&home)?;
        let expires_at_ms = match &profile.credential {
            CredentialClass::Personal { owner_person_id } => {
                if Some(owner_person_id) != requester {
                    return Err(Error::OutsideScope);
                }
                None
            }
            CredentialClass::OrgCommercial { .. } => {
                match vault
                    .acquire_commercial_lease(profile)
                    .await
                    .map_err(|_| Error::Unavailable)?
                {
                    CommercialLeaseOutcome::Active {
                        delivery,
                        expires_at_ms,
                        ..
                    } => {
                        check_expiry(clock.utc_now().timestamp_millis(), expires_at_ms)?;
                        environment.apply_delivery(delivery)?;
                        Some(expires_at_ms)
                    }
                    CommercialLeaseOutcome::HeldVaultSeamUnavailable => {
                        return Err(Error::VaultSeamUnavailable);
                    }
                    CommercialLeaseOutcome::Renewing { .. }
                    | CommercialLeaseOutcome::AwaitingApproval { .. }
                    | CommercialLeaseOutcome::Refused { .. } => return Err(Error::Unavailable),
                }
            }
        };
        let arguments = vec![
            "--plugin-dir".into(),
            home.plugin_dir()
                .into_os_string()
                .into_string()
                .map_err(|_| Error::UnsafeDirectory)?,
        ];
        Ok(Self {
            home,
            arguments,
            environment,
            mode,
            door_epoch: epoch,
            expires_at_ms,
            session: None,
        })
    }
}
pub(crate) fn check_expiry(now: i64, expires: i64) -> Result<(), Error> {
    if now >= expires {
        Err(Error::LeaseExpired)
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "launch_spec_test.rs"]
mod tests;
