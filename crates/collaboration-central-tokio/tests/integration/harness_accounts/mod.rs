//! Phase 1C-1 drives real statement hosts below socket admission.
use crate::storage_support::HeldClock;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, DataFrame, FrameDirection, LinkFrame, MacCall, MacCallKind,
    MacCallReply, TypedCallResult, encode_text, harness_accounts_mac_rpc::*, person_link_rpc::*,
};
use central_storage::{SqlValue, Statement, StoreFailure};
use collaboration_central_core::{PersonSocketAttachment, WorkspaceRuntime, harness_transport::*};
use collaboration_central_tokio::{NativeDirectMessageStore, ObjectStorage, TokioWorkspaceStores};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CallFailure, Envelope};
use fleet_runtime::{ClockIds, FleetRuntime};
use fleet_runtime_ports::{Clock, SyncTime};
use fleet_storage_schema::workspace_migrations::{central_migrator, workspace_migrator};
use serde_json::{Value, json};
use std::{
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use workspace_ids::MachineId;

mod authority;
mod ceremonies;
mod query_cost;
mod snapshots;

#[derive(Default)]
struct ReachTracker {
    cases: usize,
    bins: std::collections::BTreeMap<&'static str, usize>,
}
impl ReachTracker {
    fn hit(&mut self, name: &'static str) {
        *self.bins.entry(name).or_default() += 1;
    }
    fn check(&self, label: &str, names: &[&str]) {
        eprintln!("{label} cases={} reach={:?}", self.cases, self.bins);
        assert!(self.cases >= 300);
        for name in names {
            assert!(self.bins.contains_key(name), "missing {name}")
        }
    }
}

const NOW: i64 = 1_800_000_000_000;
const ALGO: &str = "ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2";
fn id(n: u32) -> String {
    format!("019f0000-0000-7000-8000-{n:012x}")
}
fn parse<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}
fn target() -> HarnessMachineTarget {
    parse(
        json!({"organizationId":id(1),"machineId":id(2),"enrollmentId":id(3),"routerRunId":id(4)}),
    )
}
fn account(n: u32, factor: &str, age: i64) -> PersonSocketAttachment {
    parse(
        json!({"connectionId":id(11),"clientType":"web","personId":id(n),"sessionId":id(12),
        "organizationId":id(if n==10{11}else{1}),"permissions":if n==9{vec!["workspace:joinAny"]}else{vec![]},
        "authorizationSnapshotAtMs":NOW,"authorizationSnapshotValidUntilMs":NOW+300000,
        "personRevision":1,"organizationRevision":1,"sessionExpiresAtMs":NOW+500000,
        "secondFactor":{"at":NOW/1000-age,"method":factor}}),
    )
}
fn owner() -> PersonSocketAttachment {
    account(5, "passkey", 0)
}
fn key(byte: u8) -> MachineHandoffPublicKeyWire {
    let pk = vec![byte; 1952];
    let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA512, &pk);
    let prefix = hash.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    parse(
        json!({"kid":format!("mldsa65-sha512-{prefix}"),"enrollmentId":id(3),"mlDsa65PublicKeyB64":STANDARD.encode(pk)}),
    )
}
fn begin() -> MachineOnboardingOp {
    parse(
        json!({"operation":"begin","operationId":id(14),"machineId":id(2),"harness":"codex","method":"setupToken","profileLabel":"test","targetProfileId":null,"expiresInSeconds":10}),
    )
}
fn policy(floor: u16) -> SetMachineProfilePolicy {
    let mut value: SetMachineProfilePolicy = parse(
        json!({"operationId":id(15),"machineId":id(2),"harness":"codex","profileId":id(16),"weeklyQuotaFloorBps":0}),
    );
    value.weekly_quota_floor_bps = Some(Some(floor));
    value
}
fn upsert(revision: Option<u32>) -> WorkspaceExtensionsOp {
    parse(
        json!({"operation":"upsertBundle","operationId":id(17),"workspaceId":id(6),"expectedRevision":revision,"skills":[{"name":"demo","relativeFiles":[{"path":"SKILL.md","content":"# Demo"}]}]}),
    )
}
fn sync_request() -> WorkspaceExtensionsOp {
    parse(
        json!({"operation":"triggerSync","operationId":id(18),"workspaceId":id(6),"machineId":id(2),"harness":"codex"}),
    )
}

#[derive(Default, Clone, Copy)]
enum Mode {
    #[default]
    Online,
    Offline,
    Unsupported,
    Lost,
    Disconnect,
}
#[derive(Default)]
struct Mac {
    mode: Mutex<Mode>,
    calls: AtomicUsize,
    relays: AtomicUsize,
    live: Mutex<Option<HarnessMachineTarget>>,
}
impl HarnessMacTransport for Mac {
    fn current(
        &self,
        _: &OrganizationId,
        _: &MachineId,
        kind: Option<MacCallKind>,
    ) -> Result<HarnessMachineTarget, TargetUnavailable> {
        match *self.mode.lock().map_err(|_| TargetUnavailable::Offline)? {
            Mode::Offline => Err(TargetUnavailable::Offline),
            Mode::Unsupported if kind.is_some() => Err(TargetUnavailable::Unsupported),
            _ => Ok(self
                .live
                .lock()
                .map_err(|_| TargetUnavailable::Offline)?
                .clone()
                .unwrap_or_else(target)),
        }
    }
    fn send(&self, call: MacCall) -> Pin<Box<dyn Future<Output = HarnessAnswer> + Send + '_>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if matches!(*self.mode.lock().unwrap(), Mode::Disconnect) {
                return Err(CallFailure::NeverReached);
            }
            macro_rules! ack {
                ($r:ident,$tag:ident,$answer:ident) => {
                    MacCallReply::$tag(Envelope {
                        target: $r.target,
                        body: $answer::Accepted {},
                    })
                };
            }
            let reply = match call {
                MacCall::ApplyMachineProfilePolicy(r) => {
                    ack!(r, ApplyMachineProfilePolicy, ApplyMachineProfilePolicyReply)
                }
                MacCall::BeginMachineOnboarding(r) => {
                    ack!(r, BeginMachineOnboarding, BeginMachineOnboardingReply)
                }
                MacCall::CancelMachineOnboarding(r) => {
                    ack!(r, CancelMachineOnboarding, CancelMachineOnboardingReply)
                }
                MacCall::SubmitMachineOnboardingEnvelope(r) => {
                    self.relays.fetch_add(1, Ordering::SeqCst);
                    if matches!(*self.mode.lock().unwrap(), Mode::Lost) {
                        return Err(CallFailure::AnswerLost);
                    }
                    ack!(
                        r,
                        SubmitMachineOnboardingEnvelope,
                        SubmitMachineOnboardingEnvelopeReply
                    )
                }
                MacCall::SyncWorkspaceExtensions(r) => {
                    ack!(r, SyncWorkspaceExtensions, SyncWorkspaceExtensionsReply)
                }
                _ => panic!("unexpected mac call"),
            };
            Ok(TypedCallResult::Answered { reply })
        })
    }
}

#[derive(Clone)]
struct ClockRef(Arc<HeldClock>);
impl Clock for ClockRef {
    fn now(&self) -> SyncTime {
        self.0.now()
    }
}
type Runtime = WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>;
struct Fixture {
    rt: Runtime,
    mac: Arc<Mac>,
    clock: Arc<HeldClock>,
    central: Arc<ObjectStorage>,
    workspace: Arc<ObjectStorage>,
    root: tempfile::TempDir,
}
impl Fixture {
    fn runtime(
        root: &tempfile::TempDir,
        mac: Arc<Mac>,
        clock: Arc<HeldClock>,
        central: Arc<ObjectStorage>,
        workspace: Arc<ObjectStorage>,
    ) -> Runtime {
        let stores = TokioWorkspaceStores::with_fixture_store(
            root.path().to_owned(),
            id(6).parse().unwrap(),
            workspace,
        );
        let execution = FleetRuntime::open(
            target().organization_id,
            central.clone(),
            stores,
            clock.clone(),
            Arc::new(ClockIds::new(ClockRef(clock.clone()))),
            Default::default(),
            Arc::new(|_| {}),
        );
        WorkspaceRuntime::new(
            execution,
            central.clone(),
            Arc::new(NativeDirectMessageStore::new(central, clock)),
        )
        .with_harness_transport(mac)
    }
    async fn new() -> Self {
        let fixture = Self::open(tempfile::tempdir().unwrap(), central_migrator());
        fixture.seed().await;
        fixture
    }
    fn open(root: tempfile::TempDir, migrator: sqlx::migrate::Migrator) -> Self {
        let clock = HeldClock::at(NOW);
        let mac = Arc::new(Mac::default());
        let central = Arc::new(ObjectStorage::new(
            root.path().join("central.sqlite"),
            Arc::new(migrator),
        ));
        let workspace = Arc::new(ObjectStorage::new(
            root.path().join("workspace.sqlite"),
            Arc::new(workspace_migrator()),
        ));
        let rt = Self::runtime(
            &root,
            mac.clone(),
            clock.clone(),
            central.clone(),
            workspace.clone(),
        );
        Self {
            rt,
            mac,
            clock,
            central,
            workspace,
            root,
        }
    }
    async fn seed(&self) {
        self.scalar("SELECT count(*) FROM login_machines").await;
        let mut db = self.db("central").await;
        let stamp = "2026-12-24T00:00:00.000Z";
        let seed=format!("INSERT INTO signin_authorization_floors VALUES ('{}',1,'active','{}',0,0,0);
            INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES ('{}','Mac','enrolled',1,'{stamp}','{stamp}');
            INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at) VALUES ('{}','{}','{}','Mac','[]','enrolled','{}','allow',0,'{stamp}','{stamp}','{stamp}');
            INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES ('{}','Team','active','{stamp}','{stamp}');
            INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES ('{}','{}','{}','active','{}','test','{stamp}','{stamp}');",
            id(1),"a".repeat(64),id(2),id(3),id(30),id(2),id(5),id(6),id(31),id(2),id(6),id(32));
        sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
            .execute(&mut db)
            .await
            .unwrap();
        for n in [5, 8, 9] {
            sqlx::query(
                "INSERT INTO signin_person_authorization_floors VALUES (?,?,?,1,'active',0,0)",
            )
            .bind(id(n + 100))
            .bind(id(1))
            .bind(id(n))
            .execute(&mut db)
            .await
            .unwrap();
            if n != 9 {
                sqlx::query("INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,created_at,updated_at) VALUES (?,?,?,?,'active',1,'creator',?,?,?)").bind(id(200+n)).bind(id(6)).bind(id(n)).bind(if n==5{"workspace_manager"}else{"workspace_operator"}).bind(id(5)).bind(stamp).bind(stamp).execute(&mut db).await.unwrap();
            }
        }
    }
    async fn db(&self, store: &str) -> sqlx::SqliteConnection {
        use sqlx::Connection;
        sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new()
                .filename(self.root.path().join(format!("{store}.sqlite"))),
        )
        .await
        .unwrap()
    }
    async fn scalar(&self, sql: &'static str) -> i64 {
        let rows = self
            .central
            .read(Statement { sql, args: vec![] })
            .await
            .unwrap();
        let SqlValue::Integer(n) = rows.rows[0][0] else {
            panic!()
        };
        n.get()
    }
    async fn invoke<R: CentralLinkRpc<Target = OrganizationId>>(
        &self,
        who: &PersonSocketAttachment,
        body: R::Request,
    ) -> Result<TypedCallResult<CentralCallReply>, StoreFailure> {
        let call = R::request(Envelope {
            target: who.organization().clone(),
            body,
        });
        let frame = LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: id(35).parse().map_err(|_| StoreFailure::Unavailable)?,
            request: Box::new(call),
        });
        let text = encode_text(&frame, FrameDirection::ToCentral)
            .map_err(|_| StoreFailure::Unavailable)?;
        self.rt.fixture_harness_person(who, &text).await
    }
    async fn person<R: CentralLinkRpc<Target = OrganizationId>>(
        &self,
        who: &PersonSocketAttachment,
        body: R::Request,
    ) -> R::Reply {
        let TypedCallResult::Answered { reply } = self.invoke::<R>(who, body).await.unwrap() else {
            panic!("missing typed answer")
        };
        R::take_reply(reply).unwrap().body
    }
    async fn machine<R: CentralLinkRpc<Target = HarnessMachineTarget>>(
        &self,
        body: R::Request,
    ) -> R::Reply {
        let link = self.mac.live.lock().unwrap().clone().unwrap_or_else(target);
        let call = R::request(Envelope {
            target: link.clone(),
            body,
        });
        let TypedCallResult::Answered { reply } =
            self.rt.fixture_harness_machine(&link, call).await.unwrap()
        else {
            panic!("missing machine answer")
        };
        R::take_reply(reply).unwrap().body
    }
    async fn register(&self, key: MachineHandoffPublicKeyWire) -> RegisterMachineHandoffKeyReply {
        self.machine::<RegisterMachineHandoffKeyRpc>(RegisterMachineHandoffKey {
            operation_id: parse(json!(id(36))),
            key,
        })
        .await
    }
    async fn ready() -> Self {
        let f = Self::new().await;
        assert_eq!(
            f.register(key(7)).await,
            RegisterMachineHandoffKeyReply::Accepted {}
        );
        f
    }
    async fn onboard(&self, op: MachineOnboardingOp) -> MachineOnboardingReply {
        self.person::<MachineOnboardingRpc>(&owner(), op).await
    }
    async fn extensions(&self, op: WorkspaceExtensionsOp) -> WorkspaceExtensionsReply {
        self.person::<WorkspaceExtensionsRpc>(&owner(), op).await
    }
    async fn close(&self) {
        self.workspace.close().await;
        self.central.close().await;
    }
}
