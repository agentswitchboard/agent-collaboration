use super::workspace_members::{
    MemberArguments, MemberRoleArguments, MembersArguments, WorkspaceMembershipCommand,
    WorkspaceWriteArguments,
};
use central_person_link_client::{
    approvals::{
        Answer, ApprovalListFilter, ApprovalRequestId, CentralSessionId, OfferedOptionId,
        OwnerDecisionRequest, QuestionAnswer, RequestId, WorkLogEntryId,
    },
    machines::{MachineAllowanceState, MachineId, OrganizationMachineStateFilter, WorkspaceId},
    workspaces::{WorkspaceCreateDescription, WorkspaceCreateName},
};
use clap::{Args, Parser, Subcommand};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CentralCommand {
    Serve(ServeArguments),
    Login(LoginArguments),
    Workspaces(WorkspacesListArguments),
    Workspace(WorkspaceCommand),
    Machines(MachinesListArguments),
    Machine(MachineAllowanceArguments),
    MachineRemove(MachineRemoveArguments),
    Engine(super::engine::EngineCommand),
    Management(super::person_management::ManagementCommand),
    Approvals(ApprovalCommand),
    Collaboration(super::collaborations::CollaborationCommand),
    Bot(super::bots::BotCommand),
    Help(String),
}
impl CentralCommand {
    pub fn parse(arguments: Vec<OsString>) -> Result<Self, super::CentralCommandError> {
        match CentralParser::try_parse_from(
            std::iter::once(OsString::from("central")).chain(arguments),
        ) {
            Ok(parser) => Ok(match parser.action {
                CentralAction::Serve(args) => Self::Serve(args),
                CentralAction::Login(args) => Self::Login(args),
                CentralAction::Workspaces(args) => Self::Workspaces(args),
                CentralAction::Workspace { action } => Self::Workspace(action.into_command()),
                CentralAction::Machines(args) => Self::Machines(args),
                CentralAction::Machine { action } => action.into_command(),
                CentralAction::Engine { action } => Self::Engine(action),
                CentralAction::Schedules { action } => Self::Management(
                    super::person_management::ManagementCommand::Schedules(action),
                ),
                CentralAction::Wakes { action } => {
                    Self::Management(super::person_management::ManagementCommand::Wakes(action))
                }
                CentralAction::WorkLog { action } => {
                    Self::Management(super::person_management::ManagementCommand::WorkLog(action))
                }
                CentralAction::Approvals { action } => Self::Approvals(action.into_command()?),
                CentralAction::Collaboration { action } => {
                    Self::Collaboration(action.into_command())
                }
                CentralAction::Bot { action } => Self::Bot(action.into_command()),
            }),
            Err(error)
                if matches!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                ) =>
            {
                Ok(Self::Help(error.to_string()))
            }
            Err(error) => Err(super::CentralCommandError::Arguments(error.to_string())),
        }
    }
}
#[derive(Parser)]
#[command(name = "central", about = "Serve Central or connect as a person")]
struct CentralParser {
    #[command(subcommand)]
    action: CentralAction,
}
#[derive(Subcommand)]
enum CentralAction {
    /// Launch the machine link listener and the private sign-in listener.
    Serve(ServeArguments),
    /// Sign in to Central as a person.
    Login(LoginArguments),
    /// List the organization’s workspaces through Sign-in.
    Workspaces(WorkspacesListArguments),
    /// Manage organization workspaces through Sign-in.
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    /// List the organization's enrolled machines and the workspaces each may use.
    Machines(MachinesListArguments),
    /// List, disable or enable schedules as an organization owner.
    Schedules {
        #[command(subcommand)]
        action: super::person_management::SchedulesCommand,
    },
    /// Inspect and recover retired wake deliveries as an organization owner.
    Wakes {
        #[command(subcommand)]
        action: super::person_management::WakesCommand,
    },
    /// Manage work-log text as a workspace manager.
    WorkLog {
        #[command(subcommand)]
        action: super::person_management::WorkLogCommand,
    },
    /// Inspect engine health and recover retired attempts.
    Engine {
        #[command(subcommand)]
        action: super::engine::EngineCommand,
    },
    /// Manage a machine's enrollment and workspace allowances.
    Machine {
        #[command(subcommand)]
        action: MachineAction,
    },
    /// List, read or answer approval requests as a signed-in person.
    Approvals {
        #[command(subcommand)]
        action: ApprovalAction,
    },
    /// Manage bilateral workspace collaborations and shared-thread invitations.
    Collaboration {
        #[command(subcommand)]
        action: super::collaborations::CollaborationAction,
    },
    /// Manage first-class Workspace bots, internal bot sessions, and bot approvals.
    Bot {
        #[command(subcommand)]
        action: super::bots::BotAction,
    },
}
#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ServeArguments {
    /// JSONC with listen, root, and signIn settings.
    #[arg(long)]
    pub config: PathBuf,
}

pub(crate) const DEFAULT_CENTRAL_TARGET_FILE: &str = "central-target.json";
pub(crate) const FALLBACK_CENTRAL_TARGET_FILE: &str = "prod-central-target.json";

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct FleetTargetArguments {
    /// Existing JSON target used by the Node owner CLI's Fleet commands.
    /// Defaults to <router-root>/central-target.json or <router-root>/prod-central-target.json.
    #[arg(long, value_name = "FILE")]
    pub target: Option<PathBuf>,
    /// Router state directory used to find a default saved target when --target is omitted.
    #[arg(long, value_name = "PATH")]
    pub router_root: Option<PathBuf>,
}

impl FleetTargetArguments {
    pub(super) fn resolve_target(&self) -> Result<PathBuf, super::CentralCommandError> {
        if let Some(target) = &self.target {
            return Ok(target.clone());
        }
        let router_root = crate::router_root_or_default(self.router_root.clone())
            .map_err(|error| super::CentralCommandError::TargetResolution(error.to_string()))?;
        resolve_default_target_in_root(&router_root)
    }
}

pub(super) fn resolve_default_target_in_root(
    router_root: &Path,
) -> Result<PathBuf, super::CentralCommandError> {
    let preferred = router_root.join(DEFAULT_CENTRAL_TARGET_FILE);
    if preferred.is_file() {
        return Ok(preferred);
    }
    let fallback = router_root.join(FALLBACK_CENTRAL_TARGET_FILE);
    if fallback.is_file() {
        return Ok(fallback);
    }
    Err(super::CentralCommandError::MissingDefaultTarget {
        preferred,
        fallback,
    })
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct LoginArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// Print the sign-in address without automatically opening a browser.
    #[arg(long)]
    pub no_browser: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkspacesListArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// Print one JSON document listing the organization's workspaces.
    #[arg(long, conflicts_with = "watch")]
    pub json: bool,
    /// Stay open and refresh the list on Return until Ctrl-D.
    #[arg(long)]
    pub watch: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceCommand {
    Create(WorkspaceCreateArguments),
    Membership(WorkspaceMembershipCommand),
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceCreateArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// Trimmed workspace name (1 to 256 UTF-8 bytes).
    #[arg(long, value_name = "NAME", value_parser = parse_workspace_name)]
    pub name: WorkspaceCreateName,
    /// Optional workspace description (up to 2048 UTF-8 bytes).
    #[arg(long, value_name = "DESC", value_parser = parse_workspace_description, default_value = "")]
    pub description: WorkspaceCreateDescription,
    /// Print one JSON result document.
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand)]
enum WorkspaceAction {
    /// Create an organization workspace through Sign-in.
    Create(WorkspaceCreateArguments),
    /// Add a person to the workspace (Workspace Manager, recent second factor).
    AddMember(MemberRoleArguments),
    /// Change a member's workspace role (Workspace Manager, recent second factor).
    UpdateMemberRole(MemberRoleArguments),
    /// Remove a member from the workspace (Workspace Manager, recent second factor).
    RemoveMember(MemberArguments),
    /// Leave the workspace.
    Leave(WorkspaceWriteArguments),
    /// Join the workspace as its manager (Org Owner, recent second factor).
    JoinAsOwner(WorkspaceWriteArguments),
    /// List the workspace's members (active members only).
    Members(MembersArguments),
}

impl WorkspaceAction {
    fn into_command(self) -> WorkspaceCommand {
        let membership = WorkspaceCommand::Membership;
        match self {
            Self::Create(arguments) => WorkspaceCommand::Create(arguments),
            Self::AddMember(arguments) => {
                membership(WorkspaceMembershipCommand::AddMember(arguments))
            }
            Self::UpdateMemberRole(arguments) => {
                membership(WorkspaceMembershipCommand::UpdateMemberRole(arguments))
            }
            Self::RemoveMember(arguments) => {
                membership(WorkspaceMembershipCommand::RemoveMember(arguments))
            }
            Self::Leave(arguments) => membership(WorkspaceMembershipCommand::Leave(arguments)),
            Self::JoinAsOwner(arguments) => {
                membership(WorkspaceMembershipCommand::JoinAsOwner(arguments))
            }
            Self::Members(arguments) => membership(WorkspaceMembershipCommand::Members(arguments)),
        }
    }
}

fn parse_workspace_name(value: &str) -> Result<WorkspaceCreateName, String> {
    WorkspaceCreateName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_workspace_description(value: &str) -> Result<WorkspaceCreateDescription, String> {
    WorkspaceCreateDescription::try_from(value.to_owned()).map_err(|error| error.to_string())
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MachinesListArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// Which machines to list: active, revoked or all.
    #[arg(long, value_name = "STATE", value_parser = parse_machine_state, default_value = "all")]
    pub state: OrganizationMachineStateFilter,
    /// Print one JSON document listing the machines.
    #[arg(long)]
    pub json: bool,
}

/// One machine's allowance for one workspace, moved to `state`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MachineAllowanceArguments {
    pub target: MachineWorkspaceArguments,
    pub state: MachineAllowanceState,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MachineWorkspaceArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// The enrolled machine.
    #[arg(long, value_name = "MACHINE_ID", value_parser = parse_machine_id)]
    pub machine_id: MachineId,
    /// The organization workspace.
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    /// Print one JSON result document.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MachineRemoveArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(value_parser = parse_enrollment_id)]
    pub enrollment_id: central_person_link_client::machines::EnrollmentId,
    /// Reuse the original audit key after an unknown outcome.
    #[arg(long, value_name = "UUIDV7")]
    pub operation_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

fn parse_enrollment_id(
    value: &str,
) -> Result<central_person_link_client::machines::EnrollmentId, String> {
    value
        .to_owned()
        .try_into()
        .map_err(|_| "use a UUIDv7 enrollment ID".to_owned())
}

#[derive(Subcommand)]
enum MachineAction {
    /// End the enrollment and withdraw all its workspace allowances.
    Remove(MachineRemoveArguments),
    /// Allow the machine to use the workspace.
    AllowWorkspace(MachineWorkspaceArguments),
    /// Take the workspace away from the machine.
    RevokeWorkspace(MachineWorkspaceArguments),
}

impl MachineAction {
    fn into_command(self) -> CentralCommand {
        match self {
            Self::Remove(args) => CentralCommand::MachineRemove(args),
            Self::AllowWorkspace(target) => CentralCommand::Machine(MachineAllowanceArguments {
                target,
                state: MachineAllowanceState::Active,
            }),
            Self::RevokeWorkspace(target) => CentralCommand::Machine(MachineAllowanceArguments {
                target,
                state: MachineAllowanceState::Withdrawn,
            }),
        }
    }
}

fn parse_machine_state(value: &str) -> Result<OrganizationMachineStateFilter, String> {
    match value {
        "active" => Ok(OrganizationMachineStateFilter::Active),
        "revoked" => Ok(OrganizationMachineStateFilter::Revoked),
        "all" => Ok(OrganizationMachineStateFilter::All),
        _ => Err("use active, revoked or all".to_owned()),
    }
}

fn parse_machine_id(value: &str) -> Result<MachineId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 machine ID".to_owned())
}

pub(super) fn parse_workspace_id(value: &str) -> Result<WorkspaceId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 workspace ID".to_owned())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ApprovalCommand {
    List {
        output: ApprovalOutput,
        filter: ApprovalListFilter,
        session_id: Option<CentralSessionId>,
    },
    Read {
        output: ApprovalOutput,
        request_id: ApprovalRequestId,
    },
    Decide(ApprovalDecisionArguments),
    OwnerDecision {
        output: ApprovalOutput,
        request: OwnerDecisionRequest,
    },
}

impl ApprovalCommand {
    pub(super) fn fleet(&self) -> &FleetTargetArguments {
        let output = match self {
            Self::List { output, .. }
            | Self::Read { output, .. }
            | Self::OwnerDecision { output, .. } => output,
            Self::Decide(arguments) => &arguments.output,
        };
        &output.fleet
    }
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ApprovalOutput {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// Print one JSON result document.
    #[arg(long)]
    pub json: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ApprovalDecisionArguments {
    pub output: ApprovalOutput,
    pub request_id: ApprovalRequestId,
    pub operation_id: Option<RequestId>,
    pub choice: ApprovalAnswerChoice,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ApprovalAnswerChoice {
    Option(OfferedOptionId),
    QuestionJson { raw: String, answer: QuestionAnswer },
    DeclineQuestion,
}

impl ApprovalDecisionArguments {
    pub(super) fn answer(&self) -> Answer {
        match &self.choice {
            ApprovalAnswerChoice::Option(option_id) => Answer::Approval {
                option_id: option_id.clone(),
            },
            ApprovalAnswerChoice::QuestionJson { answer, .. } => Answer::Question {
                answer: answer.clone(),
            },
            ApprovalAnswerChoice::DeclineQuestion => Answer::Question {
                answer: QuestionAnswer::declined(),
            },
        }
    }
}

#[derive(Subcommand)]
enum ApprovalAction {
    /// List requests waiting for an answer.
    List {
        #[command(flatten)]
        output: ApprovalOutput,
        /// Include ended requests still visible in Central.
        #[arg(long)]
        all: bool,
        /// List only requests raised by this provider session.
        #[arg(long = "session-id", value_name = "SESSION_ID")]
        session_id: Option<CentralSessionId>,
    },
    /// Read the offer and status of one request.
    Read {
        #[command(flatten)]
        output: ApprovalOutput,
        request_id: ApprovalRequestId,
    },
    /// Read a Session's proposed owner decision.
    ReadOwnerDecision {
        #[command(flatten)]
        output: ApprovalOutput,
        entry_id: WorkLogEntryId,
    },
    /// Approve the immutable proposal and record its owner decision.
    RecordOwnerDecision {
        #[command(flatten)]
        output: ApprovalOutput,
        entry_id: WorkLogEntryId,
    },
    /// Choose an approval option, answer a form, or decline a question.
    #[command(group(clap::ArgGroup::new("answer").required(true).multiple(false).args(["option_id","question_json","decline_question"])))]
    Decide {
        #[command(flatten)]
        output: ApprovalOutput,
        request_id: ApprovalRequestId,
        /// Select one of the provider approval's offered option IDs.
        #[arg(long = "option", value_parser = parse_option, value_name = "OPTION_ID")]
        option_id: Option<OfferedOptionId>,
        /// A typed question answer, including the field IDs shown by read.
        #[arg(long, value_name = "JSON")]
        question_json: Option<String>,
        #[arg(long)]
        decline_question: bool,
        /// Reuse this operation ID to recover a decide whose outcome is unknown.
        #[arg(long = "operation", value_name = "OPERATION_ID")]
        operation_id: Option<RequestId>,
    },
}

impl ApprovalAction {
    fn into_command(self) -> Result<ApprovalCommand, super::CentralCommandError> {
        Ok(match self {
            Self::List {
                output,
                all,
                session_id,
            } => ApprovalCommand::List {
                output,
                filter: if all {
                    ApprovalListFilter::All
                } else {
                    ApprovalListFilter::Waiting
                },
                session_id,
            },
            Self::Read { output, request_id } => ApprovalCommand::Read { output, request_id },
            Self::ReadOwnerDecision { output, entry_id } => ApprovalCommand::OwnerDecision {
                output,
                request: OwnerDecisionRequest::Read { entry_id },
            },
            Self::RecordOwnerDecision { output, entry_id } => ApprovalCommand::OwnerDecision {
                output,
                request: OwnerDecisionRequest::Record { entry_id },
            },
            Self::Decide {
                output,
                request_id,
                option_id,
                question_json,
                decline_question,
                operation_id,
            } => ApprovalCommand::Decide(ApprovalDecisionArguments {
                output,
                request_id,
                operation_id,
                choice: match (option_id, question_json, decline_question) {
                    (Some(id), None, false) => ApprovalAnswerChoice::Option(id),
                    (None, Some(raw), false) => {
                        let answer: QuestionAnswer = serde_json::from_str(&raw).map_err(|_| {
                            super::CentralCommandError::Arguments(
                                "Invalid --question-json answer".into(),
                            )
                        })?;
                        answer.check_new_size().map_err(|error| {
                            super::CentralCommandError::Arguments(error.to_string())
                        })?;
                        ApprovalAnswerChoice::QuestionJson { raw, answer }
                    }
                    (None, None, true) => ApprovalAnswerChoice::DeclineQuestion,
                    _ => {
                        return Err(super::CentralCommandError::Arguments(
                            "Choose exactly one answer".into(),
                        ));
                    }
                },
            }),
        })
    }
}

fn parse_option(value: &str) -> Result<OfferedOptionId, String> {
    let ordinal: u8 = value
        .parse()
        .map_err(|_| "use a numeric approval option ID".to_owned())?;
    OfferedOptionId::new(ordinal).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "arguments_test.rs"]
mod tests;
