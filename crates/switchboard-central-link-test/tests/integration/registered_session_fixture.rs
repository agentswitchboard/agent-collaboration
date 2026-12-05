//! Registered caller custody for the simulated socket fixtures.
#![expect(
    clippy::panic,
    reason = "Fail at a damaged fixture enrollment or binding."
)]
use std::sync::Arc;

use central_link_protocol::SessionRequestProof;
use central_storage::{AlarmUpdate, BatchOutcome, SqlValue, Statement, StatementBatch};
use collaboration_central_conformance::{
    session_link_scenarios::{
        SESSION_WORKSPACE, session_workspace_allowance_batch, session_workspace_batch,
    },
    workspace_schema_fixture::{fixture_session_binding, registered_session_rows_with_hash},
};
use collaboration_central_tokio::test_support::MachineLinkFixture;
use switchboard_message_custody::session_proof::{
    LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
    RequestSessionProofRefusal,
};
use workspace_ids::{CentralSessionId, SessionRef, WorkspaceId};

pub(super) async fn registered_fixture_session(
    central: &MachineLinkFixture,
    address: &SessionRef,
) -> SessionRequestProof {
    let owner = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let runtime = owner.runtime();
    let store = runtime.statement_host();
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let existing = store.read(Statement {
        sql: "SELECT central_session_id,secret_hash FROM actor_machine_sessions WHERE current_machine_id=? AND current_agent_session_id=?",
        args: vec![text(address.machine_id.as_str()), text(address.session_id.as_str())],
    }).await.unwrap();
    match existing.rows.as_slice() {
        [row] => {
            let [SqlValue::Text(id), SqlValue::Text(stored_hash)] = row.as_slice() else {
                panic!("invalid simulated session binding");
            };
            let (proof, hash) = fixture_session_binding(id.parse().unwrap());
            assert!(
                stored_hash == &hash,
                "the fixture must reopen its own binding"
            );
            proof
        }
        [] => {
            let workspace: WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
            let directory = store
                .read(Statement {
                    sql: "SELECT workspace_id FROM directory_workspaces WHERE workspace_id=?",
                    args: vec![text(workspace.as_str())],
                })
                .await
                .unwrap();
            let allowance = if directory.rows.is_empty() {
                session_workspace_batch(address.machine_id.as_str())
            } else {
                session_workspace_allowance_batch(address.machine_id.as_str())
            };
            assert!(matches!(
                store.run_batch(allowance).await.unwrap(),
                BatchOutcome::Applied { .. }
            ));
            let row = store.read(Statement {
                sql: "SELECT a.approval_id FROM login_machine_approvals a JOIN login_machines m ON m.machine_id=a.machine_id WHERE a.machine_id=? AND a.state='enrolled' AND m.state='enrolled' AND a.base_generation+1=m.enrollment_generation",
                args: vec![text(address.machine_id.as_str())],
            }).await.unwrap();
            let [row] = row.rows.as_slice() else {
                panic!("expected the fixture machine's active enrollment");
            };
            let [SqlValue::Text(enrollment)] = row.as_slice() else {
                panic!("invalid fixture enrollment");
            };
            let enrollment = enrollment.clone().try_into().unwrap();
            let actor: CentralSessionId = runtime.mint().unwrap();
            let (proof, hash) = fixture_session_binding(actor.clone());
            let statements = registered_session_rows_with_hash(
                &actor,
                address,
                &enrollment,
                &workspace,
                runtime.now().unwrap(),
                &hash,
            )
            .to_vec();
            assert!(matches!(
                store
                    .run_batch(StatementBatch {
                        statements,
                        alarm: AlarmUpdate::Unchanged,
                    })
                    .await
                    .unwrap(),
                BatchOutcome::Applied { .. }
            ));
            proof
        }
        _ => panic!("ambiguous simulated session binding"),
    }
}

struct SimulatedSessionProof {
    sessions: Vec<(SessionRef, SessionRequestProof)>,
}

impl RequestSessionProofProvider for SimulatedSessionProof {
    fn current_local_binding<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call> {
        Box::pin(async move {
            self.sessions
                .iter()
                .any(|(candidate, _)| candidate == address)
                .then_some(())
                .ok_or(RequestSessionProofRefusal::NotRegistered)
        })
    }

    fn current_proof<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> RequestSessionProofFuture<'call> {
        Box::pin(async move {
            self.sessions
                .iter()
                .find(|(candidate, _)| candidate == address)
                .map(|(_, proof)| proof.clone())
                .ok_or(RequestSessionProofRefusal::NotRegistered)
        })
    }
}

pub(super) async fn fixture_custody_proof(
    central: &MachineLinkFixture,
    address: &SessionRef,
) -> Arc<dyn RequestSessionProofProvider> {
    fixture_custody_proofs(central, std::slice::from_ref(address)).await
}

pub(super) async fn fixture_custody_proofs(
    central: &MachineLinkFixture,
    addresses: &[SessionRef],
) -> Arc<dyn RequestSessionProofProvider> {
    let mut sessions = Vec::with_capacity(addresses.len());
    for address in addresses {
        sessions.push((
            address.clone(),
            registered_fixture_session(central, address).await,
        ));
    }
    Arc::new(SimulatedSessionProof { sessions })
}
