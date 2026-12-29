use super::*;
use crate::{
    codex_managed_workers::tests::{Rig, id},
    codex_stand_in_test_support::drive,
    managed_login_change::ChangeLogin as _,
};
use collaboration_runtime::{CodexAccountBackends, OpenScratchScopes};
use router_clock::RuntimeClock as _;
use std::time::Duration;

const SIGN_IN_LOOK: Duration = Duration::from_millis(500);

/// Until the fork is stored nobody else knows that it works on its source's account.
#[tokio::test]
async fn a_fork_keeps_the_server_of_its_source_until_its_launch_is_over() {
    let rig = Rig::with_accounts(&[3]).await;
    let source = rig.stored_session("one", Some(3)).await;
    let shared = NativeControlBackend {
        account: None,
        endpoint: source.endpoint.clone(),
        gate: NativeGenerationGate::default(),
        codex_home: rig.codex.executable.clone(),
    };
    let mut launch = NativeLaunch {
        params: serde_json::json!({"_meta":{"codexRouter":{"forkThreadId":source.session_id}}}),
        actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
        tools: CodexThreadTools {
            servers: Vec::new(),
            bridge: None,
            codex_home: shared.codex_home.clone(),
        },
        accounts: CodexCreateAccounts::On(rig.servers.clone()),
        codex_servers: Arc::new(CodexAccountBackends::new(
            shared,
            rig.servers.clone(),
            rig.store.clone(),
        )),
        codex_home: None,
        managed: None,
        launched: None,
        in_use: None,
        operation: OperationId::generate(),
        endpoint: source.endpoint.clone(),
        holder: Arc::new(UnmaterializedThreadHolder::new()),
        recorder: crate::codex_conversation_recording_composition::adapter_recorder(None),
        scopes: Arc::new(OpenScratchScopes::new()),
        native: None,
    };
    let find = async {
        let found = launch.server().await;
        drop(found.expect("its source's server"));
    };
    let listen = async {
        let mut server = rig.codex.next_server().await;
        server.listen().await;
        server
    };
    let ((), mut server) = rig.finish(async { tokio::join!(find, listen) }).await;
    assert!(launch.account().is_some());

    let servers = rig.servers.clone();
    let change = tokio::spawn(async move { servers.change_login(id(3), Box::pin(async {})).await });
    for _ in 0..3 {
        let look = rig.clock.monotonic_now() + SIGN_IN_LOOK;
        rig.clock.not_due_check_now(look).await;
        rig.clock.advance(SIGN_IN_LOOK).expect("time");
    }
    server.thread("one", false).await;
    assert_eq!(server.told_to_stop, 0);
    drop(launch);
    let changed = drive(&rig.clock, SIGN_IN_LOOK, change).await;
    changed.expect("the sign-in").expect("its change");
    rig.servers.shutdown().await;
}
