//! The one port every Central-backed tool submits through, and the vocabulary it answers in:
//! the payload a tool hands to Central, what the link reports back, where the caller's own
//! writes stand, and why the Router refused before Central decided anything.
//!
//! A leaf of the contracts: it names Central's wire and workspace types and nothing of the
//! collaboration application, so a crate that implements or drives the port need not depend
//! on the tool contracts.
mod admission_refusal;
mod link_refusal;
mod link_tool_arguments;
mod outgoing_write_status;
mod removed_field;
mod tool_port;

pub use admission_refusal::{MessageCallerRefusal, MessageFrontRefusal};
pub use link_refusal::{InvalidRequestReason, LinkRefusal};
pub use link_tool_arguments::{LinkToolArguments, removed_input_by_name};
pub use outgoing_write_status::{
    MessageWriteRefusal, PendingPostState, PendingThreadPost, RequestEndReason, RequestStatus,
};
pub use removed_field::RemovedField;
pub use tool_port::{
    CentralPendingPostsFuture, CentralStatusFuture, CentralSubmission, CentralToolFuture,
    CentralToolPayload, CentralToolPort,
};

// The Central vocabulary a tool names when it builds a payload or reads an answer.
pub use central_link_protocol::{ReplyPayload, RequestScope};
pub use workspace_ids::{AdmittedLocalSession, RequestId};
pub use workspace_model::{
    ActorRef, ActorView, Addressee, Area, AreaState, AssignmentState, BacklogStatus, ChangeEvent,
    ChangePosition, DeliverableRole, DeliverableStatus, Description, ExternalLink, Identity,
    InboxEntry, ItemRef, ItemView, ListCursor, ListQuery, MemberRole, MembershipState,
    NotificationSetting, Post, Project, ProjectRole, ReadScope, Reference, RefusalReason,
    RequiredDescription, ResourceName, Thread, ThreadReaderView, ThreadState, Timestamp,
    WorkLogCategory, WorkLogEntry, WorkLogStanding, WorkStatus, Workspace, WorkspaceAnswer,
    WorkspaceOperation, WorkspaceReply, WorkspaceRequest, WorkspaceResult, WorkspaceState,
    central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRefusal, CentralMailRequest,
        CentralMailResult, NoticeCadence, SendMessageRequest, TimingRequirement,
    },
};
