use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::time::Duration;

use codex_router_host::AppServerCondition;
use codex_router_host::ExecutableRelation;
use codex_router_host::HostConfig;
use codex_router_host::HostConfigInputs;
use codex_router_host::HostCoordinationPaths;
use codex_router_host::HostDeadlines;
use codex_router_host::HostOperation;
use codex_router_host::HostPhase;
use codex_router_host::HostSnapshot;
use codex_router_host::HostSnapshotDimensions;
use codex_router_host::HostTerminalResponse;
use codex_router_host::HostedReadiness;
use codex_router_host::MessageSystemObservation;
use codex_router_host::MessageSystemReason;
use codex_router_host::MessageSystemStatus;
use codex_router_host::OperatorFrame;
use codex_router_host::OperatorProtocolError;
use codex_router_host::OperatorRequest;
use codex_router_host::RecoveryBudget;
use codex_router_host::RemoteControlCondition;
use codex_router_host::RouterCondition;
use codex_router_host::TerminalClassification;
use codex_router_host::decode_operator_frame;
use codex_router_host::decode_operator_request;
use codex_router_host::encode_operator_frame;
use codex_router_host::encode_operator_request;

const EXPECTED_PROTOCOL_VERSION: u16 = 1;

#[test]
fn protocol_is_versioned_bounded_and_accepts_exactly_one_request()
-> Result<(), Box<dyn std::error::Error>> {
    let encoded = encode_operator_request(&OperatorRequest::Status)?;
    check_equal(
        decode_operator_request(&encoded)?,
        OperatorRequest::Status,
        "encoded status request must round trip",
    )?;

    let mismatched = b"{\"protocol_version\":99,\"request\":\"status\"}\n";
    check(
        matches!(
            decode_operator_request(mismatched),
            Err(OperatorProtocolError::VersionMismatch {
                expected: EXPECTED_PROTOCOL_VERSION,
                actual: 99,
            })
        ),
        "mismatched protocol version must fail closed",
    )?;

    let mut oversized = vec![b' '; 64 * 1024];
    oversized.push(b'\n');
    check(
        matches!(
            decode_operator_request(&oversized),
            Err(OperatorProtocolError::FrameTooLarge)
        ),
        "oversized protocol frame must fail closed",
    )?;

    let multiple = b"{\"protocol_version\":1,\"request\":\"status\"}\n{\"protocol_version\":1,\"request\":\"restart_app_server\"}\n";
    check(
        matches!(
            decode_operator_request(multiple),
            Err(OperatorProtocolError::MultipleRequests)
        ),
        "multiple requests on one connection must fail closed",
    )?;
    Ok(())
}

#[test]
fn restart_host_request_carries_the_invoking_cli_executable()
-> Result<(), Box<dyn std::error::Error>> {
    let request = OperatorRequest::RestartHost {
        executable: PathBuf::from("/opt/codex-router/bin/codex-router"),
    };

    let encoded = encode_operator_request(&request)?;

    check_equal(
        encoded.as_slice(),
        b"{\"protocol_version\":1,\"request\":{\"restart_host\":{\"executable\":\"/opt/codex-router/bin/codex-router\"}}}\n",
        "restart request wire shape must remain explicit and stable",
    )?;
    check_equal(
        decode_operator_request(&encoded)?,
        request.clone(),
        "restart request must preserve the invoking CLI executable",
    )?;
    check_equal(
        decode_operator_request(
            b"{\"protocol_version\":1,\"request\":{\"restart_host\":{\"executable\":\"/alternate/bin/codex-router\"}}}\n",
        )?,
        OperatorRequest::RestartHost {
            executable: PathBuf::from("/alternate/bin/codex-router"),
        },
        "raw restart request must decode its exact executable",
    )?;
    check(
        matches!(
            decode_operator_request(
                b"{\"protocol_version\":1,\"request\":{\"restart_host\":{}}}\n",
            ),
            Err(OperatorProtocolError::Json(_))
        ),
        "restart request without an executable must fail decoding",
    )?;
    check(request.is_mutating(), "host restart must be mutating")?;
    Ok(())
}

#[test]
fn request_mutability_supports_immediate_busy_classification() {
    assert!(!OperatorRequest::Status.is_mutating());
    assert!(!OperatorRequest::AwaitHostStart.is_mutating());
    assert!(OperatorRequest::RestartAppServer.is_mutating());
    assert!(OperatorRequest::UpdateCodex.is_mutating());
    assert!(OperatorRequest::RestartRouter.is_mutating());
}

#[test]
fn session_admission_is_read_only_and_its_wire_is_exact() -> Result<(), Box<dyn std::error::Error>>
{
    let selection: Box<codex_router_host::AdmissionSelection> = serde_json::from_value(
        serde_json::json!({
            "choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"explicit"},
            "machineId":"019f0000-0000-7000-8000-000000000555",
            "enrollmentId":"019f0000-0000-7000-8000-000000000556",
            "organizationId":"019f0000-0000-7000-8000-000000000557"
        }),
    )?;
    let request = OperatorRequest::AdmitSession {
        selection: selection.clone(),
        session_id: "chat-1".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    };
    check(
        !request.is_mutating(),
        "admission must not contend with lifecycle mutations",
    )?;
    check_equal(
        String::from_utf8(encode_operator_request(&request)?)?,
        "{\"protocol_version\":1,\"request\":{\"admit_session\":{\"selection\":{\"choice\":{\"workspaceId\":\"019f0000-0000-7000-8000-000000000701\",\"workspaceSource\":\"explicit\"},\"machineId\":\"019f0000-0000-7000-8000-000000000555\",\"enrollmentId\":\"019f0000-0000-7000-8000-000000000556\",\"organizationId\":\"019f0000-0000-7000-8000-000000000557\"},\"session_id\":\"chat-1\",\"workspace_id\":\"019f0000-0000-7000-8000-000000000701\",\"harness\":\"claude\"}}}\n".to_owned(),
        "admission request wire must stay exact",
    )?;
    check_equal(
        decode_operator_request(
            b"{\"protocol_version\":1,\"request\":{\"admit_session\":{\"selection\":{\"choice\":{\"workspaceId\":\"019f0000-0000-7000-8000-000000000701\",\"workspaceSource\":\"explicit\"},\"machineId\":\"019f0000-0000-7000-8000-000000000555\",\"enrollmentId\":\"019f0000-0000-7000-8000-000000000556\",\"organizationId\":\"019f0000-0000-7000-8000-000000000557\"},\"session_id\":\"chat-1\",\"workspace_id\":\"w\"}}}\n",
        )?,
        OperatorRequest::AdmitSession {
            selection: selection.clone(),
            session_id: "chat-1".to_owned(),
            workspace_id: "w".to_owned(),
            harness: None,
            approval_id: None,
        },
        "an omitted harness decodes as absent",
    )?;
    let approved = OperatorRequest::AdmitSession {
        selection,
        session_id: "chat-1".to_owned(),
        workspace_id: "w".to_owned(),
        harness: None,
        approval_id: Some("019f0000-0000-7000-8000-000000000a01".to_owned()),
    };
    check_equal(
        String::from_utf8(encode_operator_request(&approved)?)?,
        "{\"protocol_version\":1,\"request\":{\"admit_session\":{\"selection\":{\"choice\":{\"workspaceId\":\"019f0000-0000-7000-8000-000000000701\",\"workspaceSource\":\"explicit\"},\"machineId\":\"019f0000-0000-7000-8000-000000000555\",\"enrollmentId\":\"019f0000-0000-7000-8000-000000000556\",\"organizationId\":\"019f0000-0000-7000-8000-000000000557\"},\"session_id\":\"chat-1\",\"workspace_id\":\"w\",\"approval_id\":\"019f0000-0000-7000-8000-000000000a01\"}}}\n".to_owned(),
        "an approved admission carries its approval id",
    )?;
    let pending = OperatorFrame::terminal(
        HostTerminalResponse::new(
            approved,
            TerminalClassification::Succeeded,
            ready_snapshot(),
            "waits for approval".to_owned(),
        )
        .with_pending_session_admission(
            codex_router_host::PendingSessionAdmissionSummary {
                approval_id: "019f0000-0000-7000-8000-000000000a01".to_owned(),
                session_id: "chat-1".to_owned(),
                workspace_id: "w".to_owned(),
                harness: "claude".to_owned(),
                endpoint_id: "claude-local".to_owned(),
                expires_at: "2030-03-17T18:01:40.000Z".to_owned(),
            },
        ),
    );
    let OperatorFrame::Terminal(decoded_pending) =
        decode_operator_frame(&encode_operator_frame(&pending)?)?
    else {
        return Err("pending admission must stay a terminal".into());
    };
    check(
        decoded_pending.pending_session_admission().is_some()
            && decoded_pending.admitted_session().is_none(),
        "a pending admission carries its approval and no admitted session",
    )?;

    let plain = OperatorFrame::terminal(HostTerminalResponse::new(
        OperatorRequest::Status,
        TerminalClassification::Ready,
        ready_snapshot(),
        "ready".to_owned(),
    ));
    let plain_bytes = encode_operator_frame(&plain)?;
    check(
        !String::from_utf8(plain_bytes.clone())?.contains("admitted_session"),
        "a terminal without an admission must not carry the field",
    )?;
    check_equal(
        decode_operator_frame(&plain_bytes)?,
        plain,
        "plain terminal round trips",
    )?;

    let admitted = codex_router_host::AdmittedSessionSummary {
        session_id: "chat-1".to_owned(),
        central_session_id: "019f0000-0000-7000-8000-000000000999".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
        harness: "claude".to_owned(),
        endpoint_id: "claude-local".to_owned(),
        token_file_path: PathBuf::from("/router/mcp-tokens/chat-1"),
        already_admitted: true,
        machine_id: Some("019f0000-0000-7000-8000-000000000555".to_owned()),
        dm_address: Some(serde_json::from_value(serde_json::json!({
            "machineId": "019f0000-0000-7000-8000-000000000555",
            "sessionId": "chat-1"
        }))?),
    };
    let answered = OperatorFrame::terminal(
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            ready_snapshot(),
            "session chat-1 was already admitted".to_owned(),
        )
        .with_admitted_session(admitted.clone()),
    );
    let OperatorFrame::Terminal(decoded) =
        decode_operator_frame(&encode_operator_frame(&answered)?)?
    else {
        return Err(std::io::Error::other("expected a terminal frame").into());
    };
    check_equal(
        decoded.admitted_session().cloned(),
        Some(admitted),
        "the admitted session round trips on the terminal frame",
    )
}

#[test]
fn runtime_startup_deadlines_compose_to_thirty_seconds() {
    assert_eq!(
        HostDeadlines::production().startup_total(),
        Duration::from_secs(30)
    );
}

#[test]
fn terminal_frames_preserve_busy_classification_and_live_snapshot()
-> Result<(), Box<dyn std::error::Error>> {
    let snapshot = ready_snapshot();
    let frame = OperatorFrame::busy(
        OperatorRequest::RestartAppServer,
        snapshot.clone(),
        "another lifecycle mutation is active".to_owned(),
    );

    let encoded = encode_operator_frame(&frame)?;
    let decoded = decode_operator_frame(&encoded)?;

    check_equal(decoded.clone(), frame, "operator frame must round trip")?;
    let OperatorFrame::Terminal(response) = decoded else {
        return Err("busy response must be terminal".into());
    };
    check_equal(
        response.classification(),
        TerminalClassification::Busy,
        "overlapping mutation must return busy",
    )?;
    check_equal(
        response.snapshot(),
        &snapshot,
        "busy result must carry its live snapshot",
    )?;
    Ok(())
}

// Literal v1 responses pinned to the Host encoder at 97b37e636.
const BASELINE_STATUS_REPLIES: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/host-operator-status-97b37e636.ndjson"
));

#[test]
fn status_reply_decodes_frozen_main_host_bytes_without_a_reason()
-> Result<(), Box<dyn std::error::Error>> {
    use MessageSystemStatus as Status;
    let expected = [
        Some(Status::Starting),
        Some(Status::NotEnrolled),
        Some(Status::EnrollmentEnded),
        Some(Status::EnrollmentUnreadable),
        Some(Status::Connecting),
        Some(Status::Connected),
        Some(Status::Stopping),
        Some(Status::Restarting),
        Some(Status::EnrollmentMismatch),
        Some(Status::Stopped),
        None,
    ];
    let lines = BASELINE_STATUS_REPLIES.split_inclusive(|byte| *byte == b'\n');
    check_equal(
        lines.clone().count(),
        expected.len(),
        "frozen baseline response count",
    )?;
    for (bytes, status) in lines.zip(expected) {
        let OperatorFrame::Terminal(decoded) = decode_operator_frame(bytes)? else {
            return Err("the frozen Host v1 status reply must be terminal".into());
        };
        check_equal(
            decoded.snapshot().message_system_status(),
            status,
            "baseline status spelling",
        )?;
        check_equal(
            decoded.snapshot().message_system_reason(),
            None,
            "baseline status has no reason",
        )?;
    }
    Ok(())
}

#[test]
fn status_reply_preserves_the_status_string_and_reports_reason_separately()
-> Result<(), Box<dyn std::error::Error>> {
    let observation = MessageSystemObservation {
        status: MessageSystemStatus::RegistrationFailed,
        reason: MessageSystemReason::RegistrationTimedOut,
    };
    let reply = OperatorFrame::terminal(HostTerminalResponse::new(
        OperatorRequest::Status,
        TerminalClassification::Ready,
        ready_snapshot().with_message_system_observation(Some(observation)),
        "shared Codex host status".to_owned(),
    ));
    let encoded = encode_operator_frame(&reply)?;
    let json: serde_json::Value = serde_json::from_slice(&encoded)?;
    check_equal(
        json.pointer("/frame/payload/snapshot/message_system_status")
            .cloned(),
        Some(serde_json::json!("registration_failed")),
        "registration status is a snake_case string",
    )?;
    check_equal(
        json.pointer("/frame/payload/snapshot/message_system_reason")
            .cloned(),
        Some(serde_json::json!("registration_timed_out")),
        "registration reason has its own wire field",
    )?;
    let OperatorFrame::Terminal(decoded) = decode_operator_frame(&encoded)? else {
        return Err("status reply must be terminal".into());
    };
    check_equal(
        decoded.snapshot().message_system_reason(),
        Some(observation.reason),
        "reason must survive the existing codec",
    )?;
    Ok(())
}

#[test]
fn terminal_frames_encode_and_decode_the_v1_snapshot_without_fleet()
-> Result<(), Box<dyn std::error::Error>> {
    // Arrange: a terminal status for each request in the retained v1 envelope.
    for request in [
        OperatorRequest::Status,
        OperatorRequest::StopHost,
        OperatorRequest::RestartRouter,
        OperatorRequest::RestartAppServer,
        OperatorRequest::UpdateCodex,
    ] {
        let frame = OperatorFrame::busy(request.clone(), ready_snapshot(), "busy".to_owned());
        let encoded: serde_json::Value = serde_json::from_slice(&encode_operator_frame(&frame)?)?;
        let snapshot = encoded
            .pointer("/frame/payload/snapshot")
            .and_then(serde_json::Value::as_object)
            .ok_or("terminal snapshot missing")?;
        check(
            !snapshot.contains_key("fleet"),
            "terminal snapshot must omit fleet state",
        )?;

        // Act: use the actual installed-CLI decoder, including protocol validation.
        let decoded = decode_operator_frame(&serde_json::to_vec(&encoded)?)?;

        // Assert: missing observation neither hides the result nor invents a link.
        let OperatorFrame::Terminal(response) = decoded else {
            return Err("decoded Host terminal became nonterminal".into());
        };
        check_equal(response.request(), &request, "terminal request preserved")?;
        check_equal(
            response.classification(),
            TerminalClassification::Busy,
            "terminal classification preserved",
        )?;
    }
    Ok(())
}

#[test]
fn hosted_readiness_is_derived_from_orthogonal_dimensions() {
    let degraded = HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Mutating {
            operation: HostOperation::RestartAppServer,
            phase: "remote-control-convergence".to_owned(),
        },
        router: RouterCondition::ExternalReachable,
        app_server: AppServerCondition::NativeReady {
            running_version: "1.2.3".to_owned(),
        },
        remote_control: RemoteControlCondition::Connecting,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Match,
        router_executable_relation: codex_router_host::RouterExecutableRelation::Match,
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    });
    assert_eq!(
        degraded.hosted_readiness(),
        HostedReadiness::LocalReadyRemoteDegraded
    );
    assert_eq!(degraded.recovery_budget(), RecoveryBudget::Available);

    let unavailable = HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::Unavailable,
        app_server: AppServerCondition::NativeReady {
            running_version: "1.2.3".to_owned(),
        },
        remote_control: RemoteControlCondition::Connected,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Unknown,
        router_executable_relation: codex_router_host::RouterExecutableRelation::Unknown {
            reason: "not observed".to_owned(),
        },
        recovery_budget: RecoveryBudget::Consumed,
        last_lifecycle_outcome: None,
    });
    assert_eq!(unavailable.hosted_readiness(), HostedReadiness::Unavailable);
    assert_eq!(unavailable.recovery_budget(), RecoveryBudget::Consumed);
}

#[test]
fn host_config_preserves_resolved_router_and_codex_boundaries() {
    let debug_paths = HostCoordinationPaths::new(
        PathBuf::from("/debug-router/host.sock"),
        PathBuf::from("/debug-router/host.lock"),
    );
    let installed_paths = HostCoordinationPaths::new(
        PathBuf::from("/installed-router/host.sock"),
        PathBuf::from("/installed-router/host.lock"),
    );
    let explicit_paths = HostCoordinationPaths::new(
        PathBuf::from("/explicit-router/host.sock"),
        PathBuf::from("/explicit-router/host.lock"),
    );
    let app_server_socket = PathBuf::from("/normal-codex/app-server.sock");
    let managed_executable = PathBuf::from("/normal-codex/current/codex");
    let router_endpoint = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8787));

    let debug = HostConfig::new(HostConfigInputs {
        coordination_paths: debug_paths,
        router_endpoint,
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        app_server_socket: app_server_socket.clone(),
        managed_executable: managed_executable.clone(),
        deadlines: HostDeadlines::production(),
    });
    let installed = HostConfig::new(HostConfigInputs {
        coordination_paths: installed_paths,
        router_endpoint,
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        app_server_socket: app_server_socket.clone(),
        managed_executable: managed_executable.clone(),
        deadlines: HostDeadlines::production(),
    });
    let explicit = HostConfig::new(HostConfigInputs {
        coordination_paths: explicit_paths,
        router_endpoint,
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        app_server_socket,
        managed_executable,
        deadlines: HostDeadlines::production(),
    });

    assert_ne!(debug.coordination_paths(), installed.coordination_paths());
    assert_ne!(
        installed.coordination_paths(),
        explicit.coordination_paths()
    );
    assert_eq!(debug.app_server_socket(), installed.app_server_socket());
    assert_eq!(installed.app_server_socket(), explicit.app_server_socket());
    assert_eq!(debug.managed_executable(), installed.managed_executable());
}

fn ready_snapshot() -> HostSnapshot {
    HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::ExternalReachable,
        app_server: AppServerCondition::NativeReady {
            running_version: "1.2.3".to_owned(),
        },
        remote_control: RemoteControlCondition::Connected,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Match,
        router_executable_relation: codex_router_host::RouterExecutableRelation::Match,
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
}

fn check(condition: bool, message: &str) -> Result<(), Box<dyn std::error::Error>> {
    if condition {
        Ok(())
    } else {
        Err(std::io::Error::other(message).into())
    }
}

fn check_equal<TValue>(
    actual: TValue,
    expected: TValue,
    message: &str,
) -> Result<(), Box<dyn std::error::Error>>
where
    TValue: PartialEq,
{
    check(actual == expected, message)
}
