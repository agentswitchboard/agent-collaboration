use super::{
    HeldIssuerFetch, IssuerReply, NOW_SECONDS, SignInKeys, published_keys, stamp,
    stamp_under_second_key,
};
use crate::ConformanceResult;
use std::future::Future;

pub trait IssuerOrderHost {
    fn issuer_fixture(&self) -> &SignInKeys;
    fn set_receipt_time(&self, millis: i64) -> impl Future<Output = ConformanceResult<()>>;
    fn offer_signed_stamp(&self, compact: &str) -> impl Future<Output = ConformanceResult<u16>>;
    fn digest_status(&self) -> impl Future<Output = ConformanceResult<u16>>;
}

/// How a second stamp offer meets the first offer's issuer fetch. Fetches are
/// single-flight (C1): a later offer reuses the set an earlier fetch received,
/// or receives its failure during the short retry backoff. The exact
/// interleaving of two waiting callers is proven by fleet-signin's
/// `issuer_key_resolution` unit tests; this oracle proves the hosts keep the
/// right set and its receipt-based lifetime.
#[derive(Clone, Copy, Debug)]
pub enum IssuerOrder {
    /// The first offer's fetch answers; the second offer reuses its set.
    SecondOfferReusesTheFirstFetch,
    /// A malformed response briefly suppresses retries, then a fresh fetch succeeds.
    MalformedFirstFetchThrottlesUntilRetry,
}

pub(super) const FAILED_ISSUER_FETCH_BACKOFF_MS: i64 = 30_000;

pub(super) async fn await_fetch(
    fetch: &mut HeldIssuerFetch,
    primary: std::pin::Pin<&mut impl Future<Output = ConformanceResult<u16>>>,
) -> ConformanceResult<()> {
    tokio::select! {
        arrived = fetch.until_requested() => Ok(arrived?),
        answer = primary => Err(format!("sign-in replied before reaching its held issuer: {answer:?}").into()),
    }
}

pub async fn prove_issuer_completion_order(
    host: &impl IssuerOrderHost,
    organization: &str,
    order: IssuerOrder,
) -> ConformanceResult<()> {
    let first_stamp = stamp(organization, NOW_SECONDS)?;
    let issuer = host.issuer_fixture();
    let before = issuer.fetches();

    let mut first_reply = issuer.hold_next_fetch();
    let mut first = std::pin::pin!(host.offer_signed_stamp(&first_stamp));
    await_fetch(&mut first_reply, first.as_mut()).await?;
    let second = std::pin::pin!(host.offer_signed_stamp(&first_stamp));

    let first_receipt = NOW_SECONDS * 1_000 + 250;
    host.set_receipt_time(first_receipt).await?;
    let receipt = match order {
        IssuerOrder::SecondOfferReusesTheFirstFetch => {
            first_reply.send_issuer_reply(IssuerReply::Document(published_keys()?))?;
            require_status(first.await?, 200)?;
            require_status(second.await?, 200)?;
            if issuer.fetches() != before + 1 {
                return Err("the second offer started its own fetch".into());
            }
            first_receipt
        }
        IssuerOrder::MalformedFirstFetchThrottlesUntilRetry => {
            first_reply.send_issuer_reply(IssuerReply::Document(serde_json::json!({})))?;
            require_status(first.await?, 503)?;
            let retry_at = first_receipt + FAILED_ISSUER_FETCH_BACKOFF_MS;
            host.set_receipt_time(retry_at - 1).await?;
            require_status(second.await?, 503)?;
            if issuer.fetches() != before + 1 {
                return Err("the second offer fetched inside the failure backoff".into());
            }
            host.set_receipt_time(retry_at).await?;
            let mut retry = std::pin::pin!(host.offer_signed_stamp(&first_stamp));
            let mut second_reply = issuer.hold_next_fetch();
            await_fetch(&mut second_reply, retry.as_mut()).await?;
            let last_receipt = retry_at + 1_000;
            host.set_receipt_time(last_receipt).await?;
            second_reply.send_issuer_reply(IssuerReply::Document(published_keys()?))?;
            require_status(retry.await?, 200)?;
            if issuer.fetches() != before + 2 {
                return Err("the second offer did not fetch exactly once".into());
            }
            last_receipt
        }
    };
    let fetched = issuer.fetches();

    // The retained set holds stamp-b, so a stamp-b probe needs no fetch.
    issuer.fail_fetches();
    let probe = stamp_under_second_key(organization, NOW_SECONDS)?;
    require_status(host.offer_signed_stamp(&probe).await?, 200)?;
    if issuer.fetches() != fetched {
        return Err(format!("{order:?} retained the wrong set").into());
    }

    // Only the actual receipt of the last successful response starts the TTL.
    host.set_receipt_time(receipt + 299_999).await?;
    require_status(host.digest_status().await?, 200)?;
    if issuer.fetches() != fetched {
        return Err(
            format!("{order:?} replaced retention before its receipt-based deadline").into(),
        );
    }
    host.set_receipt_time(receipt + 300_000).await?;
    require_status(host.digest_status().await?, 503)?;
    if issuer.fetches() != fetched + 1 {
        return Err(format!("{order:?} missed the exact receipt-based expiration").into());
    }
    Ok(())
}

fn require_status(actual: u16, expected: u16) -> ConformanceResult<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("expected sign-in status {expected}, received {actual}").into())
    }
}
