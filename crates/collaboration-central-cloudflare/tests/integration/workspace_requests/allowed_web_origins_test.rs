//! R14 / V11 on the compiled Worker: origin configuration and issuer trust
//! stay separate, and refusals never address an organization's Durable Object.
use super::*;
use crate::workspace_requests::support::HeldClock;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest_websocket::RequestBuilderExt as _;
use serde_json::json;
use std::sync::atomic::AtomicI64;

const APP_ORIGIN: &str = "https://app.example.invalid";

struct OriginFixture {
    host: WorkerdHost,
    keys: signed::SignInKeys,
    _plan: tempfile::TempDir,
}

impl OriginFixture {
    async fn open(origins: &str) -> Self {
        let keys = signed::SignInKeys::start().await.unwrap();
        let root = tempfile::tempdir().unwrap();
        let plan = root.path().join("signin-plan.json");
        std::fs::write(
            &plan,
            serde_json::to_vec(&json!({"textBindings":{
            "CENTRAL_SIGN_IN_ISSUER":signed::ISSUER,
            "CENTRAL_SIGN_IN_AUDIENCE":signed::AUDIENCE,
            "CENTRAL_MACHINE_AUDIENCE":signed::MACHINE_AUDIENCE,
            "CENTRAL_ADMIN_AUDIENCE":signed::ADMIN_AUDIENCE,
            "CENTRAL_WEB_LINK_AUDIENCE":signed::WEB_LINK_AUDIENCE,
            "CENTRAL_CLI_LINK_AUDIENCE":signed::CLI_LINK_AUDIENCE,
            "CENTRAL_ALLOWED_WEB_ORIGIN":origins,
            "CENTRAL_PUBLIC_ORIGIN":signed::PUBLIC_ORIGIN,
            "CENTRAL_SIGN_IN_SERVICE_ID":"019f0000-0000-7000-8000-00000000d290"
        },"jwksFixtureUrl":keys.url}))
            .unwrap(),
        )
        .unwrap();
        let clock = Arc::new(HeldClock(AtomicI64::new(signed::NOW_SECONDS * 1000)));
        let host = WorkerdHost::open_c2(clock, &plan).await.unwrap();
        Self {
            host,
            keys,
            _plan: root,
        }
    }

    async fn object_calls(&self) -> u64 {
        self.host
            .transport
            .client
            .get(format!(
                "{}/test-support/front-door/object-calls/{}",
                self.host.public_origin(),
                signed::ORGANIZATION,
            ))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn upgrade(&self, route: &str, origin: &str, token: &str) -> u16 {
        let response = self
            .host
            .transport
            .client
            .get(format!(
                "{}/v1/organizations/{}/{route}",
                self.host.public_origin(),
                signed::ORGANIZATION,
            ))
            .header("origin", origin)
            .upgrade()
            .protocols(["switchboard.v1".to_owned(), format!("bearer.{token}")])
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        if status == 101 {
            let socket = response.into_websocket().await.unwrap();
            socket
                .close(reqwest_websocket::CloseCode::Normal, None)
                .await
                .unwrap();
        }
        status
    }

    async fn provision(&self) {
        let statement = signed::stamp(signed::ORGANIZATION, signed::NOW_SECONDS).unwrap();
        let response = self
            .host
            .transport
            .client
            .post(format!(
                "{}/internal/organization-provisioning",
                self.host.signin_origin(),
            ))
            .json(&json!({"organizationId":signed::ORGANIZATION,"organizationStatement":statement}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        for revision in [
            json!({"kind":"organization","organizationId":signed::ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":signed::POLICY}),
            json!({"kind":"person","organizationId":signed::ORGANIZATION,"personId":signed::OWNER,"subjectId":signed::OWNER_SUBJECT,"revision":4,"state":"active"}),
        ] {
            let response = self
                .host
                .transport
                .client
                .post(format!(
                    "{}/internal/organization-authorization-revisions",
                    self.host.signin_origin(),
                ))
                .json(&revision)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), 200);
        }
    }

    async fn close(self) {
        self.host.close().await;
        self.keys.shutdown().await.unwrap();
    }
}

fn web_token() -> String {
    let person = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS).unwrap();
    signed::person_link::person_link_bearer(&person, signed::NOW_SECONDS, 100, 140).unwrap()
}

#[tokio::test]
async fn workerd_dual_origins_upgrade_and_narrow_without_widening_issuer_trust() {
    let dual = format!("{},{APP_ORIGIN}", signed::ALLOWED_WEB_ORIGIN);
    let fixture = OriginFixture::open(&dual).await;
    // Gate refusals happen before the organization has ever been addressed.
    for (route, origin) in [
        ("ws/web", "https://third.example.invalid"),
        ("ws/web", "https://app.example.invalid.evil.test"),
        ("ws/cli", APP_ORIGIN),
        ("link", APP_ORIGIN),
    ] {
        assert_eq!(fixture.upgrade(route, origin, "a.b.c").await, 403);
    }
    assert_eq!(fixture.object_calls().await, 0);
    fixture.provision().await;
    for origin in [signed::ALLOWED_WEB_ORIGIN, APP_ORIGIN] {
        assert_eq!(fixture.upgrade("ws/web", origin, &web_token()).await, 101);
    }
    let before = fixture.object_calls().await;
    let token = web_token();
    let mut claims: serde_json::Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(token.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap();
    claims["iss"] = json!(APP_ORIGIN);
    let wrong_issuer = signed::sign(
        &json!({"typ":"at+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"}),
        &claims,
        7,
    )
    .unwrap();
    assert_eq!(
        fixture.upgrade("ws/web", APP_ORIGIN, &wrong_issuer).await,
        401
    );
    assert_eq!(fixture.object_calls().await, before);
    fixture.close().await;

    let narrowed = OriginFixture::open(APP_ORIGIN).await;
    assert_eq!(
        narrowed
            .upgrade("ws/web", signed::ALLOWED_WEB_ORIGIN, "a.b.c")
            .await,
        403
    );
    assert_eq!(narrowed.object_calls().await, 0);
    narrowed.provision().await;
    assert_eq!(
        narrowed.upgrade("ws/web", APP_ORIGIN, &web_token()).await,
        101
    );
    narrowed.close().await;
}

#[tokio::test]
async fn workerd_invalid_origin_configuration_fails_closed_without_object_calls() {
    for origins in [
        "https://*.example.invalid",
        "https://app.example.invalid,https://app.example.invalid",
        "https://a.test,https://b.test,https://c.test,https://d.test,https://e.test",
    ] {
        let fixture = OriginFixture::open(origins).await;
        for route in ["ws/web", "ws/cli", "link"] {
            assert_eq!(fixture.upgrade(route, APP_ORIGIN, "a.b.c").await, 503);
        }
        assert_eq!(fixture.object_calls().await, 0);
        fixture.close().await;
    }
}
