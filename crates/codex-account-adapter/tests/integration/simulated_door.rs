use super::{manual_clock, profile};
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAdapterError as Error, CodexRpcTransport,
    CodexTransportConnector, ProfileHomeSpec,
    wire::{self, CodexWireNotification, JsonRpcFrame},
};
use router_clock::{ManualClock, timeout};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_account_contracts::EpochBoundAppServerLiveness;
use switchboard_account_contracts::{ProfileQuotaHealth, QuotaUpdateKind};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, AccountHealthEffect, HealthEvent,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use turmoil::net::{TcpListener, TcpStream};

struct SimulatedConnector(Arc<ManualClock>);
struct SimulatedTransport(BufReader<TcpStream>, Arc<ManualClock>);
impl CodexTransportConnector for SimulatedConnector {
    type Transport = SimulatedTransport;
    async fn connect(&self, _home: &ProfileHomeSpec) -> Result<Self::Transport, Error> {
        let socket = TcpStream::connect("door:7789").await?;
        Ok(SimulatedTransport(BufReader::new(socket), self.0.clone()))
    }
}

impl SimulatedTransport {
    async fn frame(&mut self) -> Result<JsonRpcFrame, Error> {
        let mut bytes = Vec::new();
        let count = timeout(
            &*self.1,
            Duration::from_millis(500),
            self.0.read_until(b'\n', &mut bytes),
        )
        .await
        .map_err(|_| Error::RequestTimedOut)??;
        if count == 0 {
            return Err(Error::TransportUnavailable);
        }
        wire::decode_json_rpc_response(&bytes)
    }
}
impl CodexRpcTransport for SimulatedTransport {
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        let request = json!({"method":method,"id":1,"params":params});
        self.0
            .get_mut()
            .write_all(format!("{request}\n").as_bytes())
            .await?;
        let JsonRpcFrame::Response { id, result } = self.frame().await? else {
            return Err(Error::TransportUnavailable);
        };
        assert_eq!(id, 1);
        Ok(result)
    }
    async fn next_notification(&mut self) -> Result<Option<CodexWireNotification>, Error> {
        let JsonRpcFrame::Notification(event) = self.frame().await? else {
            return Err(Error::TransportUnavailable);
        };
        Ok(Some(event))
    }
}

async fn server(
    lost: Arc<AtomicBool>,
    seed: u64,
    ready: tokio::sync::watch::Sender<bool>,
) -> turmoil::Result {
    let listener = TcpListener::bind("0.0.0.0:7789").await?;
    if lost.load(Ordering::Acquire) {
        ready.send_replace(true);
        let (socket, _) = listener.accept().await?;
        let mut socket = BufReader::new(socket);
        let mut request = String::new();
        socket.read_line(&mut request).await?;
        assert_eq!(
            serde_json::from_str::<Value>(&request)?["method"],
            "account/rateLimits/read"
        );
        let reply = json!({"id":1,"result":{"ordinaryUsageAllowed":true,"rateLimits":{"spendControlReached":false}}});
        socket
            .get_mut()
            .write_all(format!("{reply}\n").as_bytes())
            .await?;
        return Ok(());
    }
    let (mut socket, _) = listener.accept().await?;
    let mut frames = [
        json!({"method":"account/updated","params":{"authMode":null}}),
        json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"spendControlReached":false}}}),
    ];
    if seed % 2 == 1 {
        frames.reverse();
    }
    socket.write_all(b"{\"method\":\"account/rateLimits/updated\",\"params\":{\"rateLimits\":{\"spendControlReached\":true}}}\n").await?;
    for frame in frames {
        socket.write_all(format!("{frame}\n").as_bytes()).await?;
    }
    socket.write_all(b"{malformed\n").await?;
    drop(socket);
    let (socket, _) = listener.accept().await?;
    let mut socket = BufReader::new(socket);
    let mut request = String::new();
    socket.read_line(&mut request).await?;
    assert_eq!(
        serde_json::from_str::<Value>(&request)?["method"],
        "turn/start"
    );
    turmoil::partition_oneway("door", "client");
    socket
        .get_mut()
        .write_all(b"{\"id\":1,\"result\":{}}\n")
        .await?;
    lost.store(true, Ordering::Release);
    std::future::pending().await
}

#[test]
fn seeded_reordering_malformed_frame_and_lost_reply_require_recovery() {
    for seed in 1..=8 {
        eprintln!("Turmoil seed {seed}");
        let mut sim = turmoil::Builder::new()
            .rng_seed(seed)
            .simulation_duration(Duration::from_secs(10))
            .build();
        let lost = Arc::new(AtomicBool::new(false));
        let clock = manual_clock();
        let connector = SimulatedConnector(clock.clone());
        let mut owner = AppServerLifecycleOwner::new(clock.clone(), Duration::from_secs(1));
        let sent = lost.clone();
        let (ready, mut restarted) = tokio::sync::watch::channel(false);
        let (bounce, mut restart_request) = tokio::sync::oneshot::channel();
        sim.host("door", move || server(sent.clone(), seed, ready.clone()));
        sim.client("client", async move {
            let account = profile(1);
            let id = account.profile_id;
            let home = ProfileHomeSpec {
                auth_method: account.auth_method,
                profile_id: id,
                root_dir: "fixture".into(),
                socket_path: "sim".into(),
            };
            let epoch = owner.start_door(&home)?;
            let mut rpc = connector.connect(&home).await?;
            let old = owner.mark_ready(id, epoch)?;
            let mut health = AccountHealth::default();
            let mut refresh = Vec::new();
            for at in 1..=3 {
                let notification = rpc.next_notification().await?.unwrap();
                owner.observe_login_notification(id, &notification);
                if let CodexWireNotification::RateLimits(event) = notification {
                    let quota = ProfileQuotaHealth {
                        observed_at_ms: at,
                        spend_control_reached: event.rate_limits.spend_control_reached.flatten(),
                        ..Default::default()
                    };
                    let (next, effects) = AccountHealthAndSelectionMachine::observe(
                        &health,
                        HealthEvent::Observe {
                            quota,
                            kind: QuotaUpdateKind::SparseIncremental,
                        },
                    )
                    .unwrap();
                    health = next;
                    refresh.extend(effects);
                }
                assert_eq!(
                    health.quota.as_ref().unwrap().spend_control_reached,
                    Some(true)
                );
            }
            assert!(owner.is_signed_out(id));
            assert!(!owner.is_signed_out(profile(2).profile_id));
            owner.observe_login_notification(
                id,
                &CodexWireNotification::Account(wire::AccountUpdateSignal::AuthChanged),
            );
            assert!(owner.is_signed_out(id));
            owner.mark_auth_observed(id);
            assert!(!owner.is_signed_out(id));
            assert_eq!(refresh, [AccountHealthEffect::RefreshRateLimits]);
            assert!(matches!(
                rpc.next_notification().await,
                Err(Error::ProtocolViolation { .. })
            ));
            let mut rpc = connector.connect(&home).await?;
            assert!(matches!(
                rpc.request("turn/start", json!({})).await,
                Err(Error::RequestTimedOut)
            ));
            assert!(lost.load(Ordering::Acquire));
            owner.on_door_crashed(id, epoch)?;
            assert!(owner.start_door(&home).is_err());
            drop(rpc);
            bounce.send(()).unwrap();
            restarted.wait_for(|ready| *ready).await?;
            turmoil::repair_oneway("door", "client");
            let next = owner.start_door(&home)?;
            let mut rpc = connector.connect(&home).await?;
            let current = owner.mark_ready(id, next)?;
            assert!(current.is_alive() && !old.is_alive());
            assert_eq!(epoch.next(), Some(next));
            let result = rpc.request("account/rateLimits/read", Value::Null).await?;
            let quota = wire::map_rate_limits_read(serde_json::from_value(result)?, 4)?;
            (health, _) = AccountHealthAndSelectionMachine::observe(
                &health,
                HealthEvent::Observe {
                    quota,
                    kind: QuotaUpdateKind::AuthoritativeFull,
                },
            )
            .unwrap();
            assert_eq!(
                health.quota.as_ref().unwrap().spend_control_reached,
                Some(false)
            );
            Ok(())
        });
        while !sim.step().unwrap() {
            if restart_request.try_recv().is_ok() {
                sim.crash("door");
                clock.advance(Duration::from_secs(1)).unwrap();
                sim.bounce("door");
            }
            clock.advance(Duration::from_millis(1)).unwrap();
        }
    }
}
