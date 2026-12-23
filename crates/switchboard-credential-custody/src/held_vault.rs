use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountProfile, AdapterPortError, CommercialLeaseOutcome,
    CredentialClass,
};

pub struct HeldVaultCustodyPort;

impl AccountCredentialCustodyPort for HeldVaultCustodyPort {
    async fn acquire_commercial_lease(
        &self,
        profile: &AccountProfile,
    ) -> Result<CommercialLeaseOutcome, AdapterPortError> {
        Ok(match profile.credential {
            CredentialClass::OrgCommercial { .. } => {
                CommercialLeaseOutcome::HeldVaultSeamUnavailable
            }
            CredentialClass::Personal { .. } => CommercialLeaseOutcome::Refused {
                reason: "personal profile does not acquire a commercial vault lease".to_owned(),
            },
        })
    }
}
