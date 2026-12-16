//! Dual-host real-link integration suite for D111 Option A portable Central
//! sessions on the Tokio host.
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    time::Duration,
};

use central_link_protocol::{DataFrame, LinkFrame, MacCallKind};
use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    approval_link_scenarios::receive_frame,
    portable_session_scenarios::{
        MachineHandle, PortableSessionFixture,
        authority_and_reopen::run_authority_recovery_and_reopen,
        fencing_and_aba::run_fencing_and_aba_races,
        live_delivery_b::run_live_delivery_on_already_connected_b,
        lost_reply_recovery::run_committed_move_lost_reply_recovery,
        owner_membership_fencing::run_owner_membership_fencing,
        parent_approval_move::run_parent_approval_three_route_move,
        person_boards_and_nudge::{BoardDrainFixture, run_person_boards_and_nudge},
        person_create_fencing::run_person_create_session_fencing,
        person_session_list::run_person_session_list_parity_and_revocation,
        post_issuance_standing::run_post_issuance_standing_changes,
        removed_manager_refusals::run_removed_manager_write_refusals,
        starting_schedule_and_backlog::{
            run_large_backlog_reattach_on_already_connected_b,
            run_starting_schedule_recovery_fencing,
        },
        title_socket_replacement::run_title_update_across_same_enrollment_replacement,
    },
    session_link_scenarios::{SESSION_WORKSPACE, session_workspace_allowance_batch},
    signin_fixtures::{
        self as signed, Person,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{
    MACHINE_LINK_FIXTURE_MACHINE, MachineLinkFixture, start_session_link_fixture,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::{HeldPause, PausePoint};
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use router_clock::RuntimeClock;
use serde_json::json;
use workspace_ids::WorkspaceId;

use super::fixture::signed_clock;

fn map_pause_point(name: &'static str) -> Result<PausePoint> {
    match name {
        "beforeWorkspaceRequestApplying" => Ok(PausePoint::BeforeWorkspaceRequestApplying),
        "beforeCentralMailApplying" => Ok(PausePoint::BeforeCentralMailApplying),
        "beforeApprovalNoticeWrite" => Ok(PausePoint::BeforeApprovalNoticeWrite),
        "beforeScheduleStartWrite" => Ok(PausePoint::BeforeScheduleStartWrite),
        "beforeSessionTransaction" => Ok(PausePoint::BeforeSessionTransaction),
        "afterCentralCallDispatch" => Ok(PausePoint::AfterCentralCallDispatch),
        "beforeSessionReattachReply" => Ok(PausePoint::BeforeSessionReattachReply),
        "beforeParentApprovalTransaction" => Ok(PausePoint::BeforeParentApprovalTransaction),
        other => Err(format!("unsupported Tokio portable pause point: {other}").into()),
    }
}

struct TokioPortableFixture {
    link: MachineLinkFixture,
    before_alarm: Cell<u64>,
    holds: RefCell<BTreeMap<&'static str, HeldPause>>,
}

impl TokioPortableFixture {
    async fn start() -> Result<Self> {
        Ok(Self {
            link: start_session_link_fixture(signed_clock()?).await?,
            before_alarm: Cell::new(0),
            holds: RefCell::new(BTreeMap::new()),
        })
    }

    async fn close(self) -> Result<()> {
        self.holds.borrow_mut().clear();
        self.link.close().await
    }
}

impl BoardDrainFixture for TokioPortableFixture {
    async fn hold_board_drain(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let held = owner
            .runtime()
            .pause_points()
            .hold(&self.workspace_id()?, PausePoint::BeforeDrainCommit);
        self.holds.borrow_mut().insert("boardDrain", held);
        Ok(())
    }

    async fn check_and_release_board_drain(&self) -> Result<()> {
        self.until_held_central("boardDrain").await?;
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let free = owner
            .runtime()
            .workspace_turns()
            .try_take(&self.workspace_id()?)
            .is_some();
        self.release_central("boardDrain").await?;
        assert!(
            !free,
            "another drain acquired the posting workspace before commit"
        );
        Ok(())
    }
}

impl PortableSessionFixture for TokioPortableFixture {
    fn organization_id(&self) -> Result<OrganizationId> {
        Ok(self.link.organization_id.clone())
    }

    fn workspace_id(&self) -> Result<WorkspaceId> {
        Ok(SESSION_WORKSPACE.parse()?)
    }

    fn machine_a(&self) -> Result<MachineHandle> {
        Ok(MachineHandle {
            machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse()?,
            enrollment_id: self.link.enrollment_id.clone(),
            bearer: self.link.token.clone(),
        })
    }

    fn now_seconds(&self) -> i64 {
        self.link.clock.utc_now().timestamp()
    }

    async fn advance(&self, seconds: u64) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        self.before_alarm
            .set(owner.runtime().alarm_completion_count());
        self.link.clock.advance(Duration::from_secs(seconds))?;
        Ok(())
    }

    async fn observe_due_alarm(&self) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        owner
            .runtime()
            .until_alarm_completed(self.before_alarm.get() + 1)
            .await;
        Ok(())
    }

    async fn enroll_machine(
        &self,
        machine_id: &str,
        request_id: &str,
        allow_workspace: bool,
    ) -> Result<MachineHandle> {
        let (enrollment, bearer) = self.link.grant_machine(machine_id, request_id).await?;
        if allow_workspace {
            let owner = self.link.host.central(&self.link.organization_id).await?;
            let outcome = owner
                .runtime()
                .statement_host()
                .run_batch(session_workspace_allowance_batch(machine_id))
                .await?;
            if !matches!(outcome, BatchOutcome::Applied { .. }) {
                return Err(format!("failed to allow workspace for {machine_id}").into());
            }
        }
        Ok(MachineHandle {
            machine_id: machine_id.parse()?,
            enrollment_id: enrollment.try_into()?,
            bearer,
        })
    }

    async fn supersede_machine(&self, machine_id: &str, request_id: &str) -> Result<MachineHandle> {
        let (enrollment, bearer) = self.link.grant_machine(machine_id, request_id).await?;
        Ok(MachineHandle {
            machine_id: machine_id.parse()?,
            enrollment_id: enrollment.try_into()?,
            bearer,
        })
    }

    async fn refresh_machine(&self, machine: &MachineHandle) -> Result<String> {
        self.link
            .grant_machine_token(machine.machine_id.as_str(), machine.enrollment_id.as_str())
            .await
    }

    async fn connect_machine(
        &self,
        bearer: &str,
        _capabilities: &[MacCallKind],
    ) -> Result<WebSocket> {
        let mut socket = self
            .link
            .client()?
            .get(self.link.url(self.link.organization_id.as_str()))
            .bearer_auth(bearer)
            .upgrade()
            .send()
            .await
            .map_err(|e| format!("connect_machine upgrade failed: {e}"))?
            .into_websocket()
            .await
            .map_err(|e| format!("connect_machine ws failed: {e}"))?;
        if !matches!(
            receive_frame(&mut socket).await?,
            LinkFrame::Data(DataFrame::Welcome { .. })
        ) {
            return Err("machine socket did not receive Welcome".into());
        }
        Ok(socket)
    }

    async fn publish_floors(
        &self,
        organization_revision: i64,
        person_id: &str,
        person_revision: i64,
        standing: &str,
    ) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let subject_id = Person::fixture_subject(person_id);
        for floor in [
            json!({
                "kind": "organization",
                "organizationId": self.link.organization_id.as_str(),
                "revision": organization_revision,
                "state": "active",
                "permissionPolicyDigest": signed::POLICY,
            }),
            json!({
                "kind": "person",
                "organizationId": self.link.organization_id.as_str(),
                "personId": person_id,
                "subjectId": subject_id,
                "revision": person_revision,
                "state": standing,
            }),
        ] {
            owner
                .deliver_authorization_revision(&serde_json::from_value(floor)?)
                .await?;
        }
        Ok(())
    }

    async fn connect_person(
        &self,
        person: &Person,
        snapshot_seconds: i64,
        session_seconds: i64,
    ) -> Result<WebSocket> {
        let bearer = client_link_bearer(
            person,
            LinkRoute::Cli,
            self.now_seconds(),
            snapshot_seconds,
            session_seconds,
        )?;
        let url = format!(
            "{}/v1/organizations/{}/ws/cli",
            self.link.origin(),
            self.link.organization_id.as_str()
        );
        let resp = self
            .link
            .client()?
            .get(url)
            .upgrade()
            .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
            .send()
            .await
            .map_err(|e| format!("connect_person upgrade failed: {e}"))?;
        let status = resp.status();
        let socket = resp
            .into_websocket()
            .await
            .map_err(|e| format!("connect_person ws failed (HTTP {status}): {e}"))?;
        Ok(socket)
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        Ok(owner.runtime().statement_host().read(statement).await?)
    }

    async fn write(&self, batch: StatementBatch) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        match owner.runtime().statement_host().run_batch(batch).await? {
            BatchOutcome::Applied { .. } => Ok(()),
            other => Err(format!("fixture write did not apply: {other:?}").into()),
        }
    }

    async fn read_workspace(&self, statement: Statement) -> Result<ReadOutcome> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let ws = self.workspace_id()?;
        Ok(owner.runtime().inspect_workspace(&ws, statement).await?)
    }

    async fn reopen_store(&mut self) -> Result<()> {
        self.holds.borrow_mut().clear();
        self.link.restart_host().await
    }

    async fn hold_central(&self, point: &'static str) -> Result<()> {
        let target = map_pause_point(point)?;
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let held = owner.runtime().pause_points().hold_central(target);
        self.holds.borrow_mut().insert(point, held);
        Ok(())
    }

    async fn until_held_central(&self, point: &'static str) -> Result<()> {
        let mut held = self
            .holds
            .borrow_mut()
            .remove(point)
            .ok_or_else(|| format!("missing Tokio hold for {point}"))?;
        held.until_held().await;
        self.holds.borrow_mut().insert(point, held);
        Ok(())
    }

    async fn release_central(&self, point: &'static str) -> Result<()> {
        self.holds
            .borrow_mut()
            .remove(point)
            .ok_or_else(|| format!("missing Tokio hold for {point}"))?
            .release();
        Ok(())
    }
}

#[tokio::test]
async fn tokio_portable_session_authority_recovery_and_reopen() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_authority_recovery_and_reopen(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_fencing_and_aba_races() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_fencing_and_aba_races(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_live_delivery_on_already_connected_b() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_live_delivery_on_already_connected_b(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_parent_approval_three_route_move() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_parent_approval_three_route_move(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_starting_schedule_recovery_fencing() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_starting_schedule_recovery_fencing(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_large_backlog_on_already_connected_b() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_large_backlog_reattach_on_already_connected_b(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_lost_reply_recovery() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_committed_move_lost_reply_recovery(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_owner_membership_fencing() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_owner_membership_fencing(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_person_create_session_fencing() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_person_create_session_fencing(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_portable_session_post_issuance_standing_changes() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_post_issuance_standing_changes(&mut fixture).await;
    fixture.close().await?;
    outcome
}

/// `sessions/DEL-22` V21 on Tokio.
#[tokio::test]
async fn tokio_person_session_list_parity_and_revocation() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_person_session_list_parity_and_revocation(&mut fixture).await;
    fixture.close().await?;
    outcome
}

/// `workspaces-boards-and-nudge/DEL-BN-1` V1 on Tokio.
#[tokio::test]
async fn tokio_person_boards_and_nudge() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_person_boards_and_nudge(&mut fixture).await;
    fixture.close().await?;
    outcome
}

/// `sessions/DEL-22` R57 title race across a same-enrollment socket
/// replacement on Tokio.
#[tokio::test]
async fn tokio_title_update_across_same_enrollment_replacement() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_title_update_across_same_enrollment_replacement(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn tokio_removed_manager_write_refusals() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let outcome = run_removed_manager_write_refusals(&mut fixture).await;
    fixture.close().await?;
    outcome
}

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
