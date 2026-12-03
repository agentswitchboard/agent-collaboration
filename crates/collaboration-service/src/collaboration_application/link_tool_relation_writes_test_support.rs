//! Shared generators, per-branch reachability counters, and write-property harness for the
//! 14 relation write campaigns in `link_tool_relation_writes_test.rs`.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use central_tool_port::{
    CentralSubmission, CentralToolPayload, ItemRef, RequestId, WorkspaceOperation, WorkspaceRequest,
};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::backlog_write_tools::{
    ReferenceTarget, RequiredDescription, ResourceName,
};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::reference_write_tools::ReferenceSource;
use switchboard_workspace_ports::role_write_tools::{ActorRef, DeliverableRole, ProjectRole};
use switchboard_workspace_ports::workspace_tools::WorkspaceId;

use super::super::LinkToolOperations;
use super::super::test_fixture::{
    CALLER, MACHINE, draw_id, expected_result, link_tools_at, workspace_reply,
};
use super::super::write_tests::{
    assert_write_id, draw_clock, draw_requested, submitted_write, write_answers,
};
use crate::FakeCentralToolPort;

pub(super) const CAMPAIGN_CASES: u64 = 300;
const OUTCOME_COUNT: usize = 8;
const OUTCOME_NAMES: [&str; OUTCOME_COUNT] = [
    "done",
    "refused:notMember",
    "refused:requestIdReused",
    "conflict",
    "outcomeUnknown",
    "submission:uncertain",
    "err:requestIdConflict",
    "err:centralUnavailable",
];

/// Central's done answer for one write and the text an agent reads for it.
pub(super) struct DoneAnswer {
    pub(super) answer: Value,
    pub(super) text: String,
    pub(super) unchanged: bool,
}

/// Central applied the write: `change` is `created`, `updated` or `removed`, at position 5.
pub(super) fn changed(change: &str, kind: &str, id: &str) -> DoneAnswer {
    let heading = match change {
        "created" => "Created",
        "removed" => "Removed",
        _ => "Updated",
    };
    DoneAnswer {
        answer: json!({"kind":"done","answer":{"kind":change,
            "item":{"kind":kind,"id":id},"position":5}}),
        text: format!("{heading}: {kind} {id}\nChange: 5"),
        unchanged: false,
    }
}

/// Central found the item already in the requested state.
pub(super) fn unchanged(kind: &str, id: &str) -> DoneAnswer {
    DoneAnswer {
        answer: json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":kind,"id":id}}}),
        text: format!("Unchanged: {kind} {id} was already in that state"),
        unchanged: true,
    }
}

/// Per-branch reachability counters shared by every relation-write campaign: caller vs minted
/// request ID, every one of the 8 `write_answers` outcomes, and Changed vs Unchanged Done answers.
#[derive(Default)]
pub(super) struct WriteReachability {
    caller_request_id: AtomicUsize,
    minted_request_id: AtomicUsize,
    outcomes: [AtomicUsize; OUTCOME_COUNT],
    changed_done: AtomicUsize,
    unchanged_done: AtomicUsize,
}

impl WriteReachability {
    pub(super) fn assert_base_reached(&self, label: &str) {
        assert!(
            self.caller_request_id.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew caller-supplied requestId"
        );
        assert!(
            self.minted_request_id.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew omitted requestId (minted UUIDv7)"
        );
        for (counter, name) in self.outcomes.iter().zip(OUTCOME_NAMES) {
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "{label}: campaign never drew write outcome `{name}`"
            );
        }
    }

    pub(super) fn assert_changed_and_unchanged_reached(&self, label: &str) {
        self.assert_base_reached(label);
        assert!(
            self.changed_done.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew Updated Done answer"
        );
        assert!(
            self.unchanged_done.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew Unchanged Done answer"
        );
    }
}

#[derive(Default)]
pub(super) struct ActorRefReachability([AtomicUsize; 3]);

impl ActorRefReachability {
    const NAMES: [&'static str; 3] = ["me", "actor", "session"];

    pub(super) fn record(&self, actor: &ActorRef) {
        let idx = match actor {
            ActorRef::Me => 0,
            ActorRef::Actor(_) => 1,
            ActorRef::Session(_) => 2,
        };
        self.0[idx].fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn assert_all_reached(&self, label: &str) {
        for (counter, name) in self.0.iter().zip(Self::NAMES) {
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "{label}: campaign never drew ActorRef::{name}"
            );
        }
    }
}

#[derive(Default)]
pub(super) struct ReferenceSourceReachability([AtomicUsize; 6]);

impl ReferenceSourceReachability {
    const NAMES: [&'static str; 6] = [
        "initiative",
        "deliverable",
        "thread",
        "post",
        "workLogEntry",
        "backlogItem",
    ];

    pub(super) fn record(&self, source: &ReferenceSource) {
        let idx = match source {
            ReferenceSource::Initiative(_) => 0,
            ReferenceSource::Deliverable(_) => 1,
            ReferenceSource::Thread(_) => 2,
            ReferenceSource::Post(_) => 3,
            ReferenceSource::WorkLogEntry(_) => 4,
            ReferenceSource::BacklogItem(_) => 5,
        };
        self.0[idx].fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn assert_all_reached(&self, label: &str) {
        for (counter, name) in self.0.iter().zip(Self::NAMES) {
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "{label}: campaign never drew ReferenceSource::{name}"
            );
        }
    }
}

#[derive(Default)]
pub(super) struct ReferenceTargetReachability([AtomicUsize; 9]);

impl ReferenceTargetReachability {
    const NAMES: [&'static str; 9] = [
        "area",
        "project",
        "initiative",
        "deliverable",
        "issue",
        "thread",
        "post",
        "workLogEntry",
        "backlogItem",
    ];

    pub(super) fn record(&self, target: &ReferenceTarget) {
        let idx = match target.as_item_ref() {
            ItemRef::Area(_) => 0,
            ItemRef::Project(_) => 1,
            ItemRef::Initiative(_) => 2,
            ItemRef::Deliverable(_) => 3,
            ItemRef::Issue(_) => 4,
            ItemRef::Thread(_) => 5,
            ItemRef::Post(_) => 6,
            ItemRef::WorkLogEntry(_) => 7,
            ItemRef::BacklogItem(_) => 8,
            other => panic!("unexpected ReferenceTarget variant: {other:?}"),
        };
        self.0[idx].fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn assert_all_reached(&self, label: &str) {
        for (counter, name) in self.0.iter().zip(Self::NAMES) {
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "{label}: campaign never drew ReferenceTarget::{name}"
            );
        }
    }
}

#[derive(Default)]
pub(super) struct DetailsReachability([AtomicUsize; 6]);

impl DetailsReachability {
    const NAMES: [&'static str; 6] = ["none", "object", "array", "string", "number", "bool"];

    pub(super) fn record(&self, details: &Option<Value>) {
        let idx = match details {
            None => 0,
            Some(Value::Object(_)) => 1,
            Some(Value::Array(_)) => 2,
            Some(Value::String(_)) => 3,
            Some(Value::Number(_)) => 4,
            Some(Value::Bool(_)) => 5,
            Some(other) => panic!("unexpected details shape: {other:?}"),
        };
        self.0[idx].fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn assert_all_reached(&self, label: &str) {
        for (counter, name) in self.0.iter().zip(Self::NAMES) {
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "{label}: campaign never drew details shape `{name}`"
            );
        }
    }
}

/// One write's contract, for any drawn caller request ID, clock and port answer: exactly one
/// workspace request carrying `operation` under the right write ID, Central's answer returned
/// unchanged, a success only for its done answer, and that answer's text.
pub(super) fn assert_one_write(
    case: &hegel::TestCase,
    reach: &WriteReachability,
    workspace: WorkspaceId,
    done: DoneAnswer,
    operation: WorkspaceOperation,
    call: impl FnOnce(LinkToolOperations, Option<RequestId>) -> LinkToolOutput,
) {
    // Arrange
    let requested = draw_requested(case);
    let (clock_millis, clock) = draw_clock(case);
    let echo: RequestId = draw_id(case, "019f0000-0000-7000-8008");
    let mut answers = write_answers(&draw_id(case, "019f0000-0000-7000-8011"), &echo);
    assert_eq!(
        answers.len(),
        OUTCOME_COUNT,
        "write_answers outcome count drifted from per-outcome reachability counters"
    );
    answers[0] = (
        Ok(CentralSubmission::Answered(workspace_reply(done.answer))),
        true,
    );
    let outcome_idx = case.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(OUTCOME_COUNT - 1),
    );
    let (answer, success) = answers.remove(outcome_idx);
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));

    if requested.is_some() {
        reach.caller_request_id.fetch_add(1, Ordering::SeqCst);
    } else {
        reach.minted_request_id.fetch_add(1, Ordering::SeqCst);
    }

    // Act
    let output = call(link_tools_at(port.clone(), clock), requested.clone());

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation,
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    reach.outcomes[outcome_idx].fetch_add(1, Ordering::SeqCst);
    if success {
        if done.unchanged {
            reach.unchanged_done.fetch_add(1, Ordering::SeqCst);
        } else {
            reach.changed_done.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(output.text, done.text);
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

pub(super) fn run_campaign(body: impl FnMut(hegel::TestCase)) {
    hegel::Hegel::new(body)
        .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
        .run();
}

pub(super) fn draw_name(case: &hegel::TestCase) -> ResourceName {
    let name = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(40),
    );
    ResourceName::try_from(name).unwrap()
}

pub(super) fn draw_required_description(case: &hegel::TestCase) -> RequiredDescription {
    let text = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz ")
            .min_size(0)
            .max_size(80),
    );
    RequiredDescription::try_from(format!("d{text}")).unwrap()
}

pub(super) fn draw_actor_ref(case: &hegel::TestCase) -> ActorRef {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => ActorRef::Me,
        1 => ActorRef::Actor(draw_id(case, "019f0000-0000-7000-8031")),
        _ => ActorRef::Session(switchboard_coordination_ports::message_tools::SessionRef {
            machine_id: MACHINE.parse().unwrap(),
            session_id: CALLER.parse().unwrap(),
        }),
    }
}

pub(super) fn draw_project_role(case: &hegel::TestCase) -> ProjectRole {
    if case.draw(gs::booleans()) {
        ProjectRole::Lead
    } else {
        ProjectRole::Advisor
    }
}

pub(super) fn draw_deliverable_role(case: &hegel::TestCase) -> DeliverableRole {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => DeliverableRole::Implementer,
        1 => DeliverableRole::Verifier,
        _ => DeliverableRole::Reviewer,
    }
}

pub(super) fn draw_role_answer(case: &hegel::TestCase, kind: &str, id: &str) -> DoneAnswer {
    if case.draw(gs::booleans()) {
        changed("updated", kind, id)
    } else {
        unchanged(kind, id)
    }
}

pub(super) fn draw_reference_source(case: &hegel::TestCase) -> ReferenceSource {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
        0 => ReferenceSource::Initiative(draw_id(case, "019f0000-0000-7000-8040")),
        1 => ReferenceSource::Deliverable(draw_id(case, "019f0000-0000-7000-8041")),
        2 => ReferenceSource::Thread(draw_id(case, "019f0000-0000-7000-8042")),
        3 => ReferenceSource::Post(draw_id(case, "019f0000-0000-7000-8043")),
        4 => ReferenceSource::WorkLogEntry(draw_id(case, "019f0000-0000-7000-8044")),
        _ => ReferenceSource::BacklogItem(draw_id(case, "019f0000-0000-7000-8045")),
    }
}

fn draw_reference_target_variant(case: &hegel::TestCase, variant: u8) -> ReferenceTarget {
    let item = match variant {
        0 => ItemRef::Area(draw_id(case, "019f0000-0000-7000-8046")),
        1 => ItemRef::Project(draw_id(case, "019f0000-0000-7000-8047")),
        2 => ItemRef::Initiative(draw_id(case, "019f0000-0000-7000-8048")),
        3 => ItemRef::Deliverable(draw_id(case, "019f0000-0000-7000-8049")),
        4 => ItemRef::Issue(draw_id(case, "019f0000-0000-7000-804a")),
        5 => ItemRef::Thread(draw_id(case, "019f0000-0000-7000-804b")),
        6 => ItemRef::Post(draw_id(case, "019f0000-0000-7000-804c")),
        7 => ItemRef::WorkLogEntry(draw_id(case, "019f0000-0000-7000-804d")),
        _ => ItemRef::BacklogItem(draw_id(case, "019f0000-0000-7000-804e")),
    };
    ReferenceTarget::try_from(item).unwrap()
}

pub(super) fn draw_reference_target(case: &hegel::TestCase) -> ReferenceTarget {
    draw_reference_target_variant(
        case,
        case.draw(gs::integers::<u8>().min_value(0).max_value(8)),
    )
}

pub(super) fn draw_optional_reference_target(case: &hegel::TestCase) -> Option<ReferenceTarget> {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
        0 => None,
        variant => Some(draw_reference_target_variant(case, variant - 1)),
    }
}

pub(super) fn draw_details(case: &hegel::TestCase) -> Option<Value> {
    let note = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(24),
    );
    match case.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
        0 => None,
        1 => Some(json!({"reason": note})),
        2 => Some(json!([
            note,
            case.draw(gs::integers::<u16>().min_value(0).max_value(999))
        ])),
        3 => Some(Value::String(note)),
        4 => Some(json!(
            case.draw(gs::integers::<i32>().min_value(-999).max_value(999))
        )),
        _ => Some(Value::Bool(case.draw(gs::booleans()))),
    }
}
