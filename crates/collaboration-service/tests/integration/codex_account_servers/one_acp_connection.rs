//! One client connection with sessions on two Codex servers.
use super::*;
use codex_acp_adapter::{
    NativeStoredSessions,
    test_support::{
        conversation_operation_recorder::AcceptingConversationRecorder,
        recording_scratch_scopes::RecordingScratchScopes,
    },
};
use collaboration_runtime::{AccountFolders, AcpChannelListener};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines},
    net::unix::{OwnedReadHalf, OwnedWriteHalf},
};
use tokio_util::sync::CancellationToken;

struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    write: OwnedWriteHalf,
    /// Answers that came while the test waited for another one.
    early: Vec<Value>,
    stop: CancellationToken,
    serving: tokio::task::JoinHandle<std::io::Result<()>>,
    _folder: tempfile::TempDir,
}

impl Client {
    async fn connect(rig: &Rig) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::Builder::new().prefix("acp-").tempdir().unwrap();
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = folder.path().join("a.sock");
        let listener = AcpChannelListener::bind(
            &path,
            SERVICE.to_owned().try_into().unwrap(),
            rig.servers.clone(),
            Arc::new(
                NativeStoredSessions::new(rig.shared.home().to_owned(), "fixture".into())
                    .with_accounts(Arc::new(AccountFolders(rig.servers.clone()))),
            ),
            Arc::new(UnmaterializedThreadHolder::new()),
            Arc::new(AcceptingConversationRecorder),
            Arc::new(RecordingScratchScopes::default()),
        )
        .unwrap();
        let stop = CancellationToken::new();
        let serving = tokio::spawn(listener.run(stop.clone()));
        let stream = tokio::net::UnixStream::connect(&path).await.unwrap();
        let (read, write) = stream.into_split();
        let mut client = Self {
            lines: BufReader::new(read).lines(),
            write,
            early: Vec::new(),
            stop,
            serving,
            _folder: folder,
        };
        client
            .send(0, "initialize", json!({"protocolVersion":1}))
            .await;
        assert!(client.answer(0).await["error"].is_null());
        client
    }

    async fn send(&mut self, id: u64, method: &str, params: Value) {
        let frame = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let line = format!("{frame}\n");
        self.write.write_all(line.as_bytes()).await.unwrap();
    }
    async fn load(&mut self, id: u64, target: &SessionRef) {
        let params = json!({"sessionId":target.session_id,"cwd":"/tmp","mcpServers":[],
            "_meta":{"codex-router/replayHistory":false}});
        self.send(id, "session/load", params).await;
    }
    async fn prompt(&mut self, id: u64, target: &SessionRef) {
        let params = json!({"sessionId":target.session_id,"prompt":[{"type":"text","text":"go"}]});
        self.send(id, "session/prompt", params).await;
    }

    async fn answer(&mut self, id: u64) -> Value {
        if let Some(known) = self.early.iter().position(|frame| frame["id"] == id) {
            return self.early.swap_remove(known);
        }
        loop {
            let line = self.lines.next_line().await.unwrap();
            let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if frame["id"] == id {
                return frame;
            }
            if frame["id"].is_u64() {
                self.early.push(frame);
            }
        }
    }
    async fn succeeds(&mut self, id: u64) {
        let answer = self.answer(id).await;
        assert!(answer["error"].is_null(), "{answer}");
    }
    async fn stop(self) {
        drop(self.write);
        self.stop.cancel();
        self.serving.await.unwrap().unwrap();
    }
}

async fn owned_and_managed(rig: &Rig) -> [SessionRef; 2] {
    [
        rig.save(&thread(), None).await,
        rig.save(&thread(), Some(first_account(rig))).await,
    ]
}

/// Each prompt runs on its own session's server. When one server is replaced, only its
/// sessions are lost, and they come back with a load.
#[tokio::test]
async fn two_sessions_on_one_connection_each_stay_on_their_server() {
    let rig = Rig::new().await;
    let [owned, managed] = owned_and_managed(&rig).await;
    let mut client = Client::connect(&rig).await;
    client.load(1, &managed).await;
    client.succeeds(1).await;
    rig.assert_only(1, &managed, "the managed load");
    client.load(2, &owned).await;
    client.succeeds(2).await;
    rig.assert_only(0, &owned, "the owner's load");
    for (id, server, target) in [(3, 1, &managed), (4, 0, &owned), (5, 1, &managed)] {
        client.prompt(id, target).await;
        client.succeeds(id).await;
        rig.assert_only(server, target, "a prompt");
    }

    first_account(&rig).codex.backend.gate.retire().unwrap();
    client.prompt(6, &owned).await;
    client.succeeds(6).await;
    rig.assert_only(0, &owned, "a prompt beside a stopped server");
    client.prompt(7, &managed).await;
    let lost = client.answer(7).await;
    let reason = lost["error"]["message"].as_str().unwrap();
    assert!(reason.contains("retired"), "{lost}");
    client.stop().await;
}

/// The managed session's server has to start first. The owner's session goes on meanwhile.
/// What the client sent for the waiting session is kept, and answered after its load. A
/// prompt sent before the load was answered is refused as busy on any server, as always.
#[tokio::test]
async fn a_server_that_starts_holds_up_only_its_own_session() {
    let rig = Rig::new().await;
    let [owned, managed] = owned_and_managed(&rig).await;
    let account = first_account(&rig);
    account.may_start.send_replace(false);
    let mut client = Client::connect(&rig).await;
    client.load(1, &managed).await;
    client.prompt(2, &managed).await;
    account.asked_to_start().await;
    client.load(3, &owned).await;
    client.succeeds(3).await;
    client.prompt(4, &owned).await;
    client.succeeds(4).await;
    rig.assert_only(0, &owned, "the owner's session");
    assert!(client.early.is_empty(), "{:?}", client.early);

    account.may_start.send_replace(true);
    client.succeeds(1).await;
    let sent_too_early = client.answer(2).await;
    assert_ne!(sent_too_early["error"]["code"], -32000, "{sent_too_early}");
    client.prompt(5, &managed).await;
    client.succeeds(5).await;
    let methods: Vec<_> = account
        .codex
        .take_calls()
        .into_iter()
        .map(|(method, _)| method)
        .collect();
    let at = |wanted: &str| methods.iter().position(|method| method == wanted);
    assert!(
        at("thread/resume").is_some() && at("thread/resume") < at("turn/start"),
        "{methods:?}"
    );
    assert_eq!(account.starts(), 1);
    client.stop().await;
}

/// The account may not serve. Only the load that needed it hears so.
#[tokio::test]
async fn a_refused_load_leaves_the_connection_and_its_other_session() {
    let rig = Rig::new().await;
    let [owned, managed] = owned_and_managed(&rig).await;
    rig.damage_account_of(&managed).await;
    let mut client = Client::connect(&rig).await;
    client.load(1, &managed).await;
    let refused = client.answer(1).await;
    assert!(refused["error"]["message"].is_string(), "{refused}");
    client.load(2, &owned).await;
    client.succeeds(2).await;
    client.prompt(3, &owned).await;
    client.succeeds(3).await;
    rig.assert_only(0, &owned, "the owner's session");
    client.stop().await;
}

/// The account's server is about to stop for a sign-in. The client keeps its connection, and
/// its next prompt is refused with what to do. Its other session does not notice.
#[tokio::test]
async fn a_server_that_is_closing_gets_no_new_turn_from_an_open_connection() {
    let rig = Rig::new().await;
    let [owned, managed] = owned_and_managed(&rig).await;
    let mut client = Client::connect(&rig).await;
    client.load(1, &managed).await;
    client.succeeds(1).await;
    client.load(2, &owned).await;
    client.succeeds(2).await;
    let account = first_account(&rig);
    account.codex.take_calls();
    account.codex.backend.gate.close().unwrap();
    client.prompt(3, &managed).await;
    let refused = client.answer(3).await;
    let reason = refused["error"]["message"].as_str().unwrap();
    assert!(reason.contains("signing in"), "{refused}");
    assert!(account.codex.take_calls().is_empty());
    client.prompt(4, &owned).await;
    client.succeeds(4).await;
    client.stop().await;
}

/// This connection opened only the owner's session. A prompt for another one is refused, and
/// begins no turn on either server.
#[tokio::test]
async fn a_prompt_for_a_session_that_was_never_opened_here_starts_no_turn_anywhere() {
    let rig = Rig::new().await;
    let [owned, managed] = owned_and_managed(&rig).await;
    let mut client = Client::connect(&rig).await;
    client.load(1, &owned).await;
    client.succeeds(1).await;
    client.prompt(2, &managed).await;
    let refused = client.answer(2).await;
    assert!(refused["error"].is_object(), "{refused}");
    for codex in rig.codexes() {
        let calls = codex.take_calls();
        assert!(
            calls.iter().all(|(method, _)| method != "turn/start"),
            "{calls:?}"
        );
    }
    client.stop().await;
}

/// The Router answers the list itself, from every folder. No account's server is started.
#[tokio::test]
async fn the_acp_list_has_the_sessions_of_every_folder_and_says_when_one_is_missing() {
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    rig.shared.store_listed_thread("owned", 20, "hello").await;
    first.codex.store_listed_thread("first", 30, "hello").await;
    second
        .codex
        .store_listed_thread("second", 10, "hello")
        .await;
    let mut client = Client::connect(&rig).await;
    let listed = |answer: &Value| -> Vec<String> {
        let sessions = answer["result"]["sessions"].as_array().unwrap().iter();
        sessions
            .map(|session| session["sessionId"].as_str().unwrap().to_owned())
            .collect()
    };
    client.send(1, "session/list", json!({})).await;
    let answer = client.answer(1).await;
    assert_eq!(listed(&answer), ["first", "owned", "second"]);
    assert!(answer["result"]["_meta"].is_null(), "{answer}");

    second.codex.break_catalogue();
    client.send(2, "session/list", json!({})).await;
    let answer = client.answer(2).await;
    assert_eq!(listed(&answer), ["first", "owned"]);
    let incomplete = answer.pointer("/result/_meta/codexRouter/incomplete");
    assert_eq!(incomplete, Some(&json!(true)));
    assert_eq!((first.starts(), second.starts()), (0, 0));
    client.stop().await;
}
