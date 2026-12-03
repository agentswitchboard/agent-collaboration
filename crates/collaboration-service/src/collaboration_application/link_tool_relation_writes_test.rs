//! `role_*`, `dependency_*`, `backlog_*` and `reference_*`: each of the 14 relation writes
//! submits one workspace request carrying the caller's own request ID unchanged, or a fresh
//! UUIDv7 stamped from the injected clock, returns Central's answer unchanged, and records
//! campaign reachability across every variant it claims to cover.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use central_tool_port::{
    CentralSubmission, CentralToolPayload, ItemRef, LinkRefusal, MessageFrontRefusal, RequestId,
    WorkspaceOperation, WorkspaceRequest,
};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::backlog_write_tools::{
    AreaId, BacklogAddArguments, BacklogCloseArguments, BacklogItemId, BacklogRemoveArguments,
    BacklogUpdateArguments, Description, ReferenceTarget, RequiredDescription, ResourceName,
};
use switchboard_workspace_ports::dependency_write_tools::{
    DeliverableId, DependencyAddArguments, DependencyId, DependencyRemoveArguments,
};
use switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult};
use switchboard_workspace_ports::reference_write_tools::{
    LinkId, ReferenceAddArguments, ReferenceId, ReferenceLinkAddArguments,
    ReferenceLinkRemoveArguments, ReferenceRemoveArguments, ReferenceSource,
};
use switchboard_workspace_ports::role_write_tools::{
    ActorRef, DeliverableRole, ProjectRole, RoleDeliverableGrantArguments,
    RoleDeliverableReleaseArguments, RoleProjectGrantArguments, RoleProjectReleaseArguments,
};
use switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};

use super::LinkToolOperations;
use super::test_fixture::{
    CALLER, MACHINE, draw_id, expected_result, link_tools_at, run, workspace_reply,
};
use super::tests::CountingSessions;
use super::write_tests::{
    assert_write_id, draw_clock, draw_requested, pick, submitted_write, write_answers,
};
use crate::FakeCentralToolPort;
use crate::collaboration_application::message_operations::V0MessageAdmission;

const CAMPAIGN_CASES: u64 = 100;

/// Central's done answer for one write and the text an agent reads for it.
struct DoneAnswer {
    answer: Value,
    text: String,
    unchanged: bool,
}

/// Central applied the write: `change` is `created`, `updated` or `removed`, at position 5.
fn changed(change: &str, kind: &str, id: &str) -> DoneAnswer {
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
fn unchanged(kind: &str, id: &str) -> DoneAnswer {
    DoneAnswer {
        answer: json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":kind,"id":id}}}),
        text: format!("Unchanged: {kind} {id} was already in that state"),
        unchanged: true,
    }
}

/// Campaign-recorded reachability counters for every write property.
#[derive(Default)]
struct WriteReachability {
    caller_request_id: AtomicUsize,
    minted_request_id: AtomicUsize,
    done_success: AtomicUsize,
    non_success: AtomicUsize,
    unchanged_done: AtomicUsize,
    changed_done: AtomicUsize,
}

impl WriteReachability {
    fn assert_base_reached(&self, label: &str) {
        assert!(
            self.caller_request_id.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew caller-supplied requestId"
        );
        assert!(
            self.minted_request_id.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew omitted requestId (minted UUIDv7)"
        );
        assert!(
            self.done_success.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew Central Done answer"
        );
        assert!(
            self.non_success.load(Ordering::SeqCst) > 0,
            "{label}: campaign never drew non-success answer"
        );
    }

    fn assert_changed_and_unchanged_reached(&self, label: &str) {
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

/// One write's contract, for any drawn caller request ID, clock and port answer: exactly one
/// workspace request carrying `operation` under the right write ID, Central's answer returned
/// unchanged, a success only for its done answer, and that answer's text.
fn assert_one_write(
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
    answers[0] = (
        Ok(CentralSubmission::Answered(workspace_reply(done.answer))),
        true,
    );
    let (answer, success) = pick(case, answers);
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
    if success {
        reach.done_success.fetch_add(1, Ordering::SeqCst);
        if done.unchanged {
            reach.unchanged_done.fetch_add(1, Ordering::SeqCst);
        } else {
            reach.changed_done.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(output.text, done.text);
    } else {
        reach.non_success.fetch_add(1, Ordering::SeqCst);
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

fn run_campaign(body: impl FnMut(hegel::TestCase)) {
    hegel::Hegel::new(body)
        .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
        .run();
}

fn draw_name(case: &hegel::TestCase) -> ResourceName {
    let name = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(40),
    );
    ResourceName::try_from(name).unwrap()
}

fn draw_required_description(case: &hegel::TestCase) -> RequiredDescription {
    let text = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz ")
            .min_size(0)
            .max_size(80),
    );
    RequiredDescription::try_from(format!("d{text}")).unwrap()
}

fn draw_actor_ref(case: &hegel::TestCase) -> ActorRef {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => ActorRef::Me,
        1 => ActorRef::Actor(draw_id(case, "019f0000-0000-7000-8031")),
        _ => ActorRef::Session(switchboard_coordination_ports::message_tools::SessionRef {
            machine_id: MACHINE.parse().unwrap(),
            session_id: CALLER.parse().unwrap(),
        }),
    }
}

fn draw_project_role(case: &hegel::TestCase) -> ProjectRole {
    if case.draw(gs::booleans()) {
        ProjectRole::Lead
    } else {
        ProjectRole::Advisor
    }
}

fn draw_deliverable_role(case: &hegel::TestCase) -> DeliverableRole {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => DeliverableRole::Implementer,
        1 => DeliverableRole::Verifier,
        _ => DeliverableRole::Reviewer,
    }
}

fn draw_role_answer(case: &hegel::TestCase, kind: &str, id: &str) -> DoneAnswer {
    if case.draw(gs::booleans()) {
        changed("updated", kind, id)
    } else {
        unchanged(kind, id)
    }
}

fn draw_reference_source(case: &hegel::TestCase) -> ReferenceSource {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
        0 => ReferenceSource::Initiative(draw_id(case, "019f0000-0000-7000-8040")),
        1 => ReferenceSource::Deliverable(draw_id(case, "019f0000-0000-7000-8041")),
        2 => ReferenceSource::Thread(draw_id(case, "019f0000-0000-7000-8042")),
        3 => ReferenceSource::Post(draw_id(case, "019f0000-0000-7000-8043")),
        4 => ReferenceSource::WorkLogEntry(draw_id(case, "019f0000-0000-7000-8044")),
        _ => ReferenceSource::BacklogItem(draw_id(case, "019f0000-0000-7000-8045")),
    }
}

fn draw_reference_target(case: &hegel::TestCase) -> ReferenceTarget {
    let item = match case.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
        0 => ItemRef::Project(draw_id(case, "019f0000-0000-7000-8046")),
        1 => ItemRef::Deliverable(draw_id(case, "019f0000-0000-7000-8047")),
        2 => ItemRef::Issue(draw_id(case, "019f0000-0000-7000-8048")),
        _ => ItemRef::Thread(draw_id(case, "019f0000-0000-7000-8049")),
    };
    ReferenceTarget::try_from(item).unwrap()
}

fn draw_details(case: &hegel::TestCase) -> Option<Value> {
    case.draw(gs::booleans()).then(|| {
        let note = case.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz")
                .min_size(1)
                .max_size(24),
        );
        json!({"reason": note})
    })
}

#[test]
fn role_project_grant_submits_one_grant_project_role_and_reaches_every_variant() {
    let reach = WriteReachability::default();
    let lead_hits = AtomicUsize::new(0);
    let advisor_hits = AtomicUsize::new(0);
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
        let role = draw_project_role(&case);
        match role {
            ProjectRole::Lead => lead_hits.fetch_add(1, Ordering::SeqCst),
            ProjectRole::Advisor => advisor_hits.fetch_add(1, Ordering::SeqCst),
        };
        let holder = draw_actor_ref(&case);
        let done = draw_role_answer(&case, "project", project.as_str());
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            done,
            WorkspaceOperation::GrantProjectRole {
                project_id: project.clone(),
                role,
                holder: holder.clone(),
            },
            |tools, request_id| {
                run(tools.grant_project_role(RoleProjectGrantArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    project_id: project,
                    role,
                    holder,
                    request_id,
                }))
            },
        );
    });
    reach.assert_changed_and_unchanged_reached("role_project_grant");
    assert!(lead_hits.load(Ordering::SeqCst) > 0);
    assert!(advisor_hits.load(Ordering::SeqCst) > 0);
}

#[test]
fn role_project_release_submits_one_release_project_role_and_reaches_every_variant() {
    let reach = WriteReachability::default();
    let lead_hits = AtomicUsize::new(0);
    let advisor_hits = AtomicUsize::new(0);
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
        let role = draw_project_role(&case);
        match role {
            ProjectRole::Lead => lead_hits.fetch_add(1, Ordering::SeqCst),
            ProjectRole::Advisor => advisor_hits.fetch_add(1, Ordering::SeqCst),
        };
        let done = draw_role_answer(&case, "project", project.as_str());
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            done,
            WorkspaceOperation::ReleaseProjectRole {
                project_id: project.clone(),
                role,
            },
            |tools, request_id| {
                run(tools.release_project_role(RoleProjectReleaseArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    project_id: project,
                    role,
                    request_id,
                }))
            },
        );
    });
    reach.assert_changed_and_unchanged_reached("role_project_release");
    assert!(lead_hits.load(Ordering::SeqCst) > 0);
    assert!(advisor_hits.load(Ordering::SeqCst) > 0);
}

#[test]
fn role_deliverable_grant_submits_one_grant_deliverable_role_and_reaches_every_variant() {
    let reach = WriteReachability::default();
    let role_hits = [
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ];
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let deliverable: DeliverableId = draw_id(&case, "019f0000-0000-7000-8023");
        let role = draw_deliverable_role(&case);
        let idx = match role {
            DeliverableRole::Implementer => 0,
            DeliverableRole::Verifier => 1,
            DeliverableRole::Reviewer => 2,
        };
        role_hits[idx].fetch_add(1, Ordering::SeqCst);
        let holder = draw_actor_ref(&case);
        let done = draw_role_answer(&case, "deliverable", deliverable.as_str());
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            done,
            WorkspaceOperation::GrantDeliverableRole {
                deliverable_id: deliverable.clone(),
                role,
                holder: holder.clone(),
            },
            |tools, request_id| {
                run(tools.grant_deliverable_role(RoleDeliverableGrantArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    deliverable_id: deliverable,
                    role,
                    holder,
                    request_id,
                }))
            },
        );
    });
    reach.assert_changed_and_unchanged_reached("role_deliverable_grant");
    for hit in &role_hits {
        assert!(hit.load(Ordering::SeqCst) > 0);
    }
}

#[test]
fn role_deliverable_release_submits_one_release_deliverable_role_and_reaches_every_variant() {
    let reach = WriteReachability::default();
    let role_hits = [
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ];
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let deliverable: DeliverableId = draw_id(&case, "019f0000-0000-7000-8023");
        let role = draw_deliverable_role(&case);
        let idx = match role {
            DeliverableRole::Implementer => 0,
            DeliverableRole::Verifier => 1,
            DeliverableRole::Reviewer => 2,
        };
        role_hits[idx].fetch_add(1, Ordering::SeqCst);
        let done = draw_role_answer(&case, "deliverable", deliverable.as_str());
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            done,
            WorkspaceOperation::ReleaseDeliverableRole {
                deliverable_id: deliverable.clone(),
                role,
            },
            |tools, request_id| {
                run(
                    tools.release_deliverable_role(RoleDeliverableReleaseArguments {
                        caller_session_id: CALLER.parse().unwrap(),
                        workspace_id: workspace,
                        deliverable_id: deliverable,
                        role,
                        request_id,
                    }),
                )
            },
        );
    });
    reach.assert_changed_and_unchanged_reached("role_deliverable_release");
    for hit in &role_hits {
        assert!(hit.load(Ordering::SeqCst) > 0);
    }
}

#[test]
fn dependency_add_submits_one_add_dependency() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let blocking: DeliverableId = draw_id(&case, "019f0000-0000-7000-8023");
        let blocked: DeliverableId = draw_id(&case, "019f0000-0000-7000-8024");
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("updated", "deliverable", blocked.as_str()),
            WorkspaceOperation::AddDependency {
                blocking: blocking.clone(),
                blocked: blocked.clone(),
            },
            |tools, request_id| {
                run(tools.add_dependency(DependencyAddArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    blocking,
                    blocked,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("dependency_add");
}

#[test]
fn dependency_remove_submits_one_remove_dependency() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let dependency: DependencyId = draw_id(&case, "019f0000-0000-7000-8025");
        let blocked: DeliverableId = draw_id(&case, "019f0000-0000-7000-8024");
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("updated", "deliverable", blocked.as_str()),
            WorkspaceOperation::RemoveDependency {
                dependency_id: dependency.clone(),
            },
            |tools, request_id| {
                run(tools.remove_dependency(DependencyRemoveArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    dependency_id: dependency,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("dependency_remove");
}

#[test]
fn backlog_add_submits_one_add_backlog_item() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let area: AreaId = draw_id(&case, "019f0000-0000-7000-8020");
        let item: BacklogItemId = draw_id(&case, "019f0000-0000-7000-8026");
        let title = draw_name(&case);
        let description = draw_required_description(&case);
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("created", "backlogItem", item.as_str()),
            WorkspaceOperation::AddBacklogItem {
                area_id: area.clone(),
                title: title.clone(),
                description: Description::from(description.clone()),
            },
            |tools, request_id| {
                run(tools.add_backlog_item(BacklogAddArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    area_id: area,
                    title,
                    description,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("backlog_add");
}

#[test]
fn backlog_update_submits_one_update_backlog_item() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let item: BacklogItemId = draw_id(&case, "019f0000-0000-7000-8026");
        let title = draw_name(&case);
        let description = draw_required_description(&case);
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("updated", "backlogItem", item.as_str()),
            WorkspaceOperation::UpdateBacklogItem {
                item_id: item.clone(),
                title: title.clone(),
                description: Description::from(description.clone()),
            },
            |tools, request_id| {
                run(tools.update_backlog_item(BacklogUpdateArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    item_id: item,
                    title,
                    description,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("backlog_update");
}

#[test]
fn backlog_remove_submits_one_remove_backlog_item() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let item: BacklogItemId = draw_id(&case, "019f0000-0000-7000-8026");
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("removed", "backlogItem", item.as_str()),
            WorkspaceOperation::RemoveBacklogItem {
                item_id: item.clone(),
            },
            |tools, request_id| {
                run(tools.remove_backlog_item(BacklogRemoveArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    item_id: item,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("backlog_remove");
}

#[test]
fn backlog_close_submits_one_close_backlog_item_with_and_without_link() {
    let reach = WriteReachability::default();
    let with_link = AtomicUsize::new(0);
    let without_link = AtomicUsize::new(0);
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let item: BacklogItemId = draw_id(&case, "019f0000-0000-7000-8026");
        let note = draw_required_description(&case);
        let link = case
            .draw(gs::booleans())
            .then(|| draw_reference_target(&case));
        if link.is_some() {
            with_link.fetch_add(1, Ordering::SeqCst);
        } else {
            without_link.fetch_add(1, Ordering::SeqCst);
        }
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("updated", "backlogItem", item.as_str()),
            WorkspaceOperation::CloseBacklogItem {
                item_id: item.clone(),
                note: Description::from(note.clone()),
                link: link.clone().map(ItemRef::from),
            },
            |tools, request_id| {
                run(tools.close_backlog_item(BacklogCloseArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    item_id: item,
                    note,
                    link,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("backlog_close");
    assert!(with_link.load(Ordering::SeqCst) > 0);
    assert!(without_link.load(Ordering::SeqCst) > 0);
}

#[test]
fn reference_add_submits_one_add_reference_with_and_without_details() {
    let reach = WriteReachability::default();
    let with_details = AtomicUsize::new(0);
    let without_details = AtomicUsize::new(0);
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let reference: ReferenceId = draw_id(&case, "019f0000-0000-7000-8027");
        let source = draw_reference_source(&case);
        let target = draw_reference_target(&case);
        let details = draw_details(&case);
        if details.is_some() {
            with_details.fetch_add(1, Ordering::SeqCst);
        } else {
            without_details.fetch_add(1, Ordering::SeqCst);
        }
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("created", "reference", reference.as_str()),
            WorkspaceOperation::AddReference {
                source: source.clone(),
                target: target.clone(),
                details: details.clone(),
            },
            |tools, request_id| {
                run(tools.add_reference(ReferenceAddArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    source,
                    target,
                    details,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("reference_add");
    assert!(with_details.load(Ordering::SeqCst) > 0);
    assert!(without_details.load(Ordering::SeqCst) > 0);
}

#[test]
fn reference_remove_submits_one_remove_reference() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let reference: ReferenceId = draw_id(&case, "019f0000-0000-7000-8027");
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("removed", "reference", reference.as_str()),
            WorkspaceOperation::RemoveReference {
                reference_id: reference.clone(),
            },
            |tools, request_id| {
                run(tools.remove_reference(ReferenceRemoveArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    reference_id: reference,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("reference_remove");
}

#[test]
fn reference_link_add_submits_one_add_link_with_and_without_details() {
    let reach = WriteReachability::default();
    let with_details = AtomicUsize::new(0);
    let without_details = AtomicUsize::new(0);
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let link_id: LinkId = draw_id(&case, "019f0000-0000-7000-8028");
        let source = draw_reference_source(&case);
        let slug = case.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789")
                .min_size(1)
                .max_size(24),
        );
        let url = format!("https://example.invalid/{slug}");
        let title = format!("Doc {slug}");
        let details = draw_details(&case);
        if details.is_some() {
            with_details.fetch_add(1, Ordering::SeqCst);
        } else {
            without_details.fetch_add(1, Ordering::SeqCst);
        }
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("created", "link", link_id.as_str()),
            WorkspaceOperation::AddLink {
                source: source.clone(),
                url: url.clone(),
                title: title.clone(),
                details: details.clone(),
            },
            |tools, request_id| {
                run(tools.add_reference_link(ReferenceLinkAddArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    source,
                    url,
                    title,
                    details,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("reference_link_add");
    assert!(with_details.load(Ordering::SeqCst) > 0);
    assert!(without_details.load(Ordering::SeqCst) > 0);
}

#[test]
fn reference_link_remove_submits_one_remove_link() {
    let reach = WriteReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let link_id: LinkId = draw_id(&case, "019f0000-0000-7000-8028");
        assert_one_write(
            &case,
            &reach,
            workspace.clone(),
            changed("removed", "link", link_id.as_str()),
            WorkspaceOperation::RemoveLink {
                link_id: link_id.clone(),
            },
            |tools, request_id| {
                run(tools.remove_reference_link(ReferenceLinkRemoveArguments {
                    caller_session_id: CALLER.parse().unwrap(),
                    workspace_id: workspace,
                    link_id,
                    request_id,
                }))
            },
        );
    });
    reach.assert_base_reached("reference_link_remove");
}

fn args<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// Each of the 14 relation writes, for an unknown caller and without a request ID.
async fn every_relation_write(tools: &LinkToolOperations) -> Vec<LinkToolOutput> {
    let caller = "someone-else";
    let ws = "019a0000-0000-7000-8000-000000000081";
    let id = "019a0000-0000-7000-8000-000000000082";
    let other = "019a0000-0000-7000-8000-000000000083";
    let source = json!({"kind":"deliverable","id":id});
    let target = json!({"kind":"project","id":other});
    vec![
        tools.grant_project_role(args(json!({"callerSessionId":caller,"workspaceId":ws,"projectId":id,"role":"advisor","holder":{"kind":"me"}}))).await,
        tools.release_project_role(args(json!({"callerSessionId":caller,"workspaceId":ws,"projectId":id,"role":"advisor"}))).await,
        tools.grant_deliverable_role(args(json!({"callerSessionId":caller,"workspaceId":ws,"deliverableId":id,"role":"implementer","holder":{"kind":"me"}}))).await,
        tools.release_deliverable_role(args(json!({"callerSessionId":caller,"workspaceId":ws,"deliverableId":id,"role":"implementer"}))).await,
        tools.add_dependency(args(json!({"callerSessionId":caller,"workspaceId":ws,"blocking":id,"blocked":other}))).await,
        tools.remove_dependency(args(json!({"callerSessionId":caller,"workspaceId":ws,"dependencyId":id}))).await,
        tools.add_backlog_item(args(json!({"callerSessionId":caller,"workspaceId":ws,"areaId":id,"title":"Backlog","description":"Needs triage"}))).await,
        tools.update_backlog_item(args(json!({"callerSessionId":caller,"workspaceId":ws,"itemId":id,"title":"Backlog","description":"Needs triage"}))).await,
        tools.remove_backlog_item(args(json!({"callerSessionId":caller,"workspaceId":ws,"itemId":id}))).await,
        tools.close_backlog_item(args(json!({"callerSessionId":caller,"workspaceId":ws,"itemId":id,"note":"Needs triage","link":target}))).await,
        tools.add_reference(args(json!({"callerSessionId":caller,"workspaceId":ws,"source":source,"target":target}))).await,
        tools.remove_reference(args(json!({"callerSessionId":caller,"workspaceId":ws,"referenceId":id}))).await,
        tools.add_reference_link(args(json!({"callerSessionId":caller,"workspaceId":ws,"source":source,"url":"https://example.invalid/spec","title":"Spec"}))).await,
        tools.remove_reference_link(args(json!({"callerSessionId":caller,"workspaceId":ws,"linkId":id}))).await,
    ]
}

#[tokio::test]
async fn a_router_that_is_not_ready_refuses_every_relation_write_before_judging_the_caller() {
    // Arrange
    let not_ready = LinkRefusal::RouterNotReady {
        state: MessageFrontRefusal::NotEnrolled,
    };
    let port = Arc::new(FakeCentralToolPort::not_ready(not_ready.clone()));
    let sessions = Arc::new(CountingSessions::default());
    let tools = LinkToolOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            sessions.clone(),
        )),
        port.clone(),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );

    // Act
    let outputs = every_relation_write(&tools).await;

    // Assert
    assert_eq!(outputs.len(), 14);
    for output in outputs {
        assert_eq!(
            output.result,
            LinkToolResult::Refused {
                code: not_ready.clone()
            }
        );
    }
    assert!(port.submitted().is_empty(), "nothing is submitted");
    assert_eq!(
        sessions.0.load(Ordering::SeqCst),
        0,
        "admission is not consulted"
    );
}

#[tokio::test]
async fn an_unknown_caller_or_an_unwired_router_sends_no_relation_write() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let tools = link_tools_at(
        port.clone(),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );

    // Act
    let unknown = every_relation_write(&tools).await;
    let unwired = every_relation_write(&LinkToolOperations::default()).await;

    // Assert
    assert_eq!(unknown.len(), 14);
    for output in unknown {
        assert_eq!(
            output.result,
            LinkToolResult::Refused {
                code: LinkRefusal::Caller {
                    reason: central_tool_port::MessageCallerRefusal::UnknownSession
                }
            }
        );
    }
    for output in unwired {
        assert_eq!(
            output.result,
            LinkToolResult::Refused {
                code: LinkRefusal::CentralUnavailable
            }
        );
    }
    assert!(port.submitted().is_empty(), "nothing is submitted");
}
