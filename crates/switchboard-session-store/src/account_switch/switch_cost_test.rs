use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_account_switch::machine::Route;

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture errors propagate and cost assertions identify the failing operation."
)]
async fn switch_cost_is_independent_of_unrelated_sessions() -> Result<(), Box<dyn std::error::Error>>
{
    let mut first = None;
    for size in [100, 5000] {
        let root = tempfile::tempdir()?;
        let mut store =
            ProviderOperationStore::open(&root.path().join("provider-operations.sqlite")).await?;
        sqlx::query("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?)
            INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms)
            SELECT 'service','claude-local','session-'||i,'/fixture','{}','{}','{}',1 FROM n").bind(size).execute(store.connection_mut().await?).await?;
        sqlx::query("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?)
            INSERT INTO session_account_switch_receipts SELECT printf('01890f2e-7b4c-7cc0-98c4-%012x',i),'session-'||i,printf('01890f2e-7b4c-7cc0-98c4-%012x',i),'digest','{}',1,1 FROM n")
            .bind(size).execute(store.connection_mut().await?).await?;
        let session = format!("session-{size}");
        let address = SwitchAddress {
            service: "service",
            endpoint: "claude-local",
            session: &session,
            session_key: &session,
        };
        let request = SwitchRequest {
            request_id: "01890f2e-7b4c-7cc0-98c4-100000000001".parse()?,
            switch_id: "01890f2e-7b4c-7cc0-98c4-100000000002".parse()?,
            route: Route::Proxy { from: None },
            to: "b".into(),
            to_label: "B".into(),
            timing: AccountSwitchTiming::AtTurnEnd,
            warnings: Vec::new(),
        };
        let receipt = "01890f2e-7b4c-7cc0-98c4-100000000003".parse()?;
        let pending = SwitchState::RebindingAffinity(request.clone());
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        store
            .connection_mut()
            .await?
            .lock_handle()
            .await?
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let count = || steps.swap(0, Ordering::Relaxed);
        assert!(
            store
                .account_switch_receipt(&session, &request.request_id, Some("b"), request.timing)
                .await?
                .is_none()
        );
        let miss = count();
        store
            .persist_account_switch(&address, &SwitchState::Idle, &pending, 10)
            .await?;
        let save = count();
        assert_eq!(store.active_account_switches().await?.len(), 1);
        let recover = count();
        assert_eq!(store.account_switch_state(&address).await?, pending);
        let load = count();
        let outcome = Outcome::Refused {
            code: Code::AffinityRebindFailed,
        };
        store
            .atomic_commit_receipt_and_clear_switch(&address, &request, &receipt, &outcome, 11)
            .await?;
        let commit = count();
        assert_eq!(
            store
                .account_switch_receipt(&session, &request.request_id, Some("b"), request.timing)
                .await?,
            Some(outcome)
        );
        let hit = count();
        store
            .connection_mut()
            .await?
            .lock_handle()
            .await?
            .remove_progress_handler();
        let counts = [miss, save, recover, load, commit, hit];
        eprintln!("switch_cost rows={size} [miss,save,recover,load,commit,hit]={counts:?}");
        let baseline = first.get_or_insert(counts);
        for (work, base) in counts.iter().zip(baseline.iter()) {
            assert!(*work > 0 && *work < 2 * base);
        }
    }
    Ok(())
}
