use super::*;
use collaboration_central_conformance::portable_session_scenarios::welcome_paging;

impl welcome_paging::WelcomeFixture for WorkerdPortableFixture {
    async fn resume_parked(
        &self,
        socket: &mut WebSocket,
        machine: &MachineHandle,
        field: &str,
    ) -> Result<()> {
        let state: serde_json::Value = self
            .inner
            .runtime()
            .control("pending-mail-drains", &machine.machine_id)
            .await?;
        let field = match field {
            "initialWelcome" => "w",
            "deferredDirectCursor" => "c",
            "movedBacklogs" => "m",
            "retries" => "r",
            _ => return Err("unknown persisted drain".into()),
        };
        assert!(
            !state[field].is_null() && state[field] != json!([]),
            "missing {field} in {state}"
        );
        self.inner.host.c2_evict(&self.inner.organization).await?;
        let correlation_id =
            collaboration_central_conformance::portable_session_scenarios::uuid_key(0xe6a1)
                .parse()?;
        collaboration_central_conformance::portable_session_scenarios::send_machine_frame(
            socket,
            LinkFrame::Data(DataFrame::RenewMachineToken {
                correlation_id,
                token: machine.bearer.clone().try_into()?,
            }),
        )
        .await?;
        assert!(matches!(
            receive_frame(socket).await?,
            LinkFrame::Data(DataFrame::MachineTokenRenewal {
                result: central_link_protocol::TokenRenewalResult::Renewed { .. },
                ..
            })
        ));
        Ok(())
    }

    async fn first_scan(&self, token: &str) -> Result<(usize, bool, Option<String>)> {
        Ok(self
            .inner
            .runtime()
            .control("first-mail-scan", &token)
            .await?)
    }

    async fn inject(
        &self,
        ids: Vec<workspace_ids::MessageId>,
        remote: bool,
        count: usize,
    ) -> Result<()> {
        assert!(
            self.inner
                .runtime()
                .control::<bool>("mail-admission-failure", &(ids, remote, count))
                .await?
        );
        Ok(())
    }
    async fn check_persisted_retries_cleared(&self) -> Result<()> {
        let state: serde_json::Value = self
            .inner
            .runtime()
            .control("pending-mail-drains", &self.machine_a()?.machine_id)
            .await?;
        if state.get("r").is_some() {
            return Err(
                format!("persisted retry state remains after budget exhaustion: {state}").into(),
            );
        }
        Ok(())
    }

    async fn admissions(&self) -> Result<usize> {
        Ok(self
            .inner
            .runtime()
            .control("mail-admission-count", &())
            .await?)
    }
}

#[tokio::test]
async fn welcome_paging_corrupt_boundary() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::corrupt_boundary(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_corrupt_senders() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::corrupt_senders(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_capped_scan() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::capped_scan(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_single_transient() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::retry_notices(&fixture, 1, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_overflow_transient() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::retry_notices(&fixture, 40, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_overflow_persistent() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::retry_notices(&fixture, 40, true).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn paged_parent_approvals_after_reattach() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    use collaboration_central_conformance::portable_session_scenarios::parent_approval_move::run_paged_parent_approvals;
    let outcome = run_paged_parent_approvals(&fixture).await;
    fixture.close().await?;
    outcome
}
#[tokio::test]
async fn welcome_paging_moved_notices() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    if !fixture
        .inner
        .runtime()
        .control::<bool>("park-mail-pump", &true)
        .await?
    {
        fixture.close().await?;
        return Err("mail pump did not park".into());
    }
    let outcome = welcome_paging::moved_notices(&fixture, true).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_deferred_direct() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    if !fixture
        .inner
        .runtime()
        .control::<bool>("park-mail-pump", &true)
        .await?
    {
        fixture.close().await?;
        return Err("mail pump did not park".into());
    }
    let outcome = welcome_paging::deferred_direct(&fixture, true).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_parked_initial() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    if !fixture
        .inner
        .runtime()
        .control::<bool>("park-mail-pump", &true)
        .await?
    {
        fixture.close().await?;
        return Err("mail pump did not park".into());
    }
    let outcome = welcome_paging::parked_initial(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_idle_renewal() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::idle_renewal(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_live_central() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::live_admission(&fixture, false).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_live_remote() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::live_admission(&fixture, true).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn welcome_paging_paused_merge_preserves_live_retry() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = paused_welcome_merge(&fixture).await;
    fixture.close().await?;
    outcome
}

async fn paused_welcome_merge(fixture: &WorkerdPortableFixture) -> Result<()> {
    use collaboration_central_conformance::portable_session_scenarios::{
        MACHINE_B, queue_direct_mail_id, receive_delivery, register_ordinary, utc, uuid_key,
        welcome_paging::WelcomeFixture,
    };
    let target = welcome_paging::recipient(fixture).await?;
    let machine = fixture.machine_a()?;
    let other = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0x19210), true)
        .await?;
    let mut sender = fixture.connect_machine(&other.bearer, &[]).await?;
    let session = register_ordinary(
        &mut sender,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &other,
        "concurrent",
        0x19211,
    )
    .await?;
    welcome_paging::seed_notices(fixture, &target, 1, 501, true).await?;
    let control = fixture.inner.runtime();
    let hold: u64 = control
        .control(
            "hold-engine",
            &json!({"point":"afterMachineMailOffer","key":"initial-welcome-chunk"}),
        )
        .await?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    welcome_paging::expect_range(&mut socket, 1..=501).await?;
    assert!(control.control::<bool>("until-held-engine", &hold).await?);
    fixture.inject(vec![], true, 1).await?;
    let id = queue_direct_mail_id(
        &mut sender,
        &session,
        &target.address,
        "concurrent",
        utc(fixture.now_seconds())?,
        0x19220,
    )
    .await?;
    let mut before = serde_json::Value::Null;
    for _ in 0..100 {
        before = control
            .control("pending-mail-drains", &machine.machine_id)
            .await?;
        if !before["r"]["i"].is_null() {
            break;
        }
    }
    assert_eq!(before["r"]["i"][0][0], json!(id));
    assert!(!before["w"].is_null());
    assert!(control.control::<bool>("release-engine", &hold).await?);
    let mut after = before.clone();
    for _ in 0..100 {
        after = control
            .control("pending-mail-drains", &machine.machine_id)
            .await?;
        if after["w"].is_null() {
            break;
        }
    }
    assert!(after["w"].is_null());
    assert_eq!(before["r"], after["r"]);
    fixture.advance(2).await?;
    fixture
        .resume_parked(&mut socket, &machine, "retries")
        .await?;
    assert_eq!(receive_delivery(&mut socket).await?.0.message_id(), &id);
    Ok(())
}

#[tokio::test]
async fn welcome_paging_saturated_aba_return() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = welcome_paging::saturated_return(&fixture).await;
    fixture.close().await?;
    outcome
}
