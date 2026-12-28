//! Delay the model catalogue reply or lose it after the request arrived.
use super::fixture::{provider, receipt};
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
        sim.host("server",move ||{let sent=sent.clone();async move{
 let listener=turmoil::net::TcpListener::bind("0.0.0.0:7971").await?;
 let (socket,_)=listener.accept().await?;
 let mut peer=tokio_tungstenite::accept_async(socket).await?;
 while let Some(frame)=peer.next().await{
 let request:Value=serde_json::from_str(frame?.to_text()?)?;
 let result=match request["method"].as_str(){
 Some("initialize")=>json!({}),
 Some("initialized")=>continue,
 Some("model/list")=>{
 if loss{turmoil::partition_oneway("server","client")}else{turmoil::hold("server","client")}
 json!({"data":[{"id":"test","displayName":"Scripted","isDefault":true}],"nextCursor":null})
 }
 _=>panic!("unexpected request")
 };
 peer.send(Message::Text(json!({"id":request["id"],"result":result}).to_string().into())).await?;
 if request["method"]=="model/list"{sent.send_replace(true);return std::future::pending().await}
 }
 Ok(())
 }});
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
