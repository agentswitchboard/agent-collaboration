use super::super::closed_wire_test_support::{
    OPERATION, PERSON, WORKSPACE, assert_closed_round_trip, assert_refused, parse,
};
use super::{
    BoardPostOrder, FetchPersonInbox, ListThreadPosts, ListWorkspaceThreads, PersonBoardIdentity,
    PersonBoardPageLimit, PersonBoardPost, PersonBoardPostPage, PersonBoardRefusalReason,
    PersonBoardThreadPage, PersonBoardThreadState, PersonBoardThreadSummary,
    PersonDirectNudgeRefusalReason, PersonDirectNudgeReply, PersonInboxItem, PersonInboxPage,
    PersonPostToThreadReply, PersonSeatedActor, PersonSessionLiveness, PostToThread,
    SendPersonDirectNudge,
};
use crate::{CentralCall, CentralLinkRpc};
use fleet_rpc::Envelope;
use serde_json::{Value, json};
use workspace_model::Identity;

const THREAD: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f1";
const POST: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f2";
const ACTOR: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f3";
const SESSION_ACTOR: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f4";
const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f5";
const MESSAGE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f6";
const ORGANIZATION: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f7";

fn limit(value: u16) -> PersonBoardPageLimit {
    value.try_into().unwrap()
}

fn session_actor() -> (PersonSeatedActor, Value) {
    (
        PersonSeatedActor {
            actor_id: parse(SESSION_ACTOR),
            identity: PersonBoardIdentity::AgentSession {
                session: parse_session(),
            },
            display_name: "Planner".to_owned(),
            machine_id: Some(parse(MACHINE)),
            session_id: Some(parse("codex-session-1")),
            session_liveness: PersonSessionLiveness::Active,
        },
        json!({
            "actorId": SESSION_ACTOR,
            "identity": {"kind": "agentSession", "session": {"machineId": MACHINE, "sessionId": "codex-session-1"}},
            "displayName": "Planner",
            "machineId": MACHINE,
            "sessionId": "codex-session-1",
            "sessionLiveness": "active",
        }),
    )
}

fn parse_session() -> workspace_ids::SessionRef {
    serde_json::from_value(json!({"machineId": MACHINE, "sessionId": "codex-session-1"})).unwrap()
}

#[test]
fn board_unknown_identity_carries_no_address() {
    let wire = json!({"kind": "unknown"});
    let identity: PersonBoardIdentity = serde_json::from_value(wire.clone()).unwrap();
    assert_closed_round_trip(&identity, &wire);
    assert_refused::<PersonBoardIdentity>(&json!({"kind": "unknown", "personId": PERSON}));
    assert_refused::<PersonBoardIdentity>(&json!({"kind": "unknown", "session": parse_session()}));
}

#[test]
fn board_cursor_requires_both_activity_and_thread() {
    for after in [
        json!(THREAD),
        json!({"threadId": THREAD}),
        json!({"lastActivityAtMs": 7}),
    ] {
        assert_refused::<ListWorkspaceThreads>(&json!({
            "operationId": OPERATION, "workspaceId": WORKSPACE, "limit": 1, "after": after
        }));
        assert_refused::<PersonBoardThreadPage>(&json!({"threads": [], "next": after}));
    }
}

#[test]
fn board_requests_have_closed_camel_case_wires() {
    assert_closed_round_trip(
        &ListWorkspaceThreads {
            operation_id: parse(OPERATION),
            workspace_id: parse(WORKSPACE),
            after: Some(super::BoardThreadCursor {
                last_activity_at_ms: 7,
                thread_id: parse(THREAD),
            }),
            limit: limit(20),
        },
        &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "after": {"lastActivityAtMs":7,"threadId":THREAD}, "limit": 20}),
    );
    assert_closed_round_trip(
        &ListThreadPosts {
            operation_id: parse(OPERATION),
            workspace_id: parse(WORKSPACE),
            thread_id: parse(THREAD),
            order: Some(BoardPostOrder::Descending),
            cursor: Some(parse(POST)),
            limit: limit(100),
        },
        &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "threadId": THREAD, "order": "descending", "cursor": POST, "limit": 100}),
    );
    assert_closed_round_trip(
        &PostToThread {
            operation_id: parse(OPERATION),
            workspace_id: parse(WORKSPACE),
            thread_id: parse(THREAD),
            body: parse("Ship it"),
            addressees: vec![parse(SESSION_ACTOR)],
        },
        &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "threadId": THREAD, "body": "Ship it", "addressees": [SESSION_ACTOR]}),
    );
    assert_closed_round_trip(
        &FetchPersonInbox {
            operation_id: parse(OPERATION),
            workspace_id: None,
            after: None,
            limit: limit(1),
        },
        &json!({"operationId": OPERATION, "workspaceId": null, "after": null, "limit": 1}),
    );
    assert_closed_round_trip(
        &SendPersonDirectNudge {
            operation_id: parse(OPERATION),
            workspace_id: parse(WORKSPACE),
            target_machine_id: parse(MACHINE),
            target_session_id: parse("codex-session-1"),
            body: parse("Look at the failing test"),
        },
        &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "targetMachineId": MACHINE, "targetSessionId": "codex-session-1", "body": "Look at the failing test"}),
    );
}

#[test]
fn omitted_optional_request_fields_read_as_absent() {
    let posts: ListThreadPosts = serde_json::from_value(
        json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "threadId": THREAD, "limit": 5}),
    )
    .unwrap();
    assert_eq!(posts.order, None);
    assert_eq!(posts.order.unwrap_or_default(), BoardPostOrder::Ascending);
    assert_eq!(posts.cursor, None);
    let inbox: FetchPersonInbox =
        serde_json::from_value(json!({"operationId": OPERATION, "limit": 5})).unwrap();
    assert_eq!(inbox.workspace_id, None);
}

#[test]
fn board_requests_refuse_out_of_range_limits_and_unknown_orders() {
    for limit in [0, 101] {
        assert_refused::<ListWorkspaceThreads>(
            &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "limit": limit}),
        );
        assert_refused::<FetchPersonInbox>(&json!({"operationId": OPERATION, "limit": limit}));
    }
    assert_refused::<ListThreadPosts>(
        &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "threadId": THREAD, "order": "newest", "limit": 5}),
    );
    assert_refused::<SendPersonDirectNudge>(
        &json!({"operationId": OPERATION, "workspaceId": WORKSPACE, "targetMachineId": MACHINE, "targetSessionId": "", "body": "x"}),
    );
    assert_refused::<PostToThread>(&json!([OPERATION, WORKSPACE, THREAD, "x", []]));
}

#[test]
fn board_replies_have_closed_camel_case_wires() {
    let (actor, actor_wire) = session_actor();
    assert_closed_round_trip(
        &PersonBoardThreadPage {
            threads: vec![PersonBoardThreadSummary {
                workspace_id: parse(WORKSPACE),
                thread_id: parse(THREAD),
                title: parse("Release"),
                state: PersonBoardThreadState::Archived,
                post_count: 3,
                last_activity_at_ms: 1_765_000_000_000,
                last_post_at_ms: Some(1_765_000_000_000),
                last_post_preview: Some("Done".to_owned()),
                seated_actors: vec![actor.clone()],
            }],
            next: None,
        },
        &json!({"threads": [{
            "workspaceId": WORKSPACE, "threadId": THREAD, "title": "Release", "state": "archived",
            "postCount": 3, "lastActivityAtMs": 1_765_000_000_000_i64, "lastPostAtMs": 1_765_000_000_000_i64, "lastPostPreview": "Done",
            "seatedActors": [&actor_wire],
        }], "next": null}),
    );
    let person_identity = PersonBoardIdentity::from(Identity::Person {
        person_id: parse(PERSON),
    });
    assert_closed_round_trip(
        &PersonBoardPostPage {
            posts: vec![PersonBoardPost {
                workspace_id: parse(WORKSPACE),
                thread_id: parse(THREAD),
                post_id: parse(POST),
                author_actor_id: parse(ACTOR),
                author_identity: person_identity.clone(),
                body: parse("Ship it"),
                addressees: vec![parse(SESSION_ACTOR)],
                created_at_ms: 7,
            }],
            actors: vec![actor],
            next_cursor: Some(parse(POST)),
        },
        &json!({"posts": [{
            "workspaceId": WORKSPACE, "threadId": THREAD, "postId": POST, "authorActorId": ACTOR,
            "authorIdentity": {"kind": "person", "personId": PERSON}, "body": "Ship it",
            "addressees": [SESSION_ACTOR], "createdAtMs": 7,
        }], "actors": [actor_wire], "nextCursor": POST}),
    );
    assert_closed_round_trip(
        &PersonInboxPage {
            items: vec![PersonInboxItem {
                workspace_id: parse(WORKSPACE),
                thread_id: parse(THREAD),
                post_id: parse(POST),
                author_actor_id: parse(ACTOR),
                author_identity: person_identity,
                body: parse("Ship it"),
                created_at_ms: 7,
                read: false,
            }],
            next: Some(parse(POST)),
        },
        &json!({"items": [{
            "workspaceId": WORKSPACE, "threadId": THREAD, "postId": POST, "authorActorId": ACTOR,
            "authorIdentity": {"kind": "person", "personId": PERSON}, "body": "Ship it",
            "createdAtMs": 7, "read": false,
        }], "next": POST}),
    );
}

#[test]
fn write_replies_carry_their_result_and_refusal_kinds() {
    assert_closed_round_trip(
        &PersonPostToThreadReply::Posted {
            post_id: parse(POST),
        },
        &json!({"result": "posted", "postId": POST}),
    );
    for (reason, kind) in [
        (PersonBoardRefusalReason::NotPermitted {}, "notPermitted"),
        (
            PersonBoardRefusalReason::ThreadNotFound {},
            "threadNotFound",
        ),
        (
            PersonBoardRefusalReason::ThreadArchived {},
            "threadArchived",
        ),
        (
            PersonBoardRefusalReason::RequestIdReused {},
            "requestIdReused",
        ),
        (
            PersonBoardRefusalReason::InvalidAddressee {},
            "invalidAddressee",
        ),
    ] {
        assert_closed_round_trip(
            &PersonPostToThreadReply::Refused { reason },
            &json!({"result": "refused", "reason": {"kind": kind}}),
        );
    }
    assert_closed_round_trip(
        &PersonDirectNudgeReply::Delivered {
            message_id: parse(MESSAGE),
        },
        &json!({"result": "delivered", "messageId": MESSAGE}),
    );
    for (reason, kind) in [
        (
            PersonDirectNudgeRefusalReason::NotPermitted {},
            "notPermitted",
        ),
        (
            PersonDirectNudgeRefusalReason::UnknownSession {},
            "unknownSession",
        ),
        (
            PersonDirectNudgeRefusalReason::MachineNotAllowed {},
            "machineNotAllowed",
        ),
        (
            PersonDirectNudgeRefusalReason::RequestIdReused {},
            "requestIdReused",
        ),
    ] {
        assert_closed_round_trip(
            &PersonDirectNudgeReply::Refused { reason },
            &json!({"result": "refused", "reason": {"kind": kind}}),
        );
    }
}

/// The five calls are registered under their wire names and read back from a
/// whole `CentralCall`.
#[test]
fn the_five_calls_are_registered_central_calls() {
    let organization: fleet_identity_protocol::OrganizationId = parse(ORGANIZATION);
    let calls = [
        (
            super::ListWorkspaceThreadsRpc::request(Envelope {
                target: organization.clone(),
                body: ListWorkspaceThreads {
                    operation_id: parse(OPERATION),
                    workspace_id: parse(WORKSPACE),
                    after: None,
                    limit: limit(10),
                },
            }),
            "listWorkspaceThreads",
        ),
        (
            super::ListThreadPostsRpc::request(Envelope {
                target: organization.clone(),
                body: ListThreadPosts {
                    operation_id: parse(OPERATION),
                    workspace_id: parse(WORKSPACE),
                    thread_id: parse(THREAD),
                    order: None,
                    cursor: None,
                    limit: limit(10),
                },
            }),
            "listThreadPosts",
        ),
        (
            super::PostToThreadRpc::request(Envelope {
                target: organization.clone(),
                body: PostToThread {
                    operation_id: parse(OPERATION),
                    workspace_id: parse(WORKSPACE),
                    thread_id: parse(THREAD),
                    body: parse("x"),
                    addressees: vec![],
                },
            }),
            "postToThread",
        ),
        (
            super::FetchPersonInboxRpc::request(Envelope {
                target: organization.clone(),
                body: FetchPersonInbox {
                    operation_id: parse(OPERATION),
                    workspace_id: Some(parse(WORKSPACE)),
                    after: None,
                    limit: limit(10),
                },
            }),
            "fetchPersonInbox",
        ),
        (
            super::SendPersonDirectNudgeRpc::request(Envelope {
                target: organization,
                body: SendPersonDirectNudge {
                    operation_id: parse(OPERATION),
                    workspace_id: parse(WORKSPACE),
                    target_machine_id: parse(MACHINE),
                    target_session_id: parse("codex-session-1"),
                    body: parse("x"),
                },
            }),
            "sendPersonDirectNudge",
        ),
    ];
    for (call, name) in calls {
        let wire = serde_json::to_value(&call).unwrap();
        assert_eq!(wire["call"], name);
        assert_eq!(serde_json::from_value::<CentralCall>(wire).unwrap(), call);
    }
}

/// Any inbox page built from arbitrary ids, bodies and read flags writes a
/// closed wire that reads back to itself. The campaign must reach an empty
/// page, all three author kinds, and both read flags.
#[test]
fn generated_inbox_pages_round_trip() {
    use hegel::generators as gs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let reach: [(&str, AtomicUsize); 6] = [
        ("empty page", AtomicUsize::new(0)),
        ("person author", AtomicUsize::new(0)),
        ("agent session author", AtomicUsize::new(0)),
        ("read item", AtomicUsize::new(0)),
        ("unread item", AtomicUsize::new(0)),
        ("unknown author", AtomicUsize::new(0)),
    ];
    let bump = |cell: usize| reach[cell].1.fetch_add(1, Ordering::Relaxed);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let id = |case: &hegel::TestCase, kind: u8| {
            let suffix = case.draw(gs::integers::<u64>().max_value(0xff_ffff_ffff));
            format!("01890f2e-7b4c-7cc0-98c4-{kind:02x}{suffix:010x}")
        };
        let count = case.draw(gs::integers::<usize>().max_value(4));
        let items = (0..count)
            .map(|_| PersonInboxItem {
                workspace_id: parse(&id(&case, 1)),
                thread_id: parse(&id(&case, 2)),
                post_id: parse(&id(&case, 3)),
                author_actor_id: parse(&id(&case, 4)),
                author_identity: if case.draw(gs::booleans()) {
                    PersonBoardIdentity::Unknown {}
                } else if case.draw(gs::booleans()) {
                    PersonBoardIdentity::Person {
                        person_id: parse(&id(&case, 5)),
                    }
                } else {
                    PersonBoardIdentity::AgentSession {
                        session: serde_json::from_value(
                            json!({"machineId": id(&case, 6), "sessionId": "s"}),
                        )
                        .unwrap(),
                    }
                },
                body: parse(&format!(
                    "post {}",
                    case.draw(gs::integers::<u32>().max_value(1000))
                )),
                created_at_ms: case.draw(gs::integers::<i64>().min_value(0)),
                read: case.draw(gs::booleans()),
            })
            .collect::<Vec<_>>();
        let page = PersonInboxPage {
            next: items.last().map(|item| item.post_id.clone()),
            items,
        };
        let wire = serde_json::to_value(&page).unwrap();
        assert_eq!(
            serde_json::from_value::<PersonInboxPage>(wire.clone()).unwrap(),
            page
        );
        assert!(!wire.to_string().contains('_'), "{wire}");

        if page.items.is_empty() {
            bump(0);
        }
        for item in &page.items {
            bump(match item.author_identity {
                PersonBoardIdentity::Person { .. } => 1,
                PersonBoardIdentity::AgentSession { .. } => 2,
                PersonBoardIdentity::Unknown {} => 5,
            });
            bump(if item.read { 3 } else { 4 });
        }
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
    let counts: Vec<(&str, usize)> = reach
        .iter()
        .map(|(label, count)| (*label, count.load(Ordering::Relaxed)))
        .collect();
    eprintln!("inbox-page round-trip reach: {counts:?}");
    for (label, count) in counts {
        assert!(count > 0, "the round-trip campaign never reached: {label}");
    }
}

#[test]
fn generated_activity_cursor_preserves_both_ordering_keys() {
    use hegel::generators as gs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let checked = AtomicUsize::new(0);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let suffix = case.draw(gs::integers::<u64>().max_value(0xffff_ffff_ffff));
        let thread = format!("01890f2e-7b4c-7cc0-98c4-{suffix:012x}");
        let millis = case.draw(gs::integers::<i64>());
        let cursor = super::BoardThreadCursor {
            last_activity_at_ms: millis,
            thread_id: parse(&thread),
        };
        assert_closed_round_trip(
            &cursor,
            &json!({"lastActivityAtMs":millis,"threadId":thread}),
        );
        assert_refused::<super::BoardThreadCursor>(
            &json!({"lastActivityAtMs":millis.to_string(),"threadId":thread}),
        );
        checked.fetch_add(1, Ordering::Relaxed);
    })
    .settings(hegel::Settings::new().test_cases(1000))
    .run();
    eprintln!("generated board cursors: {checked:?}");
    assert!(checked.into_inner() > 0);
}
