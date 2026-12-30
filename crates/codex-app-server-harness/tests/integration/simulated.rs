//! Delay the model catalogue reply or lose it after the request arrived.
use super::{
    fixture::{provider, receipt},
    scripted::{models, modes},
};
use codex_app_server_harness::{ByteStream, ConnectFuture, SocketConnector};
use futures_util::{SinkExt, StreamExt};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use switchboard_harness_contracts::{CatalogueFact, CatalogueRequest, HarnessProvider};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::task::TaskTracker;

struct SimSocket;
impl SocketConnector for SimSocket {
    fn connect<'a>(&'a self, _: &'a Path) -> ConnectFuture<'a> {
        Box::pin(async {
            let socket: Box<dyn ByteStream> =
                Box::new(turmoil::net::TcpStream::connect("server:7971").await?);
            Ok(socket)
        })
    }
}
#[test]
fn a_delayed_catalogue_is_received_and_a_lost_reply_is_unavailable() {
    for loss in [false, true] {
        let seed = 734;
        eprintln!("Turmoil seed {seed}, loss {loss}");
        let mut sim = turmoil::Builder::new()
            .rng_seed(seed)
            .simulation_duration(Duration::from_secs(10))
            .build();
        let (sent, mut observed) = tokio::sync::watch::channel(false);
        sim.host("server", move || {
            let sent = sent.clone();
            async move {
                let listener = turmoil::net::TcpListener::bind("0.0.0.0:7971").await?;
                let (socket, _) = listener.accept().await?;
                let mut peer = tokio_tungstenite::accept_async(socket).await?;
                while let Some(frame) = peer.next().await {
                    let request: Value = serde_json::from_str(frame?.to_text()?)?;
                    let method = request["method"].as_str();
                    let result = match method {
                        Some("initialize") => json!({}),
                        Some("initialized") => continue,
                        Some("model/list") => {
                            if loss {
                                turmoil::partition_oneway("server", "client");
                            } else {
                                turmoil::hold("server", "client");
                            }
                            json!({"data":[{
                                "id":"test","model":"test","description":"Scripted","hidden":false,
                                "displayName":"Scripted","isDefault":true,"defaultReasoningEffort":"low",
                                "supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Low"}],
                                "inputModalities":["text"]
                            }],"nextCursor":null})
                        }
                        Some("collaborationMode/list") => modes(),
                        _ => panic!("unexpected request"),
                    };
                    peer.send(Message::Text(
                        json!({"id":request["id"],"result":result}).to_string().into(),
                    )).await?;
                    if method == Some("model/list") {
                        sent.send_replace(true);
                        if loss {
                            return std::future::pending().await;
                        }
                    } else if method == Some("collaborationMode/list") {
                        return std::future::pending().await;
                    }
                }
                Ok(())
            }
        });
        sim.client("client", async move {
            let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
            let tasks = TaskTracker::new();
            let session = provider(
                Arc::new(SimSocket),
                Default::default(),
                clock.clone(),
                tasks.clone(),
            );
            let (reply, mut answer) = receipt();
            session
                .model_catalogue(CatalogueRequest::Harness, reply)
                .unwrap();
            observed.changed().await?;
            assert!(matches!(
                answer.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            if loss {
                clock.advance(Duration::from_secs(31)).unwrap()
            } else {
                turmoil::release("server", "client")
            }
            match answer.await? {
                CatalogueFact::Reported(catalogue) => {
                    assert!(!loss);
                    assert_eq!(catalogue.config_options[0].choices[0].value, "test");
                }
                CatalogueFact::Unavailable(_) => assert!(loss),
            }
            tasks.close();
            tasks.wait().await;
            Ok(())
        });
        sim.run().unwrap();
    }
}

#[test]
fn delayed_approval_survives_transport_loss_on_the_running_turn() {
    use super::wire_fixture::{Rig, active, command, completion, generation, thread};
    use switchboard_harness_contracts::{
        ActivationSetup, DispatchResult, OpeningFact, WireOutcome, WorkReply,
    };
    let seed = 735;
    eprintln!("Turmoil seed {seed}");
    let mut sim = turmoil::Builder::new()
        .rng_seed(seed)
        .simulation_duration(Duration::from_secs(15))
        .build();
    let (held, mut held_rx) = tokio::sync::watch::channel(false);
    let (cut, cut_rx) = tokio::sync::watch::channel(false);
    sim.host("server", move || {
        let held = held.clone();
        let mut cut_rx = cut_rx.clone();
        async move {
            let listener = turmoil::net::TcpListener::bind("0.0.0.0:7971").await?;
            let mut starts = 0;
            for connection in 0..2 {
                let (socket, _) = listener.accept().await?;
                let mut peer = tokio_tungstenite::accept_async(socket).await?;
                while let Some(frame) = peer.next().await {
                    let req: Value = serde_json::from_str(frame?.to_text()?)?;
                    let method = req["method"].as_str();
                    let result = match method {
                        Some("initialize") => json!({}),
                        Some("initialized") => continue,
                        Some("model/list") if connection == 0 => models(),
                        Some("collaborationMode/list") if connection == 0 => modes(),
                        Some("skills/list") => json!({"data":[]}),
                        Some("thread/start") => json!({"thread":{"id":thread()}}),
                        Some("account/read") => json!({"account":null}),
                        Some("turn/start") => {
                            starts += 1;
                            json!({"turn":active()})
                        }
                        Some("thread/resume") => {
                            assert_eq!(req["params"]["excludeTurns"], true);
                            json!({"thread":{"id":thread()}})
                        }
                        Some("thread/turns/list") => json!({"data":[active()],"nextCursor":null}),
                        Some("thread/items/list") => json!({"data":[],"nextCursor":null}),
                        None => {
                            assert_eq!(connection, 1);
                            assert_eq!(starts, 1);
                            assert_eq!(req, json!({"id":0,"result":{"decision":"accept"}}));
                            peer.send(Message::Text(completion().to_string().into()))
                                .await?;
                            return std::future::pending().await;
                        }
                        _ => panic!("unexpected RPC {req}"),
                    };
                    peer.send(Message::Text(
                        json!({"id":req["id"],"result":result}).to_string().into(),
                    ))
                    .await?;
                    if method == Some("turn/start") {
                        turmoil::hold("server", "client");
                        peer.send(Message::Text(command().to_string().into()))
                            .await?;
                        held.send_replace(true);
                        cut_rx.changed().await?;
                        turmoil::partition_oneway("client", "server");
                        break;
                    }
                    if method == Some("thread/resume") {
                        peer.send(Message::Text(command().to_string().into()))
                            .await?
                    }
                }
            }
            Err("no decision received".into())
        }
    });
    sim.client("client", async move {
        let mut rig = Rig::with_connector(Some(Arc::new(SimSocket)));
        let OpeningFact::Created { attempt, .. } = rig.open(false).await? else {
            panic!("not created")
        };
        let (reply, rx) = receipt();
        rig.binding
            .configure_created(attempt, reply, Box::pin(std::future::pending()))
            .unwrap();
        let _setup = rx.await?;
        rig.activate_binding(ActivationSetup::Created {
            attempt,
            generation: generation(),
        });
        let primary = rig.offer(1, false);
        held_rx.changed().await?;
        assert!(rig.admitted.try_recv().is_err());
        turmoil::release("server", "client");
        let wait = rig.admitted.recv().await.unwrap().waiting_request().clone();
        cut.send_replace(true);
        rig.clock
            .not_due_check_now(
                router_clock::RuntimeClock::monotonic_now(rig.clock.as_ref())
                    .after(Duration::from_millis(100)),
            )
            .await;
        turmoil::repair("client", "server");
        rig.clock.advance(Duration::from_millis(100)).unwrap();
        rig.approve(wait.clone());
        assert!(matches!(
            primary.await?,
            WorkReply::Dispatch(DispatchResult::PromptFinished {
                outcome: WireOutcome::Confirmed(_),
                ..
            })
        ));
        assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, wait);
        assert!(rig.admitted.try_recv().is_err());
        rig.finish().await;
        Ok(())
    });
    sim.run().unwrap();
}
