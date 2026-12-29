use crate::{ExecutableRelation, HostSnapshotDimensions, RecoveryBudget};
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;

use super::*;

#[test]
fn operator_request_admission_classifies_read_only_busy_and_new_mutation() {
    assert_eq!(
        classify_operator_request(
            Some(HostOperation::RestartAppServer),
            &OperatorRequest::Status,
        ),
        MutationAdmission::ReadOnly
    );
    assert_eq!(
        classify_operator_request(
            Some(HostOperation::RestartAppServer),
            &OperatorRequest::UpdateCodex,
        ),
        MutationAdmission::Busy
    );
    assert_eq!(
        classify_operator_request(None, &OperatorRequest::RestartRouter),
        MutationAdmission::StartMutation(HostOperation::RestartRouter)
    );
    let restart_host = OperatorRequest::RestartHost {
        executable: std::path::PathBuf::from("/installed/codex-router"),
    };
    assert_eq!(
        classify_operator_request(None, &restart_host),
        MutationAdmission::StartMutation(HostOperation::RestartHost)
    );
    assert_eq!(
        classify_operator_request(Some(HostOperation::UpdateCodex), &restart_host),
        MutationAdmission::Busy
    );
    assert_eq!(
        drain_operation(true, &restart_host),
        Some(HostOperation::RestartHost)
    );
}

#[test]
fn session_admission_stays_available_during_a_lifecycle_mutation() {
    let admit = OperatorRequest::AdmitSession {
        selection:serde_json::from_str(r#"{"choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"explicit"},"machineId":"019f0000-0000-7000-8000-000000000555","enrollmentId":"019f0000-0000-7000-8000-000000000556","organizationId":"019f0000-0000-7000-8000-000000000557"}"#).unwrap(),
        session_id: "chat-1".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    };
    for active in [
        None,
        Some(HostOperation::RestartAppServer),
        Some(HostOperation::UpdateCodex),
        Some(HostOperation::RestartHost),
    ] {
        assert_eq!(
            classify_operator_request(active, &admit),
            MutationAdmission::ReadOnly
        );
    }
    assert_eq!(drain_operation(true, &admit), None);
}

#[tokio::test]
async fn response_write_deadline_starts_after_long_lifecycle_work()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut client, server) = UnixStream::pair()?;
    let (operator_sender, mut operator_receiver) = mpsc::channel(1);
    let mut connection_tasks = tokio::task::JoinSet::new();
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let pre_auth_permit =
        std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
    #[cfg(target_os = "macos")]
    let policy = {
        let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
            switchboard_local_peer_auth::OwnProgram::Router,
        )
        .map_err(|_| std::io::Error::other("signed test binary unavailable"))?;
        switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![pin])
    };
    #[cfg(not(target_os = "macos"))]
    let policy = switchboard_local_peer_auth::OwnProgramPolicy::for_current_build();
    spawn_operator_connection(
        &mut connection_tasks,
        server,
        operator_sender,
        std::time::Duration::from_millis(20),
        OperatorConnectionAdmission {
            pre_auth_permit,
            connection_permits: semaphore,
            own_program_policy: policy,
            peer_tracker: std::sync::Arc::new(
                switchboard_local_peer_auth::PeerVerificationTracker::new(),
            ),
            #[cfg(target_os = "macos")]
            initial_peer_admitted: None,
        },
    );
    client
        .write_all(&crate::encode_operator_request(
            &OperatorRequest::RestartAppServer,
        )?)
        .await?;
    client.shutdown().await?;
    let work = operator_receiver
        .recv()
        .await
        .ok_or("operator work was not admitted")?;

    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    work.response
        .send(OperatorFrame::terminal(HostTerminalResponse::new(
            OperatorRequest::RestartAppServer,
            TerminalClassification::Succeeded,
            fixture_snapshot(),
            "restart completed".to_owned(),
        )))
        .await?;
    drop(work.response);

    let mut response = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        client.read_to_end(&mut response),
    )
    .await??;
    if !matches!(
        crate::decode_operator_frame(&response)?,
        OperatorFrame::Terminal(terminal)
            if terminal.classification() == TerminalClassification::Succeeded
    ) {
        return Err("delayed lifecycle response was not delivered".into());
    }
    let _completed = connection_tasks.join_next().await;
    Ok(())
}

pub(super) fn fixture_snapshot() -> HostSnapshot {
    HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::OwnedReachable,
        app_server: AppServerCondition::NativeReady {
            running_version: "1.2.3".to_owned(),
        },
        remote_control: RemoteControlCondition::Connected,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Match,
        router_executable_relation: crate::RouterExecutableRelation::Match,
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
}
