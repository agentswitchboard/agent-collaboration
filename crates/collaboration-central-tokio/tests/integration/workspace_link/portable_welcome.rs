use super::*;
use collaboration_central_conformance::portable_session_scenarios::welcome_paging;

impl welcome_paging::WelcomeFixture for TokioPortableFixture {
    async fn resume_parked(&self, _: &mut WebSocket, _: &MachineHandle, _: &str) -> Result<()> {
        Err("eviction requires workerd".into())
    }
    async fn first_scan(&self, token: &str) -> Result<(usize, bool, Option<String>)> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        let connection = runtime
            .admit_machine_connection(token)
            .await?
            .map_err(|_| "refused")?;
        let fleet_contracts::mail_link::WelcomeScanOutcome::Ready(page) = runtime
            .windowed_welcome_scan_page_in_held_turn(connection.attachment_ref(), None, None, false)
            .await?
        else {
            return Err("lapsed".into());
        };
        Ok((
            page.deliveries.len(),
            page.exhausted,
            page.next_cursor.map(|key| key.message_id),
        ))
    }

    async fn inject(
        &self,
        ids: Vec<workspace_ids::MessageId>,
        remote: bool,
        count: usize,
    ) -> Result<()> {
        self.link
            .host
            .central(&self.link.organization_id)
            .await?
            .fail_mail_admissions(ids, remote, count);
        Ok(())
    }
    async fn check_persisted_retries_cleared(&self) -> Result<()> {
        // Native sockets have no persisted attachment. The shared scenario checks admission counts.
        Ok(())
    }

    async fn admissions(&self) -> Result<usize> {
        Ok(self
            .link
            .host
            .central(&self.link.organization_id)
            .await?
            .mail_admission_count())
    }
}

#[tokio::test]
async fn welcome_paging_corrupt_boundary() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::corrupt_boundary(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_corrupt_senders() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::corrupt_senders(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_capped_scan() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::capped_scan(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_single_transient() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::retry_notices(&fixture, 1, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_overflow_transient() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::retry_notices(&fixture, 40, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_overflow_persistent() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::retry_notices(&fixture, 40, true).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn paged_parent_approvals_after_reattach() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    use collaboration_central_conformance::portable_session_scenarios::parent_approval_move::run_paged_parent_approvals;
    let outcome = run_paged_parent_approvals(&fixture).await;
    fixture.close().await?;
    outcome
}
#[tokio::test]
async fn welcome_paging_moved_notices() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;

    let outcome = welcome_paging::moved_notices(&fixture, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_deferred_direct() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;

    let outcome = welcome_paging::deferred_direct(&fixture, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_idle_renewal() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::idle_renewal(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_live_central() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::live_admission(&fixture, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_live_remote() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::live_admission(&fixture, true).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_saturated_aba_return() -> Result<()> {
    let fixture = TokioPortableFixture::start().await?;
    let outcome = welcome_paging::saturated_return(&fixture).await;
    fixture.close().await?;
    outcome
}
