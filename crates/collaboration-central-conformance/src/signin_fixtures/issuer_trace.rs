//! Observable issuer retention over the actual private provision and digest routes.
use super::{
    IssuerOrder, IssuerReply, NOW_SECONDS, TrustTraceHost, claims, digest, first_statement,
    issuer_order::{FAILED_ISSUER_FETCH_BACKOFF_MS, await_fetch},
    published_keys, published_keys_except, set_claim, sign, stamp,
    trust_trace::expect_reply,
};
use crate::ConformanceResult;
use serde_json::json;

#[derive(Clone, Copy, Debug)]
pub enum ScriptedKeyReply {
    FirstKey,
    BothKeys,
    Malformed,
    Transient,
}

impl ScriptedKeyReply {
    fn into_issuer_reply(self) -> ConformanceResult<IssuerReply> {
        Ok(match self {
            Self::FirstKey => {
                IssuerReply::Document(published_keys_except(&["stamp-b".to_owned()])?)
            }
            Self::BothKeys => IssuerReply::Document(published_keys()?),
            Self::Malformed => IssuerReply::Document(json!({})),
            Self::Transient => IssuerReply::Unavailable,
        })
    }

    fn wire_with_max_age(self, max_age_seconds: u64) -> ConformanceResult<IssuerReply> {
        match self {
            Self::FirstKey => Ok(IssuerReply::CacheableDocument {
                document: published_keys_except(&["stamp-b".to_owned()])?,
                max_age_seconds,
            }),
            Self::BothKeys => Ok(IssuerReply::CacheableDocument {
                document: published_keys()?,
                max_age_seconds,
            }),
            Self::Malformed | Self::Transient => self.into_issuer_reply(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum IssuerProbeKey {
    Stored,
    Successor,
}

#[derive(Clone, Copy, Debug)]
pub struct IssuerProbe {
    pub key: IssuerProbeKey,
    pub advance_ms: i64,
    pub response: ScriptedKeyReply,
}

pub struct IssuerTracePlan {
    pub order: IssuerOrder,
    pub first_receipt_delay_ms: i64,
    pub between_receipts_ms: i64,
    pub advertised_max_age_seconds: u64,
    pub probes: Vec<IssuerProbe>,
}

const FRESH_FOR_MS: i64 = 300_000;
/// C1: a fresh set without the token's key is refreshed at most once per this
/// long, counted from the last fetch attempt, failed ones included.
const FORCED_REFRESH_COOLDOWN_MS: i64 = 30_000;

#[derive(Clone, Copy)]
enum PublishedKeys {
    FirstOnly,
    Both,
}

/// The oracle tracks the last successful document and its scheduled receipt.
/// Its only sources are the fixture's scripted replies and injected clock.
#[derive(Default)]
struct IssuerOracle {
    retained: Option<(PublishedKeys, i64)>,
    last_attempt: Option<i64>,
    last_failure: Option<i64>,
}

impl IssuerOracle {
    fn record_issuer_receipt(&mut self, reply: ScriptedKeyReply, receipt: i64) {
        let keys = match reply {
            ScriptedKeyReply::FirstKey => PublishedKeys::FirstOnly,
            ScriptedKeyReply::BothKeys => PublishedKeys::Both,
            ScriptedKeyReply::Malformed | ScriptedKeyReply::Transient => {
                self.last_failure = Some(receipt);
                return;
            }
        };
        self.last_failure = None;
        self.retained = Some((keys, receipt));
    }

    fn retry_suppressed(&self, now: i64) -> bool {
        !self.has_fresh_keys(now)
            && self
                .last_failure
                .is_some_and(|failure| now < failure + FAILED_ISSUER_FETCH_BACKOFF_MS)
    }

    fn has_fresh_keys(&self, now: i64) -> bool {
        self.retained
            .is_some_and(|(_, receipt)| now < receipt + FRESH_FOR_MS)
    }

    fn can_answer(&self, key: IssuerProbeKey, now: i64) -> bool {
        self.retained.is_some_and(|(reply, receipt)| {
            now < receipt + FRESH_FOR_MS
                && matches!(
                    (key, reply),
                    (IssuerProbeKey::Stored, PublishedKeys::FirstOnly) | (_, PublishedKeys::Both)
                )
        })
    }

    /// A fresh set lacks the key, and its receipt is inside the cooldown: the
    /// host refuses the key as unknown without a fetch.
    fn cooling_down(&self, key: IssuerProbeKey, now: i64) -> bool {
        !self.can_answer(key, now)
            && self.has_fresh_keys(now)
            && self
                .last_attempt
                .is_some_and(|attempt| now < attempt + FORCED_REFRESH_COOLDOWN_MS)
    }

    fn record_fetch_attempt(&mut self, at: i64) {
        self.last_attempt = Some(at);
    }
}

pub async fn prove_issuer_trace(
    host: &impl TrustTraceHost,
    organization: &str,
    plan: &IssuerTracePlan,
) -> ConformanceResult<()> {
    let first = stamp(organization, NOW_SECONDS)?;
    let mut oracle = IssuerOracle::default();
    let (mut now, retained_receipt) = complete_cold_pair(host, &first, plan, &mut oracle).await?;

    // A stale successor signed with B never writes the stamp or invalidates
    // the prepared standing. 409 proves B was trusted, 422 proves it wasn't.
    let unrelated = first_statement(organization, NOW_SECONDS, 1)?;
    let mut candidate = claims(organization, NOW_SECONDS);
    set_claim(&mut candidate, "replaces", json!(digest(&unrelated)))?;
    let stale_successor = sign(
        &json!({"typ":"fleet-organization-stamp+jwt","alg":"EdDSA","kid":"stamp-b"}),
        &candidate,
        8,
    )?;

    let before = host.issuer_fixture().fetches();
    let (status, _) = host.post_standing_revision().await?;
    expect_reply(
        host.issuer_fixture(),
        "prepare standing with the retained A key",
        before,
        0,
        status,
        200,
    )?;

    probe_issuer_key(
        host,
        &mut oracle,
        &stale_successor,
        now,
        IssuerProbeKey::Successor,
        ScriptedKeyReply::Malformed,
        "last successful completion controls B membership",
    )
    .await?;
    now = retained_receipt + FRESH_FOR_MS - 1;
    probe_issuer_key(
        host,
        &mut oracle,
        &stale_successor,
        now,
        IssuerProbeKey::Stored,
        ScriptedKeyReply::Transient,
        "receipt boundary minus one millisecond",
    )
    .await?;
    now += 1;
    let expiry = now;
    for (offset, response) in [
        (0, ScriptedKeyReply::Transient),
        (
            FAILED_ISSUER_FETCH_BACKOFF_MS - 1,
            ScriptedKeyReply::FirstKey,
        ),
        (FAILED_ISSUER_FETCH_BACKOFF_MS, ScriptedKeyReply::Malformed),
        (
            2 * FAILED_ISSUER_FETCH_BACKOFF_MS,
            ScriptedKeyReply::FirstKey,
        ),
    ] {
        now = expiry + offset;
        probe_issuer_key(
            host,
            &mut oracle,
            &stale_successor,
            now,
            IssuerProbeKey::Stored,
            response,
            "expired keys follow the failed-fetch backoff before recovery",
        )
        .await?;
    }

    for (index, step) in plan.probes.iter().enumerate() {
        now += step.advance_ms;
        probe_issuer_key(
            host,
            &mut oracle,
            &stale_successor,
            now,
            step.key,
            step.response,
            format_args!("generated issuer probe {index} ({step:?})"),
        )
        .await?;
    }
    Ok(())
}

/// Two offers on a cold cache. Fetches are single-flight (C1): the second
/// offer reuses the first fetch's set or its failure inside the backoff.
async fn complete_cold_pair(
    host: &impl TrustTraceHost,
    first: &str,
    plan: &IssuerTracePlan,
    oracle: &mut IssuerOracle,
) -> ConformanceResult<(i64, i64)> {
    use ScriptedKeyReply::{BothKeys, FirstKey, Malformed};

    let issuer = host.issuer_fixture();
    let before = issuer.fetches();
    let start = NOW_SECONDS * 1_000;
    host.set_receipt_time(start).await?;
    oracle.record_fetch_attempt(start);
    let mut first_reply = issuer.hold_next_fetch();
    let mut first_offer = std::pin::pin!(host.offer_signed_stamp(first));
    await_fetch(&mut first_reply, first_offer.as_mut()).await?;
    let first_receipt = NOW_SECONDS * 1_000 + plan.first_receipt_delay_ms;
    let last_receipt = first_receipt + plan.between_receipts_ms;
    host.set_receipt_time(first_receipt).await?;
    match plan.order {
        IssuerOrder::SecondOfferReusesTheFirstFetch => {
            first_reply
                .send_issuer_reply(BothKeys.wire_with_max_age(plan.advertised_max_age_seconds)?)?;
            expect_reply(
                issuer,
                "first cold response",
                before,
                1,
                first_offer.await?,
                200,
            )?;
            oracle.record_issuer_receipt(BothKeys, first_receipt);
            host.set_receipt_time(last_receipt).await?;
            let second = host.offer_signed_stamp(first).await?;
            expect_reply(
                issuer,
                "second offer reuses the set",
                before,
                1,
                second,
                200,
            )?;
            Ok((last_receipt, first_receipt))
        }
        IssuerOrder::MalformedFirstFetchThrottlesUntilRetry => {
            first_reply
                .send_issuer_reply(Malformed.wire_with_max_age(plan.advertised_max_age_seconds)?)?;
            expect_reply(
                issuer,
                "malformed cold response",
                before,
                1,
                first_offer.await?,
                503,
            )?;
            oracle.record_issuer_receipt(Malformed, first_receipt);
            let retry_at = first_receipt + FAILED_ISSUER_FETCH_BACKOFF_MS;
            host.set_receipt_time(retry_at - 1).await?;
            let refused = host.offer_signed_stamp(first).await?;
            expect_reply(
                issuer,
                "cold backoff one millisecond before retry",
                before,
                1,
                refused,
                503,
            )?;
            host.set_receipt_time(retry_at).await?;
            oracle.record_fetch_attempt(retry_at);
            let mut second_reply = issuer.hold_next_fetch();
            let mut second_offer = std::pin::pin!(host.offer_signed_stamp(first));
            await_fetch(&mut second_reply, second_offer.as_mut()).await?;
            let last_receipt = retry_at + plan.between_receipts_ms;
            host.set_receipt_time(last_receipt).await?;
            second_reply
                .send_issuer_reply(FirstKey.wire_with_max_age(plan.advertised_max_age_seconds)?)?;
            expect_reply(
                issuer,
                "second offer's own fetch",
                before,
                2,
                second_offer.await?,
                200,
            )?;
            oracle.record_issuer_receipt(FirstKey, last_receipt);
            Ok((last_receipt, last_receipt))
        }
    }
}

async fn probe_issuer_key(
    host: &impl TrustTraceHost,
    oracle: &mut IssuerOracle,
    stale_successor: &str,
    now: i64,
    key: IssuerProbeKey,
    response: ScriptedKeyReply,
    label: impl std::fmt::Display,
) -> ConformanceResult<()> {
    host.set_receipt_time(now).await?;
    let issuer = host.issuer_fixture();
    let before = issuer.fetches();
    let cooling_down = oracle.cooling_down(key, now);
    let retry_suppressed = oracle.retry_suppressed(now);
    let expected_fetches =
        usize::from(!oracle.can_answer(key, now) && !cooling_down && !retry_suppressed);
    let expected_status = if retry_suppressed {
        503
    } else if cooling_down {
        // Only the successor's B key can be missing from a fresh set.
        422
    } else if expected_fetches == 0 {
        match key {
            IssuerProbeKey::Stored => 200,
            IssuerProbeKey::Successor => 409,
        }
    } else {
        issuer
            .hold_next_fetch()
            .send_issuer_reply(response.into_issuer_reply()?)?;
        oracle.record_fetch_attempt(now);
        oracle.record_issuer_receipt(response, now);
        match (key, response) {
            (_, ScriptedKeyReply::Malformed | ScriptedKeyReply::Transient) => 503,
            (IssuerProbeKey::Stored, ScriptedKeyReply::FirstKey | ScriptedKeyReply::BothKeys) => {
                200
            }
            (IssuerProbeKey::Successor, ScriptedKeyReply::BothKeys) => 409,
            (IssuerProbeKey::Successor, ScriptedKeyReply::FirstKey) => 422,
        }
    };
    let actual = match key {
        IssuerProbeKey::Stored => host.digest_status().await?,
        IssuerProbeKey::Successor => host.offer_signed_stamp(stale_successor).await?,
    };
    expect_reply(
        issuer,
        label,
        before,
        expected_fetches,
        actual,
        expected_status,
    )
}
