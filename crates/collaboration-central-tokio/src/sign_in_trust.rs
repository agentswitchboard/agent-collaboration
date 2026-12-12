//! Native sign-in trust: real HTTP key publication and Fleet issuer cache.

use crate::sign_in_crypto::{NativeEd25519, NativeEs256};
use collaboration_central_core::{
    SignInTrustSettings,
    organization_authority::{
        McpTokenVerifiers, PersonLinkAudiences, SignInVerification, SignInVerifiers,
    },
    person_request::{PersonRequestPolicy, PersonRequestVerifier},
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::Clock;
use fleet_runtime_ports::{IssuerKeySource, KeyFetchFailure, RawJwks};
use fleet_signin::{
    IssuerKeyCache, IssuerSignatureVerifier,
    machine_token::{MachineTokenPolicy, MachineTokenVerifier},
    mcp_connect_grant_token::McpConnectGrantVerifier,
    mcp_portal_token::McpPortalTokenVerifier,
    organization_authority::{
        FleetOrganizationStatementTrust, FleetOrganizationStatementVerifier, InvalidStampTrust,
    },
};
use std::sync::Arc;

/// The largest issuer key document central reads; a longer body is refused.
const MAX_JWKS_BODY_BYTES: usize = 64 * 1024;

enum VerificationLifetime {
    Organization,
    LinkUpgrade,
}

/// The host retains one trust configuration and key cache across its org runtimes.
pub struct NativeSignInTrust {
    settings: SignInTrustSettings,
    client: reqwest::Client,
    cache: Arc<IssuerKeyCache>,
}

impl NativeSignInTrust {
    pub fn new(settings: SignInTrustSettings) -> Result<Self, reqwest::Error> {
        Self::with_client_builder(settings, reqwest::Client::builder())
    }

    /// [`Self::new`], whose key fetches also trust `root`.
    #[cfg(test)]
    fn also_trusting(
        settings: SignInTrustSettings,
        root: reqwest::Certificate,
    ) -> Result<Self, reqwest::Error> {
        Self::with_client_builder(
            settings,
            reqwest::Client::builder().add_root_certificate(root),
        )
    }

    fn with_client_builder(
        settings: SignInTrustSettings,
        builder: reqwest::ClientBuilder,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            settings,
            client: builder
                .no_proxy()
                // The configured key URL is the only source: a redirect is a refusal.
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(10))
                .build()?,
            cache: Arc::default(),
        })
    }

    /// The deployment's configured trust, read by the link routes before admission.
    pub(crate) fn settings(&self) -> &SignInTrustSettings {
        &self.settings
    }

    /// Bind trust to this org and the same clock its runtime uses for admission.
    pub fn for_organization(
        &self,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<dyn SignInVerification>, InvalidStampTrust> {
        self.verifiers(organization, clock, VerificationLifetime::Organization)
    }

    pub(crate) fn for_link_upgrade(
        &self,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<dyn SignInVerification>, InvalidStampTrust> {
        self.verifiers(organization, clock, VerificationLifetime::LinkUpgrade)
    }

    fn verifiers(
        &self,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
        lifetime: VerificationLifetime,
    ) -> Result<Arc<dyn SignInVerification>, InvalidStampTrust> {
        if !self.settings.link_trust_is_valid() {
            return Err(InvalidStampTrust);
        }
        let trust = FleetOrganizationStatementTrust::new(
            self.settings.issuer.clone(),
            self.settings.audience.clone(),
            organization,
        )?;
        let keys = || NativeSignInKeys {
            client: self.client.clone(),
            source: self.settings.jwks_url.clone(),
        };
        let signatures = || {
            let verifier = IssuerSignatureVerifier::new(
                NativeEd25519,
                keys(),
                self.cache.clone(),
                clock.clone(),
            );
            match lifetime {
                VerificationLifetime::Organization => verifier,
                VerificationLifetime::LinkUpgrade => verifier.for_link_upgrade(),
            }
        };
        let statement_verifier = FleetOrganizationStatementVerifier::new(
            NativeEd25519,
            keys(),
            self.cache.clone(),
            clock.clone(),
            trust,
        );
        let person_request_verifier = PersonRequestVerifier::new(
            signatures(),
            NativeEs256,
            clock.clone(),
            PersonRequestPolicy {
                issuer: self.settings.issuer.clone(),
                audience: self.settings.admin_audience.clone(),
                public_origin: self.settings.public_origin.clone(),
            },
        );
        let portal =
            McpPortalTokenVerifier::new(signatures(), clock.clone(), self.settings.issuer.clone());
        let connect =
            McpConnectGrantVerifier::new(signatures(), clock.clone(), self.settings.issuer.clone());
        let machine_token_verifier = MachineTokenVerifier::new(
            signatures(),
            clock,
            MachineTokenPolicy {
                issuer: self.settings.issuer.clone(),
                audience: self.settings.machine_audience.clone(),
            },
        );
        Ok(Arc::new(SignInVerifiers::from_host_verifiers(
            statement_verifier,
            person_request_verifier,
            machine_token_verifier,
            McpTokenVerifiers { portal, connect },
            self.settings.service_id.clone(),
            &self.cache,
            PersonLinkAudiences::from_settings(&self.settings),
        )))
    }
}

struct NativeSignInKeys {
    client: reqwest::Client,
    source: String,
}

impl IssuerKeySource for NativeSignInKeys {
    fn configured_source(&self) -> &str {
        &self.source
    }

    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        let response = self
            .client
            .get(&self.source)
            .send()
            .await
            .map_err(|_| KeyFetchFailure::Unreachable)?;
        let status = response.status();
        if !status.is_success() {
            return Err(KeyFetchFailure::BadResponse {
                status: status.as_u16(),
            });
        }
        let mut response = response;
        let cache_control = response
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if response
            .content_length()
            .is_some_and(|length| length > MAX_JWKS_BODY_BYTES as u64)
        {
            return Err(KeyFetchFailure::Unreachable);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| KeyFetchFailure::Unreachable)?
        {
            if body.len() + chunk.len() > MAX_JWKS_BODY_BYTES {
                return Err(KeyFetchFailure::Unreachable);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(RawJwks {
            body,
            cache_control,
        })
    }
}

#[cfg(test)]
#[path = "sign_in_trust_test.rs"]
mod tests;

#[cfg(test)]
#[path = "sign_in_trust_tls_matrix_test.rs"]
mod tls_matrix_tests;
