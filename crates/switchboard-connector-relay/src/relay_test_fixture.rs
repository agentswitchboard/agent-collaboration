//! This Mac, sign-in and the Portal as the relay sees them, each scripted by a test.
use crate::*;
use central_link_protocol::WorkLinkEnrollment;
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_message_system::machine_token_port::{MachineTokenRefusal, MachineTokenVersion};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub(crate) const PORTAL: &str = "https://portal.example";

pub(crate) fn uuid(kind: u32, number: u32) -> String {
    format!("019a{kind:04x}-0000-7000-8000-{number:012x}")
}

pub(crate) fn owner(number: u32) -> SessionRef {
    serde_json::from_value(json!({
        "endpoint": { "serviceId": uuid(1, 1), "endpointId": "claude-local" },
        "sessionId": uuid(2, number),
    }))
    .unwrap()
}

/// Session `number`, in a workspace of its own, in `run` under `enrollment`.
pub(crate) fn standing(number: u32, run: u32, enrollment: u32) -> ConnectorSession {
    ConnectorSession {
        central_session_id: uuid(3, number).parse().unwrap(),
        workspace_id: uuid(4, number).parse().unwrap(),
        enrollment: WorkLinkEnrollment {
            machine_id: uuid(1, 1).parse().unwrap(),
            organization_id: uuid(5, 1).try_into().unwrap(),
            enrollment_id: uuid(6, enrollment).try_into().unwrap(),
        },
        router_run_id: uuid(7, run).parse().unwrap(),
    }
}

pub(crate) fn call(id: u32, tool: &str) -> ProgramRequest {
    ProgramRequest::read(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {
            "name": "call_tool",
            "arguments": { "name": tool, "arguments": {} },
            "_meta": { "progressToken": format!("progress-{id}") },
        },
    }))
    .unwrap()
}

pub(crate) struct FakeMac {
    clock: Arc<ManualClock>,
    sessions: Mutex<BTreeMap<SessionRef, Result<ConnectorSession, SessionUnavailable>>>,
    changed: watch::Sender<()>,
    /// The machine token's version and end.
    machine: Mutex<(u64, ClockInstant)>,
    pub(crate) lifetime: Mutex<Duration>,
    pub(crate) renewals: Mutex<Vec<u64>>,
    pub(crate) refusal: Mutex<Option<MachineTokenRefusal>>,
}

impl FakeMac {
    pub(crate) fn set(&self, number: u32, standing: Result<ConnectorSession, SessionUnavailable>) {
        self.sessions
            .lock()
            .unwrap()
            .insert(owner(number), standing);
        self.changed.send_replace(());
    }

    /// Who session `number` is now; none while it has no place.
    pub(crate) fn standing(&self, number: u32) -> Option<ConnectorSession> {
        let sessions = self.sessions.lock().unwrap();
        sessions.get(&owner(number))?.clone().ok()
    }

    pub(crate) fn machine_token_ends_in(&self, left: Duration) {
        self.machine.lock().unwrap().1 = self.clock.monotonic_now().after(left);
    }
}

struct FakeChanges(watch::Receiver<()>);

impl SessionChanges for FakeChanges {
    fn changed(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            if self.0.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }
}

impl ConnectorSessions for FakeMac {
    fn find<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<ConnectorSession, SessionUnavailable>> {
        let found = self
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .cloned()
            .unwrap_or(Err(SessionUnavailable::NotRegistered));
        Box::pin(std::future::ready(found))
    }

    fn changes(&self) -> BoxFuture<'_, Box<dyn SessionChanges>> {
        let changes: Box<dyn SessionChanges> = Box::new(FakeChanges(self.changed.subscribe()));
        Box::pin(std::future::ready(changes))
    }
}

impl MachineAccessTokens for FakeMac {
    fn access<'a>(
        &'a self,
        _enrollment: &'a WorkLinkEnrollment,
        newer_than: Option<MachineTokenVersion>,
    ) -> BoxFuture<'a, Result<MachineAccess, MachineTokenRefusal>> {
        Box::pin(async move {
            if let Some(refusal) = *self.refusal.lock().unwrap() {
                return Err(refusal);
            }
            let mut machine = self.machine.lock().unwrap();
            if newer_than.is_some_and(|version| version.0 >= machine.0) {
                machine.0 += 1;
                machine.1 = self
                    .clock
                    .monotonic_now()
                    .after(*self.lifetime.lock().unwrap());
                self.renewals.lock().unwrap().push(machine.0);
            }
            Ok(MachineAccess {
                token: text(&format!("machine-{}", machine.0)),
                version: MachineTokenVersion(machine.0),
                usable_until: machine.1,
                sign_in_origin: "https://sign-in.example/".parse().unwrap(),
            })
        })
    }
}

/// Which request to sign-in brought this token.
pub(crate) fn token_number(token: &str) -> usize {
    token.strip_prefix("canary-").unwrap().parse().unwrap()
}

pub(crate) fn text(token: &str) -> TokenText {
    TokenText::new(Zeroizing::new(token.to_owned())).unwrap()
}

/// One request sign-in got: who for, with which machine token, and when.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) session: ConnectorSession,
    pub(crate) machine_token: String,
    pub(crate) at: ClockInstant,
}

pub(crate) struct FakeSignIn {
    clock: Arc<ManualClock>,
    pub(crate) asked: Mutex<Vec<Asked>>,
    pub(crate) next: Mutex<VecDeque<SignInRefusal>>,
    pub(crate) lifetime: Mutex<Duration>,
    pub(crate) portal: Mutex<String>,
    /// The numbers of the requests under way.
    pub(crate) asking: Mutex<BTreeSet<usize>>,
    /// `true` lets answers out.
    pub(crate) open: watch::Sender<bool>,
}

struct UnderWay<'a>(&'a Mutex<BTreeSet<usize>>, usize);
impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

impl FakeSignIn {
    /// The requests under way for session `number`.
    pub(crate) fn asking_for(&self, number: u32) -> Vec<usize> {
        let workspace = standing(number, 1, 1).workspace_id;
        let asked = self.asked.lock().unwrap();
        self.asking
            .lock()
            .unwrap()
            .iter()
            .copied()
            .filter(|request| asked[request - 1].session.workspace_id == workspace)
            .collect()
    }
}

impl SessionConnectorTokens for FakeSignIn {
    fn mint<'a>(
        &'a self,
        session: &'a ConnectorSession,
        access: &'a MachineAccess,
    ) -> BoxFuture<'a, Result<MintedToken, SignInRefusal>> {
        Box::pin(async move {
            let number = {
                let mut asked = self.asked.lock().unwrap();
                asked.push(Asked {
                    session: session.clone(),
                    machine_token: access.token.expose().to_owned(),
                    at: self.clock.monotonic_now(),
                });
                asked.len()
            };
            self.asking.lock().unwrap().insert(number);
            let _under_way = UnderWay(&self.asking, number);
            self.open.subscribe().wait_for(|open| *open).await.unwrap();
            if let Some(refusal) = self.next.lock().unwrap().pop_front() {
                return Err(refusal);
            }
            let portal = self.portal.lock().unwrap().clone();
            Ok(MintedToken {
                token: text(&format!("canary-{number}")),
                lifetime: *self.lifetime.lock().unwrap(),
                portal_url: format!("{portal}/workspaces/{}/mcp", session.workspace_id.as_str())
                    .parse()
                    .unwrap(),
            })
        })
    }
}

/// What the Portal does with the next call.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Next {
    Exchange(PortalExchange),
    /// Tells progress each minute until the test decides.
    WaitForApproval,
}

/// One call the Portal got.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    pub(crate) id: Value,
    pub(crate) url: String,
    pub(crate) token: String,
    /// Who the session of this workspace was when the call went out.
    pub(crate) standing: Option<ConnectorSession>,
    pub(crate) refused: bool,
    pub(crate) lost: bool,
}

pub(crate) struct FakePortal {
    clock: Arc<ManualClock>,
    mac: Arc<FakeMac>,
    pub(crate) sent: Mutex<Vec<Sent>>,
    pub(crate) lists: Mutex<Vec<String>>,
    pub(crate) list: Mutex<PortalExchange>,
    pub(crate) next: Mutex<VecDeque<Next>>,
    pub(crate) approved: watch::Sender<bool>,
    pub(crate) waiting: watch::Sender<usize>,
}

pub(crate) fn answered(result: Value) -> PortalExchange {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "result": result });
    PortalExchange::Answered(PortalAnswer(message.as_object().unwrap().clone()))
}

struct Waiting<'a>(&'a watch::Sender<usize>);
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl ConnectorPortal for FakePortal {
    fn exchange<'a>(
        &'a self,
        request: PortalRequest<'a>,
        progress: ProgressSink,
    ) -> BoxFuture<'a, PortalExchange> {
        Box::pin(async move {
            let token = request.token.expose().to_owned();
            if *request.request.method() == ConnectorMethod::ListTools {
                self.lists.lock().unwrap().push(token);
                return self.list.lock().unwrap().clone();
            }
            let next = self
                .next
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Next::Exchange(answered(json!({ "content": [] }))));
            let workspace = request.url.path().split('/').nth(2).unwrap();
            let number = u32::from_str_radix(workspace.rsplit('-').next().unwrap(), 16).unwrap();
            self.sent.lock().unwrap().push(Sent {
                id: request.request.id().clone(),
                url: request.url.to_string(),
                token,
                standing: self.mac.standing(number),
                refused: next == Next::Exchange(PortalExchange::CallerRefused),
                lost: next == Next::Exchange(PortalExchange::AnswerLost),
            });
            match next {
                Next::Exchange(exchange) => exchange,
                Next::WaitForApproval => {
                    self.waiting.send_modify(|count| *count += 1);
                    let _waiting = Waiting(&self.waiting);
                    let mut approved = self.approved.subscribe();
                    for minute in 1_u64.. {
                        tokio::select! {
                            biased;
                            () = async { let _ = approved.wait_for(|yes| *yes).await; } => break,
                            () = self.clock.sleep_for(Duration::from_secs(60)) => {
                                let _ = progress.send(json!({
                                    "jsonrpc": "2.0", "method": "notifications/progress",
                                    "params": { "progressToken": 1, "progress": minute, "unknown": true },
                                })).await;
                            }
                        }
                    }
                    answered(json!({ "content": [], "approved": true }))
                }
            }
        })
    }
}

pub(crate) struct Fixture {
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) mac: Arc<FakeMac>,
    pub(crate) sign_in: Arc<FakeSignIn>,
    pub(crate) portal: Arc<FakePortal>,
    pub(crate) relay: ConnectorRelay,
    pub(crate) stopping: CancellationToken,
}

impl Fixture {
    /// Sessions 1 to `sessions` are registered, each in its own workspace.
    pub(crate) fn new(sessions: u32) -> Self {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let mac = Arc::new(FakeMac {
            sessions: Mutex::default(),
            changed: watch::channel(()).0,
            machine: Mutex::new((1, clock.monotonic_now().after(Duration::from_secs(1800)))),
            lifetime: Mutex::new(Duration::from_secs(1800)),
            renewals: Mutex::default(),
            refusal: Mutex::default(),
            clock: clock.clone(),
        });
        for number in 1..=sessions {
            mac.set(number, Ok(standing(number, 1, 1)));
        }
        let sign_in = Arc::new(FakeSignIn {
            clock: clock.clone(),
            asked: Mutex::default(),
            next: Mutex::default(),
            lifetime: Mutex::new(Duration::from_secs(300)),
            portal: Mutex::new(PORTAL.to_owned()),
            asking: Mutex::default(),
            open: watch::channel(true).0,
        });
        let portal = Arc::new(FakePortal {
            clock: clock.clone(),
            mac: mac.clone(),
            sent: Mutex::default(),
            lists: Mutex::default(),
            list: Mutex::new(PortalExchange::NotSent),
            next: Mutex::default(),
            approved: watch::channel(false).0,
            waiting: watch::channel(0).0,
        });
        let relay = ConnectorRelay::new(ConnectorRelayPorts {
            sessions: mac.clone(),
            machine_tokens: mac.clone(),
            session_tokens: sign_in.clone(),
            portal: portal.clone(),
            clock: clock.clone(),
        });
        Self {
            clock,
            mac,
            sign_in,
            portal,
            relay,
            stopping: CancellationToken::new(),
        }
    }

    pub(crate) fn begin(&self, session: u32, id: u32) -> RelayedMessages {
        self.relay.call(
            Box::pin(std::future::ready(Some(owner(session)))),
            call(id, "tracker__add"),
            self.stopping.clone(),
        )
    }

    /// Runs `future` to its end; when nothing can move, a second passes.
    pub(crate) async fn drive<T>(&self, future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        loop {
            for _ in 0..40 {
                tokio::select! {
                    biased;
                    done = &mut future => return done,
                    () = tokio::task::yield_now() => {}
                }
            }
            self.clock.advance(Duration::from_secs(1)).unwrap();
        }
    }

    pub(crate) async fn answer(&self, session: u32, id: u32) -> Value {
        self.drive(last(self.begin(session, id))).await
    }
}

pub(crate) async fn last(messages: RelayedMessages) -> Value {
    use futures_util::StreamExt as _;
    messages.collect::<Vec<_>>().await.pop().unwrap()
}

/// Lets every spawned task go as far as it can without time passing.
pub(crate) async fn settle() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

pub(crate) fn sentence(answer: &Value) -> &str {
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    answer["result"]["content"][0]["text"].as_str().unwrap()
}
