use super::*;
use crate::test_support::fake_api_support::{FakeCollaborationApi, FakeReply};
use serde_json::json;
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};

const SESSION: &str = "019f0000-0000-7000-8000-00000000a001";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Folder {
    NeverUsed,
    Lacks,
    HasArchived,
    Broken,
}

impl Folder {
    async fn create(self, home: &Path) {
        std::fs::create_dir(home).unwrap();
        let file = home.join("state_5.sqlite");
        match self {
            Self::NeverUsed => {}
            Self::Broken => std::fs::write(file, "not a database").unwrap(),
            Self::Lacks | Self::HasArchived => {
                let thread = if self == Self::Lacks {
                    "other"
                } else {
                    SESSION
                };
                let options = SqliteConnectOptions::new()
                    .filename(file)
                    .create_if_missing(true);
                let mut catalogue = SqliteConnection::connect_with(&options).await.unwrap();
                sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER)")
                    .execute(&mut catalogue)
                    .await
                    .unwrap();
                sqlx::query("INSERT INTO threads VALUES (?, 1)")
                    .bind(thread)
                    .execute(&mut catalogue)
                    .await
                    .unwrap();
                catalogue.close().await.unwrap();
            }
        }
    }
}

struct Mac {
    homes: tempfile::TempDir,
    api: FakeCollaborationApi,
}

impl Mac {
    async fn new(person: Folder, account: Folder) -> Self {
        let homes = tempfile::tempdir().unwrap();
        person.create(&homes.path().join("person")).await;
        account.create(&homes.path().join("account")).await;
        let api = FakeCollaborationApi::new(
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
        );
        Self {
            homes,
            api: api.unwrap(),
        }
    }

    fn folders(&self, label: &str) -> FakeReply {
        let home = self.homes.path().join("account");
        FakeReply::Result(json!({"accounts":[{"codexHome":home,"label":label}]}))
    }

    /// Whose the session is, when the Router gets exactly these calls.
    async fn owner(
        &mut self,
        replies: Vec<FakeReply>,
        starts_nothing: bool,
    ) -> Result<CodexSessionOwner, SessionsCommandError> {
        let calls = self.api.serve(replies);
        let owner = find_codex_session_owner(
            Some(self.api.directory()),
            &self.homes.path().join("person"),
            SESSION,
            starts_nothing,
        )
        .await;
        assert!(calls.is_finished(), "a call to the Router is missing");
        calls.await.unwrap().unwrap();
        owner
    }
}

#[derive(Clone, Copy, Debug)]
enum Answer {
    Shared,
    Account,
    Refused,
    None,
}

/// Every state of the two folders with every answer of the Router. The session is taken for
/// the person's own only if their folder has it, the Router says so, or all was read.
#[tokio::test]
async fn a_session_is_never_taken_for_the_persons_own_by_guessing() {
    use Folder::{Broken, HasArchived, Lacks, NeverUsed};
    for person in [NeverUsed, Lacks, HasArchived, Broken] {
        for account in [NeverUsed, Lacks, HasArchived, Broken] {
            for answer in [
                Answer::Shared,
                Answer::Account,
                Answer::Refused,
                Answer::None,
            ] {
                let mut mac = Mac::new(person, account).await;
                let home = mac.homes.path().join("account");
                let mut replies = Vec::new();
                if person != HasArchived {
                    replies.push(mac.folders("work"));
                    if account != HasArchived {
                        replies.push(match answer {
                            Answer::Shared => FakeReply::Result(json!({"kind":"shared"})),
                            Answer::Account => FakeReply::Result(json!({
                                "kind":"account","codexHome":home,"socket":"/s/one.sock",
                                "generation":{"serviceEpoch":"00000000-0000-4000-8000-000000000002","generation":7}
                            })),
                            Answer::Refused => FakeReply::Result(
                                json!({"kind":"refused","reason":"it is not signed in"}),
                            ),
                            Answer::None => FakeReply::Disconnect,
                        });
                    }
                }

                let owner = mac.owner(replies, false).await;

                let case = format!("{person:?} {account:?} {answer:?}: {owner:?}");
                let work = CodexSessionOwner::Account("work".to_owned());
                match (person, account, answer) {
                    (HasArchived, _, _) | (_, NeverUsed | Lacks | Broken, Answer::Shared) => {
                        assert_eq!(owner.expect(&case), CodexSessionOwner::Person, "{case}");
                    }
                    (_, HasArchived, _) | (_, _, Answer::Account) => {
                        assert_eq!(owner.expect(&case), work, "{case}");
                    }
                    (_, _, Answer::Refused) => {
                        assert!(owner.expect_err(&case).to_string().contains("signed in"));
                    }
                    (_, Broken, Answer::None) => {
                        let said = owner.expect_err(&case).to_string();
                        assert!(said.contains("\"work\" could not be read"), "{said}");
                    }
                    (_, NeverUsed | Lacks, Answer::None) => {
                        assert_eq!(owner.expect(&case), CodexSessionOwner::Person, "{case}");
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn a_router_that_names_no_accounts_stops_it_and_one_without_accounts_does_not() {
    let unavailable = || FakeReply::Result(json!({"accounts":[],"unavailable":true}));
    for silent in [unavailable(), FakeReply::Disconnect] {
        let mut mac = Mac::new(Folder::Lacks, Folder::Lacks).await;
        let owner = mac.owner(vec![silent], false).await;
        assert!(matches!(
            owner,
            Err(SessionsCommandError::SessionOwnerUnknown { .. })
        ));
    }
    let none = FakeReply::Result(json!({"accounts":[]}));
    for without_accounts in [none, FakeReply::UnknownTool] {
        let mut mac = Mac::new(Folder::Lacks, Folder::Lacks).await;
        let owner = mac.owner(vec![without_accounts], false).await;
        assert_eq!(owner.unwrap(), CodexSessionOwner::Person);
    }
}

/// A dry run asks only for the folders. An account without a label still has a name.
#[tokio::test]
async fn a_dry_run_starts_no_server_and_guesses_nothing_either() {
    for (account, expected) in [
        (Folder::HasArchived, Some("unnamed account")),
        (Folder::Broken, None),
    ] {
        let mut mac = Mac::new(Folder::Lacks, account).await;
        let folders = mac.folders(" ");
        let owner = mac.owner(vec![folders], true).await.ok();
        let expected = expected.map(|label| CodexSessionOwner::Account(label.to_owned()));
        assert_eq!(owner, expected);
    }
}
