use approval_request_protocol::RaiseReply;
use central_engine_model::{Context, DueEntry, EngineTime};
use central_storage::{
    BatchOutcome, EngineAlarmTimes, ReadOutcome, Statement, StatementBatch, StoreFailure,
};
use fleet_actor_identity::{
    AuthenticatedSession, SessionCallOutcome, SessionSecretSource, SessionService,
    SessionServiceError,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyingStore, ApprovalHolderAdmission, ApprovalHolderScope,
    ApprovalSession,
};
use fleet_identity_protocol::{
    HarnessKind, PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, SessionCreator, SessionKind, SessionSecret,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_machine_login::{
    MachineLoginService, link_authority::ValidatedMachineConnection, policy::DecisionTime,
};
use fleet_runtime_ports::{CentralStore, DueListQuery};
use workspace_ids::CentralSessionId;

use super::{
    approval_store_cases::{first_holder, register},
    fixtures::{key, provider, time},
    native_approval_store::{
        FIXTURE_WORKSPACE, NativeApprovalStoreFixture, NativeApprovalTransaction,
    },
};

pub(super) struct ReadOnlyApprovalStore {
    database: std::path::PathBuf,
    reads: std::sync::Mutex<Vec<Statement>>,
}

impl ReadOnlyApprovalStore {
    pub(super) fn new(store: &NativeApprovalStoreFixture) -> Self {
        Self {
            database: store.database_path(),
            reads: std::sync::Mutex::default(),
        }
    }

    pub(super) fn into_reads(self) -> Vec<Statement> {
        self.reads.into_inner().unwrap()
    }
}

struct FixtureIds;

impl fleet_runtime_ports::IdSource for FixtureIds {
    fn new_id(&self) -> uuid::Uuid {
        panic!("restoring a machine attachment never mints an ID")
    }
}

impl CentralStore for ReadOnlyApprovalStore {
    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("a read-only approval lookup never writes")
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        self.reads.lock().unwrap().push(statement.clone());
        NativeApprovalStoreFixture::read_authority_statement(&self.database, statement).await
    }

    async fn read_timed_due_entries(&self, _: DueListQuery) -> Result<Vec<DueEntry>, StoreFailure> {
        panic!("a read-only approval lookup never reads due work")
    }

    async fn engine_alarm_inputs(&self) -> Result<EngineAlarmTimes, StoreFailure> {
        panic!("a read-only approval lookup never reads alarm inputs")
    }

    async fn published_alarm(&self) -> Result<Option<EngineTime>, StoreFailure> {
        panic!("a read-only approval lookup never reads the published alarm")
    }
}

struct FixtureSessionSecret(u8);

impl SessionSecretSource for FixtureSessionSecret {
    fn new_session_secret(&mut self) -> Result<SessionSecret, SessionServiceError> {
        Ok(SessionSecret::from_bytes(&[self.0; 32]))
    }
}

pub(super) struct NativeSessionApprovalFixture {
    pub store: NativeApprovalStoreFixture,
    holder: ApprovalHolderScope,
    pub requester: ApprovalSession,
    pub machine: ValidatedMachineConnection,
    parent: CentralSessionId,
    presented: PresentedSessionSecret,
}

impl NativeSessionApprovalFixture {
    /// The parent session has no recorded parent: it passes requests on to People.
    pub async fn open() -> Self {
        Self::open_with(false).await
    }

    /// The parent session is itself a delegate of a grandparent session: it passes
    /// requests on to that session.
    pub async fn open_with_grandparent() -> Self {
        Self::open_with(true).await
    }

    async fn open_with(with_grandparent: bool) -> Self {
        let store = NativeApprovalStoreFixture::open_fresh().await;
        let holder = first_holder();
        register(&store, &holder).await;
        store
            .alter_fixture(include_str!("../fixtures/approval_machine_authority.sql"))
            .await;
        let attach = serde_json::from_value(serde_json::json!({
            "organizationId": holder.organization_id,
            "machineId": holder.run.enrollment.machine_id,
            "enrollmentId": holder.run.enrollment.enrollment_id,
            "clientId": holder.run.enrollment.enrollment_id,
            "effectiveExpiresAt": 86_400,
        }))
        .unwrap();
        let authority = ReadOnlyApprovalStore::new(&store);
        let result =
            MachineLoginService::for_organization(&authority, &holder.organization_id, &FixtureIds)
                .restore_link(&attach, DecisionTime { now_ms: 0 })
                .await
                .unwrap();
        let Ok(machine) = result else {
            panic!("the machine attachment must restore against the enrollment rows");
        };
        let (opened, _) = store
            .apply_on_loan(None, async |loan, _, ids| {
                let mut service = SessionService::in_transaction(loan);
                let mut context = Context { now: time(0), ids };
                let grandparent = if with_grandparent {
                    let (grandparent, _) = register_session(
                        &mut service,
                        &machine,
                        &mut context,
                        13,
                        "approval-grandparent",
                        SessionCreator::RouterOperator {},
                        SessionKind::Ordinary {},
                    )
                    .await;
                    Some(grandparent)
                } else {
                    None
                };
                let (parent, presented) = register_session(
                    &mut service,
                    &machine,
                    &mut context,
                    11,
                    "approval-parent",
                    SessionCreator::RouterOperator {},
                    SessionKind::Ordinary {},
                )
                .await;
                let (child, _) = register_session(
                    &mut service,
                    &machine,
                    &mut context,
                    12,
                    "approval-requester",
                    SessionCreator::Session {
                        session_id: parent.clone(),
                        presented: presented.clone(),
                    },
                    SessionKind::Delegate {
                        parent: parent.clone(),
                    },
                )
                .await;
                if let Some(grandparent) = &grandparent {
                    seed_delegate_edge(loan, &parent, grandparent).await;
                }
                Ok((parent, presented, child))
            })
            .await;
        let (_, (parent, presented, child)) = opened.unwrap();
        let requester = ApprovalSession {
            enrollment: holder.run.enrollment.clone(),
            session_id: child,
        };
        Self {
            store,
            holder,
            requester,
            machine,
            parent,
            presented,
        }
    }

    pub async fn raise(&self, number: u16) -> approval_request_protocol::ApprovalRequestId {
        let request = key(&self.holder.run, number);
        let raise = provider(&request, &self.requester, "Routed to a session");
        self.raise_custom(raise).await;
        request.request_id
    }

    pub fn holder_scope(&self) -> &ApprovalHolderScope {
        &self.holder
    }

    pub async fn raise_custom(&self, raise: approval_request_protocol::Raise) {
        let holder = ApprovalHolderAdmission::for_connection(
            &self.machine,
            self.holder.run.router_run.clone(),
        );
        let (raised, _) = self
            .store
            .apply_on_loan(None, async |loan, commit, ids| {
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    loan,
                    &ActorApprovalSessionFacts,
                    &self.store.clock,
                    ids,
                );
                store.raise_from_holder(&holder, Box::new(raise)).await
            })
            .await;
        let (proof, reply) = raised.unwrap();
        assert!(matches!(
            reply.take_fixture_reply(&proof).unwrap(),
            RaiseReply::Receipt { .. }
        ));
    }

    pub async fn authenticate(
        &self,
        loan: &mut NativeApprovalTransaction,
        context: &mut Context<'_>,
    ) -> Result<AuthenticatedSession, StoreFailure> {
        Ok(SessionService::in_transaction(loan)
            .authenticate_live_session(&self.machine, &self.parent, &self.presented, context)
            .await?
            .expect("the registered destination session authenticates"))
    }
}

/// Records `child` as a delegate of `parent`, as the shared conformance chain does: a
/// delegate cannot register a session itself, so a chain longer than one hop is seeded.
async fn seed_delegate_edge(
    loan: &mut NativeApprovalTransaction,
    child: &CentralSessionId,
    parent: &CentralSessionId,
) {
    sqlx::query(
        "UPDATE actor_machine_sessions SET session_kind='delegate', creator_kind='session',
         creator_actor_id=?1 WHERE central_session_id=?2",
    )
    .bind(parent.as_str())
    .bind(child.as_str())
    .execute(loan.executor())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO actor_delegates (delegate_session_id, parent_session_id, created_at, updated_at)
         SELECT central_session_id, ?1, created_at, updated_at FROM actor_machine_sessions
         WHERE central_session_id=?2",
    )
    .bind(parent.as_str())
    .bind(child.as_str())
    .execute(loan.executor())
    .await
    .unwrap();
}

async fn register_session(
    service: &mut SessionService<'_, NativeApprovalTransaction>,
    machine: &ValidatedMachineConnection,
    context: &mut Context<'_>,
    number: u8,
    agent_session_id: &str,
    creator: SessionCreator,
    session_kind: SessionKind,
) -> (CentralSessionId, PresentedSessionSecret) {
    let request = RegisterFleetSession {
        agent_session_id: agent_session_id.parse().unwrap(),
        workspace_id: Some(FIXTURE_WORKSPACE.parse().unwrap()),
        agent_program: HarnessKind::Codex,
        session_kind,
        creator,
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    };
    let registered = service
        .register(machine, request, context, &mut FixtureSessionSecret(number))
        .await
        .unwrap();
    let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    }) = registered
    else {
        panic!("expected a new registration, got {registered:?}");
    };
    assert_eq!(address.machine_id, *machine.machine_id());
    assert_eq!(address.session_id.as_str(), agent_session_id);
    (
        central_session_id,
        PresentedSessionSecret::Secret { secret },
    )
}
