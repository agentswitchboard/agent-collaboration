//! Translate admitted semantic inputs into the existing pure rule's declared rows.
use crate::WorkspaceRuntime;
use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_model as m;

pub(crate) struct ResolvedOperation {
    pub initiative_project_ids: Vec<m::InitiativeProjectId>,
    pub creator_missing: bool,
    pub can_manage_workspace: bool,
    pub command: m::WorkspaceCommand,
    pub post_addressee_ids: Vec<m::PostAddresseeId>,
    pub tag_ids: Vec<m::WorkLogTagId>,
    pub read_mark_id: m::ReadMarkId,
}
/// Areas and projects require a description; a blank one is invalid input.
fn required_description(
    description: &m::Description,
) -> Result<m::RequiredDescription, m::RefusalReason> {
    m::RequiredDescription::try_from(description.as_str().to_owned()).map_err(|_| {
        m::RefusalReason::InvalidInput {
            field: "description".to_owned(),
        }
    })
}
fn optional_description(
    description: Option<&m::Description>,
) -> Result<Option<m::RequiredDescription>, m::RefusalReason> {
    description.map(required_description).transpose()
}
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) async fn resolve_command(
        &self,
        op: &m::WorkspaceOperation,
        actor: &m::ActorIdentityId,
    ) -> Result<Result<ResolvedOperation, m::RefusalReason>, StoreFailure> {
        use m::WorkspaceOperation as Op;
        let mut tags = Vec::new();
        let command = match op {
            Op::CreateArea { name, description } => {
                let description = match required_description(description) {
                    Ok(description) => description,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                m::WorkspaceCommand::Organization(m::OrganizationCommand::CreateArea {
                    area_id: self.execution.mint()?,
                    name: name.clone(),
                    description,
                })
            }
            Op::ArchiveArea { area_id } => {
                m::WorkspaceCommand::Organization(m::OrganizationCommand::ArchiveArea {
                    area_id: area_id.clone(),
                })
            }
            Op::UpdateArea {
                area_id,
                name,
                description,
            } => {
                let description = match optional_description(description.as_ref()) {
                    Ok(description) => description,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                m::WorkspaceCommand::Organization(m::OrganizationCommand::UpdateArea {
                    area_id: area_id.clone(),
                    name: name.clone(),
                    description,
                })
            }
            Op::UpdateProject {
                project_id,
                title,
                description,
            } => {
                let description = match optional_description(description.as_ref()) {
                    Ok(description) => description,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                m::WorkspaceCommand::Organization(m::OrganizationCommand::UpdateProject {
                    project_id: project_id.clone(),
                    title: title.clone(),
                    description,
                })
            }
            Op::UpdateIssue { issue_id, title } => {
                m::WorkspaceCommand::Organization(m::OrganizationCommand::UpdateIssue {
                    issue_id: issue_id.clone(),
                    title: title.clone(),
                })
            }
            Op::CreateProject {
                area_id,
                title,
                description,
                lead,
            } => {
                let description = match required_description(description) {
                    Ok(description) => description,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                let holder = match lead {
                    Some(reference) => {
                        match self.access().resolve_actor_ref(reference, actor).await? {
                            Ok(holder) => holder,
                            Err(refusal) => return Ok(Err(refusal)),
                        }
                    }
                    None => actor.clone(),
                };
                m::WorkspaceCommand::Organization(m::OrganizationCommand::CreateProject {
                    project_id: self.execution.mint()?,
                    area_id: area_id.clone(),
                    title: title.clone(),
                    description,
                    lead: holder,
                    role_id: self.execution.mint()?,
                })
            }
            Op::CreateInitiative { name, description } => {
                m::WorkspaceCommand::Organization(m::OrganizationCommand::CreateInitiative {
                    initiative_id: self.execution.mint()?,
                    name: name.clone(),
                    description: description.clone(),
                })
            }
            Op::UpdateInitiative {
                initiative_id,
                name,
                description,
            } => m::WorkspaceCommand::Organization(m::OrganizationCommand::UpdateInitiative {
                initiative_id: initiative_id.clone(),
                name: name.clone(),
                description: description.clone(),
            }),
            Op::SetInitiativeProjects {
                initiative_id,
                project_ids,
            } => m::WorkspaceCommand::Organization(m::OrganizationCommand::SetInitiativeProjects {
                initiative_id: initiative_id.clone(),
                project_ids: project_ids.clone(),
            }),
            Op::UpdateDeliverable {
                deliverable_id,
                title,
            } => m::WorkspaceCommand::Organization(m::OrganizationCommand::UpdateDeliverable {
                deliverable_id: deliverable_id.clone(),
                title: title.clone(),
            }),
            Op::CreateDeliverable { project_id, title } => {
                m::WorkspaceCommand::Organization(m::OrganizationCommand::CreateDeliverable {
                    deliverable_id: self.execution.mint()?,
                    project_id: project_id.clone(),
                    title: title.clone(),
                })
            }
            Op::CreateIssue {
                deliverable_id,
                title,
            } => m::WorkspaceCommand::Organization(m::OrganizationCommand::CreateIssue {
                issue_id: self.execution.mint()?,
                deliverable_id: deliverable_id.clone(),
                title: title.clone(),
            }),
            Op::GrantProjectRole {
                project_id,
                role,
                holder,
            } => {
                let holder = match self.access().resolve_actor_ref(holder, actor).await? {
                    Ok(holder) => holder,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                m::WorkspaceCommand::Role(m::RoleCommand::GrantProject {
                    assignment_id: self.execution.mint()?,
                    project_id: project_id.clone(),
                    role: *role,
                    holder,
                })
            }
            Op::ReleaseProjectRole { project_id, role } => {
                m::WorkspaceCommand::Role(m::RoleCommand::ReleaseProject {
                    project_id: project_id.clone(),
                    role: *role,
                })
            }
            Op::GrantDeliverableRole {
                deliverable_id,
                role,
                holder,
            } => {
                let holder = match self.access().resolve_actor_ref(holder, actor).await? {
                    Ok(holder) => holder,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                m::WorkspaceCommand::Role(m::RoleCommand::GrantDeliverable {
                    assignment_id: self.execution.mint()?,
                    deliverable_id: deliverable_id.clone(),
                    role: *role,
                    holder,
                })
            }
            Op::ReleaseDeliverableRole {
                deliverable_id,
                role,
            } => m::WorkspaceCommand::Role(m::RoleCommand::ReleaseDeliverable {
                deliverable_id: deliverable_id.clone(),
                role: *role,
            }),
            Op::CreateThread {
                area_id,
                title,
                body,
                addressees,
            } => {
                if let Err(refusal) = self.named_actor_addressees(addressees).await? {
                    return Ok(Err(refusal));
                }
                m::WorkspaceCommand::Thread(m::ThreadCommand::CreateThread {
                    thread_id: self.execution.mint()?,
                    member_id: self.execution.mint()?,
                    area_id: area_id.clone(),
                    title: title.clone(),
                    first_post: m::ThreadPostDraft {
                        post_id: self.execution.mint()?,
                        change_id: self.execution.mint()?,
                        body: body.clone(),
                        addressees: addressees.clone(),
                    },
                })
            }
            Op::JoinThread { thread_id, role } => {
                m::WorkspaceCommand::Thread(m::ThreadCommand::JoinThread {
                    thread_id: thread_id.clone(),
                    member_id: self.execution.mint()?,
                    role: *role,
                })
            }
            Op::AddThreadMember {
                thread_id,
                actor: target,
                role,
            } => {
                if !self.access().named_actor(target).await? {
                    return Ok(Err(m::RefusalReason::UnknownActor {
                        actor_identity_id: target.clone(),
                    }));
                }
                m::WorkspaceCommand::Thread(m::ThreadCommand::AddThreadMember {
                    thread_id: thread_id.clone(),
                    member_id: self.execution.mint()?,
                    actor: target.clone(),
                    role: *role,
                })
            }
            Op::LeaveThread { thread_id } => {
                m::WorkspaceCommand::Thread(m::ThreadCommand::LeaveThread {
                    thread_id: thread_id.clone(),
                })
            }
            Op::SetNotifications { thread_id, setting } => {
                m::WorkspaceCommand::Thread(m::ThreadCommand::SetNotifications {
                    thread_id: thread_id.clone(),
                    setting: *setting,
                })
            }
            Op::ThreadPost {
                thread_id,
                body,
                addressees,
            } => {
                if let Err(refusal) = self.named_actor_addressees(addressees).await? {
                    return Ok(Err(refusal));
                }
                m::WorkspaceCommand::Thread(m::ThreadCommand::ThreadPost {
                    post_id: self.execution.mint()?,
                    thread_id: thread_id.clone(),
                    body: body.clone(),
                    addressees: addressees.clone(),
                })
            }
            Op::ReopenThread { thread_id } => {
                m::WorkspaceCommand::Thread(m::ThreadCommand::ReopenThread {
                    thread_id: thread_id.clone(),
                })
            }
            Op::ResolveThread {
                thread_id,
                closing_post,
            } => {
                let closing_post = match closing_post {
                    Some(body) => Some(m::ThreadPostDraft {
                        post_id: self.execution.mint()?,
                        change_id: self.execution.mint()?,
                        body: body.clone(),
                        addressees: vec![],
                    }),
                    None => None,
                };
                m::WorkspaceCommand::Thread(m::ThreadCommand::ResolveThread {
                    thread_id: thread_id.clone(),
                    closing_post,
                })
            }
            Op::AddDependency { blocking, blocked } => {
                m::WorkspaceCommand::Dependency(m::DependencyCommand::Add {
                    dependency_id: self.execution.mint()?,
                    blocking: blocking.clone(),
                    blocked: blocked.clone(),
                })
            }
            Op::RemoveDependency { dependency_id } => {
                m::WorkspaceCommand::Dependency(m::DependencyCommand::Remove {
                    dependency_id: dependency_id.clone(),
                })
            }
            Op::SetDeliverableStatus {
                deliverable_id,
                status,
            } => m::WorkspaceCommand::Status(m::StatusCommand::SetDeliverable {
                deliverable_id: deliverable_id.clone(),
                status: *status,
            }),
            Op::SetIssueStatus { issue_id, status } => {
                m::WorkspaceCommand::Status(m::StatusCommand::SetIssue {
                    issue_id: issue_id.clone(),
                    status: *status,
                })
            }
            Op::SetProjectStatus { project_id, status } => {
                m::WorkspaceCommand::Status(m::StatusCommand::SetProject {
                    project_id: project_id.clone(),
                    status: *status,
                })
            }
            Op::SetInitiativeStatus {
                initiative_id,
                status,
            } => m::WorkspaceCommand::Status(m::StatusCommand::SetInitiative {
                initiative_id: initiative_id.clone(),
                status: *status,
            }),
            Op::AddBacklogItem {
                area_id,
                title,
                description,
            } => m::WorkspaceCommand::Backlog(m::BacklogCommand::Add {
                item_id: self.execution.mint()?,
                area_id: area_id.clone(),
                title: title.clone(),
                description: description.clone(),
            }),
            Op::UpdateBacklogItem {
                item_id,
                title,
                description,
            } => m::WorkspaceCommand::Backlog(m::BacklogCommand::Update {
                item_id: item_id.clone(),
                title: title.clone(),
                description: description.clone(),
            }),
            Op::RemoveBacklogItem { item_id } => {
                m::WorkspaceCommand::Backlog(m::BacklogCommand::Remove {
                    item_id: item_id.clone(),
                })
            }
            Op::CloseBacklogItem {
                item_id,
                note,
                link,
            } => {
                let link = match link {
                    Some(target) => {
                        let target = match m::ReferenceTarget::try_from(target.clone()) {
                            Ok(target) => target,
                            Err(_) => {
                                return Ok(Err(m::RefusalReason::InvalidInput {
                                    field: "link".to_owned(),
                                }));
                            }
                        };
                        Some(m::BacklogClosingReference {
                            change_id: self.execution.mint()?,
                            reference: m::Reference {
                                reference_id: self.execution.mint()?,
                                source: m::ReferenceSource::BacklogItem(item_id.clone()),
                                target,
                                details: None,
                            },
                        })
                    }
                    None => None,
                };
                m::WorkspaceCommand::Backlog(m::BacklogCommand::Close {
                    item_id: item_id.clone(),
                    note: note.clone(),
                    link,
                })
            }
            Op::AddReference {
                source,
                target,
                details,
            } => m::WorkspaceCommand::Reference(m::ReferenceCommand::AddReference {
                reference: m::Reference {
                    reference_id: self.execution.mint()?,
                    source: source.clone(),
                    target: target.clone(),
                    details: details.clone(),
                },
            }),
            Op::RemoveReference { reference_id } => {
                m::WorkspaceCommand::Reference(m::ReferenceCommand::RemoveReference {
                    reference_id: reference_id.clone(),
                })
            }
            Op::AddLink {
                source,
                url,
                title,
                details,
            } => m::WorkspaceCommand::Reference(m::ReferenceCommand::AddLink {
                link: m::ExternalLink {
                    link_id: self.execution.mint()?,
                    source: source.clone(),
                    url: url.clone(),
                    title: title.clone(),
                    details: details.clone(),
                },
            }),
            Op::RemoveLink { link_id } => {
                m::WorkspaceCommand::Reference(m::ReferenceCommand::RemoveLink {
                    link_id: link_id.clone(),
                })
            }
            Op::WorkLogAdd {
                project_id,
                body,
                tags: labels,
                category,
                supersedes,
                deliverable_id,
            } => {
                for _ in labels {
                    tags.push(self.execution.mint()?);
                }
                m::WorkspaceCommand::WorkLog(m::WorkLogCommand::Add {
                    entry_id: self.execution.mint()?,
                    project_id: project_id.clone(),
                    body: body.clone(),
                    tags: labels.clone(),
                    category: *category,
                    supersedes: supersedes.clone(),
                    deliverable_id: deliverable_id.clone(),
                })
            }
            Op::MarkRead { scope, through } => m::WorkspaceCommand::MarkRead {
                scope: scope.clone(),
                through: *through,
            },
            Op::Show { .. }
            | Op::ProposeOwnerDecision { .. }
            | Op::List { .. }
            | Op::Inbox { .. }
            | Op::CreateWorkspace { .. }
            | Op::UpdateWorkspace { .. }
            | Op::ArchiveWorkspace => {
                return Err(corrupt("operation dispatch"));
            }
        };
        let post_addressee_ids = match op {
            Op::CreateThread { addressees, .. } | Op::ThreadPost { addressees, .. } => addressees
                .iter()
                .map(|_| self.execution.mint())
                .collect::<Result<_, _>>()?,
            _ => Vec::new(),
        };
        let initiative_project_ids = match op {
            Op::SetInitiativeProjects { project_ids, .. } => project_ids
                .iter()
                .map(|_| self.execution.mint())
                .collect::<Result<_, _>>()?,
            _ => Vec::new(),
        };
        Ok(Ok(ResolvedOperation {
            initiative_project_ids,
            creator_missing: false,
            can_manage_workspace: false,
            post_addressee_ids,
            command,
            tag_ids: tags,
            read_mark_id: self.execution.mint()?,
        }))
    }
    /// Actor addressees must name known actors; role addressees are checked by the rule.
    async fn named_actor_addressees(
        &self,
        addressees: &[m::Addressee],
    ) -> Result<Result<(), m::RefusalReason>, StoreFailure> {
        for addressee in addressees {
            if let m::Addressee::Actor { actor_identity_id } = addressee
                && !self.access().named_actor(actor_identity_id).await?
            {
                return Ok(Err(m::RefusalReason::UnknownActor {
                    actor_identity_id: actor_identity_id.clone(),
                }));
            }
        }
        Ok(Ok(()))
    }
}
