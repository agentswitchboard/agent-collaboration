//! Command admission and queue dispatch against a real log, affinity store and chat files.
use super::*;
use crate::{CommandLimits, CommandServiceParts, NoCommandSteps, command_ports::*};
use codex_router_core::{ids::AccountId, provider::Provider};
use codex_router_state::{
    account::{AccountRecord, AccountStatus},
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    },
    sqlite::AsyncSqliteStateStore,
};
use router_clock::{ClockNow, ManualClock};
use switchboard_session_account_switch::ports::{CommitSignal, PinStorePort, StoreCall};
use switchboard_session_calls::{
    CommandAction, CommandEnding, CommandRequest, CommandResponse, PromptPart, PromptSettings,
    ReadContractVersion, session_client::ClientReply,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::{SessionLogSessionInput, WaitingState};
use switchboard_session_payloads::{CommandRefusalCode, ItemId, ItemOrder, TurnId};
use switchboard_session_ports::{
    SessionCommandPort, VerifiedReadPrincipal, test_support::local_owner_reader,
};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
};
use uuid::Uuid;
use workspace_ids::{
    AttachmentGeneration, CentralSessionId, PersonId, RequestId, SessionId, SessionReadAddress,
};

const CHAT: &str = "019f0000-0000-7000-8000-000000000001";
fn request(n: u32) -> RequestId {
    format!("019f0000-0000-7000-8000-{n:012x}")
        .parse()
        .expect("request")
}
fn original() -> TurnId {
    "original".parse().expect("turn")
}

#[derive(Default)]
struct SwitchStore {
    state: State,
    pin: Option<Uuid>,
    receipts: BTreeMap<String, Outcome>,
}
impl PinStorePort for SwitchStore {
    fn next_commit(&self) -> CommitSignal {
        Box::pin(std::future::pending())
    }
    fn active_account_switches<'a>(&'a mut self) -> StoreCall<'a, Vec<(String, String, String)>> {
        panic!("account switching must not scan for interrupted switches")
    }
    fn account_switch_pin<'a>(
        &'a mut self,
        _: &'a SwitchAddress<'a>,
    ) -> StoreCall<'a, Option<Uuid>> {
        Box::pin(async { Ok(self.pin) })
    }
    fn account_switch_state<'a>(&'a mut self, _: &'a SwitchAddress<'a>) -> StoreCall<'a, State> {
        Box::pin(async { Ok(self.state.clone()) })
    }
    fn persist_account_switch<'a>(
        &'a mut self,
        _: &'a SwitchAddress<'a>,
        previous: &'a State,
        next: &'a State,
        _: i64,
    ) -> StoreCall<'a, ()> {
        assert_eq!(&self.state, previous);
        self.state = next.clone();
        Box::pin(async { Ok(()) })
    }
    fn rebind_antigravity_pin<'a>(
        &'a mut self,
        _: &'a SwitchAddress<'a>,
        _: &'a RequestId,
        from: Uuid,
        to: Uuid,
        _: i64,
    ) -> StoreCall<'a, ()> {
        assert_eq!(self.pin.replace(to), Some(from));
        Box::pin(async { Ok(()) })
    }
}
impl SwitchReceiptPort for SwitchStore {
    fn account_switch_receipt<'a>(
        &'a mut self,
        _: &'a str,
        id: &'a RequestId,
        _: Option<&'a str>,
        _: Timing,
    ) -> StoreCall<'a, Option<Outcome>> {
        Box::pin(async { Ok(self.receipts.get(id.as_str()).cloned()) })
    }
    fn save_switch_refusal<'a>(
        &'a mut self,
        _: &'a str,
        id: &'a RequestId,
        _: (Option<&'a str>, Timing),
        _: &'a RequestId,
        code: Code,
        _: i64,
    ) -> StoreCall<'a, ()> {
        assert!(
            self.receipts
                .insert(id.to_string(), Outcome::Refused { code })
                .is_none()
        );
        Box::pin(async { Ok(()) })
    }
    fn atomic_commit_receipt_and_clear_switch<'a>(
        &'a mut self,
        _: &'a SwitchAddress<'a>,
        r: &'a SwitchRequest,
        _: &'a RequestId,
        outcome: &'a Outcome,
        _: i64,
    ) -> StoreCall<'a, ()> {
        assert_eq!(self.state.active().expect("held").0, r);
        self.state = State::Idle;
        assert!(
            self.receipts
                .insert(r.request_id.to_string(), outcome.clone())
                .is_none()
        );
        Box::pin(async { Ok(()) })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Proxy,
    Move,
    Rollback,
    Locked,
}
struct ProviderFixture {
    key: SessionLogKey,
    live: Mutex<AgentLiveState>,
    scenario: Scenario,
    interrupt_result: Mutex<Option<StopOutcome>>,
    closing: CancellationToken,
    release: CancellationToken,
    store: Arc<Mutex<SwitchStore>>,
    proxy: AsyncSqliteStateStore,
    starts: Mutex<Vec<(String, String)>>,
}
impl ReadSessionDirectory for ProviderFixture {
    fn archived<'a>(&'a self, _: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry> {
        Box::pin(async { None })
    }
    fn locate<'a>(&'a self, _: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry> {
        Box::pin(async {
            Some(SessionDirectoryEntry {
                workspace_id: None,
                log_key: self.key.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
                running: true,
            })
        })
    }
    fn address_of<'a>(
        &'a self,
        _: &'a SessionLogKey,
    ) -> DirectoryLookup<'a, (SessionId, AttachmentGeneration)> {
        Box::pin(async { Some((CHAT.parse().expect("chat"), AttachmentGeneration::INITIAL)) })
    }
}
impl CentralSessionCommandPort for ProviderFixture {
    fn end_session<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: AttachmentGeneration,
    ) -> PortCall<'a, Result<ArchiveOutcome, CentralRefused>> {
        panic!("account switching must not archive the session")
    }
    fn publish_title<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: &'a str,
    ) -> PortCall<'a, Result<(), CentralRefused>> {
        panic!("account switching must not publish a title")
    }
    fn fork_binding<'a>(
        &'a self,
        _: &'a ForkedChild,
    ) -> PortCall<'a, Result<Option<CentralSessionId>, CentralRefused>> {
        panic!("account switching must not read a fork binding")
    }
}
impl CommandAgentPort for ProviderFixture {
    fn owns_machine(&self, _: &PersonId) -> bool {
        true
    }
    fn compact_session<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: &'a TurnId,
        _: CommandSender,
    ) -> PortCall<'a, CompactOutcome> {
        panic!("account switching must not compact a session")
    }
    fn save_control<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: SessionControl,
    ) -> PortCall<'a, ControlOutcome> {
        panic!("account switching must not change saved session state")
    }
    fn check_saved_state<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: SavedSessionCommand,
    ) -> PortCall<'a, Result<(SavedAdmission, u64), CommandRefusalCode>> {
        Box::pin(async { Ok((SavedAdmission::Allowed, 0)) })
    }
    fn live_state<'a>(&'a self, _: &'a SessionLogKey) -> PortCall<'a, Option<AgentLiveState>> {
        Box::pin(async { Some(self.live.lock().await.clone()) })
    }
    fn start_turn<'a>(
        &'a self,
        _: &'a SessionLogKey,
        turn: &'a TurnId,
        prompt: &'a AgentPrompt,
    ) -> PortCall<'a, PlacementOutcome> {
        Box::pin(async {
            let store = self.store.lock().await;
            assert_eq!(store.state, State::Idle);
            let account = if let Some(pin) = store.pin {
                pin.to_string()
            } else {
                self.proxy
                    .load_session_account_affinity(Provider::Claude, CHAT)
                    .await
                    .expect("read")
                    .expect("pin")
                    .account_id()
                    .expect("profile")
                    .as_str()
                    .to_owned()
            };
            let mut live = self.live.lock().await;
            assert_eq!(live.turn, AgentTurn::Idle);
            live.turn = AgentTurn::Running(turn.clone());
            let mut starts = self.starts.lock().await;
            starts.push((prompt.request_id.to_string(), account));
            let place = ItemOrder::from(u64::try_from(starts.len()).expect("place"));
            PlacementOutcome::Placed(HubPlacement {
                turn_id: turn.clone(),
                place,
                live_place: place,
                item_id: prompt.item_id.clone(),
                first_seen_at_ms: prompt.user_message.first_seen_at_ms,
            })
        })
    }
    fn steer_turn<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: &'a TurnId,
        _: &'a AgentPrompt,
    ) -> PortCall<'a, PlacementOutcome> {
        panic!("account switching must not steer a running turn")
    }
    fn interrupt_turn<'a>(
        &'a self,
        _: &'a SessionLogKey,
        turn: &'a TurnId,
    ) -> PortCall<'a, StopOutcome> {
        Box::pin(async move {
            let mut live = self.live.lock().await;
            assert_eq!(live.running_turn(), Some(turn));
            if let Some(outcome) = self.interrupt_result.lock().await.take() {
                if outcome == StopOutcome::TurnAlreadyEnded {
                    live.turn = AgentTurn::Idle;
                    live.last_ended = Some((turn.clone(), TurnEnding::Cancelled));
                }
                return outcome;
            }
            if live.stopping_turn().is_some() {
                return StopOutcome::AlreadyStopping;
            }
            live.turn = AgentTurn::Stopping(turn.clone());
            StopOutcome::Sent
        })
    }
    fn close_for_switch<'a>(&'a self, _: &'a SessionLogKey, _: RequestId) -> PortCall<'a, bool> {
        Box::pin(async {
            self.closing.cancel();
            self.release.cancelled().await;
            let mut live = self.live.lock().await;
            live.turn = AgentTurn::Idle;
            live.loaded = false;
            live.last_ended = None;
            self.scenario != Scenario::Locked
        })
    }
    fn rebind_pool(&self, _: &SessionLogKey, _: Uuid, _: Uuid) -> bool {
        true
    }
    fn restore_session<'a>(&'a self, _: &'a SessionLogKey) -> PortCall<'a, RestoreOutcome> {
        Box::pin(async {
            if self.scenario == Scenario::Rollback
                && matches!(self.store.lock().await.state, State::OpeningTarget(_))
            {
                return RestoreOutcome::Lost { detail: None };
            }
            self.live.lock().await.loaded = true;
            RestoreOutcome::Restored
        })
    }
    fn fork_session<'a>(
        &'a self,
        _: &'a PersonId,
        _: &'a SessionLogKey,
        _: Option<&'a ItemId>,
    ) -> PortCall<'a, ForkOutcome> {
        panic!("account switching must not fork a session")
    }
}

#[path = "switch_queue_test.rs"]
mod journeys;
