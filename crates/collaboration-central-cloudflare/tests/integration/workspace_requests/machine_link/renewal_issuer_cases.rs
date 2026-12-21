//! Connect and renewal classification over the actual Workerd socket.
use super::super::{
    baseline,
    fixture::{self, Fixture, ORGANIZATION},
};
use super::{advance, area, fresh, is_done, renew, renewal, retryable_expiry};
use central_link_protocol::{TokenRenewalRefusal, TokenRenewalResult};
use collaboration_central_conformance::{ConformanceResult as Result, signin_fixtures as signed};

#[tokio::test]
async fn a_renewal_whose_key_cannot_be_fetched_is_central_unavailable() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = key_fetch_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn key_fetch_journey(fixture: &Fixture) -> Result<()> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let (mut link, _, workspace, _, _) = baseline(fixture).await?;
    fixture.keys().fail_fetches();
    // A fresh token whose header names a key central never cached.
    let fresh = fresh(fixture, 0, 900)?;
    let rest = fresh.split_once('.').ok_or("token header")?.1;
    let header = URL_SAFE_NO_PAD.encode(
        br#"{"alg":"ML-DSA-65","typ":"at+jwt","kid":"019f0000-0000-7000-8000-00000000aa12"}"#,
    );
    // C1: an unknown kid forces a refresh only 30 seconds after the last fetch.
    advance(fixture, 30).await?;

    let answer = renewal(
        &mut link,
        renew(
            "019f0000-0000-7000-8000-00000000c351",
            &format!("{header}.{rest}"),
        )?,
    )
    .await?;
    let still_open = link
        .call_as(
            fixture::session_caller()?,
            area(
                "019f0000-0000-7000-8000-00000000cf51",
                "Still open",
                &workspace,
            )?,
        )
        .await?;

    let unavailable = TokenRenewalResult::Refused {
        reason: TokenRenewalRefusal::CentralUnavailable,
    };
    if answer != unavailable {
        return Err(format!("an unreachable key set is CentralUnavailable: {answer:?}").into());
    }
    if !is_done(&still_open.reply) {
        return Err(format!("the link stays up: {:?}", still_open.reply).into());
    }
    drop(link);
    Ok(())
}

#[tokio::test]
async fn machine_link_distinguishes_issuer_cache_outages_from_unknown_keys() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = issuer_cache_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn issuer_cache_journey(fixture: &Fixture) -> Result<()> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use reqwest_websocket::RequestBuilderExt;
    use serde_json::json;

    let (mut link, _, workspace, _, _) = baseline(fixture).await?;
    let runtime = fixture.runtime();
    let rest = fixture.token.split_once('.').ok_or("token header")?.1;
    let header = URL_SAFE_NO_PAD.encode(
        br#"{"alg":"ML-DSA-65","typ":"at+jwt","kid":"019f0000-0000-7000-8000-00000000aa12"}"#,
    );
    let unknown = format!("{header}.{rest}");
    // The front door refuses an upgrade under an unknown kid itself, inside its
    // own key cooldown (C1), with no fetch: the object's cache, which the
    // renewals below exercise, is never consulted for an upgrade.
    let before = fixture.keys().fetches();
    let response = fixture
        .client
        .get(fixture.link_url(ORGANIZATION))
        .bearer_auth(&unknown)
        .upgrade()
        .send()
        .await?;
    assert_eq!(response.status().as_u16(), 401);
    assert_eq!(fixture.keys().fetches(), before);
    let digest = || {
        fixture
            .client
            .post(format!(
                "{}/internal/organization-statement-digest",
                fixture.host.signin_origin()
            ))
            .json(&json!({"organizationId": ORGANIZATION}))
            .send()
    };
    let mut advanced = 0;
    for (arm, document, fetch_count, refusal) in [
        (
            Some("read"),
            None,
            0,
            TokenRenewalRefusal::CentralUnavailable,
        ),
        (
            None,
            Some(json!({})),
            1,
            TokenRenewalRefusal::CentralUnavailable,
        ),
        (
            Some("remember"),
            Some(signed::published_keys_except(&[
                "019f0000-0000-7000-8000-00000000aa07".to_owned(),
            ])?),
            1,
            TokenRenewalRefusal::CentralUnavailable,
        ),
        (None, None, 1, TokenRenewalRefusal::TokenRejected),
    ] {
        // C1: each fetching case waits out the cooldown since the last attempt.
        if fetch_count == 1 {
            advance(fixture, 30).await?;
            advanced += 30;
        }
        let before = fixture.keys().fetches();
        if let Some(operation) = arm {
            assert!(
                runtime
                    .control::<bool>("fail-issuer-cache", &operation)
                    .await?
            );
        }
        let refused_publication = document.is_some();
        if let Some(document) = document {
            fixture
                .keys()
                .hold_next_fetch()
                .send_issuer_reply(signed::IssuerReply::Document(document))?;
        }
        let answer = renewal(
            &mut link,
            renew("019f0000-0000-7000-8000-00000000c361", &unknown)?,
        )
        .await?;
        assert_eq!(answer, TokenRenewalResult::Refused { reason: refusal });
        assert_eq!(fixture.keys().fetches(), before + fetch_count);
        assert_eq!(digest().await?.status().as_u16(), 200);
        assert_eq!(fixture.keys().fetches(), before + fetch_count);
        // Reacquire the expired set before the next independent warm miss.
        if refused_publication {
            advance(fixture, 30).await?;
            advanced += 30;
            assert_eq!(digest().await?.status().as_u16(), 200);
            assert_eq!(fixture.keys().fetches(), before + fetch_count + 1);
        }
    }

    fixture.host.c2_evict(&fixture.organization).await?;
    advance(fixture, 599 - advanced).await?;
    let before = link
        .call_as(
            fixture::session_caller()?,
            area(
                "019f0000-0000-7000-8000-00000000cf61",
                "Before the retained expiry",
                &workspace,
            )?,
        )
        .await?;
    assert!(is_done(&before.reply));
    advance(fixture, 1).await?;
    assert_eq!(
        renewal(
            &mut link,
            renew(
                "019f0000-0000-7000-8000-00000000c362",
                &fresh(fixture, 600, 1200)?
            )?
        )
        .await?,
        retryable_expiry()
    );
    drop(link);
    Ok(())
}
