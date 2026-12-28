//! Exercise the handlers beneath dispatch using an admitted, signed gateway connection.
use super::{PersonLinkAdmission, PersonLinkReply, WorkspaceRuntime};
use crate::{
    central_timers::{HeldTime, OutsideWakeDispatch},
    mcp_control_plane::SqliteCentral,
    organization_authority::{McpTokenVerifiers, PersonLinkAudiences, SignInVerifiers},
    person_request::{PersonRequestPolicy, PersonRequestVerifier},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_engine_test_support::sqlite::{database, key};
use central_link_protocol::{
    CentralCallReply, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult,
    person_link_rpc::{
        IssueMachineCapabilityTicket, IssueMachineCapabilityTicketRefusal,
        IssueMachineCapabilityTicketResult,
    },
    session_create_rpc::{CreateRemoteSessionRequest, RemoteSessionAccess},
};
use central_person_link::{PersonClientType, PersonSocketAttachment};
use central_storage::{BatchOutcome, StoreFailure};
use fleet_identity_protocol::{HarnessKind, OrganizationId};
use fleet_rpc::Envelope;
use fleet_runtime::{ClockIds, FleetRuntime};
use fleet_runtime_ports::{
    Clock, Ed25519Verification, Es256Verification, IssuerKeySource, KeyFetchFailure, ProofJwk,
    RawJwks, SignatureValidity, SyncTime, VerifyFailure,
};
use fleet_signin::{
    FleetPermission, IssuerKeyCache, IssuerSignatureVerifier,
    machine_token::{MachineTokenPolicy, MachineTokenVerifier},
    mcp_connect_grant_token::McpConnectGrantVerifier,
    mcp_portal_token::McpPortalTokenVerifier,
    organization_authority::{
        FleetOrganizationStatementTrust, FleetOrganizationStatementVerifier, StoredStampRead,
    },
    stamp_store::{StampStore, StampWrite, read_stamp},
};
use futures_util::future::BoxFuture;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde_json::{Value, json};
use std::sync::Arc;

const ISSUER: &str = "https://signin.example.invalid";
const CLI: &str = "https://central.example.invalid/ws/cli";
const STAMP: &str = "https://central.example.invalid/identity";
const NOW: i64 = 1_800_000_000;
const MACHINE_A: u32 = 6;
const MACHINE_B: u32 = 7;

struct ReadOnlyStamp(StoredStampRead);
impl StampStore for ReadOnlyStamp {
    fn read_stamp(&self) -> BoxFuture<'_, Result<StoredStampRead, StoreFailure>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
    fn write_stamp(&self, _: StampWrite) -> BoxFuture<'_, Result<BatchOutcome, StoreFailure>> {
        panic!("link admission must not replace the organization stamp")
    }
}

struct IssuerKeys(Vec<u8>);
impl IssuerKeySource for IssuerKeys {
    fn configured_source(&self) -> &str {
        "https://signin.example.invalid/jwks"
    }
    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        let keys = json!({"keys": [{
            "kid": "gateway-test", "kty": "OKP", "crv": "Ed25519", "alg": "EdDSA",
            "x": URL_SAFE_NO_PAD.encode(&self.0)
        }]});
        Ok(RawJwks {
            body: serde_json::to_vec(&keys).unwrap(),
            cache_control: None,
        })
    }
}

#[derive(Clone, Copy)]
struct LinkSignatures;
impl Ed25519Verification for LinkSignatures {
    async fn verify_ed25519(
        &self,
        key: &[u8],
        signed: &[u8],
        signature: &[u8],
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ED25519, key)
                .verify(signed, signature)
                .is_ok()
            {
                SignatureValidity::Valid
            } else {
                SignatureValidity::Invalid
            },
        )
    }
}
impl Es256Verification for LinkSignatures {
    async fn verify_es256(
        &self,
        _: &ProofJwk,
        _: &[u8],
        _: &[u8],
    ) -> Result<SignatureValidity, VerifyFailure> {
        panic!("link bearers do not carry a DPoP proof")
    }
}

fn signed(key: &Ed25519KeyPair, typ: &str, claims: Value) -> String {
    let header = json!({"typ":typ,"alg":"EdDSA","kid":"gateway-test"});
    let encode = |value: Value| URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).unwrap());
    let input = format!("{}.{}", encode(header), encode(claims));
    format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(key.sign(input.as_bytes()).as_ref())
    )
}

async fn admitted_gateway() -> (
    WorkspaceRuntime<SqliteCentral, OutsideWakeDispatch>,
    PersonSocketAttachment,
) {
    gateway_with_sessions(false).await
}

async fn gateway_with_sessions(
    seed_sessions: bool,
) -> (
    WorkspaceRuntime<SqliteCentral, OutsideWakeDispatch>,
    PersonSocketAttachment,
) {
    let signing = Ed25519KeyPair::from_seed_unchecked(&[37; 32]).unwrap();
    let keys = || IssuerKeys(signing.public_key().as_ref().to_vec());
    let time = HeldTime(SyncTime::from_unix_millis(NOW * 1000));
    let clock: Arc<dyn Clock> = Arc::new(time);
    let cache = Arc::new(IssuerKeyCache::default());
    let signatures =
        || IssuerSignatureVerifier::new(LinkSignatures, keys(), cache.clone(), clock.clone());
    let org: OrganizationId = key(1).try_into().unwrap();
    let trust =
        FleetOrganizationStatementTrust::new(ISSUER.into(), STAMP.into(), org.clone()).unwrap();
    let verifiers = SignInVerifiers::from_host_verifiers(
        FleetOrganizationStatementVerifier::new(
            LinkSignatures,
            keys(),
            cache.clone(),
            clock.clone(),
            trust,
        ),
        PersonRequestVerifier::new(
            signatures(),
            LinkSignatures,
            clock.clone(),
            PersonRequestPolicy {
                issuer: ISSUER.into(),
                audience: "central-admin".into(),
                public_origin: "https://central.example.invalid".into(),
            },
        ),
        MachineTokenVerifier::new(
            signatures(),
            clock.clone(),
            MachineTokenPolicy {
                issuer: ISSUER.into(),
                audience: "central-machine".into(),
            },
        ),
        McpTokenVerifiers {
            portal: McpPortalTokenVerifier::new(signatures(), clock.clone(), ISSUER.into()),
            connect: McpConnectGrantVerifier::new(signatures(), clock.clone(), ISSUER.into()),
        },
        None,
        &cache,
        PersonLinkAudiences {
            web: "central-web".into(),
            cli: CLI.into(),
        },
    );
    let stamp = signed(
        &signing,
        "fleet-organization-stamp+jwt",
        json!({
            "purpose":"fleet-organization-stamp","version":1,"iss":ISSUER,"aud":STAMP,
            "sub":org,"organization_id":org,"iat":NOW-1,"exp":NOW+600
        }),
    );
    let mut db = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    sqlx::query("UPDATE signin_organization_identity SET organization_statement=? WHERE id=?")
        .bind(stamp)
        .bind(org.as_str())
        .execute(&mut db)
        .await
        .unwrap();
    let stored = read_stamp(&mut db).await.unwrap();
    let policy = "a".repeat(64);
    sqlx::query("INSERT INTO signin_authorization_floors VALUES (?,3,'active',?,0,0,0)")
        .bind(org.as_str())
        .bind(&policy)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO signin_person_authorization_floors VALUES (?,?,?,4,'active',0,0)")
        .bind(key(2))
        .bind(org.as_str())
        .bind(key(3))
        .execute(&mut db)
        .await
        .unwrap();
    if seed_sessions {
        seed_machine_sessions(&mut db).await;
    }
    let token = signed(
        &signing,
        "at+jwt",
        json!({
            "iss":ISSUER,"aud":CLI,"sub":key(3),"sid":key(4),"jti":key(5),
            "iat":NOW-1,"exp":NOW+59,"organization_id":org,"authorization_subject_id":key(2),
            "token_profile":"person-ws-tui-gateway","target_machine_id":key(MACHINE_A),
            "person_revision":4,"organization_revision":3,"permission_policy_digest":policy,
            "permissions":["workspace:joinAny"],"session_expires_at_ms":(NOW+120)*1000,
            "authorization_snapshot_at_ms":NOW*1000,"authorization_snapshot_valid_until_ms":(NOW+100)*1000,
            "second_factor_at":null,"second_factor_method":null
        }),
    );
    let execution = FleetRuntime::open(
        org,
        Arc::new(SqliteCentral::from_connection(db)),
        OutsideWakeDispatch,
        clock,
        Arc::new(ClockIds::new(time)),
        Default::default(),
        Arc::new(|_| {}),
    );
    let runtime = WorkspaceRuntime::new(
        execution,
        Arc::new(ReadOnlyStamp(stored)),
        Arc::new(OutsideWakeDispatch),
    )
    .with_sign_in_verification(Arc::new(verifiers));
    let PersonLinkAdmission::Admitted(connection) = runtime
        .admit_person_link(PersonClientType::Cli, &token)
        .await
        .unwrap()
    else {
        panic!("signed gateway admission failed")
    };
    assert_eq!(connection.client_type(), PersonClientType::TuiGateway);
    assert_eq!(
        connection.target_machine_id().unwrap().as_str(),
        key(MACHINE_A)
    );
    assert!(connection.permits(FleetPermission::JoinAnyWorkspace));
    assert!(
        runtime
            .current_person_link_floors(&connection)
            .await
            .unwrap()
            .is_some()
    );
    (runtime, connection)
}

fn result(reply: PersonLinkReply, expected: &CorrelationId) -> TypedCallResult<CentralCallReply> {
    let PersonLinkReply::Frames(frames) = reply else {
        panic!("expected a call reply")
    };
    let [
        LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        }),
    ]: [LinkFrame; 1] = frames.try_into().unwrap()
    else {
        panic!("expected a single correlated reply")
    };
    assert_eq!(&correlation_id, expected);
    *result
}

#[tokio::test]
async fn gateway_ticket_handler_rejects_a_machine_outside_the_pin() {
    let (runtime, connection) = admitted_gateway().await;
    let request = |machine| Envelope {
        target: connection.organization().clone(),
        body: IssueMachineCapabilityTicket {
            machine_id: key(machine).parse().unwrap(),
            workspace_ids: None,
        },
    };
    let id = key(10).parse::<CorrelationId>().unwrap();
    let reply = runtime
        .handle_ticket_issuance(&connection, id.clone(), request(MACHINE_B))
        .await
        .unwrap();
    assert!(matches!(
        result(reply, &id),
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    ));

    // No signing custody is installed. A matching pin reaches ticket issuance.
    let id = key(11).parse::<CorrelationId>().unwrap();
    let reply = runtime
        .handle_ticket_issuance(&connection, id.clone(), request(MACHINE_A))
        .await
        .unwrap();
    assert!(matches!(
        result(reply, &id),
        TypedCallResult::Answered {
            reply: CentralCallReply::IssueMachineCapabilityTicket(Envelope {
                body: IssueMachineCapabilityTicketResult::Refused {
                    reason: IssueMachineCapabilityTicketRefusal::IssuanceUnavailable {}
                },
                ..
            })
        }
    ));
}

#[tokio::test]
async fn gateway_create_handler_rejects_a_machine_outside_the_pin() {
    let (runtime, connection) = admitted_gateway().await;
    let request = |machine| Envelope {
        target: connection.organization().clone(),
        body: CreateRemoteSessionRequest {
            operation_id: key(12),
            target_machine_id: key(machine).parse().unwrap(),
            workspace_id: Some(key(13).parse().unwrap()),
            agent_program: HarnessKind::Claude,
            working_directory: "/fixture".into(),
            access: RemoteSessionAccess::WorkspaceWrite,
            mode: "acceptEdits".into(),
            model: None,
            effort: None,
            fast: None,
            work_roots: vec![],
            caller_session: None,
            delegate: false,
        },
    };
    let id = key(14).parse::<CorrelationId>().unwrap();
    let reply = runtime
        .handle_person_create_session(&connection, id.clone(), request(MACHINE_B))
        .await
        .unwrap();
    assert!(matches!(
        result(reply, &id),
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    ));

    // The matching machine reaches the absent dispatcher, past the handler's permission checks.
    let id = key(15).parse::<CorrelationId>().unwrap();
    let reply = runtime
        .handle_person_create_session(&connection, id.clone(), request(MACHINE_A))
        .await
        .unwrap();
    assert!(matches!(
        result(reply, &id),
        TypedCallResult::Refused {
            reason: LinkCallRefusal::UnknownCall
        }
    ));
}

pub(super) async fn seed_machine_sessions(db: &mut sqlx::SqliteConnection) {
    let at = "2026-12-10T10:00:00.000Z";
    sqlx::query("INSERT INTO directory_workspaces(workspace_id,name,description,state,created_at,updated_at)
        VALUES (?1,'Test','','active',?2,?2)")
        .bind(key(20)).bind(at).execute(&mut *db).await.unwrap();
    sqlx::query("INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,created_at,updated_at)
        VALUES (?1,?2,?3,'workspace_manager','active',1,'creator',?3,?4,?4)")
        .bind(key(21)).bind(key(20)).bind(key(3)).bind(at).execute(&mut *db).await.unwrap();
    for machine in [MACHINE_A, MACHINE_B] {
        sqlx::query("INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at)
            VALUES (?1,?1,'enrolled',1,?2,?2)")
            .bind(key(machine)).bind(at).execute(&mut *db).await.unwrap();
        sqlx::query("INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at,allowance_generation)
            VALUES (?1,?2,?3,'active',?4,'person',?5,?5,1)")
            .bind(key(30+machine)).bind(key(machine)).bind(key(20)).bind(key(40+machine)).bind(at).execute(&mut *db).await.unwrap();
        sqlx::query("INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2)")
            .bind(key(50+machine)).bind(at).execute(&mut *db).await.unwrap();
        sqlx::query("INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at)
            VALUES (?1,?2,?3,'chat',?2,?3,'chat',1,?4,'codex','ordinary','operator','hash','confirmed','active',?5,?5,?5)")
            .bind(key(50+machine)).bind(key(machine)).bind(key(60+machine)).bind(key(20)).bind(at).execute(&mut *db).await.unwrap();
    }
}

#[tokio::test]
async fn gateway_session_pin_precedes_page_limit_and_lookahead() {
    let (runtime, gateway) = gateway_with_sessions(true).await;
    let correlation = key(80).parse().unwrap();
    let page = async |socket: &PersonSocketAttachment, limit: u16| {
        runtime
            .read_person_session_page(
                socket,
                serde_json::from_value(json!({"limit":limit})).unwrap(),
                &correlation,
                socket.organization(),
            )
            .await
    };

    let pinned = page(&gateway, 1).await.unwrap();
    let [session] = pinned.sessions.as_slice() else {
        panic!("expected one session")
    };
    assert_eq!(session.read_address.machine_id.as_str(), key(MACHINE_A));
    assert_eq!(pinned.next, None);

    let mut fields = serde_json::to_value(&gateway).unwrap();
    fields.as_object_mut().unwrap().remove("targetMachineId");
    let missing = serde_json::from_value(fields.clone()).unwrap();
    assert!(matches!(
        page(&missing, 1).await,
        Err(StoreFailure::Unavailable)
    ));
    for client in ["web", "cli"] {
        fields["clientType"] = json!(client);
        let unpinned = serde_json::from_value(fields.clone()).unwrap();
        let both = page(&unpinned, 2).await.unwrap();
        let ids = both
            .sessions
            .iter()
            .map(|s| s.read_address.machine_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, [key(MACHINE_B), key(MACHINE_A)]);
    }
}
