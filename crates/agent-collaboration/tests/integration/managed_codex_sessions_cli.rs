//! `agent-sessions` with sessions of managed Codex accounts: the compiled program against a
//! scripted Router, real Codex catalogues, and a stand-in `codex` that records how it was
//! started.
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "Invalid test fixtures must fail immediately."
)]
use agent_session_inventory::test_support::fake_api_support::{
    FakeCollaborationApi, FakeReply, RecordedCall,
};
use serde_json::{Value, json};
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

const OWNED: &str = "019f0000-0000-7000-8000-00000000a001";
const MANAGED: &str = "019f0000-0000-7000-8000-00000000a002";
const ACCOUNT: &str = "work account";

struct Mac {
    api: FakeCollaborationApi,
    home: tempfile::TempDir,
}

struct Ran {
    stdout: String,
    stderr: String,
    succeeded: bool,
    calls: Vec<RecordedCall>,
}

async fn store_session(home: &Path, id: &str, updated_at_ms: i64) {
    std::fs::create_dir_all(home).unwrap();
    let options = SqliteConnectOptions::new()
        .filename(home.join("state_5.sqlite"))
        .create_if_missing(true);
    let mut catalogue = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, rollout_path TEXT,
          cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT,
          thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT,
          preview TEXT, first_user_message TEXT, created_at_ms INTEGER, updated_at_ms INTEGER);
         CREATE INDEX idx_threads_updated_at_ms ON threads(updated_at_ms DESC, id DESC);
         CREATE INDEX idx_threads_created_at_ms ON threads(created_at_ms DESC, id DESC);",
    )
    .execute(&mut catalogue)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO threads (id, archived, cwd, model, reasoning_effort, source, title,
          first_user_message, created_at_ms, updated_at_ms)
         VALUES (?, 0, '/work', 'gpt-5.6-sol', 'high', 'cli', 'Title', 'hello', ?, ?)",
    )
    .bind(id)
    .bind(updated_at_ms)
    .bind(updated_at_ms)
    .execute(&mut catalogue)
    .await
    .unwrap();
    catalogue.close().await.unwrap();
}

impl Mac {
    /// The owner's own session is older than the one on the managed account.
    async fn new() -> Self {
        let api = FakeCollaborationApi::in_router_root(
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
        )
        .expect("scripted Router");
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let mac = Self { api, home };
        store_session(&mac.home.path().join(".codex"), OWNED, 1_000).await;
        store_session(&mac.account_folder(), MANAGED, 2_000).await;
        let private = mac.home.path().join("app-server");
        std::fs::create_dir(&private).unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        let codex = mac.home.path().join("bin/codex");
        std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
        let recorded = mac.recorded();
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\" \"$@\" > '{}'\n",
            recorded.display()
        );
        std::fs::write(&codex, script).unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o700)).unwrap();
        mac
    }

    fn account_folder(&self) -> PathBuf {
        self.home.path().join("account")
    }
    fn recorded(&self) -> PathBuf {
        self.home.path().join("codex-started")
    }
    fn folders(&self) -> FakeReply {
        let folder = self.account_folder();
        FakeReply::Result(json!({"accounts":[{"codexHome":folder,"label":ACCOUNT}]}))
    }
    fn server(&self) -> FakeReply {
        FakeReply::Result(json!({
            "kind":"account","codexHome":self.account_folder(),"socket":"/tmp/account.sock",
            "generation":{"serviceEpoch":"00000000-0000-4000-8000-000000000002","generation":7}
        }))
    }

    async fn agent_sessions(&mut self, arguments: &[&str], replies: Vec<FakeReply>) -> Ran {
        let expected = replies.len();
        let calls = self.api.serve(replies);
        let path = format!("{}:/usr/bin:/bin", self.home.path().join("bin").display());
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-sessions"))
            .args(arguments)
            .current_dir(self.home.path())
            .env_clear()
            .env("HOME", self.home.path())
            .env("PATH", path)
            .env("CODEX_ROUTER_DEBUG_ROUTER_ROOT", self.api.directory())
            // A debug build refuses to guess it. No managed session uses it.
            .env(
                "CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET",
                self.home.path().join("app-server/shared.sock"),
            )
            .kill_on_drop(true)
            .output()
            .await
            .expect("agent-sessions");
        assert!(
            calls.is_finished(),
            "it made fewer than {expected} calls: {output:?}"
        );
        Ran {
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
            succeeded: output.status.success(),
            calls: calls.await.unwrap().unwrap(),
        }
    }

    /// The folder and the arguments that Codex was started with.
    fn started(&self) -> (String, Vec<String>) {
        let started = std::fs::read_to_string(self.recorded()).expect("codex was started");
        let mut lines = started.lines().map(str::to_owned);
        (lines.next().unwrap(), lines.collect())
    }
}

#[tokio::test]
async fn a_list_shows_the_managed_sessions_with_their_account_in_one_order() {
    let mut mac = Mac::new().await;
    let folders = mac.folders();
    let list = ["--list", "--any", "--format", "json"];
    let ran = mac.agent_sessions(&list, vec![folders]).await;
    assert!(ran.succeeded, "{}", ran.stderr);
    assert_eq!(ran.stderr, "");
    assert_eq!(ran.calls[0]["tool"], "codex_account_folders");
    let listed: Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(listed[0]["session_id"], MANAGED);
    assert_eq!(listed[0]["account"], ACCOUNT);
    assert_eq!(listed[1]["session_id"], OWNED);
    assert!(listed[1].get("account").is_none());
    assert_eq!(listed.as_array().unwrap().len(), 2);
}

/// The programs are updated before the Router is restarted.
#[tokio::test]
async fn an_older_router_leaves_the_owners_sessions_and_says_what_is_missing() {
    let mut mac = Mac::new().await;
    let list = ["--list", "--any", "--format", "json"];
    let ran = mac
        .agent_sessions(&list, vec![FakeReply::UnknownTool])
        .await;
    assert!(ran.succeeded, "{}", ran.stderr);
    let listed: Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["session_id"], OWNED);
    assert!(
        ran.stderr
            .contains("Sessions of Codex accounts are missing"),
        "{}",
        ran.stderr
    );
}

/// The Router loaded the session with its tools. Codex gets nothing that differs from that,
/// no Router profile, and no word of the tools or a token.
#[tokio::test]
async fn a_managed_session_is_resumed_on_its_accounts_server_with_nothing_changed() {
    let mut mac = Mac::new().await;
    let replies = vec![mac.folders(), mac.server()];
    let ran = mac.agent_sessions(&["--last", "--any"], replies).await;
    assert!(ran.succeeded, "{}", ran.stderr);
    assert_eq!(ran.stderr, "");
    let open = &ran.calls[1];
    assert_eq!(open["tool"], "codex_session_server");
    assert_eq!(
        open["arguments"],
        json!({"sessionId":MANAGED,"purpose":"open"})
    );
    let (codex_home, arguments) = mac.started();
    assert_eq!(Path::new(&codex_home), mac.account_folder());
    assert_eq!(
        arguments,
        [
            "--remote",
            "unix:///tmp/account.sock",
            "resume",
            "--",
            MANAGED
        ]
    );
}

#[tokio::test]
async fn an_argument_that_differs_is_passed_on_and_its_price_is_said_first() {
    let mut mac = Mac::new().await;
    let replies = vec![mac.folders(), mac.server()];
    let resume = ["--last", "--any", "--", "--model", "gpt-other"];
    let ran = mac.agent_sessions(&resume, replies).await;
    assert!(ran.succeeded, "{}", ran.stderr);
    assert!(
        ran.stderr.contains("without the Router's tools"),
        "{}",
        ran.stderr
    );
    let (_, arguments) = mac.started();
    let expected = [
        "--remote",
        "unix:///tmp/account.sock",
        "--model",
        "gpt-other",
        "resume",
        "--",
        MANAGED,
    ];
    assert_eq!(arguments, expected);
}

#[tokio::test]
async fn a_refusal_of_the_router_is_shown_and_codex_is_not_started() {
    let mut mac = Mac::new().await;
    let refused = json!({"kind":"refused","reason":"this Codex account is not signed in"});
    let replies = vec![mac.folders(), FakeReply::Result(refused)];
    let ran = mac.agent_sessions(&["--last", "--any"], replies).await;
    assert!(!ran.succeeded);
    assert!(ran.stderr.contains("is not signed in"), "{}", ran.stderr);
    assert!(!mac.recorded().exists());
}

fn catalogue(home: &Path) -> PathBuf {
    home.join("state_5.sqlite")
}

/// Found by the beginning of its id, also when the owner never ran Codex and when the account has no label.
#[tokio::test]
async fn a_managed_session_is_opened_by_its_id_on_its_accounts_server() {
    let mut mac = Mac::new().await;
    std::fs::remove_file(catalogue(&mac.home.path().join(".codex"))).unwrap();
    let unnamed = json!({"accounts":[{"codexHome":mac.account_folder(),"label":""}]});
    let folders = || FakeReply::Result(unnamed.clone());
    let replies = vec![folders(), folders(), mac.server()];
    let resume = ["--provider", "openai", "--id", "019f0000"];
    let ran = mac.agent_sessions(&resume, replies).await;
    assert!(ran.succeeded, "{}", ran.stderr);
    let (codex_home, arguments) = mac.started();
    assert_eq!(Path::new(&codex_home), mac.account_folder());
    assert_eq!(arguments.last().map(String::as_str), Some(MANAGED));
    assert_eq!(arguments[1], "unix:///tmp/account.sock");
}

/// The id is known, and whose it is cannot be found out: nothing is started.
#[tokio::test]
async fn an_id_whose_owner_cannot_be_found_is_not_opened_on_the_shared_server() {
    for (broken, replies) in [(false, 0), (true, 1)] {
        let mut mac = Mac::new().await;
        if broken {
            std::fs::write(catalogue(&mac.account_folder()), "not a database").unwrap();
        }
        let mut answers: Vec<_> = (0..replies).map(|_| mac.folders()).collect();
        answers.push(FakeReply::Disconnect);
        let resume = ["--provider", "openai", "--id", MANAGED];
        let ran = mac.agent_sessions(&resume, answers).await;
        assert!(!ran.succeeded);
        assert!(
            ran.stderr
                .contains("could not find out which Codex account"),
            "{}",
            ran.stderr
        );
        assert_eq!(ran.stderr.contains(ACCOUNT), broken, "{}", ran.stderr);
        assert!(!mac.recorded().exists());
    }
}

/// His own session needs no word of the Router.
#[tokio::test]
async fn the_owners_own_session_is_his_without_a_question() {
    let mut mac = Mac::new().await;
    let resume = ["--provider", "openai", "--dry-run", "--id", OWNED];
    let ran = mac.agent_sessions(&resume, Vec::new()).await;
    assert!(ran.succeeded, "{}", ran.stderr);
    assert!(
        ran.stdout.starts_with("codex --profile codex-router"),
        "{}",
        ran.stdout
    );
}
