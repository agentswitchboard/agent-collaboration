use super::{
    CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
    CreateSessionRpc, CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
    ExecuteCreateSessionRpc, MAX_REMOTE_CREATE_WORK_ROOTS, RemoteCreateCreator,
    RemoteProviderEndpoint, RemoteSessionAccess, is_forbidden_remote_mode,
};
use crate::{
    CentralCall, CentralCallReply, CentralLinkRpc, MacCall, MacCallAddress, MacCallKind,
    MacCallReply, MacLinkRpc, SessionRequestProof, SocketMacCallState, TypedCallResult,
};
use fleet_identity_protocol::{
    EnrollmentId, HarnessKind, OrganizationId, SessionCreateGrant, SessionSecret,
};
use fleet_rpc::Envelope;
use workspace_ids::{CentralSessionId, MachineId, SessionId, SessionRef, WorkspaceId};

fn sample_org() -> OrganizationId {
    OrganizationId::try_from("01960000-0000-7000-8000-000000000001".to_owned()).unwrap()
}

fn sample_machine() -> MachineId {
    MachineId::try_from("01960000-0000-7000-8000-000000000002".to_owned()).unwrap()
}

fn sample_enrollment() -> EnrollmentId {
    EnrollmentId::try_from("01960000-0000-7000-8000-000000000003".to_owned()).unwrap()
}

fn sample_workspace() -> WorkspaceId {
    WorkspaceId::try_from("01960000-0000-7000-8000-000000000004".to_owned()).unwrap()
}

fn sample_central_session() -> CentralSessionId {
    CentralSessionId::try_from("01960000-0000-7000-8000-000000000005".to_owned()).unwrap()
}

fn sample_grant() -> SessionCreateGrant {
    SessionCreateGrant::from_bytes(&[0x42; 32])
}

fn sample_secret() -> SessionSecret {
    SessionSecret::from_bytes(&[0x24; 32])
}

#[test]
fn create_session_rpc_wire_roundtrip_and_redaction() {
    let request = CreateRemoteSessionRequest {
        operation_id: "01960000-0000-7000-8000-000000000099".to_owned(),
        target_machine_id: sample_machine(),
        workspace_id: Some(sample_workspace()),
        agent_program: HarnessKind::Claude,
        working_directory: "/tmp/repo".to_owned(),
        access: RemoteSessionAccess::WorkspaceWrite,
        mode: "acceptEdits".to_owned(),
        model: Some("sonnet".to_owned()),
        effort: Some("medium".to_owned()),
        fast: Some("auto".to_owned()),
        work_roots: vec!["/tmp/repo".to_owned()],
        caller_session: Some(SessionRequestProof {
            central_session_id: sample_central_session(),
            secret: sample_secret(),
        }),
        delegate: true,
    };
    let debug_text = format!("{request:?}");
    assert!(!debug_text.contains(sample_secret().expose_secret()));

    let call = CreateSessionRpc::request(Envelope {
        target: sample_org(),
        body: request,
    });
    let json = serde_json::to_string(&call).unwrap();
    assert!(json.contains("\"call\":\"createSession\""));
    let parsed: CentralCall = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, call);

    let reply = CreateSessionRpc::reply(Envelope {
        target: sample_org(),
        body: CreateRemoteSessionReply::Created {
            target: SessionRef {
                machine_id: sample_machine(),
                session_id: SessionId::try_from("sess-remote-1".to_owned()).unwrap(),
            },
            central_session_id: sample_central_session(),
            provider_endpoint: RemoteProviderEndpoint {
                service_id: "01960000-0000-7000-8000-0000000000b2".to_owned(),
                endpoint_id: "claude-local".to_owned(),
            },
        },
    });
    let reply_json = serde_json::to_string(&reply).unwrap();
    let parsed_reply: CentralCallReply = serde_json::from_str(&reply_json).unwrap();
    assert_eq!(parsed_reply, reply);
}

#[test]
fn execute_create_session_rpc_roundtrip_redacts_grant_and_checks_mac_capability() {
    let target = CreateSessionTarget {
        organization_id: sample_org(),
        machine_id: sample_machine(),
        enrollment_id: sample_enrollment(),
    };
    let grant = sample_grant();
    let body = ExecuteCreateSession {
        operation_id: "01960000-0000-7000-8000-0000000000aa".to_owned(),
        grant: grant.clone(),
        workspace_id: sample_workspace(),
        agent_program: HarnessKind::Cursor,
        working_directory: "/tmp/repo".to_owned(),
        access: RemoteSessionAccess::WriteRestricted,
        mode: "default".to_owned(),
        model: None,
        effort: None,
        fast: Some("off".to_owned()),
        work_roots: vec![],
        creator: RemoteCreateCreator::ParentSession {
            parent_central_session_id: sample_central_session(),
        },
    };
    assert!(!format!("{body:?}").contains(grant.expose_secret()));

    let call = ExecuteCreateSessionRpc::request(Envelope {
        target: target.clone(),
        body,
    });
    assert_eq!(call.announceable_kind(), Some(MacCallKind::CreateSession));
    let address = MacCallAddress::from(&call);
    assert!(address.permits(&sample_org(), &sample_machine(), &sample_enrollment(), None));
    assert!(!address.permits(
        &sample_org(),
        &sample_machine(),
        &EnrollmentId::try_from("01960000-0000-7000-8000-0000000000fe".to_owned()).unwrap(),
        None
    ));

    let state = SocketMacCallState::default();
    assert!(state.check_request(&call).is_err());

    let reply = ExecuteCreateSessionRpc::reply(Envelope {
        target,
        body: ExecuteCreateSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::FullAccessForbidden {},
        },
    });
    assert!(address.matches_reply(&TypedCallResult::Answered {
        reply: reply.clone(),
    }));
    let json = serde_json::to_string(&call).unwrap();
    let decoded: MacCall = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, call);
    let reply_json = serde_json::to_string(&reply).unwrap();
    let decoded_reply: MacCallReply = serde_json::from_str(&reply_json).unwrap();
    assert_eq!(decoded_reply, reply);
}

#[test]
fn remote_create_defaults_only_an_omitted_mode() {
    for program in [
        HarnessKind::Claude,
        HarnessKind::Codex,
        HarnessKind::Cursor,
        HarnessKind::Antigravity,
    ] {
        let mut wire = serde_json::json!({
            "operationId": "op-1", "targetMachineId": sample_machine(),
            "agentProgram": program, "workingDirectory": "/tmp/repo",
            "access": RemoteSessionAccess::WorkspaceWrite, "delegate": false,
        });
        let request: CreateRemoteSessionRequest = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(request.mode, "auto");
        for mode in ["", "  "] {
            wire["mode"] = serde_json::json!(mode);
            assert!(serde_json::from_value::<CreateRemoteSessionRequest>(wire.clone()).is_err());
        }
        // Central must receive the explicit value to answer FullAccessForbidden.
        for mode in ["bypassPermissions", "danger-full-access"] {
            wire["mode"] = serde_json::json!(mode);
            let request: CreateRemoteSessionRequest = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(request.mode, mode);
            assert!(is_forbidden_remote_mode(&request.mode));
        }
    }
}

#[test]
fn rejects_empty_fields_excessive_work_roots_and_identifies_forbidden_modes() {
    assert!(is_forbidden_remote_mode("bypassPermissions"));
    assert!(is_forbidden_remote_mode("BYPASS_PERMISSIONS"));
    assert!(is_forbidden_remote_mode("danger-full-access"));
    assert!(is_forbidden_remote_mode("full-access"));
    assert!(is_forbidden_remote_mode("yolo"));
    assert!(is_forbidden_remote_mode("   "));
    assert!(!is_forbidden_remote_mode("acceptEdits"));
    assert!(!is_forbidden_remote_mode("default"));
    assert!(!is_forbidden_remote_mode("plan"));

    let mut invalid = serde_json::json!({
        "operationId": "",
        "targetMachineId": sample_machine(),
        "agentProgram": "claude",
        "workingDirectory": "/tmp/repo",
        "access": "workspaceWrite",
        "mode": "acceptEdits",
        "delegate": false,
    });
    assert!(serde_json::from_value::<CreateRemoteSessionRequest>(invalid.clone()).is_err());

    invalid["operationId"] = serde_json::json!("op-1");
    invalid["workRoots"] = serde_json::json!(vec!["/tmp/a"; MAX_REMOTE_CREATE_WORK_ROOTS + 1]);
    assert!(serde_json::from_value::<CreateRemoteSessionRequest>(invalid).is_err());
}

#[test]
fn person_creator_names_the_signed_in_person_and_the_identity_free_owner_form_is_refused() {
    let person_id: workspace_ids::PersonId =
        "01960000-0000-7000-8000-0000000000b1".parse().unwrap();
    let creator = RemoteCreateCreator::Person {
        person_id: person_id.clone(),
    };
    let wire = serde_json::to_value(&creator).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({ "kind": "person", "personId": person_id.as_str() })
    );
    assert_eq!(
        serde_json::from_value::<RemoteCreateCreator>(wire).unwrap(),
        creator
    );
    for refused in [
        serde_json::json!({ "kind": "owner" }),
        serde_json::json!({ "kind": "person" }),
    ] {
        assert!(
            serde_json::from_value::<RemoteCreateCreator>(refused.clone()).is_err(),
            "{refused} must be refused"
        );
    }
}
