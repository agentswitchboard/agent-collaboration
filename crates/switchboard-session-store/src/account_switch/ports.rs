use super::{
    AccountSwitchTiming, Code, Error, Outcome, ProviderOperationStore, RequestId, SwitchAddress,
    SwitchRequest, SwitchState,
};
use switchboard_session_account_switch::ports::{
    CommitSignal, PinStorePort, StoreCall, SwitchReceiptPort, SwitchStoreError,
};
fn failure(error: Error) -> SwitchStoreError {
    match error {
        Error::NotFound => SwitchStoreError::NotFound,
        Error::TransitionConflict => SwitchStoreError::Conflict,
        _ => SwitchStoreError::Unavailable,
    }
}

impl PinStorePort for ProviderOperationStore {
    fn next_commit(&self) -> CommitSignal {
        let mut signal = self.subscribe_commits();
        Box::pin(async move {
            let _changed = signal.changed().await;
        })
    }
    fn active_account_switches<'a>(&'a mut self) -> StoreCall<'a, Vec<(String, String, String)>> {
        Box::pin(async move { self.active_account_switches().await.map_err(failure) })
    }
    fn account_switch_pin<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
    ) -> StoreCall<'a, Option<uuid::Uuid>> {
        Box::pin(async move { self.account_switch_pin(address).await.map_err(failure) })
    }
    fn account_switch_state<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
    ) -> StoreCall<'a, SwitchState> {
        Box::pin(async move { self.account_switch_state(address).await.map_err(failure) })
    }
    fn persist_account_switch<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
        previous: &'a SwitchState,
        next: &'a SwitchState,
        at_ms: i64,
    ) -> StoreCall<'a, ()> {
        Box::pin(async move {
            self.persist_account_switch(address, previous, next, at_ms)
                .await
                .map_err(failure)
        })
    }
    fn rebind_antigravity_pin<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
        switch_id: &'a RequestId,
        from: uuid::Uuid,
        to: uuid::Uuid,
        at_ms: i64,
    ) -> StoreCall<'a, ()> {
        Box::pin(async move {
            self.rebind_antigravity_pin(address, switch_id, from, to, at_ms)
                .await
                .map_err(failure)
        })
    }
}

impl SwitchReceiptPort for ProviderOperationStore {
    fn account_switch_receipt<'a>(
        &'a mut self,
        key: &'a str,
        request_id: &'a RequestId,
        target: Option<&'a str>,
        timing: AccountSwitchTiming,
    ) -> StoreCall<'a, Option<Outcome>> {
        Box::pin(async move {
            self.account_switch_receipt(key, request_id, target, timing)
                .await
                .map_err(failure)
        })
    }
    fn save_switch_refusal<'a>(
        &'a mut self,
        key: &'a str,
        request_id: &'a RequestId,
        selection: (Option<&'a str>, AccountSwitchTiming),
        receipt_id: &'a RequestId,
        code: Code,
        at_ms: i64,
    ) -> StoreCall<'a, ()> {
        Box::pin(async move {
            self.save_switch_refusal(key, request_id, selection, receipt_id, code, at_ms)
                .await
                .map_err(failure)
        })
    }
    fn atomic_commit_receipt_and_clear_switch<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
        request: &'a SwitchRequest,
        receipt_id: &'a RequestId,
        outcome: &'a Outcome,
        at_ms: i64,
    ) -> StoreCall<'a, ()> {
        Box::pin(async move {
            self.atomic_commit_receipt_and_clear_switch(
                address, request, receipt_id, outcome, at_ms,
            )
            .await
            .map_err(failure)
        })
    }
}
