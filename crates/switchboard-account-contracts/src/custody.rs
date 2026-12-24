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

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Switchboard refused an invalid commercial credential delivery")]
pub struct InvalidCommercialDelivery;

/// Applies shared restrictions before each adapter checks its own credential allowlist.
pub fn validate_commercial_lease_delivery(
    delivery: &CommercialCredentialDelivery,
) -> Result<(), InvalidCommercialDelivery> {
    validate_delivery(delivery, None)
}

/// Switchboard reserves API key names and the Bedrock STS selector for their owning harness.
/// Other launch settings in the same namespace remain protected.
pub fn validate_commercial_lease_for_harness(
    delivery: &CommercialCredentialDelivery,
    harness: crate::AccountHarnessKind,
) -> Result<(), InvalidCommercialDelivery> {
    validate_delivery(delivery, Some(harness))
}

fn validate_delivery(
    delivery: &CommercialCredentialDelivery,
    harness: Option<crate::AccountHarnessKind>,
) -> Result<(), InvalidCommercialDelivery> {
    let valid = match delivery {
        CommercialCredentialDelivery::GatewayBearerLease {
            endpoint_url,
            bearer_token,
            ..
        } => {
            valid_gateway(endpoint_url)
                && !bearer_token.trim().is_empty()
                && !bearer_token.chars().any(char::is_control)
        }
        CommercialCredentialDelivery::ShortLivedCloudStsLease { env_vars, .. }
        | CommercialCredentialDelivery::DirectApiKeyLease { env_vars } => {
            let mut names = std::collections::BTreeSet::new();
            !env_vars.is_empty()
                && env_vars.iter().all(|(name, value)| {
                    let own_key = matches!(
                        (harness, name.as_str()),
                        (Some(crate::AccountHarnessKind::Cursor), "CURSOR_API_KEY")
                            | (Some(crate::AccountHarnessKind::GrokBuild), "GROK_API_KEY")
                    );
                    let bedrock_sts = harness == Some(crate::AccountHarnessKind::Claude)
                        && matches!(
                            delivery,
                            CommercialCredentialDelivery::ShortLivedCloudStsLease { .. }
                        )
                        && name == "CLAUDE_CODE_USE_BEDROCK"
                        && value == "1"
                        && env_vars.iter().any(|(key, _)| key == "AWS_SESSION_TOKEN");
                    let name = name.to_ascii_uppercase();
                    !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        && (own_key || bedrock_sts || !protected_environment_variable(&name))
                        && names.insert(name)
                        && !value.trim().is_empty()
                        && !value.chars().any(char::is_control)
                })
        }
    };
    valid.then_some(()).ok_or(InvalidCommercialDelivery)
}

fn valid_gateway(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    !authority.is_empty()
        && !authority.contains('@')
        && !raw.contains('\\')
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
        && url::Url::parse(raw).is_ok_and(|url| {
            url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
}

fn protected_environment_variable(name: &str) -> bool {
    matches!(
        name,
        "HOME"
            | "PATH"
            | "TMPDIR"
            | "TMP"
            | "TEMP"
            | "SHELL"
            | "BASH_ENV"
            | "ENV"
            | "ZDOTDIR"
            | "CDPATH"
            | "IFS"
            | "SHELLOPTS"
            | "BASHOPTS"
            | "LANG"
            | "TERM"
            | "USER"
            | "LOGNAME"
            | "DEVELOPER_DIR"
            | "SSH_AUTH_SOCK"
            | "CARGO_HOME"
            | "RUSTUP_HOME"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "ALL_PROXY"
            | "NO_PROXY"
            | "REQUESTS_CA_BUNDLE"
            | "CURL_CA_BUNDLE"
            | "ANTHROPIC_BASE_URL"
            | "OPENAI_BASE_URL"
            | "GOOGLE_GEMINI_BASE_URL"
            | "RUBYOPT"
            | "PERL5OPT"
            | "PERL5LIB"
    ) || [
        "DYLD_", "LD_", "NODE_", "PYTHON", "CLAUDE_", "CODEX_", "AGY_", "CURSOR_", "GROK_", "SSL_",
        "XDG_", "LC_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
#[path = "custody_test.rs"]
mod tests;
