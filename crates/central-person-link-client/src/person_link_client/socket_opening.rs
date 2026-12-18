//! Opening the person WebSocket: a Fleet access grant, a single-use CLI
//! credential minted with it, and the upgrade that credential authorizes.

use reqwest::StatusCode;
use router_clock::{ClockInstant, timeout_at};

use super::PersonLinkClient;
use crate::{
    PersonLinkError,
    fleet_access::{AccessDemand, fleet_access},
    fleet_credential::{CliMintAttempt, FleetAccessGrant},
    person_socket::{PersonSocket, upgrade},
};

impl PersonLinkClient {
    pub(super) async fn open_socket(
        &self,
        deadline: ClockInstant,
    ) -> Result<PersonSocket, PersonLinkError> {
        if self.clock.monotonic_now() >= deadline {
            return Err(PersonLinkError::Deadline);
        }
        let mut grant = self.fleet_access(deadline, AccessDemand::Usable).await?;
        let mut opened = self
            .mint_and_upgrade(&grant, deadline, CliMintAttempt::Initial)
            .await;
        if matches!(
            opened,
            Err(PersonLinkError::MintRefused(StatusCode::UNAUTHORIZED))
        ) {
            // Sign-in refused the saved access token before its expiry. Replace it
            // once; a second refusal is returned rather than looped.
            let replacement = self
                .fleet_access(
                    deadline,
                    AccessDemand::ReplacingRejected(grant.access_token()),
                )
                .await?;
            grant = replacement;
            opened = self
                .mint_and_upgrade(&grant, deadline, CliMintAttempt::Initial)
                .await;
        }
        match opened {
            Err(PersonLinkError::UpgradeRefused(StatusCode::SERVICE_UNAVAILABLE)) => {
                // A cold Central can lose standing after mint. A new mint asks Sign-in
                // to restore standing and returns a fresh single-use credential.
                if grant.has_expired(self.clock.as_ref()) {
                    grant = self.fleet_access(deadline, AccessDemand::Usable).await?;
                }
                self.mint_and_upgrade(&grant, deadline, CliMintAttempt::CentralUnavailable)
                    .await
            }
            result => result,
        }
    }

    /// Mint a fresh, machine-pinned gateway credential. A reported failure, including
    /// a 503 after Central claimed a token, never establishes a pre-send failure.
    pub async fn mint_tui_gateway_upgrade(
        &self,
        machine: &workspace_ids::MachineId,
        deadline: ClockInstant,
    ) -> Result<crate::GatewayUpgrade, PersonLinkError> {
        let clock = self.clock.as_ref();
        timeout_at(clock, deadline, async {
            let grant = self.fleet_access(deadline, AccessDemand::Usable).await?;
            let mint = |grant: FleetAccessGrant| async move {
                let result = grant
                    .mint_upgrade(
                        &self.http,
                        &self.target,
                        clock,
                        CliMintAttempt::Initial,
                        Some(machine),
                    )
                    .await;
                (grant, result)
            };
            let (grant, result) = mint(grant).await;
            let upgrade = match result {
                Err(PersonLinkError::MintRefused(StatusCode::UNAUTHORIZED)) => {
                    let fresh = self
                        .fleet_access(
                            deadline,
                            AccessDemand::ReplacingRejected(grant.access_token()),
                        )
                        .await?;
                    mint(fresh).await.1?
                }
                other => other?,
            };
            crate::GatewayUpgrade::validate(upgrade, &self.target, machine)
        })
        .await
        .map_err(|_| PersonLinkError::Deadline)?
    }

    async fn fleet_access(
        &self,
        deadline: ClockInstant,
        demand: AccessDemand<'_>,
    ) -> Result<FleetAccessGrant, PersonLinkError> {
        fleet_access(
            &self.http,
            &self.target,
            self.store.clone(),
            self.clock.as_ref(),
            deadline,
            demand,
        )
        .await
    }

    async fn mint_and_upgrade(
        &self,
        grant: &FleetAccessGrant,
        deadline: ClockInstant,
        attempt: CliMintAttempt,
    ) -> Result<PersonSocket, PersonLinkError> {
        let clock = self.clock.as_ref();
        if clock.monotonic_now() >= deadline {
            return Err(PersonLinkError::Deadline);
        }
        timeout_at(clock, deadline, async {
            let credential = grant
                .mint_cli_upgrade(&self.http, &self.target, clock, attempt)
                .await?;
            if clock.monotonic_now() >= deadline {
                return Err(PersonLinkError::Deadline);
            }
            upgrade(&self.http, credential).await
        })
        .await
        .map_err(|_| PersonLinkError::Deadline)?
    }
}
