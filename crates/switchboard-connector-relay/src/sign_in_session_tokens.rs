//! Asks the enrollment's sign-in for one session's connector token over HTTPS.

use futures_util::future::BoxFuture;
use reqwest::{
    StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap},
};
use router_clock::RuntimeClock;
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    ConnectorSession, MachineAccess, MintedToken, OutboundClientError, SessionConnectorTokens,
    SignInRefusal, TokenText,
    outbound_https::{answered_at, bearer, client, retry_after},
};

const ANSWER_LIMIT: usize = 64 * 1024;
const ANSWER_WAIT: Duration = Duration::from_secs(30);

pub struct HttpsSessionConnectorTokens {
    http: reqwest::Client,
    clock: Arc<dyn RuntimeClock>,
    #[cfg(any(test, feature = "test-support"))]
    stand_in: Option<Url>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenRequest<'a> {
    central_session_id: &'a str,
    router_run_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenAnswer {
    token: String,
    expires_at: u64,
    portal_url: String,
}

#[derive(Deserialize)]
struct RefusalAnswer {
    error: String,
}

impl HttpsSessionConnectorTokens {
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Result<Self, OutboundClientError> {
        Ok(Self {
            http: client()?,
            clock,
            #[cfg(any(test, feature = "test-support"))]
            stand_in: None,
        })
    }

    /// The same client with one more trusted root.
    #[cfg(any(test, feature = "test-support"))]
    pub fn trusting(
        clock: Arc<dyn RuntimeClock>,
        certificate_pem: &[u8],
    ) -> Result<Self, OutboundClientError> {
        Ok(Self {
            http: crate::outbound_https::client_trusting(certificate_pem)?,
            clock,
            stand_in: None,
        })
    }

    /// Asks the stand-in at `origin`, whatever sign-in the enrollment names.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn at(mut self, origin: Url) -> Self {
        self.stand_in = Some(origin);
        self
    }

    async fn ask(
        &self,
        session: &ConnectorSession,
        access: &MachineAccess,
    ) -> Result<MintedToken, SignInRefusal> {
        const NO_ANSWER: SignInRefusal = SignInRefusal::TryLater { retry_after: None };
        let mut url = access.sign_in_origin.clone();
        #[cfg(any(test, feature = "test-support"))]
        if let Some(origin) = &self.stand_in {
            url = origin.clone();
        }
        url.set_path(&format!(
            "/api/fleet/organizations/{}/workspaces/{}/mcp-session-token",
            session.enrollment.organization_id.as_str(),
            session.workspace_id.as_str(),
        ));
        let body = serde_json::to_vec(&TokenRequest {
            central_session_id: session.central_session_id.as_str(),
            router_run_id: session.router_run_id.as_str(),
        })
        .map_err(|_| SignInRefusal::UnreadableAnswer)?;
        let authorization = bearer(&access.token).ok_or(SignInRefusal::MachineTokenInvalid)?;
        let mut answer = self
            .http
            .post(url)
            .header(AUTHORIZATION, authorization)
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|_| NO_ANSWER)?;
        let mut body = Zeroizing::new(Vec::with_capacity(ANSWER_LIMIT));
        while let Some(chunk) = answer.chunk().await.map_err(|_| NO_ANSWER)? {
            if chunk.len() > ANSWER_LIMIT - body.len() {
                return Err(SignInRefusal::UnreadableAnswer);
            }
            body.extend_from_slice(&chunk);
        }
        if answer.status() == StatusCode::OK {
            self.read_token(answer.headers(), &body)
        } else {
            Err(read_refusal(answer.status(), answer.headers(), &body))
        }
    }

    fn read_token(&self, headers: &HeaderMap, body: &[u8]) -> Result<MintedToken, SignInRefusal> {
        let answer: TokenAnswer =
            serde_json::from_slice(body).map_err(|_| SignInRefusal::UnreadableAnswer)?;
        let token = Zeroizing::new(answer.token);
        // A Mac whose clock is wrong still knows how long the token lives.
        let now = answered_at(headers).unwrap_or_else(|| self.clock.utc_now().into());
        let ends = UNIX_EPOCH
            .checked_add(Duration::from_secs(answer.expires_at))
            .ok_or(SignInRefusal::UnreadableAnswer)?;
        Ok(MintedToken {
            token: TokenText::new(token).ok_or(SignInRefusal::UnreadableAnswer)?,
            lifetime: ends.duration_since(now).unwrap_or_default(),
            portal_url: Url::parse(&answer.portal_url)
                .map_err(|_| SignInRefusal::UnreadableAnswer)?,
        })
    }
}

fn read_refusal(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> SignInRefusal {
    let reason = serde_json::from_slice::<RefusalAnswer>(body)
        .map(|refusal| refusal.error)
        .unwrap_or_default();
    match (status, reason.as_str()) {
        (StatusCode::UNAUTHORIZED, "machine-token-invalid") => SignInRefusal::MachineTokenInvalid,
        (StatusCode::FORBIDDEN, "enrollment-refused") => SignInRefusal::EnrollmentRefused,
        (StatusCode::FORBIDDEN, "organization-refused") => SignInRefusal::OrganizationRefused,
        (StatusCode::TOO_MANY_REQUESTS, _) => SignInRefusal::TryLater {
            retry_after: retry_after(headers),
        },
        (status, _) if status.is_server_error() => SignInRefusal::TryLater {
            retry_after: retry_after(headers),
        },
        (status, _) => SignInRefusal::RequestRefused {
            status: status.as_u16(),
        },
    }
}

impl SessionConnectorTokens for HttpsSessionConnectorTokens {
    fn mint<'a>(
        &'a self,
        session: &'a ConnectorSession,
        access: &'a MachineAccess,
    ) -> BoxFuture<'a, Result<MintedToken, SignInRefusal>> {
        Box::pin(async move {
            router_clock::timeout(self.clock.as_ref(), ANSWER_WAIT, self.ask(session, access))
                .await
                .unwrap_or(Err(SignInRefusal::TryLater { retry_after: None }))
        })
    }
}
