//! The joined board's two sessions register through its real Mac link.

use std::{future::ready, sync::OnceLock, time::Duration};

use central_link_protocol::{SessionRequestProof, session_lifecycle_rpc::RegisterFleetSessionRpc};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_tokio::test_support::MachineLinkFixture;
use fleet_identity_protocol::RegisterFleetSessionReply;
use router_clock::RuntimeClock;
use serde_json::json;
use switchboard_message_custody::session_proof::{
    LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
    RequestSessionProofRefusal,
};
use switchboard_message_system::{CentralWorkOutcome, test_support::RunningFixtureMac};
use workspace_ids::{MachineId, SessionRef, WorkspaceId};

pub(super) async fn seed_home_workspace(central: &MachineLinkFixture, workspace: &WorkspaceId) {
    let owner = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let at = central
        .clock
        .utc_now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let outcome = owner.runtime().statement_host().run_batch(StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Release board','active',?,?)",
                args: vec![SqlValue::Text(workspace.to_string()), SqlValue::Text(at.clone()), SqlValue::Text(at)],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    }).await.unwrap();
    assert!(matches!(outcome, BatchOutcome::Applied { .. }));
    let standing =
        collaboration_central_conformance::session_link_scenarios::enrolled_owner_standing(
            workspace.as_str(),
        );
    let applied = owner
        .runtime()
        .statement_host()
        .run_batch(standing)
        .await
        .unwrap();
    assert!(matches!(applied, BatchOutcome::Applied { .. }));
}

#[derive(Default)]
pub(super) struct BoardSessionBindings {
    registered: OnceLock<[(SessionRef, SessionRequestProof); 2]>,
}

impl BoardSessionBindings {
    pub(super) async fn register(
        &self,
        central: &MachineLinkFixture,
        mac: &RunningFixtureMac,
        machine: &MachineId,
        workspace: &WorkspaceId,
        names: [&str; 2],
    ) {
        let mut bindings = Vec::with_capacity(names.len());
        for name in names {
            let outcome = mac.system.central_calls().call::<RegisterFleetSessionRpc>(
                central.organization_id.clone(),
                serde_json::from_value(json!({
                    "agentSessionId":name,"workspaceId":workspace,"creator":{"kind":"routerOperator"},
                    "agentProgram":"codex","sessionKind":{"kind":"ordinary"},"mode":{"kind":"initial"},
                })).unwrap(),
                central.clock.monotonic_now().after(Duration::from_secs(10)),
            ).await;
            let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
                central_session_id,
                secret,
                ..
            }) = outcome
            else {
                panic!("Central did not register the joined board session {name}");
            };
            let address = SessionRef {
                machine_id: machine.clone(),
                session_id: name.parse().unwrap(),
            };
            bindings.push((
                address,
                SessionRequestProof {
                    central_session_id,
                    secret,
                },
            ));
        }
        self.registered.set(bindings.try_into().unwrap()).unwrap();
    }

    fn binding(
        &self,
        address: &SessionRef,
    ) -> Result<&SessionRequestProof, RequestSessionProofRefusal> {
        self.registered
            .get()
            .and_then(|bindings| bindings.iter().find(|(candidate, _)| candidate == address))
            .map(|(_, proof)| proof)
            .ok_or(RequestSessionProofRefusal::NotRegistered)
    }
}

impl RequestSessionProofProvider for BoardSessionBindings {
    fn current_local_binding<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call> {
        Box::pin(ready(self.binding(address).map(|_| ())))
    }

    fn current_proof<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> RequestSessionProofFuture<'call> {
        Box::pin(ready(self.binding(address).cloned()))
    }
}
