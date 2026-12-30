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
use workspace_ids::RequestId;

fn notice_request_id(
    sender: &SessionRef,
    parent: &SessionRef,
    notice: &RenderedExhaustionNotice,
) -> Result<RequestId, Error> {
    let mut hash = Sha512::new();
    hash.update(b"switchboard.exhaustion.notice.v1");
    match notice.id {
        switchboard_account_controller::ExhaustionNoticeId::Pool(id) => {
            hash.update(id.as_uuid().as_bytes())
        }
        switchboard_account_controller::ExhaustionNoticeId::Pinned(id) => {
            hash.update(b"pinned");
            hash.update(id.as_uuid().as_bytes());
        }
    }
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
            .submit_silent(caller.address(), write)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok(())
    }
}

pub struct AccountExhaustionNoticeBridge {
    pub(crate) pins: ProviderSessionAccountPinStore,
    pub(crate) accounts: Weak<crate::HarnessAccountsRuntime>,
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
        use crate::delegate_parent_resolution::{ResolvedDelegateParent, resolve_delegate_parent};
        match resolve_delegate_parent(
            &self.store,
            &self.service_id,
            &self.machine,
            session,
            resolve,
        )
        .await
        .map_err(|_| Error::Unavailable)?
        {
            ResolvedDelegateParent::Human => Ok(DelegateParent::Human),
            ResolvedDelegateParent::Session(parent) => Ok(DelegateParent::Session(parent)),
            ResolvedDelegateParent::SelfParent => Ok(DelegateParent::Session(session.clone())),
            ResolvedDelegateParent::None => Err(Error::Unavailable),
        }
    }
}

impl ExhaustionRoutes for AccountExhaustionNoticeBridge {
    async fn parent_of(&self, delegate: &SessionRef) -> Result<DelegateParent, Error> {
        self.pins
            .delegate_parent(delegate, |central| async move {
                crate::delegate_parent_resolution::resolve_remote_parent_from_credentials(
                    &self.credentials,
                    &central,
                )
                .await
                .map_err(|_| Error::Unavailable)
            })
            .await
    }
    async fn local(&self, parent: &SessionRef, notice: &RenderedExhaustionNotice) -> LocalDelivery {
        use switchboard_account_contracts::SessionPinStorePort;
        match self.pins.pinned_profile(parent).await {
            Ok(Some(id)) => {
                let Some(runtime) = self.accounts.upgrade() else {
                    return LocalDelivery::Failed;
                };
                match runtime.controller().notice_credit_block(id).await {
                    Ok(None) => {}
                    Ok(Some(reason)) => {
                        tracing::warn!(?reason,reset=?notice.earliest_reset_at_ms,left=?notice.time_until_earliest_reset_ms,"suppressed direct account notice to avoid a paid turn");
                        return LocalDelivery::NotHere;
                    }
                    Err(_) => return LocalDelivery::Failed,
                }
            }
            Ok(None) => {}
            Err(_) => return LocalDelivery::Failed,
        }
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
        tracing::warn!(notice_id=?notice.id,reset=?notice.earliest_reset_at_ms,left=?notice.time_until_earliest_reset_ms,"human session has no available account");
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
