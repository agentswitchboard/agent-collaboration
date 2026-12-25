use super::{DisplayActorRecord, WorkspaceAccess, display_records, text};
use central_storage::{
    BatchOutcome, ReadOutcome, SqlValue, Statement, StatementBatch, StoreCall, StoreFailure,
    StoreReply,
};
use fleet_contracts::UnknownActorReason::{BindingGone, Contradictory, NoDisplayForm, NoIdentity};
use fleet_runtime_ports::{CentralStore, Clock, SyncTime, WorkspaceStores};
use std::sync::Arc;
use workspace_model::{ActorIdentityId, ActorRef, RefusalReason};

fn actor(serial: u16) -> ActorIdentityId {
    format!("019ac1b0-0000-7000-8000-{serial:012x}")
        .parse()
        .unwrap()
}

fn rows(rows: Vec<Vec<SqlValue>>) -> ReadOutcome {
    ReadOutcome {
        columns: [
            "actor_id",
            "actor_kind",
            "machine_id",
            "agent_session_id",
            "session_title",
            "person_id",
        ]
        .map(str::to_owned)
        .to_vec(),
        rows,
    }
}

#[test]
fn display_faults_are_local_unless_the_actor_id_cannot_be_matched() {
    let session = vec![
        text(actor(1)),
        text("session"),
        text(actor(2)),
        text("agent"),
        text("Title"),
        SqlValue::Null,
    ];
    let mut untitled = session.clone();
    untitled[0] = text(actor(3));
    untitled[3] = text("other");
    untitled[4] = SqlValue::Null;
    let person = vec![
        text(actor(4)),
        text("person"),
        SqlValue::Null,
        SqlValue::Null,
        SqlValue::Null,
        text(actor(5)),
    ];
    let records = display_records(
        &[actor(1), actor(3), actor(4), actor(6)],
        rows(vec![session.clone(), untitled, person.clone()]),
    )
    .unwrap();
    assert_eq!(records[&actor(6)], DisplayActorRecord::Unknown(NoIdentity));
    assert_eq!(
        records[&actor(4)],
        DisplayActorRecord::Person {
            person_id: actor(5).as_str().parse().unwrap()
        }
    );
    for (id, name, title) in [(1, "agent", Some("Title".to_owned())), (3, "other", None)] {
        assert_eq!(
            records[&actor(id)],
            DisplayActorRecord::AgentSession {
                session: workspace_ids::SessionRef {
                    machine_id: actor(2).as_str().parse().unwrap(),
                    session_id: name.parse().unwrap()
                },
                title
            }
        );
    }
    for (mut row, index, bad) in [
        (session.clone(), 1, text("bogus")),
        (session.clone(), 2, SqlValue::Null),
        (session.clone(), 3, text("")),
        (session.clone(), 4, SqlValue::Blob(vec![0])),
        (session.clone(), 4, text("")),
        (session.clone(), 4, text("bad\0title")),
        (session.clone(), 4, text("界".repeat(342))),
        (person.clone(), 2, text(actor(7))),
        (session.clone(), 5, text(actor(7))),
        (person.clone(), 5, text("broken")),
    ] {
        row[index] = bad;
        let id = if row[0] == text(actor(1)) {
            actor(1)
        } else {
            actor(4)
        };
        let records = display_records(std::slice::from_ref(&id), rows(vec![row])).unwrap();
        assert_eq!(records[&id], DisplayActorRecord::Unknown(Contradictory));
    }
    for (kind, reason) in [
        ("session", BindingGone),
        ("person", BindingGone),
        ("workspace_bot", NoDisplayForm),
        ("other", Contradictory),
    ] {
        let row = vec![
            text(actor(6)),
            text(kind),
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Null,
        ];
        let records = display_records(
            &[actor(1), actor(4), actor(6)],
            rows(vec![session.clone(), row, person.clone()]),
        )
        .unwrap();
        assert_eq!(records[&actor(6)], DisplayActorRecord::Unknown(reason));
        assert!(matches!(
            records[&actor(1)],
            DisplayActorRecord::AgentSession { .. }
        ));
        assert!(matches!(
            records[&actor(4)],
            DisplayActorRecord::Person { .. }
        ));
    }
    for row in [person, vec![SqlValue::Null], vec![text("invalid")]] {
        assert!(matches!(
            display_records(&[actor(1)], rows(vec![row])),
            Err(StoreFailure::Corrupt { .. })
        ));
    }
    assert!(matches!(
        display_records(&[actor(1)], rows(vec![session.clone(), session])),
        Err(StoreFailure::Corrupt { .. })
    ));
}

#[derive(Clone)]
struct EmptyStore;
impl Clock for EmptyStore {
    fn now(&self) -> SyncTime {
        panic!("no clock reads")
    }
}
impl WorkspaceStores for EmptyStore {
    async fn call_workspace(
        &self,
        _: &workspace_ids::WorkspaceId,
        _: StoreCall,
    ) -> Result<StoreReply, StoreFailure> {
        panic!("no workspace calls")
    }
}
impl CentralStore for EmptyStore {
    async fn read(&self, _: Statement) -> Result<ReadOutcome, StoreFailure> {
        Ok(rows(vec![]))
    }
    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("no writes")
    }
    async fn read_timed_due_entries(
        &self,
        _: fleet_runtime_ports::DueListQuery,
    ) -> Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure> {
        panic!("no timers")
    }
    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        panic!("no alarms")
    }
    async fn published_alarm(
        &self,
    ) -> Result<Option<fleet_runtime_ports::EngineTime>, StoreFailure> {
        panic!("no alarms")
    }
}

#[tokio::test]
async fn missing_historical_identity_never_resolves_as_a_recipient() {
    let runtime = fleet_runtime::FleetRuntime::open(
        actor(9).to_string().try_into().unwrap(),
        Arc::new(EmptyStore),
        EmptyStore,
        Arc::new(EmptyStore),
        Arc::new(fleet_runtime::ClockIds::new(EmptyStore)),
        Arc::default(),
        Arc::new(|_| {}),
    );
    let access = WorkspaceAccess::new(&runtime);
    let ids = [actor(1), actor(1)];
    assert_eq!(
        access
            .display_actor_records(&ids)
            .await
            .unwrap()
            .get(&actor(1)),
        Some(&DisplayActorRecord::Unknown(NoIdentity))
    );
    assert!(matches!(
        access.actor_views(&ids).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(!access.named_actor(&actor(1)).await.unwrap());
    assert_eq!(
        access
            .resolve_actor_ref(&ActorRef::Actor(actor(1)), &actor(2))
            .await
            .unwrap(),
        Err(RefusalReason::UnknownActor {
            actor_identity_id: actor(1)
        })
    );
}
