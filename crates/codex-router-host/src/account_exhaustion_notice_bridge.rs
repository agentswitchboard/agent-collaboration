#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    ExternalProviderSupervisor, ProviderSessionAccountPinStore,
    claude_peer_notice_delivery::ClaudePeerTerminals,
    codex_app_server_notice_delivery::CodexAppServerNoticeAdapter,
};
use collaboration_service::collaboration_application::message_operations::MessageCallerAdmission;
use sha2::{Digest, Sha512};
use std::sync::{Arc, Weak};
use switchboard_account_contracts::{AccountRouterHookEvent as Event, AdapterPortError as Error};
use switchboard_account_controller::{
    DelegateParent, ExhaustionRoutes, LocalDelivery, RenderedExhaustionNotice,
};
use switchboard_coordination_ports::message_tools::{
    DirectMessageWrite, MessageUnitPort, PostText, SessionRef,
};
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
use switchboard_session_store::StoredDelegateParent;
use workspace_ids::RequestId;

fn notice_request_id(
    sender: &SessionRef,
    parent: &SessionRef,
    notice: &RenderedExhaustionNotice,
) -> Result<RequestId, Error> {
    let mut hash = Sha512::new();
    hash.update(b"switchboard.exhaustion.notice.v1");
    hash.update(notice.episode_id.as_uuid().as_bytes());
    for address in [sender, parent] {
        hash.update(address.machine_id.as_str().as_bytes());
        let session = address.session_id.as_str().as_bytes();
        hash.update(
            u64::try_from(session.len())
                .map_err(|_| Error::Unavailable)?
                .to_be_bytes(),
        );
        hash.update(session);
    }
    let stamp = u64::try_from(notice.observed_at_ms).map_err(|_| Error::Unavailable)?;
    let mut bytes = [0; 10];
    bytes.copy_from_slice(
        hash.finalize()
            .first_chunk::<10>()
            .ok_or(Error::Unavailable)?,
    );
    uuid::Builder::from_unix_timestamp_millis(stamp, &bytes)
        .into_uuid()
        .to_string()
        .parse()
        .map_err(|_| Error::Unavailable)
}

pub struct MessageUnitExhaustionDelivery {
    admission: Weak<dyn MessageCallerAdmission>,
    messages: Arc<dyn MessageUnitPort>,
}
impl MessageUnitExhaustionDelivery {
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        messages: Arc<dyn MessageUnitPort>,
    ) -> Self {
        Self {
            admission: Arc::downgrade(&admission),
            messages,
        }
    }
    pub async fn deliver(
        &self,
        sender: &SessionRef,
        parent: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        let caller = self
            .admission
            .upgrade().ok_or_else(|| {
                tracing::warn!(harness=?notice.scope.harness, machine=notice.scope.machine_id.as_str(), "Cannot deliver account notice after message admission stopped");
                Error::Unavailable
            })?
            .admit(Some(sender.session_id.clone()))
            .await
            .map_err(|_| Error::Unavailable)?;
        if caller.address() != sender || sender == parent {
            return Err(Error::Unavailable);
        }
        let request_id = notice_request_id(sender, parent, notice)?;
        let write = DirectMessageWrite {
            request_id,
            to: parent.clone(),
            body: PostText::try_from(notice.summary_text.clone())
                .map_err(|_| Error::Unavailable)?,
        };
        self.messages
            .submit(&caller, write)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok(())
    }
}

pub struct AccountExhaustionNoticeBridge {
    pub(crate) pins: ProviderSessionAccountPinStore,
    pub(crate) supervisor: Option<Weak<ExternalProviderSupervisor>>,
    pub(crate) codex: CodexAppServerNoticeAdapter,
    pub(crate) claude: ClaudePeerTerminals,
    pub(crate) messages: Option<MessageUnitExhaustionDelivery>,
    pub(crate) credentials: crate::external_provider_supervisor::NoticeCredentials,
}
impl ProviderSessionAccountPinStore {
    pub async fn delegate_parent<F>(
        &self,
        session: &SessionRef,
        resolve: impl FnOnce(workspace_ids::CentralSessionId) -> F,
    ) -> Result<DelegateParent, Error>
    where
        F: Future<Output = Result<SessionRef, Error>> + Send,
    {
        let target = self.target(session).await?;
        let creator = self
            .store
            .lock()
            .await
            .delegate_parent(&target)
            .await
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::Unavailable)?;
        let parent = match creator {
            StoredDelegateParent::Human { .. } => return Ok(DelegateParent::Human),
            StoredDelegateParent::RemoteCentralSession(id) => resolve(id).await?,
            StoredDelegateParent::LocalSession(parent) => SessionRef {
                machine_id: self.machine.clone(),
                session_id: String::from(parent.session_id)
                    .parse()
                    .map_err(|_| Error::Unavailable)?,
            },
        };
        if parent == *session
            || (parent.machine_id == self.machine
                && parent.session_id.as_str() == String::from(target.session_id))
        {
            tracing::warn!("refused self-directed exhaustion notice");
            return Err(Error::Unavailable);
        }
        Ok(DelegateParent::Session(parent))
    }
}

impl ExhaustionRoutes for AccountExhaustionNoticeBridge {
    async fn parent_of(&self, delegate: &SessionRef) -> Result<DelegateParent, Error> {
        self.pins
            .delegate_parent(delegate, |central| async move {
                let store = self.credentials.get().ok_or(Error::Unavailable)?;
                let row = store
                    .lock()
                    .await
                    .lookup_session_credential_by_central_id(&central)
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::Unavailable)?;
                Ok(SessionRef {
                    machine_id: row.machine_id,
                    session_id: row.agent_session_id,
                })
            })
            .await
    }
    async fn local(&self, parent: &SessionRef, notice: &RenderedExhaustionNotice) -> LocalDelivery {
        if let Some(supervisor) = self.supervisor.as_ref().and_then(Weak::upgrade) {
            let target = self
                .pins
                .store
                .lock()
                .await
                .session_target(&parent.session_id)
                .await;
            match target {
                Err(_) => return LocalDelivery::Failed,
                Ok(Some(target)) => match supervisor
                    .write_exhaustion_notice(&target, notice.summary_text.clone())
                    .await
                {
                    Answer::Received => return LocalDelivery::Delivered,
                    Answer::Failed | Answer::Kept | Answer::NotKnown => {
                        return LocalDelivery::Failed;
                    }
                    Answer::NotHere => {}
                },
                Ok(None) => {}
            }
        }
        match self
            .codex
            .approval(parent, notice.summary_text.clone())
            .await
        {
            Answer::Received => LocalDelivery::Delivered,
            Answer::Failed | Answer::Kept | Answer::NotKnown => LocalDelivery::Failed,
            Answer::NotHere => match self
                .claude
                .write_exhaustion_notice(parent, &notice.summary_text)
                .await
            {
                Answer::Received => LocalDelivery::Delivered,
                Answer::Failed | Answer::Kept | Answer::NotKnown => LocalDelivery::Failed,
                Answer::NotHere => LocalDelivery::NotHere,
            },
        }
    }
    async fn remote(
        &self,
        sender: &SessionRef,
        parent: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        self.messages
            .as_ref()
            .ok_or(Error::Unavailable)?
            .deliver(sender, parent, notice)
            .await
    }
    fn human(&self, _: &SessionRef, notice: &RenderedExhaustionNotice) {
        tracing::warn!(episode=?notice.episode_id,reset=?notice.earliest_reset_at_ms,left=?notice.time_until_earliest_reset_ms,"human session has no available account");
    }
    fn observe(&self, event: &Event) {
        match event {
            Event::AccountNeedsSignIn { .. } | Event::AccountSignedIn { .. } => {}
            Event::AccountFailoverTriggered {
                harness,
                from_profile_id,
                to_profile_id,
                reason,
                load_snapshot,
                ..
            } => tracing::info!(
                ?harness,
                ?from_profile_id,
                ?to_profile_id,
                ?reason,
                ?load_snapshot,
                failover_headroom_available = true,
                "account failover"
            ),
            Event::SessionPinnedAccountExhausted {
                harness,
                profile_id,
                reason,
                load_snapshot,
                failover_headroom_available,
                time_until_reset_ms,
                ..
            } => tracing::warn!(
                ?harness,
                ?profile_id,
                ?reason,
                ?load_snapshot,
                ?failover_headroom_available,
                ?time_until_reset_ms,
                "pinned account exhausted"
            ),
            Event::PoolRecovered {
                episode_id,
                healthy_count,
                ..
            } => tracing::info!(?episode_id, ?healthy_count, "account pool recovered"),
            Event::AllAccountsExhausted {
                episode_id,
                scope,
                time_until_earliest_reset_ms,
                affected_sessions,
                ..
            } => tracing::warn!(
                ?episode_id,
                ?scope,
                ?time_until_earliest_reset_ms,
                affected_sessions = affected_sessions.len(),
                "account pool exhausted"
            ),
        }
    }
}

#[cfg(test)]
#[path = "account_exhaustion_notice_bridge_test.rs"]
mod tests;
