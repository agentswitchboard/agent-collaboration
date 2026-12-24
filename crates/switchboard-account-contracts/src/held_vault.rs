use crate::{
    AccountCredentialCustodyPort, AccountProfile, CommercialLeaseFuture, CommercialLeaseOutcome,
    CredentialClass,
};

pub struct HeldVaultCustodyPort;

impl AccountCredentialCustodyPort for HeldVaultCustodyPort {
    fn acquire_commercial_lease<'a>(
        &'a self,
        profile: &'a AccountProfile,
    ) -> CommercialLeaseFuture<'a> {
        Box::pin(async move {
            Ok(match profile.credential {
                CredentialClass::OrgCommercial { .. } => {
                    CommercialLeaseOutcome::HeldVaultSeamUnavailable
                }
                CredentialClass::Personal { .. } => CommercialLeaseOutcome::Refused {
                    reason: "personal profile does not acquire a commercial vault lease".to_owned(),
                },
            })
        })
    }
}
