//! The applying store's check that an offered ending names the holder it is applied for
//! (guard map G79).
//!
//! Every caller applies a request under the holder scope its row was stored with, so the
//! reducer's ending offer always names that holder. This test calls the store's private
//! application directly with another holder's scope, the one input no caller passes. The
//! check fails before the store reads or writes anything, so the loan is never used.
use std::{convert::Infallible, future::Future, pin::Pin};

use approval_request_protocol::{
    ApprovalOffer, CentralTime, Label, OfferedOption, OfferedOptionId, OfferedOptions,
    OptionEffect, OptionLifetime, ProviderHolder, Raise, Title,
};
use central_engine_model::{Context, IdSource, Machine};
use central_storage::{CorruptReason, ReadOutcome, Statement, StoreFailure};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use fleet_runtime_ports::{Clock, SyncTime};
use sqlx::{Connection, Sqlite, SqliteConnection};
use workspace_ids::ActorIdentityId;

use super::{ApprovalApplyFailure, ApprovalApplyingStore};
use crate::{
    ApprovalActor, ApprovalCommitOwner, ApprovalCommitScope, ApprovalEnrollment,
    ApprovalEnrollmentScope, ApprovalEnrollmentStanding, ApprovalEvent, ApprovalHolderScope,
    ApprovalLifecycle, ApprovalRequestKey, ApprovalRequestRowId, ApprovalRouting, ApprovalRun,
    ApprovalState, ApprovalStoreTransaction, ProviderSessionAvailability, RaiseAdmission,
    complete_approval_commit,
};

const HOUR: i64 = 3_600_000;

fn id(suffix: u16) -> String {
    format!("019ac19f-aa00-7000-8000-00000000{suffix:04x}")
}

fn time(at: i64) -> CentralTime {
    CentralTime::from_timestamp_millis(at).unwrap()
}

fn run(router_run: u16) -> ApprovalRun {
    ApprovalRun {
        enrollment: ApprovalEnrollment {
            machine_id: id(0x7201).parse().unwrap(),
            enrollment_id: EnrollmentId::try_from(id(0x7202)).unwrap(),
        },
        router_run: id(router_run).parse().unwrap(),
    }
}

fn option(number: u8, effect: OptionEffect) -> OfferedOption {
    OfferedOption {
        id: OfferedOptionId::new(number).unwrap(),
        label: Label::new(format!("Option {number}")).unwrap(),
        effect,
        lasts: OptionLifetime::ThisRequest {},
    }
}

fn provider_raise(key: &ApprovalRequestKey) -> Raise {
    Raise::ProviderApproval {
        request_id: key.request_id.clone(),
        holder: ProviderHolder {
            session_id: id(0x7203).parse().unwrap(),
            router_run: key.run.router_run.clone(),
        },
        offer: ApprovalOffer {
            title: Title::new("Owed ending").unwrap(),
            description: None,
            subject: None,
            options: OfferedOptions::new(vec![
                option(1, OptionEffect::Allow),
                option(2, OptionEffect::Decline),
            ])
            .unwrap(),
        },
    }
}

struct NoIds;

impl IdSource for NoIds {
    fn next_id(&mut self) -> uuid::Uuid {
        panic!("replaying an owed ending mints no id")
    }
}

fn transition(state: &ApprovalState, event: ApprovalEvent, at: i64) -> ApprovalState {
    ApprovalLifecycle::transition(
        state,
        event,
        &mut Context {
            now: time(at),
            ids: &mut NoIds,
        },
    )
    .unwrap()
    .0
}

/// A request raised at time zero and timed out at its deadline, its ending still owed.
fn owed_timeout(key: &ApprovalRequestKey) -> ApprovalState {
    let waiting = transition(
        &ApprovalState::Unraised,
        ApprovalEvent::Raise {
            key: key.clone(),
            raise: Box::new(provider_raise(key)),
            routing: ApprovalRouting::Owner,
            admission: RaiseAdmission {
                provider_session: ProviderSessionAvailability::Live,
                outstanding: 0,
            },
        },
        0,
    );
    transition(
        &waiting,
        ApprovalEvent::Alarm {
            deadline: time(HOUR),
        },
        HOUR,
    )
}

/// A lent transaction the guard under test must refuse before using.
struct UnusedLoan {
    connection: SqliteConnection,
    organization: OrganizationId,
}

impl CentralTransaction for UnusedLoan {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut self.connection
    }

    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

impl OrganizationTransaction for UnusedLoan {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization
    }
}

impl ApprovalStoreTransaction for UnusedLoan {
    async fn read_approval_statement(
        &mut self,
        _statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        panic!("replaying an owed ending reads nothing")
    }

    async fn execute_approval_statement(
        &mut self,
        _statement: Statement,
    ) -> Result<u64, StoreFailure> {
        panic!("replaying an owed ending writes nothing")
    }

    async fn approval_enrollment_standing(
        &mut self,
        _scope: &ApprovalEnrollmentScope,
    ) -> Result<ApprovalEnrollmentStanding, StoreFailure> {
        panic!("replaying an owed ending reads no enrollment")
    }

    async fn approval_decision_caller(
        &mut self,
        _organization: &OrganizationId,
        _actor: &ApprovalActor,
    ) -> Result<ActorIdentityId, StoreFailure> {
        panic!("replaying an owed ending resolves no caller")
    }
}

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(HOUR + 1)
    }
}

type OfferedEndings = Result<usize, ApprovalApplyFailure>;

/// Replays one holder's owed ending while applying under `applied_under`.
struct ReplayOwedEnding {
    holder_run: ApprovalRun,
    applied_under: ApprovalHolderScope,
}

impl ApprovalCommitOwner<OfferedEndings> for ReplayOwedEnding {
    type Error = Infallible;
    type Commit = Pin<Box<dyn Future<Output = Result<OfferedEndings, Infallible>>>>;

    fn apply_and_commit(self, scope: ApprovalCommitScope) -> Self::Commit {
        Box::pin(async move {
            let key = ApprovalRequestKey {
                run: self.holder_run,
                request_id: id(0x7204).parse().unwrap(),
            };
            let owed = owed_timeout(&key);
            let mut loan = UnusedLoan {
                connection: SqliteConnection::connect("sqlite::memory:").await.unwrap(),
                organization: self.applied_under.organization_id.clone(),
            };
            let mut ids = NoIds;
            let mut store =
                ApprovalApplyingStore::new(&scope, &mut loan, &(), &FixedClock, &mut ids);
            let row = ApprovalRequestRowId::parse(&id(0x7205)).unwrap();
            Ok(store
                .apply_request_event(
                    Some(&row),
                    &self.applied_under,
                    &owed,
                    ApprovalEvent::Reoffer,
                    time(HOUR + 1),
                )
                .await
                .map(|applied| applied.ending_offers.len()))
        })
    }
}

#[tokio::test]
async fn an_ending_offered_for_another_holder_is_corrupt() {
    // Arrange
    let other_holder = ApprovalHolderScope {
        organization_id: OrganizationId::try_from(id(0x7200)).unwrap(),
        run: run(0x7207),
    };
    let owner = ReplayOwedEnding {
        holder_run: run(0x7206),
        applied_under: other_holder,
    };

    // Act
    let (_, applied) = complete_approval_commit(owner).await.unwrap();

    // Assert
    assert!(
        matches!(
            &applied,
            Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            })) if column == "approval_requests.ending_holder"
        ),
        "an ending offered for another holder was applied under this holder: {applied:?}"
    );
}
