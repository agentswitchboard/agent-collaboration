use super::*;
use collaboration_central_conformance::portable_session_scenarios::welcome_paging::{
    queries, receipts, wake_closed_reattach, wake_not_known,
};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::central_mail::SessionQueue;

impl queries::QueueFixture for TokioPortableFixture {
    async fn queue(&self, session: &SessionRef) -> Result<SessionQueue> {
        Ok(self
            .link
            .host
            .central(&self.link.organization_id)
            .await?
            .queued_for_session(session)
            .await?)
    }
}

impl receipts::ReceiptFixture for TokioPortableFixture {
    async fn counts(&self) -> Result<(usize, usize, Option<usize>)> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        Ok((
            runtime
                .runtime()
                .statement_host()
                .receipt_enrollment_reads(),
            runtime.after_event_count(),
            None,
        ))
    }
    async fn arm_claim(&self, id: MessageId) -> Result<()> {
        self.link
            .host
            .central(&self.link.organization_id)
            .await?
            .arm_receipt_claim(id);
        Ok(())
    }
    async fn retained(&self) -> Result<bool> {
        Ok(self
            .link
            .host
            .central(&self.link.organization_id)
            .await?
            .receipt_claim_retained())
    }
    async fn fail_step(&self) -> Result<()> {
        self.link
            .host
            .central(&self.link.organization_id)
            .await?
            .runtime()
            .statement_host()
            .fail_next_receipt_batch();
        Ok(())
    }
    async fn lose_answer(&self) -> Result<()> {
        self.link
            .host
            .central(&self.link.organization_id)
            .await?
            .lose_next_receipt_answer();
        Ok(())
    }
    async fn alarm(&self) -> Result<Option<i64>> {
        Ok(self
            .link
            .host
            .central(&self.link.organization_id)
            .await?
            .runtime()
            .statement_host()
            .alarm()
            .map(|time| time.unix_millis()))
    }
    async fn drop_alarm(&self) -> Result<()> {
        self.link
            .host
            .central(&self.link.organization_id)
            .await?
            .runtime()
            .statement_host()
            .drop_published_alarm();
        Ok(())
    }
}

#[tokio::test]
async fn mail_and_machine_query_plans() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let result = queries::query_plans(&fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn reattached_and_orphaned_session_queue() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let result = queries::reattached_queue(&fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn mixed_mail_pages() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let result = queries::page_walk(
        &fixture,
        &[0, 0, 2, 5, 1, 2, 0, 4, 2, 1, 2, 0, 1, 0, 2, 1, 5, 4],
        2,
    )
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn mixed_receipt_frame() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let result = receipts::mixed_frame(&fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn corrupt_receipt_prefix() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let result = receipts::corrupt_prefix(&mut fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn lost_receipt_batch_answer() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let result = receipts::answer_lost(&fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn transient_receipt_rollback() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let result = receipts::transient_retry(&fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn wake_not_known_and_repeating_carry_on() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let result = wake_not_known::wake_not_known_and_repeating_carry_on(&mut fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn wake_last_word_across_close_enrollment_and_generation() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let result =
        wake_closed_reattach::wake_last_word_across_close_enrollment_and_generation(&mut fixture)
            .await;
    fixture.close().await?;
    result
}

#[hegel::test(test_cases = 24, suppress_health_check = [hegel::HealthCheck::TooSlow])]
fn generated_mixed_pages(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let mut skew = vec![0, 0, 3, 2, 1, 4];
    skew.extend(
        tc.draw(
            gs::vecs(gs::integers::<u32>().min_value(0).max_value(10))
                .min_size(8)
                .max_size(22),
        ),
    );
    let limit = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    eprintln!("page limit {limit}, offsets {skew:?}");
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let fixture = TokioPortableFixture::start().await.unwrap();
            let result = queries::page_walk(&fixture, &skew, limit).await;
            fixture.close().await.unwrap();
            result.unwrap();
        });
}

#[hegel::test(test_cases = 24, suppress_health_check = [hegel::HealthCheck::TooSlow])]
fn generated_receipt_equivalence(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let mut choices = tc.draw(
        gs::vecs(gs::integers::<u8>().min_value(0).max_value(10))
            .min_size(0)
            .max_size(20),
    );
    choices.extend([5, 4, 6, 7, 0, 0, 2, 1, 3, 8, 9, 10]);
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let fixture = TokioPortableFixture::start().await.unwrap();
            let result = receipts::receipt_parity(&fixture, &choices).await;
            fixture.close().await.unwrap();
            result.unwrap();
        });
}
