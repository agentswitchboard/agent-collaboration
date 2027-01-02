//! Durable switch ownership. Implementations retain exclusive writer access.
use crate::machine::{SwitchRequest, SwitchState};
use std::{future::Future, pin::Pin};
use switchboard_session_payloads::session_account::{
    AccountSwitchRefusalCode as Code, AccountSwitchTiming, SessionAccountSwitchOutcome as Outcome,
};
use workspace_ids::RequestId;

pub struct SwitchAddress<'a> {
    pub service: &'a str,
    pub endpoint: &'a str,
    pub session: &'a str,
    pub session_key: &'a str,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwitchStoreError {
    NotFound,
    Conflict,
    Unavailable,
}

pub type StoreCall<'a, T> = Pin<Box<dyn Future<Output = Result<T, SwitchStoreError>> + Send + 'a>>;
pub type CommitSignal = Pin<Box<dyn Future<Output = ()> + Send>>;

pub trait PinStorePort: Send {
    fn next_commit(&self) -> CommitSignal;
    fn active_account_switches<'a>(&'a mut self) -> StoreCall<'a, Vec<(String, String, String)>>;
    fn account_switch_pin<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
    ) -> StoreCall<'a, Option<uuid::Uuid>>;
    fn account_switch_state<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
    ) -> StoreCall<'a, SwitchState>;
    fn persist_account_switch<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
        previous: &'a SwitchState,
        next: &'a SwitchState,
        at_ms: i64,
    ) -> StoreCall<'a, ()>;
    fn rebind_antigravity_pin<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
        switch_id: &'a RequestId,
        from: uuid::Uuid,
        to: uuid::Uuid,
        at_ms: i64,
    ) -> StoreCall<'a, ()>;
}

pub trait SwitchReceiptPort: PinStorePort {
    fn account_switch_receipt<'a>(
        &'a mut self,
        key: &'a str,
        request_id: &'a RequestId,
        target: Option<&'a str>,
        timing: AccountSwitchTiming,
    ) -> StoreCall<'a, Option<Outcome>>;
    fn save_switch_refusal<'a>(
        &'a mut self,
        key: &'a str,
        request_id: &'a RequestId,
        selection: (Option<&'a str>, AccountSwitchTiming),
        receipt_id: &'a RequestId,
        code: Code,
        at_ms: i64,
    ) -> StoreCall<'a, ()>;
    fn atomic_commit_receipt_and_clear_switch<'a>(
        &'a mut self,
        address: &'a SwitchAddress<'a>,
        request: &'a SwitchRequest,
        receipt_id: &'a RequestId,
        outcome: &'a Outcome,
        at_ms: i64,
    ) -> StoreCall<'a, ()>;
}
