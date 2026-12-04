use central_engine_model::{
    AlarmInputs, DueBatchPolicy, DueListKind, DueRow, EngineTime, due_list_query,
};
use fleet_runtime_ports::Clock;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use super::{
    ApprovalTransactionEvidence, NativeApprovalStoreFixture, NativeApprovalTransaction,
    fixture_organization,
};

impl NativeApprovalStoreFixture {
    pub async fn due_rows(&self, cutoff: EngineTime, cap: usize) -> Vec<DueRow> {
        let pool = self.reopen_pool().await;
        let mut transaction = NativeApprovalTransaction {
            organization_id: fixture_organization(),
            sampled: self.clock.now(),
            transaction: pool.begin().await.unwrap(),
            fail_after_write: None,
            read_fault: None,
            evidence: ApprovalTransactionEvidence::default(),
        };
        let bounds = due_list_query(DueListKind::ApprovalExpiries, cutoff, cap).unwrap();
        let result = fleet_engine::read_timed_due_rows(&mut transaction, bounds)
            .await
            .unwrap();
        transaction.transaction.rollback().await.unwrap();
        pool.close().await;
        result
    }

    pub async fn read_alarm_times(&self) -> central_storage::EngineAlarmTimes {
        self.alter_fixture(include_str!("../fixtures/approval_alarm_provisioned.sql"))
            .await;
        let pool = self.reopen_pool().await;
        let mut transaction = NativeApprovalTransaction {
            organization_id: fixture_organization(),
            transaction: pool.begin().await.unwrap(),
            sampled: self.clock.now(),
            fail_after_write: None,
            read_fault: None,
            evidence: ApprovalTransactionEvidence::default(),
        };
        let times = fleet_engine::read_alarm_inputs(&mut transaction)
            .await
            .unwrap();
        transaction.transaction.rollback().await.unwrap();
        pool.close().await;
        times
    }

    pub async fn compare_due_table(
        &self,
        now: EngineTime,
        cutoff: EngineTime,
    ) -> Vec<fleet_engine::DueTableDifference> {
        let pool = self.reopen_pool().await;
        let mut transaction = NativeApprovalTransaction {
            organization_id: fixture_organization(),
            sampled: self.clock.now(),
            transaction: pool.begin().await.unwrap(),
            fail_after_write: None,
            read_fault: None,
            evidence: ApprovalTransactionEvidence::default(),
        };
        let inputs = AlarmInputs {
            now,
            last_batch_start: None,
            leftovers_beyond_cap: false,
            earliest_on_grid_due: None,
            earliest_legacy_due: None,
        };
        let policy = DueBatchPolicy::DEFAULT;
        let differences = fleet_engine::compare_due_table(
            &mut transaction,
            cutoff,
            policy.per_kind_cap,
            inputs,
            &policy,
        )
        .await
        .unwrap();
        transaction.transaction.rollback().await.unwrap();
        pool.close().await;
        differences
    }

    pub async fn seed_due_population(&self, waiting: i64) {
        let pool = self.reopen_pool().await;
        let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query(include_str!("../fixtures/approval_noise_requests.sql"))
            .bind(waiting)
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query(include_str!("../fixtures/approval_noise_provenance.sql"))
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query(include_str!("../fixtures/approval_noise_due_entries.sql"))
            .execute(&mut *transaction)
            .await
            .unwrap();
        transaction.commit().await.unwrap();
        pool.close().await;
    }

    pub async fn due_rows_with_progress(&self, cutoff: EngineTime) -> (Vec<DueRow>, u64) {
        let pool = self.reopen_pool().await;
        let mut transaction = NativeApprovalTransaction {
            organization_id: fixture_organization(),
            sampled: self.clock.now(),
            transaction: pool.begin().await.unwrap(),
            fail_after_write: None,
            read_fault: None,
            evidence: ApprovalTransactionEvidence::default(),
        };
        let bounds = due_list_query(DueListKind::ApprovalExpiries, cutoff, 1).unwrap();
        let warmed = fleet_engine::read_timed_due_rows(&mut transaction, bounds)
            .await
            .unwrap();
        let steps = Arc::new(AtomicU64::new(0));
        let observed = Arc::clone(&steps);
        transaction
            .transaction
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                observed.fetch_add(1, Ordering::Relaxed);
                true
            });
        let result = fleet_engine::read_timed_due_rows(&mut transaction, bounds)
            .await
            .unwrap();
        assert_eq!(result, warmed);
        transaction
            .transaction
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        transaction.transaction.rollback().await.unwrap();
        pool.close().await;
        (result, steps.load(Ordering::Relaxed))
    }
}
