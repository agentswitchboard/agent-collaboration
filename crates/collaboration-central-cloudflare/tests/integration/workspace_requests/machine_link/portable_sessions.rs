//! Dual-host real-link integration suite for D111 Option A portable Central
//! sessions on the Cloudflare Workerd host.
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
use fleet_contracts::MachineTokenDecision;
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use router_clock::ClockNow;
use serde_json::json;
use workspace_ids::WorkspaceId;

use super::fixture::{Fixture, MACHINE_ID, approve_machine, grant};

struct WorkerdPortableFixture {
    inner: Fixture,
}

impl WorkerdPortableFixture {
    async fn start() -> Result<Self> {
        Ok(Self {
            inner: Fixture::with_persistent_production_dispatcher().await?,
        })
    }

    async fn close(self) -> Result<()> {
        self.inner.close().await
    }
}

impl BoardDrainFixture for WorkerdPortableFixture {
    async fn hold_board_drain(&self) -> Result<()> {
        let pause = json!({"workspace":self.workspace_id()?, "point":"beforeDrainCommit"});
        assert!(self.inner.runtime().control::<bool>("hold", &pause).await?);
        Ok(())
    }

    async fn check_and_release_board_drain(&self) -> Result<()> {
        let workspace = self.workspace_id()?;
        let pause = json!({"workspace":workspace,"point":"beforeDrainCommit"});
        let runtime = self.inner.runtime();
        assert!(runtime.control::<bool>("until-held", &pause).await?);
        let turns = runtime
            .control::<[bool; 2]>("try-completion-turns", &workspace)
            .await;
        assert!(runtime.control::<bool>("release", &pause).await?);
        assert!(
            !turns?[1],
            "another drain acquired the posting workspace before commit"
        );
        Ok(())
    }
}

impl PortableSessionFixture for WorkerdPortableFixture {
    fn organization_id(&self) -> Result<OrganizationId> {
        Ok(self.inner.organization.clone())
    }

    fn workspace_id(&self) -> Result<WorkspaceId> {
        Ok(SESSION_WORKSPACE.parse()?)
    }

    fn machine_a(&self) -> Result<MachineHandle> {
        Ok(MachineHandle {
            machine_id: MACHINE_ID.parse()?,
            enrollment_id: self.inner.enrollment.clone(),
            bearer: self.inner.token.clone(),
        })
    }

    fn now_seconds(&self) -> i64 {
        self.inner.clock.utc_now().timestamp()
    }

    async fn advance(&self, seconds: u64) -> Result<()> {
        super::renewal::advance(&self.inner, seconds).await
    }

    async fn observe_due_alarm(&self) -> Result<()> {
        if self.inner.runtime().dispatch_due_alarm().await?.is_none() {
            return Err("workerd object did not dispatch a due alarm".into());
        }
        Ok(())
    }

    async fn enroll_machine(
        &self,
        machine_id: &str,
        request_id: &str,
        allow_workspace: bool,
    ) -> Result<MachineHandle> {
        let enrollment = approve_machine(
            &self.inner.host,
            &self.inner.client,
            machine_id,
            request_id,
            self.now_seconds(),
        )
        .await?;
        let decision = grant(&self.inner.host, &self.inner.client, &enrollment).await?;
        let MachineTokenDecision::Grant {
            decided_at,
            grant_expires_at,
            ..
        } = decision
        else {
            return Err(format!("workerd machine token grant refused for {machine_id}").into());
        };
        if allow_workspace {
            let outcome = self
                .inner
                .runtime()
                .run_batch(session_workspace_allowance_batch(machine_id))
                .await?;
            if !matches!(outcome, BatchOutcome::Applied { .. }) {
                return Err(format!("failed to allow workspace for {machine_id}").into());
            }
        }
        let bearer = signed::machine_token(
            self.inner.organization.as_str(),
            machine_id,
            enrollment.as_str(),
            decided_at.0,
            grant_expires_at.0,
        )?;
        Ok(MachineHandle {
            machine_id: machine_id.parse()?,
            enrollment_id: enrollment,
            bearer,
        })
    }

    async fn supersede_machine(&self, machine_id: &str, request_id: &str) -> Result<MachineHandle> {
        let enrollment = approve_machine(
            &self.inner.host,
            &self.inner.client,
            machine_id,
            request_id,
            self.now_seconds(),
        )
        .await?;
        let decision = grant(&self.inner.host, &self.inner.client, &enrollment).await?;
        let MachineTokenDecision::Grant {
            decided_at,
            grant_expires_at,
            ..
        } = decision
        else {
            return Err(format!("workerd supersede grant refused for {machine_id}").into());
        };
        let bearer = signed::machine_token(
            self.inner.organization.as_str(),
            machine_id,
            enrollment.as_str(),
            decided_at.0,
            grant_expires_at.0,
        )?;
        Ok(MachineHandle {
            machine_id: machine_id.parse()?,
            enrollment_id: enrollment,
            bearer,
        })
    }

    async fn refresh_machine(&self, machine: &MachineHandle) -> Result<String> {
        let decision = grant(&self.inner.host, &self.inner.client, &machine.enrollment_id).await?;
        let MachineTokenDecision::Grant {
            decided_at,
            grant_expires_at,
            ..
        } = decision
        else {
            return Err("workerd refresh grant refused".into());
        };
        signed::machine_token(
            self.inner.organization.as_str(),
            machine.machine_id.as_str(),
            machine.enrollment_id.as_str(),
            decided_at.0,
            grant_expires_at.0,
        )
    }

    async fn connect_machine(
        &self,
        bearer: &str,
        _capabilities: &[MacCallKind],
    ) -> Result<WebSocket> {
        let current = central_link_protocol::MacVocabulary::CURRENT.header_value();
        self.connect_machine_with_headers(
            bearer,
            &[(
                central_link_protocol::MAC_VOCABULARY_HEADER,
                current.as_str(),
            )],
        )
        .await
    }

    async fn connect_machine_with_headers(
        &self,
        bearer: &str,
        headers: &[(&str, &str)],
    ) -> Result<WebSocket> {
        let mut request = self
            .inner
            .client
            .get(self.inner.link_url(self.inner.organization.as_str()))
            .bearer_auth(bearer);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut socket = request.upgrade().send().await?.into_websocket().await?;
        if !matches!(
            receive_frame(&mut socket).await?,
            LinkFrame::Data(DataFrame::Welcome { .. })
        ) {
            return Err("workerd machine socket did not receive Welcome".into());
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
        let subject_id = Person::fixture_subject(person_id);
        for floor in [
            json!({
                "kind": "organization",
                "organizationId": self.inner.organization.as_str(),
                "revision": organization_revision,
                "state": "active",
                "permissionPolicyDigest": signed::POLICY,
            }),
            json!({
                "kind": "person",
                "organizationId": self.inner.organization.as_str(),
                "personId": person_id,
                "subjectId": subject_id,
                "revision": person_revision,
                "state": standing,
            }),
        ] {
            let status = self
                .inner
                .client
                .post(format!(
                    "{}/internal/organization-authorization-revisions",
                    self.inner.host.signin_origin()
                ))
                .json(&floor)
                .send()
                .await?
                .status();
            if !status.is_success() {
                return Err(format!("workerd floor revision failed with HTTP {status}").into());
            }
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
            self.inner.host.public_origin(),
            self.inner.organization.as_str()
        );
        let socket = self
            .inner
            .client
            .get(url)
            .upgrade()
            .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
            .send()
            .await?
            .into_websocket()
            .await?;
        Ok(socket)
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome> {
        Ok(self.inner.runtime().read(statement).await?)
    }

    async fn write(&self, batch: StatementBatch) -> Result<()> {
        match self.inner.runtime().run_batch(batch).await? {
            BatchOutcome::Applied { .. } => Ok(()),
            other => Err(format!("fixture write did not apply: {other:?}").into()),
        }
    }

    async fn read_workspace(&self, statement: Statement) -> Result<ReadOutcome> {
        let ws = self.workspace_id()?;
        Ok(self
            .inner
            .runtime()
            .inspect_workspace(&ws, statement)
            .await?)
    }

    async fn reopen_store(&mut self) -> Result<()> {
        self.inner.host.c2_evict(&self.inner.organization).await?;
        let _ = self.inner.host.central(&self.inner.organization).await;
        Ok(())
    }

    async fn hold_central(&self, point: &'static str) -> Result<()> {
        if !self
            .inner
            .runtime()
            .control::<bool>("hold-central", &point)
            .await?
        {
            return Err(format!("workerd hold-central did not arm {point}").into());
        }
        Ok(())
    }

    async fn until_held_central(&self, point: &'static str) -> Result<()> {
        if !self
            .inner
            .runtime()
            .control::<bool>("until-held-central", &point)
            .await?
        {
            return Err(format!("workerd until-held-central failed for {point}").into());
        }
        Ok(())
    }

    async fn release_central(&self, point: &'static str) -> Result<()> {
        if !self
            .inner
            .runtime()
            .control::<bool>("release-central", &point)
            .await?
        {
            return Err(format!("workerd release-central failed for {point}").into());
        }
        Ok(())
    }
}

#[tokio::test]
async fn workerd_portable_session_authority_recovery_and_reopen() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_authority_recovery_and_reopen(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_fencing_and_aba_races() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_fencing_and_aba_races(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_live_delivery_on_already_connected_b() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_live_delivery_on_already_connected_b(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_parent_approval_three_route_move() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_parent_approval_three_route_move(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_starting_schedule_recovery_fencing() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_starting_schedule_recovery_fencing(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_large_backlog_on_already_connected_b() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_large_backlog_reattach_on_already_connected_b(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_lost_reply_recovery() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_committed_move_lost_reply_recovery(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_owner_membership_fencing() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_owner_membership_fencing(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_person_create_session_fencing() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_person_create_session_fencing(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_portable_session_post_issuance_standing_changes() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_post_issuance_standing_changes(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_unreadable_session_lists() -> Result<()> {
    use collaboration_central_conformance::portable_session_scenarios::person_session_list::unreadable_session_lists::{check_skip_reports, run_unreadable_session_lists};
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_unreadable_session_lists(&fixture).await;
    if outcome.is_ok() {
        fixture
            .inner
            .host
            .until_log("list=EndedSessionsSince")
            .await;
    }
    let lines = fixture.inner.host.captured_logs();
    fixture.close().await?;
    check_skip_reports(&lines, &outcome?)
}

/// `sessions/DEL-22` V21 on Cloudflare workerd.
#[tokio::test]
async fn workerd_person_session_list_parity_and_revocation() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_person_session_list_parity_and_revocation(&mut fixture).await;
    fixture.close().await?;
    outcome
}

/// `workspaces-boards-and-nudge/DEL-BN-1` V1 on Cloudflare workerd.
#[tokio::test]
async fn workerd_person_boards_and_nudge() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_person_boards_and_nudge(&mut fixture).await;
    fixture.close().await?;
    outcome
}

/// `sessions/DEL-22` R57 title race across a same-enrollment socket
/// replacement on Cloudflare workerd.
#[tokio::test]
async fn workerd_title_update_across_same_enrollment_replacement() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_title_update_across_same_enrollment_replacement(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_removed_manager_write_refusals() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let outcome = run_removed_manager_write_refusals(&mut fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_two_mac_vocabulary_downgrade_renewal_and_hibernation() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = collaboration_central_conformance::portable_session_scenarios::mac_vocabulary::run_two_mac_vocabulary_scenario(
        &fixture,
        true,
        || async {
            fixture.inner.host.c2_evict(&fixture.inner.organization).await?;
            Ok(())
        },
    )
    .await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_mac_vocabulary_header_table() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = collaboration_central_conformance::portable_session_scenarios::mac_vocabulary::header_table::run_mac_vocabulary_header_table(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_mac_without_vocabulary_header_closes_reopens_and_lists_closed() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = collaboration_central_conformance::portable_session_scenarios::mac_vocabulary::run_mac_without_vocabulary_header_closes_reopens_and_lists_closed(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_two_mac_tool_request_downgrade_and_pass_on() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = collaboration_central_conformance::portable_session_scenarios::mac_vocabulary::run_two_mac_tool_request_scenario(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_person_automation() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome = collaboration_central_conformance::portable_session_scenarios::person_automation::run_person_automation(&fixture).await;
    fixture.close().await?;
    outcome
}

#[path = "mail_batch_proofs.rs"]
mod mail_batch_proofs;
#[path = "portable_welcome.rs"]
mod portable_welcome;

#[tokio::test]
async fn workerd_machine_change_fan_out_and_control() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome=collaboration_central_conformance::portable_session_scenarios::machine_changes::fan_out_and_control(&fixture).await;
    fixture.close().await?;
    outcome
}

#[tokio::test]
async fn workerd_machine_change_alarm_push() -> Result<()> {
    let fixture = WorkerdPortableFixture::start().await?;
    let outcome =
        collaboration_central_conformance::portable_session_scenarios::machine_changes::alarm_push(
            &fixture,
            async || {
                fixture
                    .inner
                    .host
                    .c2_evict(&fixture.inner.organization)
                    .await?;
                Ok(())
            },
        )
        .await;
    fixture.close().await?;
    outcome
}
