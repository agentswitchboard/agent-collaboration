use super::support::{A, Fixture, Result, signed};
use signed::{IssuerOrder, IssuerOrderHost, SignInKeys, prove_issuer_completion_order};

impl IssuerOrderHost for Fixture {
    fn issuer_fixture(&self) -> &SignInKeys {
        &self.keys
    }

    async fn set_receipt_time(&self, millis: i64) -> Result {
        self.clock
            .set_utc(chrono::DateTime::from_timestamp_millis(millis).ok_or("fixture clock")?)
            .await;
        Ok(())
    }

    async fn offer_signed_stamp(&self, compact: &str) -> Result<u16> {
        Ok(self.provision(A, compact).await?.status)
    }

    async fn digest_status(&self) -> Result<u16> {
        Ok(self.digest(A).await?.status)
    }
}

#[tokio::test]
async fn concurrent_offers_share_one_issuer_fetch_and_keep_the_last_success() -> Result {
    for order in [
        IssuerOrder::SecondOfferReusesTheFirstFetch,
        IssuerOrder::MalformedFirstFetchLeavesTheSecondToFetch,
    ] {
        let fixture = Fixture::new().await?;
        let result = prove_issuer_completion_order(&fixture, A, order).await;
        fixture.close().await?;
        result?;
    }
    Ok(())
}
