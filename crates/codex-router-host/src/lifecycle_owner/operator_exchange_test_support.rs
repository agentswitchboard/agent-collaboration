//! One operator exchange through the lifecycle owner's own accept check, connection reader
//! and request dispatch, for tests that drive the Host's real operator socket without
//! starting its managed children.
#![expect(
    clippy::expect_used,
    reason = "A test operator exchange fails at the exact setup step that broke."
)]

use std::{path::PathBuf, sync::Arc};

use super::request_admission::{
    OperatorRuntimeContext, handle_operator_work, spawn_operator_connection,
};
use super::{
    ChildCommandSpec, HostConfig, ManagedChildLaunchPlans, ManagedUpdateInputs, RouterCondition,
    RuntimeState,
};

/// Accepts one connection on `instance`'s operator socket and answers it exactly as the
/// running Host does, with `interactive_admission` as the collaboration runtime's admission.
pub async fn serve_one_operator_exchange(
    instance: &crate::HostInstance,
    root: &std::path::Path,
    interactive_admission: Option<
        Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    >,
) {
    serve_one_operator_exchange_with_rex(instance, root, interactive_admission, None).await;
}

/// The same, with the collaboration runtime's binding of chats in Rex.
pub(crate) async fn serve_one_operator_exchange_with_rex(
    instance: &crate::HostInstance,
    root: &std::path::Path,
    interactive_admission: Option<
        Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    >,
    rex_binding: Option<crate::rex_composition::RexHostBinding>,
) {
    let (stream, _peer) = instance
        .listener()
        .accept()
        .await
        .expect("operator connection");
    assert!(
        crate::host_singleton_authority::operator_peer_is_owner(&stream),
        "the test connects as the Host's own user"
    );
    let executable = PathBuf::from("/bin/sh");
    #[cfg(target_os = "macos")]
    let own_program_policy = {
        let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
            switchboard_local_peer_auth::OwnProgram::Router,
        )
        .expect("signed test binary");
        switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![pin])
    };
    #[cfg(not(target_os = "macos"))]
    let own_program_policy = switchboard_local_peer_auth::OwnProgramPolicy::for_current_build();
    let config = HostConfig::new(crate::HostConfigInputs {
        coordination_paths: crate::HostCoordinationPaths::for_router_root(root),
        router_endpoint: "127.0.0.1:9".parse().expect("router address"),
        mcp_bind: "127.0.0.1:0".parse().expect("MCP address"),
        app_server_socket: root.join("app.sock"),
        managed_executable: executable.clone(),
        deadlines: crate::HostDeadlines::production(),
    })
    .with_own_program_policy(own_program_policy);
    let identity = codex_native_integration::executable_identity(&executable)
        .await
        .expect("executable identity");
    let plans = ManagedChildLaunchPlans::new(
        Some(ChildCommandSpec::new(executable.clone())),
        crate::AppServerLaunchPlan::new(
            ChildCommandSpec::new(executable.clone()),
            identity,
            "test".to_owned(),
        ),
    );
    let updates = ManagedUpdateInputs::production();
    let mut state = RuntimeState::ready(
        RouterCondition::ExternalReachable,
        crate::AppServerReadiness::Ready {
            running_version: "test".to_owned(),
            remote_control_server_name: None,
        },
    );
    let mut app_server = None;
    let mut router_child = None;
    let mut active_app_server_restart = None;
    let mut active_router_restart = None;
    let mut active_update = None;
    let mut active_host_replacement = None;
    let mut active_status = None;
    let mut connection_tasks = tokio::task::JoinSet::new();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let pre_auth_permit = Arc::new(tokio::sync::Semaphore::new(1))
        .try_acquire_owned()
        .expect("pre-auth permit");
    let connection_permits = Arc::new(tokio::sync::Semaphore::new(1));
    spawn_operator_connection(
        &mut connection_tasks,
        stream,
        sender,
        config.deadlines().operator_request(),
        super::request_admission::OperatorConnectionAdmission {
            pre_auth_permit,
            connection_permits,
            own_program_policy: config.own_program_policy().clone(),
            peer_tracker: Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new()),
            #[cfg(all(test, target_os = "macos"))]
            initial_peer_admitted: None,
        },
    );
    let work = receiver.recv().await.expect("operator request");
    handle_operator_work(
        work,
        OperatorRuntimeContext {
            host_clock: std::sync::Arc::new(router_clock::ManualClock::new(
                chrono::DateTime::UNIX_EPOCH,
            )),
            rex_binding,
            state: &mut state,
            app_server: &mut app_server,
            router_child: &mut router_child,
            config: &config,
            mcp_listen_address: None,
            child_launch_plans: &plans,
            update_inputs: &updates,
            last_good_router_executable: None,
            active_router_restore_active: false,
            active_app_server_restart: &mut active_app_server_restart,
            active_router_restart: &mut active_router_restart,
            active_update: &mut active_update,
            active_host_replacement: &mut active_host_replacement,
            active_status: &mut active_status,
            update_drain_active: false,
            router_executable_observer: Arc::new(tokio::sync::Mutex::new(
                crate::RouterExecutableObserver::capture(Ok(executable), "test".to_owned()),
            )),
            local_owner_proofs: &switchboard_ticket_authority::LocalOwnerProofAuthority::new(0)
                .expect("proof key"),
            interactive_admission,
            connection_tasks: &mut connection_tasks,
        },
    )
    .await;
    while let Some(finished) = connection_tasks.join_next().await {
        finished.expect("operator connection task");
    }
}
