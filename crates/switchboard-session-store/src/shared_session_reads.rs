//! Each read holds the shared store lock for just that operation.
use super::SharedSessionStore;
use collaboration_protocol::{EndpointRef, SessionRef};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState, ProviderSessionRecord,
    SessionDesiredState, SessionStoreReadPort, StoreFuture,
};
use workspace_ids::{CentralSessionId, SessionId};

impl SessionStoreReadPort for SharedSessionStore {
    fn list_sessions_with_unreadable_count<'call>(
        &'call self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, (Vec<ProviderSessionRecord>, u32)> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .list_sessions_with_unreadable_count(endpoint)
                .await
                .map_err(Into::into)
        })
    }
    fn archived_session<'a>(
        &'a self,
        id: &'a SessionId,
    ) -> StoreFuture<'a, Option<switchboard_session_store_contracts::ArchivedSession>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .archived_session(id)
                .await
                .map_err(Into::into)
        })
    }

    fn session_desired_state_by_id<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionDesiredState>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .session_desired_state_by_id(session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn session_record<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderSessionRecord>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .session_record(target)
                .await
                .map_err(Into::into)
        })
    }

    fn list_sessions<'call>(
        &'call self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, Vec<ProviderSessionRecord>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .list_sessions(endpoint)
                .await
                .map_err(Into::into)
        })
    }

    fn managed_session_read_denied<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, bool> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .managed_session_read_denied(target)
                .await
                .map_err(Into::into)
        })
    }

    fn provider_registration_state<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .provider_registration_state(target)
                .await
                .map_err(Into::into)
        })
    }

    fn lookup_registered_scope<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment, CentralSessionId)>>
    {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .lookup_registered_scope(session_id)
                .await
                .map_err(Into::into)
        })
    }
}
