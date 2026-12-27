//! The owner's shared Codex server and two managed accounts with servers of their own. The
//! servers are stand-ins that answer every call and remember which thread it was for. The
//! session store, the thread catalogues and the rule between them are real.
#![expect(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "Fixture setup aborts on unexpected errors."
)]
use codex_acp_adapter::test_support::native_permission_echo::applied_router_sandbox;
use codex_native_integration::{NativePayloadSchemas, NativeSchemaBundle};
use collaboration_protocol::{
    CodexGeneration, EndpointDescription, ProviderIdentity, ProviderRequestedPolicy, RouterAccess,
    SessionRef, UuidIdentity,
};
use collaboration_runtime::{
    CodexAccountBackends, CodexAccountServers, CodexBackendDirectory, CodexBackendRefusal,
    CodexCatalogue, CodexGenerationSequence, EndpointDirectory, NativeControlBackend,
    NativeGenerationGate,
};
use futures_util::{SinkExt as _, StreamExt as _, future::BoxFuture};
use serde_json::{Value, json};
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderSessionRecord, RecordedAccountProfileId};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

pub const SERVICE: &str = "00000000-0000-4000-8000-000000000001";

fn native_schemas() -> Arc<NativePayloadSchemas> {
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "ThreadTurnsList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadQueueAdd",
        "ThreadSetName",
    ] {
        definitions.insert(format!("{name}Params"), json!({"type":"object"}));
        definitions.insert(format!("{name}Response"), json!({"type":"object"}));
    }
    let document = json!({"definitions":{
        "v2":definitions,"ServerRequest":{"type":"object"},"ServerNotification":{"type":"object"}
    }});
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&document).unwrap(),
    )]))
    .unwrap();
    Arc::new(NativePayloadSchemas::from_bundle(&bundle).unwrap())
}

/// One call a server got, without the handshake.
type Call = (String, String);

/// One Codex server on a folder of its own.
pub struct FakeCodex {
    folder: tempfile::TempDir,
    pub backend: NativeControlBackend,
    calls: Arc<Mutex<Vec<Call>>>,
    loaded: Arc<Mutex<Vec<String>>>,
    accepting: tokio::task::JoinHandle<()>,
}
impl Drop for FakeCodex {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}
impl FakeCodex {
    fn start(gate: NativeGenerationGate, sequence: &CodexGenerationSequence) -> Self {
        let folder = tempfile::Builder::new().prefix("cx-").tempdir().unwrap();
        let socket = folder.path().join("n.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        gate.activate(
            sequence.next_generation().unwrap(),
            socket,
            Some(native_schemas()),
        )
        .unwrap();
        let calls = Arc::<Mutex<Vec<Call>>>::default();
        let recorded = calls.clone();
        let loaded = Arc::<Mutex<Vec<String>>>::default();
        let listed = loaded.clone();
        let accepting = tokio::spawn(async move {
            let names = Arc::<Mutex<BTreeMap<String, String>>>::default();
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(
                    stream,
                    recorded.clone(),
                    names.clone(),
                    listed.clone(),
                ));
            }
        });
        Self {
            backend: NativeControlBackend {
                account: None,
                codex_home: folder.path().to_owned(),
                endpoint: session("any").endpoint,
                gate,
            },
            folder,
            calls,
            loaded,
            accepting,
        }
    }
    pub fn home(&self) -> &Path {
        self.folder.path()
    }
    pub fn generation(&self) -> CodexGeneration {
        self.backend.gate.acquire().unwrap().generation().clone()
    }
    /// The calls since the last look.
    pub fn take_calls(&self) -> Vec<Call> {
        std::mem::take(&mut *self.calls.lock().unwrap_or_else(PoisonError::into_inner))
    }
    /// Store threads the way Codex does, in the folder's own catalogue.
    pub async fn store_thread(&self, thread: &str, archived: bool) {
        let mut catalogue = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(self.home().join("state_5.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
        sqlx::query("CREATE TABLE IF NOT EXISTS threads (id TEXT PRIMARY KEY, archived INTEGER)")
            .execute(&mut catalogue)
            .await
            .unwrap();
        sqlx::query("INSERT INTO threads VALUES (?, ?)")
            .bind(thread)
            .bind(archived)
            .execute(&mut catalogue)
            .await
            .unwrap();
        catalogue.close().await.unwrap();
    }
    /// The thread is loaded on this server.
    pub fn load(&self, thread: &str) {
        let mut loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        loaded.push(thread.to_owned());
    }
    /// Store a thread with everything that a list of sessions reads.
    pub async fn store_listed_thread(&self, thread: &str, updated_at_ms: i64, said: &str) {
        let options = SqliteConnectOptions::new()
            .filename(self.home().join("state_5.sqlite"))
            .create_if_missing(true);
        let mut catalogue = SqliteConnection::connect_with(&options).await.unwrap();
        sqlx::raw_sql(
            "CREATE TABLE IF NOT EXISTS threads (id TEXT PRIMARY KEY, archived INTEGER,
              rollout_path TEXT, cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT,
              source TEXT, thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT,
              title TEXT, preview TEXT, first_user_message TEXT, created_at_ms INTEGER,
              updated_at_ms INTEGER);
             CREATE INDEX IF NOT EXISTS idx_threads_updated_at_ms
              ON threads(updated_at_ms DESC, id DESC);",
        )
        .execute(&mut catalogue)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO threads (id, archived, cwd, source, first_user_message, updated_at_ms)
             VALUES (?, 0, '/tmp', 'cli', ?, ?)",
        )
        .bind(thread)
        .bind(said)
        .bind(updated_at_ms)
        .execute(&mut catalogue)
        .await
        .unwrap();
        catalogue.close().await.unwrap();
    }
    pub fn break_catalogue(&self) {
        std::fs::write(self.home().join("state_5.sqlite"), "not a database").unwrap();
    }
}

async fn serve(
    stream: tokio::net::UnixStream,
    calls: Arc<Mutex<Vec<Call>>>,
    names: Arc<Mutex<BTreeMap<String, String>>>,
    loaded: Arc<Mutex<Vec<String>>>,
) {
    let mut wire = tokio_tungstenite::accept_async(stream).await.unwrap();
    while let Some(Ok(Message::Text(text))) = wire.next().await {
        let request: Value = serde_json::from_str(&text).unwrap();
        let method = request["method"].as_str().unwrap_or_default().to_owned();
        let thread = request["params"]["threadId"].as_str().unwrap_or_default();
        if method == "initialized" {
            continue;
        }
        if method != "initialize" {
            let call = (method.clone(), thread.to_owned());
            calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(call);
        }
        let result = {
            let mut names = names.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(name) = request["params"]["name"].as_str() {
                names.insert(thread.to_owned(), name.to_owned());
            }
            let about = json!({"id":thread,"cwd":"/tmp","status":{"type":"idle"},"turns":[],
                "name":names.get(thread),"model":"gpt-5.6-sol","reasoningEffort":"medium","createdAt":1,"updatedAt":1});
            match method.as_str() {
                "thread/read" => json!({"thread":about}),
                "thread/resume" => json!({
                    "cwd":"/tmp","model":"gpt-5.6-sol","approvalPolicy":"on-request",
                    "approvalsReviewer":"auto_review",
                    "activePermissionProfile":{"id":"router-workspace-write","extends":":workspace"},
                    "sandbox":applied_router_sandbox(&request),"thread":about
                }),
                "thread/turns/list" => json!({"data":[],"nextCursor":null}),
                // One thread for a page; the cursor is the place of the next one.
                "thread/loaded/list" => {
                    let loaded = loaded.lock().unwrap_or_else(PoisonError::into_inner);
                    let cursor = request["params"]["cursor"].as_str().unwrap_or("0");
                    let place: usize = cursor.parse().unwrap();
                    let next = (place + 1 < loaded.len()).then(|| (place + 1).to_string());
                    let page: Vec<_> = loaded.iter().skip(place).take(1).collect();
                    json!({"data":page,"nextCursor":next})
                }
                "thread/queue/add" => json!({"queuedSubmission":{"id":"queued-one"}}),
                "turn/start" => json!({"turn":{"id":"turn-one"}}),
                _ => json!({}),
            }
        };
        let mut frames = vec![json!({"id":request["id"],"result":result})];
        if method == "turn/start" {
            frames.push(
                json!({"method":"turn/completed","params":{"threadId":thread,
                "turn":{"id":"turn-one","items":[],"status":"completed"}}}),
            );
        }
        for frame in frames {
            if wire
                .send(Message::Text(frame.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

pub fn session(thread: &str) -> SessionRef {
    serde_json::from_value(json!({
        "endpoint":{"serviceId":SERVICE,"endpointId":"codex-local"},"sessionId":thread
    }))
    .unwrap()
}

/// One managed account. Its server exists, and serves from its start on.
pub struct Account {
    pub id: Uuid,
    pub codex: FakeCodex,
    running: Mutex<bool>,
    starts: watch::Sender<usize>,
    /// While this is false, a start does not finish.
    pub may_start: watch::Sender<bool>,
}
impl Account {
    pub fn starts(&self) -> usize {
        *self.starts.borrow()
    }
    pub async fn asked_to_start(&self) {
        self.starts
            .subscribe()
            .wait_for(|starts| *starts > 0)
            .await
            .unwrap();
    }
    fn is_running(&self) -> bool {
        *self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Accounts(pub [Account; 2]);
impl Accounts {
    fn find(&self, account: Uuid) -> Option<&Account> {
        self.0.iter().find(|known| known.id == account)
    }
}
impl CodexAccountServers for Accounts {
    fn running(&self, account: Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        let account = self
            .find(account)
            .filter(|account| account.is_running())
            .ok_or(CodexBackendRefusal::NotRunning)?;
        Ok(account.codex.backend.clone())
    }
    fn running_with<'a>(
        &'a self,
        account: Uuid,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(std::future::ready(self.running(account)))
    }
    fn start_for<'a>(
        &'a self,
        account: Uuid,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(async move {
            let account = self
                .find(account)
                .ok_or_else(|| CodexBackendRefusal::Account("no such account".to_owned()))?;
            if !account.is_running() {
                account.starts.send_modify(|starts| *starts += 1);
                let mut may_start = account.may_start.subscribe();
                may_start.wait_for(|may| *may).await.unwrap();
                *account
                    .running
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = true;
            }
            Ok(account.codex.backend.clone())
        })
    }
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>> {
        let folders = self.0.iter().map(|account| CodexCatalogue {
            codex_home: account.codex.home().to_owned(),
            account: Some(account.id),
            label: Some("work".to_owned()),
        });
        Box::pin(std::future::ready(Ok(folders.collect())))
    }
}

pub struct Rig {
    sequence: CodexGenerationSequence,
    root: tempfile::TempDir,
    pub shared: FakeCodex,
    pub accounts: Arc<Accounts>,
    pub servers: Arc<dyn CodexBackendDirectory>,
    pub endpoints: EndpointDirectory,
    pub description: EndpointDescription,
}

impl Rig {
    /// Two accounts whose servers are stopped, beside the shared server, which runs.
    pub async fn new() -> Self {
        let root = tempfile::Builder::new().prefix("rig-").tempdir().unwrap();
        let service: UuidIdentity = SERVICE.to_owned().try_into().unwrap();
        let sequence = CodexGenerationSequence::new(service.clone());
        let shared = FakeCodex::start(NativeGenerationGate::default(), &sequence);
        let accounts = Arc::new(Accounts([(); 2].map(|()| {
            let id = Uuid::now_v7();
            let mut codex = FakeCodex::start(NativeGenerationGate::for_account_server(), &sequence);
            codex.backend.account = Some(id);
            Account {
                id,
                codex,
                running: Mutex::new(false),
                starts: watch::Sender::new(0),
                may_start: watch::Sender::new(true),
            }
        })));
        let store = ProviderOperationStore::open(&database(root.path()))
            .await
            .unwrap();
        let servers = Arc::new(CodexAccountBackends::new(
            shared.backend.clone(),
            accounts.clone(),
            Arc::new(tokio::sync::Mutex::new(store)),
        ));
        // Only the shared server has an endpoint description.
        let description: EndpointDescription = serde_json::from_value(json!({
            "endpoint":session("any").endpoint,"label":"Fixture",
            "availability":{"state":"available","observedAt":"2026-12-26T00:00:00Z"},
            "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"codex-native.sock",
                "schemaDigest":native_schemas().schema_digest(),"generation":shared.generation()}]
        }))
        .unwrap();
        let endpoints = EndpointDirectory::new(service);
        endpoints.publish(description.clone()).unwrap();
        Self {
            sequence,
            root,
            shared,
            accounts,
            servers,
            endpoints,
            description,
        }
    }

    /// This server ends and runs again, on the same socket and with a new generation.
    pub fn restart(&self, codex: &FakeCodex) {
        let gate = &codex.backend.gate;
        gate.retire().unwrap();
        gate.activate(
            self.sequence.next_generation().unwrap(),
            codex.home().join("n.sock"),
            Some(native_schemas()),
        )
        .unwrap();
    }

    /// Save a session's row, with its account when it is a managed one.
    pub async fn save(&self, thread: &str, account: Option<&Account>) -> SessionRef {
        let human = ProviderIdentity::try_human("owner".into()).unwrap();
        let target = session(thread);
        let pinned = account
            .map(|account| RecordedAccountProfileId::try_from(account.id.to_string()).unwrap());
        let mut store = ProviderOperationStore::open(&database(self.root.path()))
            .await
            .unwrap();
        store
            .record_session(&ProviderSessionRecord {
                account_profile_id: pinned,
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: target.clone(),
                working_directory: "/tmp".to_owned().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: human.clone(),
                approver: human,
                updated_at_ms: 10,
                resume: Default::default(),
            })
            .await
            .unwrap();
        store.close().await.unwrap();
        target
    }

    /// Damage the stored account of a session, as no Router would write it.
    pub async fn damage_account_of(&self, target: &SessionRef) {
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(database(self.root.path())),
        )
        .await
        .unwrap();
        let changed = sqlx::query(
            "UPDATE provider_session_records SET account_profile_id='damaged' WHERE target_session_id=?",
        )
        .bind(String::from(target.session_id.clone()))
        .execute(&mut db)
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        db.close().await.unwrap();
    }

    /// The servers in one order: the shared one, then the two accounts.
    pub fn codexes(&self) -> [&FakeCodex; 3] {
        let [first, second] = &self.accounts.0;
        [&self.shared, &first.codex, &second.codex]
    }

    /// Exactly one server was called since the last look, and only for this session.
    pub fn assert_only(&self, server: usize, target: &SessionRef, what: &str) {
        let thread = String::from(target.session_id.clone());
        for (index, codex) in self.codexes().into_iter().enumerate() {
            let calls = codex.take_calls();
            assert_eq!(
                !calls.is_empty(),
                index == server,
                "{what} on {index}: {calls:?}"
            );
            assert!(
                calls.iter().all(|(_, called)| *called == thread),
                "{what}: {calls:?}"
            );
        }
    }
}

fn database(root: &Path) -> PathBuf {
    root.join("provider-operations.sqlite")
}
