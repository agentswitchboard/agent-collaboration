//! Adapt the current native child and the run's approval binding at their points of use.
pub use crate::approvals::reply_slots::SessionBindingLookup;
use crate::{
    AppServerLiveness, CodexApprovalHarness, CodexScope, CodexServer, CodexServerLookup,
    CodexServerRequest, CodexServerUnavailable, EmptyClaim, LookupFuture,
};
#[cfg(unix)]
use crate::{ConnectionInputs, LegacyTurnOwner, SessionMcpServer, UnixConnector};
#[cfg(unix)]
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc};
use switchboard_approval_ports::ApprovalCustodyPort;
use switchboard_harness_contracts::OwnerAddress;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub struct NativeChild {
    pub epoch: Uuid,
    pub socket_path: PathBuf,
    pub retirement: CancellationToken,
}

struct ChildLiveness(CancellationToken);
impl AppServerLiveness for ChildLiveness {
    fn is_alive(&self) -> bool {
        !self.0.is_cancelled()
    }
}

pub struct GateLookup<F>(pub F);
impl<F> CodexServerLookup for GateLookup<F>
where
    F: Fn() -> Option<NativeChild> + Send + Sync,
{
    fn server_for(&self, request: CodexServerRequest) -> LookupFuture<'_> {
        Box::pin(async move {
            let child = (self.0)().ok_or(CodexServerUnavailable)?;
            let claim = match request {
                CodexServerRequest::Existing(_) => None,
                CodexServerRequest::New { .. } | CodexServerRequest::Fork { .. } => {
                    Some(Box::new(EmptyClaim) as Box<dyn crate::CreationClaim>)
                }
            };
            Ok(CodexServer {
                epoch: child.epoch,
                socket_path: child.socket_path,
                liveness: Arc::new(ChildLiveness(child.retirement)),
                claim,
            })
        })
    }
}

pub fn prepare_prompt(
    input: session_event_model::ProviderTurnInput,
) -> Option<session_event_model::PreparedPrompt> {
    use session_event_model::{PreparedPrompt, PromptContent, ProviderTurnInput};
    let ProviderTurnInput::Prompt(prompt) = input else {
        return None;
    };
    if prompt.content.is_empty()
        || !prompt.selected.is_empty()
        || !prompt.content.iter().all(|block| {
            matches!(
                block,
                PromptContent::Text { .. } | PromptContent::ResourceLink { .. }
            )
        })
    {
        return None;
    }
    Some(PreparedPrompt::plain(prompt.content))
}

#[cfg(unix)]
pub fn native_inputs(
    lookup: Arc<dyn CodexServerLookup>,
    legacy_turn_owned: LegacyTurnOwner,
    clock: Arc<dyn RuntimeClock>,
    servers: impl Iterator<Item = (String, String)>,
) -> ConnectionInputs {
    let source = clock.clone();
    ConnectionInputs {
        clock,
        lookup,
        workspace: None,
        person: None,
        connector: Arc::new(UnixConnector),
        legacy_turn_owned: Some(legacy_turn_owned),
        mcp_servers: servers
            .map(|(name, url)| SessionMcpServer { name, url })
            .collect(),
        next_id: Arc::new(move || {
            let now = source.utc_now();
            Uuid::new_v7(uuid::Timestamp::from_unix(
                uuid::NoContext,
                now.timestamp().try_into().unwrap_or_default(),
                now.timestamp_subsec_nanos(),
            ))
        }),
    }
}

#[derive(Clone)]
pub struct ApprovalAttachment {
    pub harness: Arc<CodexApprovalHarness>,
    pub custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
}

impl ApprovalAttachment {
    pub fn scope(&self, owner: OwnerAddress, binding: SessionBindingLookup) -> CodexScope {
        CodexScope {
            harness: self.harness.clone(),
            custody: self.custody.clone(),
            owner: owner.incarnation,
            binding,
        }
    }
}
