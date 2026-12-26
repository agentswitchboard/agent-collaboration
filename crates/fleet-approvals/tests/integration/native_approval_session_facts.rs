use central_storage::StoreFailure;
use fleet_approvals::{ApprovalEnrollment, ApprovalRouting, ApprovalSession, ApprovalSessionFacts};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::WorkspaceId;

use super::{NativeApprovalStoreFixture, NativeApprovalTransaction, sql_failure};

/// The workspace owned by the native approval fixture's Central.
pub(in super::super) const FIXTURE_WORKSPACE: &str = "019ac19f-aa00-7000-8000-00000000a1f0";

pub struct StoredSessionFacts;

#[derive(sqlx::FromRow)]
struct StoredSessionRoute {
    parent_machine: Option<String>,
    parent_enrollment: Option<String>,
    parent_session: Option<String>,
}

impl ApprovalSessionFacts<NativeApprovalTransaction> for StoredSessionFacts {
    async fn session_initial_route(
        &self,
        transaction: &mut NativeApprovalTransaction,
        requester: &ApprovalSession,
    ) -> Result<Option<ApprovalRouting>, StoreFailure> {
        transaction
            .evidence
            .session_route_reads
            .push(requester.clone());
        let row = sqlx::query_as::<_, StoredSessionRoute>(
            "SELECT parent_machine, parent_enrollment, parent_session FROM fixture_sessions
             WHERE organization_id=?1 AND machine_id=?2 AND enrollment_id=?3 AND session_id=?4",
        )
        .bind(transaction.organization_id().as_str().to_owned())
        .bind(requester.enrollment.machine_id.as_str())
        .bind(requester.enrollment.enrollment_id.as_str())
        .bind(requester.session_id.as_str())
        .fetch_optional(&mut *transaction.transaction)
        .await
        .map_err(sql_failure)?;
        row.map(|route| {
            match (
                route.parent_machine,
                route.parent_enrollment,
                route.parent_session,
            ) {
                (None, None, None) => Ok(ApprovalRouting::Owner),
                (Some(machine), Some(enrollment), Some(session)) => Ok(ApprovalRouting::Delegate {
                    admitted_parent: ApprovalSession {
                        enrollment: ApprovalEnrollment {
                            machine_id: machine
                                .parse()
                                .map_err(|_| corrupt("fixture_sessions.parent_machine"))?,
                            enrollment_id: EnrollmentId::try_from(enrollment)
                                .map_err(|_| corrupt("fixture_sessions.parent_enrollment"))?,
                        },
                        session_id: session
                            .parse()
                            .map_err(|_| corrupt("fixture_sessions.parent_session"))?,
                    },
                }),
                _ => Err(corrupt("fixture_sessions.parent_route")),
            }
        })
        .transpose()
    }

    async fn next_approval_parent(
        &self,
        transaction: &mut NativeApprovalTransaction,
        session: &ApprovalSession,
    ) -> Result<Option<ApprovalSession>, StoreFailure> {
        match self.session_initial_route(transaction, session).await? {
            Some(ApprovalRouting::Owner) => Ok(None),
            Some(ApprovalRouting::Delegate { admitted_parent }) => Ok(Some(admitted_parent)),
            None => Err(corrupt("fixture_sessions.parent_route")),
        }
    }

    async fn session_is_live(
        &self,
        transaction: &mut NativeApprovalTransaction,
        session: &ApprovalSession,
    ) -> Result<bool, StoreFailure> {
        transaction
            .evidence
            .session_liveness_reads
            .push(session.clone());
        sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS(SELECT 1 FROM fixture_sessions
             WHERE organization_id=?1 AND machine_id=?2 AND enrollment_id=?3 AND session_id=?4 AND live=1)",
        )
        .bind(transaction.organization_id().as_str().to_owned())
        .bind(session.enrollment.machine_id.as_str())
        .bind(session.enrollment.enrollment_id.as_str())
        .bind(session.session_id.as_str())
        .fetch_one(&mut *transaction.transaction)
        .await
        .map(|live| live == 1)
        .map_err(sql_failure)
    }

    async fn live_session_workspace(
        &self,
        transaction: &mut NativeApprovalTransaction,
        session: &ApprovalSession,
    ) -> Result<Option<WorkspaceId>, StoreFailure> {
        transaction
            .evidence
            .session_liveness_reads
            .push(session.clone());
        let workspace = sqlx::query_scalar::<_, String>(
            "SELECT owner.workspace_id
             FROM fixture_sessions AS fixture
             JOIN actor_machine_sessions AS owner ON owner.central_session_id=fixture.session_id
                 AND owner.current_machine_id=fixture.machine_id AND owner.current_enrollment_id=fixture.enrollment_id
             WHERE fixture.organization_id=?1 AND fixture.machine_id=?2 AND fixture.enrollment_id=?3
                AND fixture.session_id=?4 AND fixture.live=1",
        )
        .bind(transaction.organization_id().as_str().to_owned())
        .bind(session.enrollment.machine_id.as_str())
        .bind(session.enrollment.enrollment_id.as_str())
        .bind(session.session_id.as_str())
        .fetch_optional(&mut *transaction.transaction)
        .await
        .map_err(sql_failure)?;
        workspace
            .map(|id| {
                id.parse()
                    .map_err(|_| corrupt("fixture_sessions.workspace_id"))
            })
            .transpose()
    }
}

impl NativeApprovalStoreFixture {
    pub async fn store_session(
        &self,
        organization: &OrganizationId,
        session: &ApprovalSession,
        parent: Option<&ApprovalSession>,
        live: bool,
    ) {
        let pool = self.reopen_pool().await;
        let mut transaction = pool.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO fixture_sessions VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT (organization_id,machine_id,enrollment_id,session_id)
             DO UPDATE SET live=excluded.live, parent_machine=excluded.parent_machine,
                 parent_enrollment=excluded.parent_enrollment, parent_session=excluded.parent_session",
        )
        .bind(organization.as_str())
        .bind(session.enrollment.machine_id.as_str())
        .bind(session.enrollment.enrollment_id.as_str())
        .bind(session.session_id.as_str())
        .bind(live)
        .bind(parent.map(|value| value.enrollment.machine_id.as_str()))
        .bind(parent.map(|value| value.enrollment.enrollment_id.as_str()))
        .bind(parent.map(|value| value.session_id.as_str()))
        .execute(&mut *transaction)
        .await
        .unwrap();

        // The approval decoder checks the immutable owner tuple even when
        // the fixture's applying loan controls current liveness independently.
        const AT: &str = "1970-01-01T00:00:00.000Z";
        sqlx::query(
            "INSERT INTO actor_identities (actor_id, actor_kind, created_at, updated_at)
             VALUES (?1, 'session', ?2, ?2) ON CONFLICT (actor_id) DO NOTHING",
        )
        .bind(session.session_id.as_str())
        .bind(AT)
        .execute(&mut *transaction)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id,
                 launch_agent_session_id, current_machine_id, current_enrollment_id,
                 current_agent_session_id, attachment_generation, workspace_id, agent_program, session_kind, creator_kind,
                 secret_hash, secret_binding_state, session_state, registered_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?1, ?2, ?3, ?1, 1, ?4, 'codex', 'ordinary', 'operator',
                 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA', 'unconfirmed', 'active', ?5, ?5, ?5)
             ON CONFLICT (central_session_id) DO NOTHING",
        )
        .bind(session.session_id.as_str())
        .bind(session.enrollment.machine_id.as_str())
        .bind(session.enrollment.enrollment_id.as_str())
        .bind(FIXTURE_WORKSPACE)
        .bind(AT)
        .execute(&mut *transaction)
        .await
        .unwrap();
        transaction.commit().await.unwrap();
        pool.close().await;
    }
}
