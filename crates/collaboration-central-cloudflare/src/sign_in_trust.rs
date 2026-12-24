//! Worker sign-in trust configured explicitly for org-scoped central runtimes.

use crate::sign_in_crypto::{WorkerEd25519, WorkerEs256};
use collaboration_central_core::{
    SignInTrustSettings,
    organization_authority::{
        McpTokenVerifiers, PersonLinkAudiences, SignInVerification, SignInVerifiers,
    },
    person_request::{PersonRequestPolicy, PersonRequestRefusal, PersonRequestVerifier},
};
use fleet_contracts::FleetOrganizationStatementRefusal;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::Clock;
use fleet_runtime_ports::{IssuerKeySource, KeyFetchFailure, RawJwks};
use fleet_signin::{
    IssuerKeyCache, IssuerSignatureVerifier, StampVerification, StoredStampVerificationFailure,
    machine_token::{MachineTokenPolicy, MachineTokenVerifier},
    mcp_connect_grant_token::McpConnectGrantVerifier,
    mcp_portal_token::{McpPortalTokenRefusal, McpPortalTokenVerifier, VerifiedMcpPortalToken},
    organization_authority::{
        FleetOrganizationStatementTrust, FleetOrganizationStatementVerifier, InvalidStampTrust,
        StoredStatementFacts, VerifiedFleetOrganizationStatement,
    },
    person_proof::{CheckedPersonLink, PersonClientType},
};
use futures_util::future::BoxFuture;
use std::{future::Future, sync::Arc};
use worker::{
    Env, Fetcher, Method, RequestInit, RequestRedirect,
    send::{SendFuture, SendWrapper},
};

const SIGN_IN_KEYS_BINDING: &str = "SIGN_IN_KEYS";
// Only the service binding routes the request. This URL supplies its fixed request path.
const SIGN_IN_KEYS_REQUEST: &str = "https://sign-in-keys.invalid/api/auth/jwks";

/// The retired single person audience. Its presence is refused as invalid
/// configuration: the two client routes each name their own audience.
const RETIRED_PERSON_LINK_AUDIENCE: &str = "CENTRAL_PERSON_LINK_AUDIENCE";
/// 1..=4 unique comma-separated canonical origins for `/ws/web`, without whitespace.
/// The front door reads this independently of the pinned sign-in issuer.
pub(crate) const ALLOWED_WEB_ORIGIN_VARIABLE: &str = "CENTRAL_ALLOWED_WEB_ORIGIN";

pub(crate) enum CloudflareSignInTrustLoad {
    NotConfigured,
    Ready(Arc<dyn SignInVerification>),
    ConfiguredButUnavailable(UnavailableSignInVerification),
}

/// Retained by the host so fresh verifiers share the issuer's bounded key cache.
pub(crate) struct CloudflareSignInTrust {
    settings: SignInTrustSettings,
    keys: WorkerSignInKeys,
    cache: Arc<IssuerKeyCache>,
}

impl CloudflareSignInTrust {
    /// A deployment with no sign-in configuration keeps ordinary central operation.
    /// Once any field is supplied, all required settings must be present and valid.
    pub(crate) fn from_env(
        env: &Env,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
    ) -> CloudflareSignInTrustLoad {
        Self::from_env_with_cache(env, organization, clock, Arc::default())
    }

    /// As [`Self::from_env`], sharing `cache` with every verifier built from it.
    pub(crate) fn from_env_with_cache(
        env: &Env,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
        cache: Arc<IssuerKeyCache>,
    ) -> CloudflareSignInTrustLoad {
        let variable = |name: &str| {
            let present = js_sys::Reflect::has(env, &worker::wasm_bindgen::JsValue::from_str(name))
                .map_err(|_| invalid_configuration())?;
            if !present {
                return Ok(None);
            }
            env.var(name)
                .map(|value| Some(value.to_string()))
                .map_err(|_| invalid_configuration())
        };
        let issuer = variable("CENTRAL_SIGN_IN_ISSUER");
        let audience = variable("CENTRAL_SIGN_IN_AUDIENCE");
        let admin_audience = variable("CENTRAL_ADMIN_AUDIENCE");
        let retired = variable(RETIRED_PERSON_LINK_AUDIENCE);
        let web_link_audience = variable("CENTRAL_WEB_LINK_AUDIENCE");
        let cli_link_audience = variable("CENTRAL_CLI_LINK_AUDIENCE");
        let allowed_web_origin = variable(ALLOWED_WEB_ORIGIN_VARIABLE);
        let machine_audience = variable("CENTRAL_MACHINE_AUDIENCE");
        let public_origin = variable("CENTRAL_PUBLIC_ORIGIN");
        let service_id = variable("CENTRAL_SIGN_IN_SERVICE_ID");
        if [
            &issuer,
            &audience,
            &admin_audience,
            &retired,
            &web_link_audience,
            &cli_link_audience,
            &allowed_web_origin,
            &machine_audience,
            &public_origin,
            &service_id,
        ]
        .iter()
        .all(|value| matches!(value, Ok(None)))
        {
            return CloudflareSignInTrustLoad::NotConfigured;
        }
        let prepare = || {
            if !matches!(retired, Ok(None)) {
                return Err(invalid_configuration());
            }
            let required = |value: Option<String>| {
                value
                    .filter(|value| !value.is_empty() && !value.contains('\0'))
                    .ok_or_else(invalid_configuration)
            };
            let settings = SignInTrustSettings {
                issuer: required(issuer?)?,
                audience: required(audience?)?,
                admin_audience: required(admin_audience?)?,
                web_link_audience: required(web_link_audience?)?,
                cli_link_audience: required(cli_link_audience?)?,
                allowed_web_origin: required(allowed_web_origin?)?,
                machine_audience: required(machine_audience?)?,
                public_origin: required(public_origin?)?,
                // The Worker reads keys only through its service binding.
                jwks_url: SIGN_IN_KEYS_REQUEST.to_owned(),
                service_id: service_id?
                    .map(message_board::ServiceId::try_from)
                    .transpose()
                    .map_err(|_| invalid_configuration())?,
            };
            Self::with_binding(env, settings, cache)?
                .for_organization(organization, clock)
                .map_err(|InvalidStampTrust| invalid_configuration())
        };
        match prepare() {
            Ok(verification) => CloudflareSignInTrustLoad::Ready(verification),
            Err(_) => {
                CloudflareSignInTrustLoad::ConfiguredButUnavailable(UnavailableSignInVerification)
            }
        }
    }

    fn with_binding(
        env: &Env,
        settings: SignInTrustSettings,
        cache: Arc<IssuerKeyCache>,
    ) -> worker::Result<Self> {
        // Configured audiences must also be distinct from the fixed portal audience.
        if !settings.link_trust_is_valid() {
            return Err(invalid_configuration());
        }
        // Central’s configured origin is used for DPoP, independently of the keys source.
        let origin =
            worker::Url::parse(&settings.public_origin).map_err(|_| invalid_configuration())?;
        if origin.scheme() != "https"
            || origin.host_str().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.path() != "/"
        {
            return Err(invalid_configuration());
        }
        let binding = env
            .service(SIGN_IN_KEYS_BINDING)
            .map_err(|_| invalid_configuration())?;
        Ok(Self {
            settings,
            keys: WorkerSignInKeys(SendWrapper::new(binding)),
            cache,
        })
    }

    /// Bind trust to this org and the same clock its runtime uses for admission.
    fn for_organization(
        &self,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<dyn SignInVerification>, InvalidStampTrust> {
        let trust = FleetOrganizationStatementTrust::new(
            self.settings.issuer.clone(),
            self.settings.audience.clone(),
            organization,
        )?;
        let statement_verifier = FleetOrganizationStatementVerifier::new(
            WorkerEd25519,
            self.keys.clone(),
            self.cache.clone(),
            clock.clone(),
            trust,
        );
        let signatures = || {
            IssuerSignatureVerifier::new(
                WorkerEd25519,
                self.keys.clone(),
                self.cache.clone(),
                clock.clone(),
            )
        };
        let person_request_verifier = PersonRequestVerifier::new(
            signatures(),
            WorkerEs256,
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

/// Sign-in is configured but its settings or key binding are unusable: every
/// check is unavailable, so admission answers 503 rather than a refusal.
pub(crate) struct UnavailableSignInVerification;

impl StampVerification for UnavailableSignInVerification {
    fn verify_statement<'a>(
        &'a self,
        _statement: &'a str,
    ) -> BoxFuture<'a, Result<VerifiedFleetOrganizationStatement, FleetOrganizationStatementRefusal>>
    {
        Box::pin(std::future::ready(Err(
            FleetOrganizationStatementRefusal::InvalidConfiguration,
        )))
    }

    fn verify_stored_statement_facts<'a>(
        &'a self,
        _statement: &'a str,
    ) -> BoxFuture<'a, Result<StoredStatementFacts, StoredStampVerificationFailure>> {
        Box::pin(std::future::ready(Err(
            StoredStampVerificationFailure::InvalidConfiguration,
        )))
    }
}

impl SignInVerification for UnavailableSignInVerification {
    fn verify_mcp_portal_token<'a>(
        &'a self,
        _token: &'a str,
        _organization: &'a OrganizationId,
        _workspace: &'a workspace_ids::WorkspaceId,
    ) -> BoxFuture<'a, Result<VerifiedMcpPortalToken, McpPortalTokenRefusal>> {
        Box::pin(std::future::ready(Err(McpPortalTokenRefusal::Unavailable)))
    }

    fn verify_person_link<'a>(
        &'a self,
        _token: &'a str,
        _client: PersonClientType,
        _organization: &'a OrganizationId,
    ) -> BoxFuture<'a, Result<CheckedPersonLink, PersonRequestRefusal>> {
        Box::pin(std::future::ready(Err(
            PersonRequestRefusal::VerificationUnavailable,
        )))
    }

    fn sign_in_service(&self) -> Option<message_board::ServiceId> {
        None
    }
}

fn invalid_configuration() -> worker::Error {
    worker::Error::RustError("invalid sign-in trust configuration".into())
}

#[derive(Clone)]
struct WorkerSignInKeys(SendWrapper<Fetcher>);

impl IssuerKeySource for WorkerSignInKeys {
    fn configured_source(&self) -> &str {
        SIGN_IN_KEYS_BINDING
    }

    fn fetch_issuer_keys(&self) -> impl Future<Output = Result<RawJwks, KeyFetchFailure>> + Send {
        SendFuture::new(async {
            let mut init = RequestInit::new();
            init.with_method(Method::Get)
                .with_redirect(RequestRedirect::Manual);
            let response = self
                .0
                .fetch(SIGN_IN_KEYS_REQUEST, Some(init))
                .await
                .map_err(|_| KeyFetchFailure::Unreachable)?;
            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(KeyFetchFailure::BadResponse { status });
            }
            let cache_control = response
                .headers()
                .get(http::header::CACHE_CONTROL)
                .map(|value| std::str::from_utf8(value.as_bytes()).map(str::to_owned))
                .transpose()
                .map_err(|_| KeyFetchFailure::Unreachable)?;
            let body = axum::body::to_bytes(axum::body::Body::new(response.into_body()), 64 * 1024)
                .await
                .map_err(|_| KeyFetchFailure::Unreachable)?
                .to_vec();
            Ok(RawJwks {
                body,
                cache_control,
            })
        })
    }
}
