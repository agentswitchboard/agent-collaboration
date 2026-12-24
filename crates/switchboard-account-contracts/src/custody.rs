use crate::LeaseId;
use zeroize::Zeroizing;

/// The caller invokes this hook with the lease it needs renewed.
pub trait LeaseRenewalHook: Send + Sync {
    fn renew(&self, lease_id: LeaseId) -> CommercialLeaseOutcome;
}

// Deliberately no Debug or Serialize on deliveries or their containing outcomes.
pub enum CommercialCredentialDelivery {
    GatewayBearerLease {
        endpoint_url: String,
        bearer_token: Zeroizing<String>,
        renewal_hook: Box<dyn LeaseRenewalHook>,
    },
    ShortLivedCloudStsLease {
        env_vars: Zeroizing<Vec<(String, String)>>,
        renewal_hook: Box<dyn LeaseRenewalHook>,
    },
    DirectApiKeyLease {
        env_vars: Zeroizing<Vec<(String, String)>>,
    },
}

pub enum CommercialLeaseOutcome {
    Active {
        lease_id: LeaseId,
        delivery: CommercialCredentialDelivery,
        expires_at_ms: i64,
    },
    Renewing {
        lease_id: LeaseId,
    },
    AwaitingApproval {
        approval_request_id: workspace_ids::ApprovalRequestId,
    },
    HeldVaultSeamUnavailable,
    Refused {
        reason: String,
    },
}
