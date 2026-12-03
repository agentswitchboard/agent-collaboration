//! `role_*`, `dependency_*`, `backlog_*` and `reference_*`: each of the 14 relation writes
//! submits one workspace request carrying the caller's own request ID unchanged, or a fresh
//! UUIDv7 stamped from the injected clock, returns Central's answer unchanged, and records
//! per-branch campaign reachability across every outcome and enum/shape variant.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use central_tool_port::{ItemRef, LinkRefusal, MessageFrontRefusal, WorkspaceOperation};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::backlog_write_tools::{
    AreaId, BacklogAddArguments, BacklogCloseArguments, BacklogItemId, BacklogRemoveArguments,
    BacklogUpdateArguments, Description,
};
use switchboard_workspace_ports::dependency_write_tools::{
    DeliverableId, DependencyAddArguments, DependencyId, DependencyRemoveArguments,
};
use switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult};
use switchboard_workspace_ports::reference_write_tools::{
    LinkId, ReferenceAddArguments, ReferenceId, ReferenceLinkAddArguments,
    ReferenceLinkRemoveArguments, ReferenceRemoveArguments,
};
use switchboard_workspace_ports::role_write_tools::{
    DeliverableRole, ProjectRole, RoleDeliverableGrantArguments, RoleDeliverableReleaseArguments,
    RoleProjectGrantArguments, RoleProjectReleaseArguments,
};
use switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};

#[path = "link_tool_relation_writes_test_support.rs"]
mod support;

use support::{
    ActorRefReachability, DetailsReachability, ReferenceSourceReachability,
    ReferenceTargetReachability, WriteReachability, assert_one_write, changed, draw_actor_ref,
    draw_deliverable_role, draw_details, draw_name, draw_optional_reference_target,
    draw_project_role, draw_reference_source, draw_reference_target, draw_required_description,
    draw_role_answer, run_campaign,
};

use super::LinkToolOperations;
use super::test_fixture::{CALLER, MACHINE, draw_id, link_tools_at, run};
use super::tests::CountingSessions;
use crate::FakeCentralToolPort;
use crate::collaboration_application::message_operations::V0MessageAdmission;

#[test]
fn role_project_grant_submits_one_grant_project_role_and_reaches_every_variant() {
    let reach = WriteReachability::default();
    let lead_hits = AtomicUsize::new(0);
    let advisor_hits = AtomicUsize::new(0);
    let holder_reach = ActorRefReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
        let role = draw_project_role(&case);
        match role {
            ProjectRole::Lead => lead_hits.fetch_add(1, Ordering::SeqCst),
            ProjectRole::Advisor => advisor_hits.fetch_add(1, Ordering::SeqCst),
        };
        let holder = draw_actor_ref(&case);
        holder_reach.record(&holder);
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
    holder_reach.assert_all_reached("role_project_grant");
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
    let holder_reach = ActorRefReachability::default();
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
        holder_reach.record(&holder);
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
    holder_reach.assert_all_reached("role_deliverable_grant");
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
    let without_link = AtomicUsize::new(0);
    let target_reach = ReferenceTargetReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let item: BacklogItemId = draw_id(&case, "019f0000-0000-7000-8026");
        let note = draw_required_description(&case);
        let link = draw_optional_reference_target(&case);
        match &link {
            Some(target) => target_reach.record(target),
            None => {
                without_link.fetch_add(1, Ordering::SeqCst);
            }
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
    assert!(
        without_link.load(Ordering::SeqCst) > 0,
        "backlog_close: campaign never drew omitted link"
    );
    target_reach.assert_all_reached("backlog_close");
}

#[test]
fn reference_add_submits_one_add_reference_with_and_without_details() {
    let reach = WriteReachability::default();
    let source_reach = ReferenceSourceReachability::default();
    let target_reach = ReferenceTargetReachability::default();
    let details_reach = DetailsReachability::default();
    run_campaign(|case| {
        let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
        let reference: ReferenceId = draw_id(&case, "019f0000-0000-7000-8027");
        let source = draw_reference_source(&case);
        let target = draw_reference_target(&case);
        let details = draw_details(&case);
        source_reach.record(&source);
        target_reach.record(&target);
        details_reach.record(&details);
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
    source_reach.assert_all_reached("reference_add");
    target_reach.assert_all_reached("reference_add");
    details_reach.assert_all_reached("reference_add");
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
    let source_reach = ReferenceSourceReachability::default();
    let details_reach = DetailsReachability::default();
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
        source_reach.record(&source);
        details_reach.record(&details);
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
    source_reach.assert_all_reached("reference_link_add");
    details_reach.assert_all_reached("reference_link_add");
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
