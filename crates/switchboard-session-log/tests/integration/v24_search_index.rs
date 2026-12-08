//! V24, index and concurrent-write half: the search index follows finished items through
//! concurrent saves, corrections and history replacement, and a caller only ever finds
//! sessions in workspaces it may read (R36, D43). Reader paging and hit expiry (A18) are DEL-14's.

use switchboard_session_log::{
    SearchReadScope, SearchSpeaker, SessionLogEventPayload, SessionLogFaultPoint,
    SessionLogGroupMember, SessionLogKey, SessionLogStore,
};
use switchboard_session_payloads::{AssistantBody, BoundedText, SessionBody, ToolState};
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::session_log_fixtures::{
    AT_MS, add_session, assistant_body, assistant_message, event_with_request, open_store,
    save_events, shell_call, user_message,
};

const WORKSPACE_A: &str = "01930000-0000-7000-8000-00000000000a";
const WORKSPACE_B: &str = "01930000-0000-7000-8000-00000000000b";

fn workspace(id: &str) -> WorkspaceId {
    id.parse().expect("workspace id")
}

async fn bind(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    session: u8,
    workspace_id: Option<&str>,
) {
    let central: CentralSessionId = format!("01930000-0000-7000-8000-0000000000{session:02x}")
        .parse()
        .expect("central id");
    let bound = store
        .bind_registration(key, &central, workspace_id.map(workspace).as_ref(), AT_MS)
        .await
        .expect("bind");
    assert!(bound);
}

async fn hits(
    store: &mut SessionLogStore,
    word: &str,
    scope: &SearchReadScope,
) -> Vec<(String, String, SearchSpeaker)> {
    store
        .search(word, scope, 50)
        .await
        .expect("search")
        .into_iter()
        .map(|hit| (hit.session_key, hit.item_id, hit.speaker))
        .collect()
}

#[tokio::test]
async fn the_chosen_kinds_are_found_with_whose_words_they_were_and_nothing_else_is() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "kinds").await;
    save_events(
        &mut store,
        &key,
        vec![
            SessionLogEventPayload::ItemFinished {
                item: user_message("typed", 1, "zebra typed by the person"),
            },
            SessionLogEventPayload::ItemFinished {
                item: assistant_message("reply", 2, "giraffe in the reply"),
            },
            SessionLogEventPayload::ItemFinished {
                item: shell_call(
                    "tool",
                    3,
                    "grep pelican",
                    ToolState::Completed {
                        output: Some(BoundedText::whole("walrus only in the output")),
                        exit_code: Some(0),
                    },
                ),
            },
            SessionLogEventPayload::ItemOpened {
                item: shell_call(
                    "running",
                    4,
                    "cargo heron",
                    ToolState::Running {
                        output_so_far: None,
                    },
                ),
            },
            SessionLogEventPayload::ItemFinished {
                item: assistant_body(
                    "thinking",
                    5,
                    AssistantBody::Thinking {
                        text: BoundedText::whole("okapi in private thinking"),
                    },
                ),
            },
            SessionLogEventPayload::ItemFinished {
                item: switchboard_session_payloads::Item {
                    body: switchboard_session_payloads::ItemBody::Session {
                        body: SessionBody::Notice {
                            text: "lemur in a router notice".to_owned(),
                        },
                    },
                    ..user_message("notice", 6, "unused")
                },
            },
            SessionLogEventPayload::ItemFinished {
                item: switchboard_session_payloads::Item {
                    body: switchboard_session_payloads::ItemBody::Session {
                        body: SessionBody::SettingChange {
                            text: "ibis setting changed".to_owned(),
                        },
                    },
                    ..user_message("setting", 7, "unused")
                },
            },
        ],
    )
    .await;
    let everywhere = SearchReadScope::ThisMachine;

    assert_eq!(
        hits(&mut store, "zebra", &everywhere).await,
        [(
            "kinds".to_owned(),
            "typed".to_owned(),
            SearchSpeaker::Person
        )]
    );
    assert_eq!(
        hits(&mut store, "giraffe", &everywhere).await,
        [("kinds".to_owned(), "reply".to_owned(), SearchSpeaker::Agent)]
    );
    assert_eq!(
        hits(&mut store, "pelican", &everywhere).await,
        [(
            "kinds".to_owned(),
            "tool".to_owned(),
            SearchSpeaker::ToolRequest
        )]
    );
    for absent in ["walrus", "heron", "okapi", "lemur", "ibis"] {
        assert!(
            hits(&mut store, absent, &everywhere).await.is_empty(),
            "{absent} must not be found"
        );
    }
}

#[tokio::test]
async fn a_running_tool_is_found_once_it_finishes_and_a_replaced_body_is_not() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "lifecycle").await;
    save_events(
        &mut store,
        &key,
        vec![
            SessionLogEventPayload::ItemOpened {
                item: shell_call(
                    "tool",
                    1,
                    "make falcon",
                    ToolState::Running {
                        output_so_far: None,
                    },
                ),
            },
            SessionLogEventPayload::ItemFinished {
                item: assistant_message("reply", 2, "first draft badger"),
            },
        ],
    )
    .await;
    let before = hits(&mut store, "falcon", &SearchReadScope::ThisMachine).await;

    save_events(
        &mut store,
        &key,
        vec![
            SessionLogEventPayload::ItemFinished {
                item: shell_call(
                    "tool",
                    1,
                    "make falcon",
                    ToolState::Failed {
                        output: None,
                        exit_code: Some(2),
                        message: None,
                    },
                ),
            },
            SessionLogEventPayload::ItemCorrected {
                item: assistant_message("reply", 2, "corrected answer marmot"),
            },
        ],
    )
    .await;

    assert!(before.is_empty());
    assert_eq!(
        hits(&mut store, "falcon", &SearchReadScope::ThisMachine)
            .await
            .len(),
        1
    );
    assert!(
        hits(&mut store, "badger", &SearchReadScope::ThisMachine)
            .await
            .is_empty()
    );
    assert_eq!(
        hits(&mut store, "marmot", &SearchReadScope::ThisMachine)
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn a_corrected_item_is_found_at_exactly_its_correcting_revision() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "revisions").await;
    let first = event_with_request(
        &store,
        "",
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("reply", 1, "first answer puffin"),
        },
    );
    let correction = event_with_request(
        &store,
        "",
        SessionLogEventPayload::ItemCorrected {
            item: assistant_message("reply", 1, "corrected answer puffin"),
        },
    );
    let correction_id = correction.event_id.clone();
    for event in [first, correction] {
        store
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: vec![event],
                }],
                AT_MS,
            )
            .await
            .expect("save");
    }
    let head = store.head(&key).await.expect("head").expect("session");

    let found = store
        .search("puffin", &SearchReadScope::ThisMachine, 10)
        .await
        .expect("search");

    assert_eq!(
        found
            .iter()
            .map(|hit| hit.event_id.as_str())
            .collect::<Vec<_>>(),
        [correction_id.as_str()],
        "one hit, at the correcting event"
    );
    let saved = store
        .find_event(&correction_id)
        .await
        .expect("find")
        .map(|(_, number)| number);
    assert_eq!(saved, Some(head.newest_event_number));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_separate_reader_sees_only_committed_words_while_a_save_is_in_progress() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    let folder = tempfile::tempdir().expect("temp folder");
    let armed = Arc::new(AtomicBool::new(false));
    let (paused_tx, paused_rx) = mpsc::channel::<()>();
    let (resume_tx, resume_rx) = mpsc::channel::<()>();
    let probe_armed = Arc::clone(&armed);
    let paused_tx = Mutex::new(paused_tx);
    let resume_rx = Mutex::new(resume_rx);
    let mut writer = open_store(folder.path())
        .await
        .with_probe(Box::new(move |point| {
            // Holds the writer's transaction open just before its commit, once.
            if point == SessionLogFaultPoint::BeforeCommit
                && probe_armed.swap(false, Ordering::SeqCst)
            {
                let _sent = paused_tx.lock().expect("lock").send(());
                let _resumed = resume_rx.lock().expect("lock").recv();
            }
        }));
    let key = add_session(&mut writer, "interleaved").await;
    save_events(
        &mut writer,
        &key,
        vec![SessionLogEventPayload::ItemFinished {
            item: assistant_message("first", 1, "committed kestrel"),
        }],
    )
    .await;
    let mut reader = open_store(folder.path()).await;
    let second = event_with_request(
        &writer,
        "",
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("second", 2, "pending kestrel osprey"),
        },
    );

    armed.store(true, Ordering::SeqCst);
    let saving = tokio::spawn(async move {
        writer
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: key,
                    events: vec![second],
                }],
                AT_MS,
            )
            .await
            .expect("save")
    });
    tokio::task::spawn_blocking(move || paused_rx.recv())
        .await
        .expect("join")
        .expect("the save reached its commit");
    let during_kestrel = hits(&mut reader, "kestrel", &SearchReadScope::ThisMachine).await;
    let during_osprey = hits(&mut reader, "osprey", &SearchReadScope::ThisMachine).await;
    resume_tx.send(()).expect("resume the save");
    saving.await.expect("save task");
    let after_kestrel = hits(&mut reader, "kestrel", &SearchReadScope::ThisMachine).await;
    let after_osprey = hits(&mut reader, "osprey", &SearchReadScope::ThisMachine).await;

    assert_eq!(
        during_kestrel
            .iter()
            .map(|(_, item, _)| item.as_str())
            .collect::<Vec<_>>(),
        ["first"],
        "while the save is open the reader sees only what was committed"
    );
    assert!(during_osprey.is_empty());
    assert_eq!(after_kestrel.len(), 2);
    assert_eq!(
        after_osprey
            .iter()
            .map(|(_, item, _)| item.as_str())
            .collect::<Vec<_>>(),
        ["second"]
    );
}

#[tokio::test]
async fn concurrent_saves_across_sessions_and_a_replaced_history_leave_exactly_the_current_words() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let keys = [
        add_session(&mut store, "one").await,
        add_session(&mut store, "two").await,
        add_session(&mut store, "three").await,
    ];
    for round in 0..4_u64 {
        let members = keys
            .iter()
            .map(|key| SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event_with_request(
                    &store,
                    "",
                    SessionLogEventPayload::ItemFinished {
                        item: assistant_message(
                            &format!("reply-{round}"),
                            round + 1,
                            &format!("shared otter round{round} {}", key.as_str()),
                        ),
                    },
                )],
            })
            .collect::<Vec<_>>();
        store.commit_group(&members, AT_MS).await.expect("group");
    }
    let before_replace = hits(&mut store, "otter", &SearchReadScope::ThisMachine)
        .await
        .len();

    store
        .replace_history(keys.get(1).expect("second key"), false, AT_MS)
        .await
        .expect("replace history");
    let after = hits(&mut store, "otter", &SearchReadScope::ThisMachine).await;

    assert_eq!(before_replace, 12);
    assert_eq!(after.len(), 8, "the replaced history's words are gone");
    assert!(after.iter().all(|(session, ..)| session != "two"));
    assert!(
        hits(&mut store, "round3 one", &SearchReadScope::ThisMachine)
            .await
            .len()
            == 1
    );
}

#[tokio::test]
async fn a_remote_reader_finds_only_its_workspaces_and_no_sign_of_any_other_session() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let in_a = add_session(&mut store, "in-a").await;
    let in_b = add_session(&mut store, "in-b").await;
    let local_only = add_session(&mut store, "local-only").await;
    bind(&mut store, &in_a, 1, Some(WORKSPACE_A)).await;
    bind(&mut store, &in_b, 2, Some(WORKSPACE_B)).await;
    bind(&mut store, &local_only, 3, None).await;
    for key in [&in_a, &in_b, &local_only] {
        save_events(
            &mut store,
            key,
            vec![SessionLogEventPayload::ItemFinished {
                item: assistant_message("reply", 1, "beaver everywhere"),
            }],
        )
        .await;
    }

    let reader_of_a = hits(
        &mut store,
        "beaver",
        &SearchReadScope::Workspaces(vec![workspace(WORKSPACE_A)]),
    )
    .await;
    let reader_of_nothing = hits(
        &mut store,
        "beaver",
        &SearchReadScope::Workspaces(Vec::new()),
    )
    .await;
    let owner = hits(&mut store, "beaver", &SearchReadScope::ThisMachine).await;

    assert_eq!(
        reader_of_a,
        [("in-a".to_owned(), "reply".to_owned(), SearchSpeaker::Agent)]
    );
    assert!(reader_of_nothing.is_empty());
    assert_eq!(owner.len(), 3);
}
