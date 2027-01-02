use std::collections::{BTreeSet, HashSet};

use central_tool_port::{
    CentralMailRefusal, CentralMailResult, InvalidRequestReason, LinkRefusal, MessageCallerRefusal,
    MessageFrontRefusal, RefusalReason, RemovedField, WorkspaceResult,
};
use serde_json::{Value, json};
use switchboard_coordination_ports::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};
use switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult};

use super::{
    Wording, link_tool_output, mail_result_wording, refusal_wording, workspace_result_wording,
};

const ID: &str = "019a0000-0000-7000-8000-000000000041";
const OTHER_ID: &str = "019a0000-0000-7000-8000-000000000042";

fn item() -> Value {
    json!({"kind":"thread","id":ID})
}

fn blocker() -> Value {
    json!({"item":item(),"title":"Open child","status":{"kind":"work","status":"open"}})
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// One sample of every refusal reason Central's workspace rules return.
fn every_workspace_refusal() -> Vec<RefusalReason> {
    [
        json!({"kind":"dependencyNotFound","dependencyId":ID}),
        json!({"kind":"machineRevoked"}),
        json!({"kind":"requestIdReused"}),
        json!({"kind":"workspaceNotAllowed"}),
        json!({"kind":"workspaceNameInUse","name":"Operations"}),
        json!({"kind":"notFound","item":item()}),
        json!({"kind":"notLead","project":{"item":item(),"name":"Router"},"lead":ID}),
        json!({"kind":"leadRequired","project":{"item":item(),"name":"Router"}}),
        json!({"kind":"notCreator","creator":ID}),
        json!({"kind":"threadResolved","threadId":ID}),
        json!({"kind":"notParticipant","threadId":ID}),
        json!({"kind":"notMember","threadId":ID}),
        json!({"kind":"wouldCycle","path":[ID, OTHER_ID]}),
        json!({"kind":"crossProject","blocking":ID,"blocked":OTHER_ID}),
        json!({"kind":"duplicateDependency","blocking":ID,"blocked":OTHER_ID}),
        json!({"kind":"emptyDescription"}),
        json!({"kind":"backlogItemClosed","itemId":ID}),
        json!({"kind":"sourceKindNotAllowed","item":item()}),
        json!({"kind":"childrenNotClosed","blockers":[blocker()]}),
        json!({"kind":"parentClosed","parent":blocker()}),
        json!({"kind":"unknownActor","actorIdentityId":ID}),
        json!({"kind":"unheldAddressee"}),
        json!({"kind":"invalidInput","field":"title"}),
    ]
    .into_iter()
    .map(decode)
    .collect()
}

/// One sample of every refusal reason Central's mail rules return.
fn every_mail_refusal() -> Vec<CentralMailRefusal> {
    [
        json!({"kind":"notSession"}),
        json!({"kind":"timeOutOfRange","value":{"field":"dueAt"}}),
        json!({"kind":"timingViolation","value":{"field":"dueAt","requirement":"fiveMinuteGrid"}}),
        json!({"kind":"workspace","value":{"kind":"machineRevoked"}}),
        json!({"kind":"unknownSession","value":{"target":{"machineId":ID,"sessionId":"peer"}}}),
        json!({"kind":"noOccurrence"}),
        json!({"kind":"invalidInput","value":{"field":"body"}}),
        json!({"kind":"wakeNotFound","value":{"wakeId":ID}}),
        json!({"kind":"wakeAlreadyFired","value":{"wakeId":ID}}),
        json!({"kind":"automationNotFound","value":{"automationId":ID}}),
        json!({"kind":"automationAlreadyDone","value":{"automationId":ID}}),
    ]
    .into_iter()
    .map(decode)
    .collect()
}

fn every_link_refusal() -> Vec<LinkRefusal> {
    let invalid = [
        InvalidRequestReason::MalformedFrame,
        InvalidRequestReason::RequestIdPolicy {
            field: "requestId".into(),
        },
        InvalidRequestReason::InvalidBatch,
        InvalidRequestReason::InvalidReceiptBatch,
        InvalidRequestReason::InvalidOffer,
        InvalidRequestReason::WrongDirection,
        InvalidRequestReason::TooLargeToSend,
        InvalidRequestReason::UnknownTypedCall,
        InvalidRequestReason::UnmeasurableWrite,
        InvalidRequestReason::UnstampedMessageRequired,
        InvalidRequestReason::InvalidSendTime,
    ]
    .map(|reason| LinkRefusal::InvalidRequest { reason });
    let removed = [
        RemovedField::IncludeRedacted,
        RemovedField::ProjectQualifier,
        RemovedField::ProtocolVersion,
        RemovedField::ProjectPostScope,
        RemovedField::RangeTop,
        RemovedField::ActingFor,
        RemovedField::AfterLeave,
    ]
    .map(|field| LinkRefusal::RemovedInput { field });
    let callers = [
        MessageCallerRefusal::CallerRequired,
        MessageCallerRefusal::UnknownSession,
        MessageCallerRefusal::AmbiguousSession,
        MessageCallerRefusal::CouldNotTell,
    ]
    .map(|reason| LinkRefusal::Caller { reason });
    let link_states = [
        MessageFrontRefusal::AwaitingFirstRead,
        MessageFrontRefusal::NotEnrolled,
        MessageFrontRefusal::EnrollmentEnded,
        MessageFrontRefusal::MetadataUnreadable,
        MessageFrontRefusal::Starting,
        MessageFrontRefusal::Restarting,
        MessageFrontRefusal::EnrollmentMismatch,
        MessageFrontRefusal::ShuttingDown,
        MessageFrontRefusal::CouldNotStart,
    ]
    .map(|state| LinkRefusal::RouterNotReady { state });
    [
        LinkRefusal::LinkBusy,
        LinkRefusal::SendWindowElapsed,
        LinkRefusal::RunNotRegistered,
        LinkRefusal::CentralUnavailable,
        LinkRefusal::SessionNotAdmitted,
        LinkRefusal::OutboxUnavailable,
        LinkRefusal::RequestIdConflict,
        LinkRefusal::InvalidArguments,
        LinkRefusal::RequestIdUnavailable,
    ]
    .into_iter()
    .chain(invalid)
    .chain(removed)
    .chain(callers)
    .chain(link_states)
    .collect()
}

fn distinct_variants<T>(values: &[T]) -> usize {
    values
        .iter()
        .map(std::mem::discriminant)
        .collect::<HashSet<_>>()
        .len()
}

fn distinct_values<T: serde::Serialize>(values: &[T]) -> usize {
    values
        .iter()
        .map(|value| serde_json::to_value(value).map(|json| json.to_string()))
        .collect::<Result<BTreeSet<_>, _>>()
        .map_or(0, |kinds| kinds.len())
}

fn assert_states_and_next_step(case: &str, wording: &Wording) {
    assert!(!wording.state.trim().is_empty(), "{case}: no state");
    assert!(
        wording.next_step.ends_with('.') && wording.next_step.split_whitespace().count() >= 2,
        "{case}: no next step in {wording:?}"
    );
}

#[test]
fn every_central_refusal_names_central_s_reason_and_a_next_step() {
    // Arrange
    let workspace = every_workspace_refusal();
    let mail = every_mail_refusal();
    assert_eq!(
        distinct_variants(&workspace),
        23,
        "one sample per workspace refusal"
    );
    assert_eq!(distinct_variants(&mail), 11, "one sample per mail refusal");

    for reason in workspace {
        // Act
        let wording = workspace_result_wording(&WorkspaceResult::Refused(reason.clone()));

        // Assert
        let wording = wording.unwrap_or_else(|| Wording::new("", ""));
        assert_states_and_next_step(&format!("{reason:?}"), &wording);
        assert_eq!(wording.state, format!("Refused by Central: {reason}"));
    }
    for reason in mail {
        let wording = mail_result_wording(&CentralMailResult::Refused(reason.clone()))
            .unwrap_or_else(|| Wording::new("", ""));
        assert_states_and_next_step(&format!("{reason:?}"), &wording);
        assert!(
            wording.state.starts_with("Refused by Central: "),
            "{reason:?}"
        );
    }
}

#[test]
fn every_router_refusal_and_lost_answer_names_its_state_and_a_next_step() {
    // Arrange
    let refusals = every_link_refusal();
    assert_eq!(
        distinct_values(&refusals),
        40,
        "one sample per Router refusal"
    );
    let unanswered = [
        WorkspaceResult::Conflict,
        WorkspaceResult::OutcomeUnknown,
        WorkspaceResult::CentralUnavailable,
    ];

    for code in refusals {
        // Act
        let wording = refusal_wording(&code);
        let output = link_tool_output(LinkToolResult::Refused { code: code.clone() });

        // Assert
        assert_states_and_next_step(&format!("{code:?}"), &wording);
        assert_eq!(
            output.text,
            format!("{}. {}", wording.state, wording.next_step)
        );
        assert!(!output.result.succeeded(), "{code:?} must be a tool error");
    }
    for result in unanswered {
        let wording = workspace_result_wording(&result).unwrap_or_else(|| Wording::new("", ""));
        assert_states_and_next_step(&format!("{result:?}"), &wording);
    }
    for result in [
        LinkToolResult::ReadAnswerLost,
        LinkToolResult::Uncertain {
            request_id: decode(json!(ID)),
        },
    ] {
        let output = link_tool_output(result);
        assert!(!output.result.succeeded());
        assert!(
            output.text.contains("again") || output.text.contains("status"),
            "{output:?}"
        );
    }
}

fn thread_show_answer(me: Value) -> LinkToolResult {
    LinkToolResult::Answered {
        reply: decode(
            json!({"kind":"workspace","reply":{"actors":[],"result":{"kind":"done","answer":{
            "kind":"item","item":{"kind":"thread","item":{
                "thread":{"threadId":ID,"areaId":OTHER_ID,"title":"Release checklist",
                    "creator":"019a0000-0000-7000-8000-000000000043","state":"resolved"},
                "me":me,"observed_through":0}}}}}}),
        ),
    }
}

#[test]
fn a_shown_thread_is_stated_one_fact_per_line_with_the_caller_s_standing_when_reported() {
    // Arrange
    let thread_lines = [
        "Thread: Release checklist".to_owned(),
        "State: resolved".to_owned(),
        format!("Thread ID: {ID}"),
        format!("Area ID: {OTHER_ID}"),
        "Created by: Unknown actor".to_owned(),
    ];
    let member = json!({"role":"observer","notifications":"off","readThrough":7});
    let unread_member = json!({"role":"participant","notifications":"on","readThrough":null});

    // Act
    let without_me = link_tool_output(thread_show_answer(Value::Null));
    let with_me = link_tool_output(thread_show_answer(member));
    let unread = link_tool_output(thread_show_answer(unread_member));

    // Assert
    assert_eq!(without_me.text, thread_lines.join("\n"));
    assert_eq!(
        with_me.text,
        [
            thread_lines.join("\n"),
            "Your role: observer".into(),
            "Your notifications: off".into(),
            "You have read through change 7".into(),
        ]
        .join("\n")
    );
    assert!(
        unread.text.ends_with(
            "Your role: participant\nYour notifications: on\nYou have not read this thread yet"
        ),
        "{unread:?}"
    );
    assert!(with_me.result.succeeded() && without_me.result.succeeded());
}

fn shown(item: Value) -> LinkToolResult {
    LinkToolResult::Answered {
        reply: decode(
            json!({"kind":"workspace","reply":{"actors":[],"result":{"kind":"done",
            "answer":{"kind":"item","item":item}}}}),
        ),
    }
}

#[test]
fn a_shown_project_states_title_status_ids_lead_then_its_description() {
    // Arrange
    let statuses = [
        ("backlog", "backlog"),
        ("open", "open"),
        ("onHold", "on hold"),
        ("closed", "closed"),
    ];

    for (stored, worded) in statuses {
        // Act
        let output = link_tool_output(shown(json!({"kind":"project","item":{
            "projectId":ID,"areaId":OTHER_ID,"title":"Router release",
            "description":"Two lines\nof scope","status":stored,
            "lead":"019a0000-0000-7000-8000-000000000043"}})));

        // Assert
        assert_eq!(
            output.text,
            format!(
                "Project: Router release\nStatus: {worded}\nProject ID: {ID}\nArea ID: {OTHER_ID}\nLead: Unknown actor\nDescription: Two lines\nof scope"
            )
        );
        assert!(output.result.succeeded());
    }
}

#[test]
fn a_shown_post_states_its_ids_author_addressees_then_its_text() {
    // Arrange
    let post = |addressees: Value| {
        shown(
            json!({"kind":"post","item":{"postId":ID,"threadId":OTHER_ID,
            "author":"019a0000-0000-7000-8000-000000000043","body":"Looks good","addressees":addressees}}),
        )
    };
    let every_addressee = json!([
        {"kind":"actor","actorIdentityId":"019a0000-0000-7000-8000-000000000044"},
        {"kind":"projectRole","projectId":ID,"role":"advisor"},
        {"kind":"deliverableRole","deliverableId":OTHER_ID,"role":"verifier"},
    ]);

    // Act
    let unaddressed = link_tool_output(post(json!([])));
    let addressed = link_tool_output(post(every_addressee));

    // Assert
    let head = format!("Post ID: {ID}\nThread ID: {OTHER_ID}\nAuthor: Unknown actor");
    assert_eq!(unaddressed.text, format!("{head}\nText: Looks good"));
    assert_eq!(
        addressed.text,
        format!(
            "{head}\nAddressed to: Unknown actor; advisor of project {ID}; verifier of deliverable {OTHER_ID}\nText: Looks good"
        )
    );
}

fn page(items: Value, next_cursor: Value) -> LinkToolResult {
    LinkToolResult::Answered {
        reply: decode(
            json!({"kind":"workspace","reply":{"actors":[],"result":{"kind":"done",
            "answer":{"kind":"page","items":items,"nextCursor":next_cursor}}}}),
        ),
    }
}

#[test]
fn a_page_counts_its_items_states_each_and_says_how_to_continue() {
    // Arrange
    let thread = |title: &str| {
        json!({"kind":"thread","item":{"thread":{"threadId":ID,"areaId":OTHER_ID,
            "title":title,"creator":OTHER_ID,"state":"open"},"me":null,"observed_through":0}})
    };
    let thread_text = |title: &str| {
        format!(
            "Thread: {title}\nState: open\nThread ID: {ID}\nArea ID: {OTHER_ID}\nCreated by: Unknown actor"
        )
    };

    // Act
    let two = link_tool_output(page(
        json!([thread("First"), thread("Second")]),
        json!({"order":"oldestFirst","position":12}),
    ));
    let last = link_tool_output(page(json!([thread("Only")]), Value::Null));
    let empty = link_tool_output(page(json!([]), Value::Null));

    // Assert
    assert_eq!(
        two.text,
        format!(
            "Items on this page: 2\n\n{}\n\n{}\n\nNext page: pass cursor {{\"order\":\"oldestFirst\",\"position\":12}}",
            thread_text("First"),
            thread_text("Second")
        )
    );
    assert_eq!(
        last.text,
        format!(
            "Items on this page: 1\n\n{}\n\nNo more items",
            thread_text("Only")
        )
    );
    assert_eq!(empty.text, "Items on this page: 0\n\nNo more items");
    assert!(two.result.succeeded() && empty.result.succeeded());
}

#[test]
fn a_work_log_entry_states_its_ids_category_standing_deliverable_tags_then_its_text() {
    // Arrange
    let entry = |category: &str, standing: Value, deliverable: Value, tags: Value| {
        shown(
            json!({"kind":"workLogEntry","item":{"entryId":ID,"projectId":OTHER_ID,
            "author":"019a0000-0000-7000-8000-000000000043","body":"Picked option B","tags":tags,
            "category":category,"standing":standing,"deliverableId":deliverable}}),
        )
    };
    let head = format!("Work log entry ID: {ID}\nProject ID: {OTHER_ID}\nAuthor: Unknown actor");

    // Act
    let current = link_tool_output(entry(
        "decisionOwner",
        json!({"state":"current"}),
        json!(OTHER_ID),
        json!(["decision", "release"]),
    ));
    let superseded = link_tool_output(entry(
        "log",
        json!({"state":"superseded","by":OTHER_ID}),
        Value::Null,
        json!([]),
    ));

    // Assert
    assert_eq!(
        current.text,
        format!(
            "{head}\nCategory: decision by the owner\nStanding: current\nDeliverable ID: {OTHER_ID}\nTags: decision, release\nText: Picked option B"
        )
    );
    assert_eq!(
        superseded.text,
        format!(
            "{head}\nCategory: log\nStanding: superseded by entry {OTHER_ID}\nTags: none\nText: Picked option B"
        )
    );
}

fn done(answer: Value) -> LinkToolResult {
    LinkToolResult::Answered {
        reply: decode(
            json!({"kind":"workspace","reply":{"actors":[],"result":{"kind":"done",
            "answer":answer}}}),
        ),
    }
}

#[test]
fn an_applied_write_states_what_changed_and_its_change_position() {
    // Arrange
    let thread = json!({"kind":"thread","id":ID});

    // Act
    let updated = link_tool_output(done(json!({"kind":"updated","item":thread,"position":12})));
    let created = link_tool_output(done(json!({"kind":"created","item":thread,"position":3})));
    let removed = link_tool_output(done(json!({"kind":"removed","item":thread,"position":4})));
    let unchanged = link_tool_output(done(json!({"kind":"unchanged","item":thread})));

    // Assert
    assert_eq!(updated.text, format!("Updated: thread {ID}\nChange: 12"));
    assert_eq!(created.text, format!("Created: thread {ID}\nChange: 3"));
    assert_eq!(removed.text, format!("Removed: thread {ID}\nChange: 4"));
    assert_eq!(
        unchanged.text,
        format!("Unchanged: thread {ID} was already in that state")
    );
    assert!(updated.result.succeeded() && unchanged.result.succeeded());
}

#[test]
fn a_workspace_states_its_name_state_id_then_its_description_when_it_has_one() {
    // Arrange
    let workspace = |description: &str| {
        shown(
            json!({"kind":"workspace","item":{"workspaceId":ID,"name":"Operations",
            "description":description,"state":"active"}}),
        )
    };

    // Act
    let described = link_tool_output(workspace("Shared runbooks"));
    let bare = link_tool_output(workspace(""));

    // Assert
    let head = format!("Workspace: Operations\nState: active\nWorkspace ID: {ID}");
    assert_eq!(
        described.text,
        format!("{head}\nDescription: Shared runbooks")
    );
    assert_eq!(bare.text, head);
}

#[test]
fn every_removed_input_refusal_is_the_same_output_the_command_line_prints() {
    // Arrange
    let removed = every_link_refusal()
        .into_iter()
        .filter_map(|code| match code {
            LinkRefusal::RemovedInput { field } => Some(field),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(removed.len(), 7, "one sample per removed field");

    for field in removed {
        // Act
        let tool = link_tool_output(LinkToolResult::Refused {
            code: LinkRefusal::RemovedInput { field },
        });

        // Assert
        assert_eq!(tool, LinkToolOutput::removed_input(field), "{field:?}");
    }
}

#[test]
fn an_unadmitted_session_is_told_to_admit_itself_not_that_central_is_unavailable() {
    // Arrange
    let code = LinkRefusal::SessionNotAdmitted;

    // Act
    let wording = refusal_wording(&code);
    let output = link_tool_output(LinkToolResult::Refused { code });

    // Assert
    assert_eq!(
        wording.state,
        "Session not admitted: this session is not registered with Central on this Mac"
    );
    assert_eq!(wording.next_step, SESSION_NOT_ADMITTED_NEXT_STEP);
    assert!(
        !output.text.contains("Central unavailable"),
        "{}",
        output.text
    );
    assert!(!output.result.succeeded());
}

#[test]
fn an_unknown_link_caller_keeps_its_state_and_gets_the_shared_admission_guidance() {
    let code = LinkRefusal::Caller {
        reason: MessageCallerRefusal::UnknownSession,
    };
    let output = link_tool_output(LinkToolResult::Refused { code });

    assert_eq!(
        output.text,
        format!(
            "Unknown caller: this Mac has no session with that ID. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
        )
    );
    assert!(!output.result.succeeded());
}

#[test]
fn a_known_creator_uses_the_person_from_the_reply() {
    let mut result = thread_show_answer(Value::Null);
    let LinkToolResult::Answered {
        reply: central_tool_port::ReplyPayload::Workspace(reply),
    } = &mut result
    else {
        panic!("workspace reply")
    };
    reply.actors.push(central_tool_port::ActorView {
        actor_identity_id: "019a0000-0000-7000-8000-000000000043".parse().unwrap(),
        identity: central_tool_port::Identity::Person {
            person_id: ID.parse().unwrap(),
        },
        session_liveness: None,
    });
    assert!(
        link_tool_output(result)
            .text
            .contains(&format!("Created by: Person {ID}"))
    );
}
