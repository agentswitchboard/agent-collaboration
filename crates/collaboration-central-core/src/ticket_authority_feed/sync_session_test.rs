//! Compare uninterrupted delivery with a lost in-memory tracker at generated log cuts.
use super::*;
use central_engine_test_support::{reach::ReachTracker, sqlite::key};
use central_storage::{BatchOutcome, ReadOutcome, SqlValue, Statement, StatementBatch};
use fleet_runtime_ports::{DueEntry, DueListQuery};
use fleet_signin::revocation_log::{
    AllowanceAuthorityChange, CentralRevocationEvent as Event, MembershipAuthorityChange,
    OrganizationFloorAuthorityState, OrganizationFloorChange, PersonFloorAuthorityState,
    PersonFloorChange,
};
use fleet_signin::ticket_authority::{FeedReception, FeedStatus, TicketAuthorityFeed};
use hegel::generators as gs;
use sqlx::{Column as _, Connection as _, Row as _, SqliteConnection};
use tokio::sync::Mutex;
use workspace_model::workspace_membership::{MembershipState, WorkspaceRole};

// Only the read side is under test. SQLite views materialize the most recent owning
// values from a history so test fixtures cannot disagree with their log.
struct History(Mutex<SqliteConnection>);

impl History {
    async fn new() -> Self {
        let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql("
          CREATE TABLE central_revocation_log(seq INTEGER PRIMARY KEY, event_kind TEXT, payload_json TEXT);
          CREATE VIEW workspace_members AS SELECT
            payload_json ->> 'workspace_id' workspace_id, payload_json ->> 'person_id' person_id,
            max(payload_json ->> 'workspace_auth_epoch') workspace_auth_epoch,
            payload_json ->> 'state' state, payload_json ->> 'role' role
            FROM central_revocation_log WHERE event_kind='membership_changed' GROUP BY 1,2;
          CREATE VIEW login_machine_allowances AS SELECT
            payload_json ->> 'machine_id' machine_id, payload_json ->> 'workspace_id' workspace_id,
            max(payload_json ->> 'allowance_generation') allowance_generation,
            payload_json ->> 'state' state
            FROM central_revocation_log WHERE event_kind='allowance_changed' GROUP BY 1,2;
          CREATE VIEW signin_person_authorization_floors AS SELECT
            payload_json ->> 'person_id' id, 'org' organization_id, payload_json ->> 'person_id' person_id,
            max(payload_json ->> 'minimum_revision') minimum_revision, payload_json ->> 'state' state
            FROM central_revocation_log WHERE event_kind='person_floor_changed' GROUP BY 3;
        ").execute(&mut db).await.unwrap();
        Self(Mutex::new(db))
    }

    async fn commit(&self, event: &Event) {
        sqlx::query("INSERT INTO central_revocation_log(event_kind,payload_json) VALUES (?,?)")
            .bind(event.event_kind())
            .bind(serde_json::to_string(event).unwrap())
            .execute(&mut *self.0.lock().await)
            .await
            .unwrap();
    }
}

impl CentralStore for History {
    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let mut query = sqlx::query(statement.sql);
        for arg in statement.args {
            query = match arg {
                SqlValue::Integer(n) => query.bind(n.get()),
                SqlValue::Text(s) => query.bind(s),
                _ => return Err(StoreFailure::Unavailable),
            };
        }
        let fetched = query.fetch_all(&mut *self.0.lock().await).await.unwrap();
        let columns = fetched
            .first()
            .map(|row| row.columns().iter().map(|c| c.name().to_owned()).collect())
            .unwrap_or_default();
        let rows = fetched
            .iter()
            .map(|row| {
                (0..row.len())
                    .map(|idx| {
                        if let Ok(text) = row.try_get::<String, _>(idx) {
                            SqlValue::Text(text)
                        } else {
                            SqlValue::Integer(row.get::<i64, _>(idx).try_into().unwrap())
                        }
                    })
                    .collect()
            })
            .collect();
        Ok(ReadOutcome { columns, rows })
    }

    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }
    async fn read_timed_due_entries(&self, _: DueListQuery) -> Result<Vec<DueEntry>, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }
    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }
    async fn published_alarm(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }
}

fn membership(person: u32, workspace: u32, epoch: u64) -> Event {
    Event::MembershipChanged(MembershipAuthorityChange {
        person_id: key(person).parse().unwrap(),
        workspace_id: key(workspace).parse().unwrap(),
        workspace_auth_epoch: epoch,
        state: MembershipState::Active,
        role: if epoch == 1 {
            WorkspaceRole::WorkspaceManager
        } else {
            WorkspaceRole::WorkspaceOperator
        },
    })
}

fn allowance(workspace: u32, generation: u64) -> Event {
    Event::AllowanceChanged(AllowanceAuthorityChange {
        machine_id: key(1).parse().unwrap(),
        workspace_id: key(workspace).parse().unwrap(),
        allowance_generation: generation,
        state: if generation == 1 {
            AllowanceAuthorityState::Active
        } else {
            AllowanceAuthorityState::Withdrawn
        },
    })
}

fn revision(person: u32, rev: i64) -> Event {
    Event::PersonFloorChanged(PersonFloorChange {
        person_id: key(person).parse().unwrap(),
        minimum_revision: rev,
        state: PersonFloorAuthorityState::Active,
    })
}

struct Subscriber {
    session: TicketAuthoritySyncSession,
    receiver: TicketAuthorityFeed,
}

impl Subscriber {
    fn empty(scope: TicketAuthorityScope) -> Self {
        let sync_id = key(2).parse::<TicketAuthoritySyncId>().unwrap();
        let session = TicketAuthoritySyncSession {
            sync_id: sync_id.clone(),
            tracker: ScopeTracker::new(scope),
            cursor: 0,
            stream_seq: 0,
        };
        let mut receiver = TicketAuthorityFeed::default();
        receiver.begin(sync_id.clone());
        for frame in session.chunks(0, vec![], vec![]) {
            assert!(matches!(
                receiver.receive(frame),
                FeedReception::Applied { .. }
            ));
        }
        assert!(matches!(
            receiver.receive(TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
                sync_id,
                last_stream_seq: 0,
                ready_durable_seq: 0
            })),
            FeedReception::Applied {
                became_ready: true,
                ..
            }
        ));
        Self { session, receiver }
    }

    async fn advance(&mut self, store: &History) {
        let mut expected = self.session.stream_seq;
        for frame in self.session.advance(store, "org").await.unwrap() {
            expected += 1;
            assert!(
                matches!(&frame,TicketAuthorityFeedFrame::Push(push) if push.stream_seq == expected)
            );
            let result = self.receiver.receive(frame);
            assert!(
                matches!(result, FeedReception::Applied { .. }),
                "{result:?}"
            );
        }
        assert_eq!(
            self.receiver.status(),
            FeedStatus::Ready {
                applied_stream_seq: expected
            }
        );
    }
}

async fn exercise(
    scope: TicketAuthorityScope,
    history: &[Event],
    cuts: &[usize],
    reach: &mut ReachTracker,
) {
    let store = History::new().await;
    let mut continuous = Subscriber::empty(scope.clone());
    let mut cold = Subscriber::empty(scope.clone());
    let mut offset = 0;
    for &end in cuts {
        let cursor = cold.session.persisted_cursor();
        let encoded = serde_json::to_vec(&cursor).unwrap();
        for event in &history[offset..end] {
            store.commit(event).await;
            continuous.advance(&store).await;
        }
        cold.session = TicketAuthoritySyncSession::rehydrate(
            &store,
            serde_json::from_slice(&encoded).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(cold.session.persisted_cursor(), cursor);
        cold.advance(&store).await;
        assert_eq!(cold.session.cursor, continuous.session.cursor);
        assert_eq!(
            cold.receiver.ready_table(),
            continuous.receiver.ready_table(),
            "{scope:?} replay {offset}..{end}"
        );
        if offset == end {
            reach.mark("no delta");
        }
        let machine = matches!(scope, TicketAuthorityScope::Machine { .. });
        if machine && offset == 7 && end == 9 {
            reach.mark("person floor before unrelated membership");
        }
        if machine && offset == 9 && end == 10 {
            reach.mark("machine workspace");
        }
        if machine && offset == 10 && end == 11 {
            reach.mark("machine person");
        }
        if !machine && offset == 11 && end == 12 {
            reach.mark("person workspace");
        }
        if offset <= 12 && end > 12 {
            reach.mark("demotion");
        }
        if offset <= 13 && end > 13 {
            reach.mark("withdrawal");
        }
        if end == history.len() {
            reach.mark("key lifecycle");
        }
        offset = end;
    }
    let mut invalid = cold.session.persisted_cursor();
    invalid.cursor += 1;
    assert!(matches!(
        TicketAuthoritySyncSession::rehydrate(&store, invalid).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    reach.mark("future cursor");
}

#[test]
fn hegel_rehydrated_ticket_authority_matches_uninterrupted_delivery() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = ReachTracker::new(&[
        "no delta",
        "person floor before unrelated membership",
        "machine workspace",
        "machine person",
        "person workspace",
        "demotion",
        "withdrawal",
        "key lifecycle",
        "future cursor",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let kid = key(20);
        let revision_number = case.draw(gs::integers::<i64>().min_value(2).max_value(5000));
        let history = vec![
            revision(3, 1),
            membership(3, 10, 1),
            allowance(10, 1),
            revision(4, 1),
            membership(4, 11, 1),
            revision(5, 1),
            allowance(12, 1),
            revision(3, revision_number),
            membership(3, 13, 1),
            allowance(11, 1),
            membership(5, 10, 1),
            membership(3, 12, 1),
            membership(3, 10, 2),
            allowance(10, 2),
            Event::OrganizationFloorChanged(OrganizationFloorChange {
                minimum_revision: revision_number,
                state: OrganizationFloorAuthorityState::Stopped,
            }),
            Event::TicketKeyStaged {
                kid: kid.clone(),
                public_key_b64url: URL_SAFE_NO_PAD.encode([42; 1952]),
            },
            Event::TicketKeyActivated { kid: kid.clone() },
            Event::TicketKeyGraced { kid: kid.clone() },
            if case.draw(gs::booleans()) {
                Event::TicketKeyRevoked { kid }
            } else {
                Event::TicketKeyRetired { kid }
            },
        ];
        let mut cuts = Vec::new();
        for i in 1..history.len() {
            if case.draw(gs::booleans()) {
                cuts.push(i);
                if case.draw(gs::booleans()) {
                    cuts.push(i);
                }
            }
        }
        cuts.push(history.len());
        let machine = key(1).parse::<workspace_ids::MachineId>().unwrap();
        for scope in [
            TicketAuthorityScope::Machine {
                machine: machine.clone(),
            },
            TicketAuthorityScope::PersonOnMachine {
                person: key(3).parse().unwrap(),
                machine,
            },
        ] {
            runtime.block_on(exercise(scope, &history, &cuts, &mut reach));
        }
    })
    .settings(hegel::Settings::new().test_cases(100))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

#[tokio::test]
async fn regressed_durable_cut_rejects_live_and_opening_feeds() {
    let store = History::new().await;
    let mut session = Subscriber::empty(TicketAuthorityScope::Machine {
        machine: key(1).parse().unwrap(),
    })
    .session;
    assert!(session.advance(&store, "org").await.unwrap().is_empty());
    session.cursor = 1;
    let expected = fleet_runtime_ports::workspace_decode_error::corrupt("ticket_feed_cursor");
    assert!(matches!(session.advance(&store, "org").await, Err(error) if error == expected));
    let opening = OpeningTicketAuthoritySession {
        session,
        snapshot: Vec::new(),
    };
    assert!(
        matches!(opening.catch_up(&store, "org").await, Err(SessionOpenFailure::Store(error)) if error == expected)
    );
}
