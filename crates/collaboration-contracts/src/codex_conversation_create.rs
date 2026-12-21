//! In-process entry to the Codex managed-create lifecycle.

use crate::AuthenticatedSessionCreator;
use collaboration_protocol::{
    AdapterOperationFailure, ConversationCreateOutcome, ConversationCreateRequest,
    ConversationOperationFailure, SessionRef, WorkspaceId,
};
use std::{future::Future, pin::Pin, time::Duration};

pub struct CodexConversationCreate {
    pub request: ConversationCreateRequest,
    /// The ACP session/new parameters assembled by the collaboration application ingress.
    pub session_new: serde_json::Value,
    pub authority: Option<(AuthenticatedSessionCreator, Option<WorkspaceId>)>,
    pub timeout: Duration,
}

#[derive(Debug)]
pub enum CodexConversationCreateError {
    Adapter {
        failure: Box<AdapterOperationFailure>,
        target: Option<SessionRef>,
    },
    Admission(Box<ConversationOperationFailure>),
}

pub type CodexConversationCreateFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<ConversationCreateOutcome, CodexConversationCreateError>>
            + Send
            + 'a,
    >,
>;

pub trait CodexConversationCreatePort: Send + Sync {
    fn create(&self, create: CodexConversationCreate) -> CodexConversationCreateFuture<'_>;
}
