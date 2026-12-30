use super::{
    Arc, ConversationBindingIdentity, LiveOperation, OperationId, ProviderBindingIdentity,
    ProviderOperationRecord, SessionRef, SupervisorInner,
};
impl SupervisorInner {
    pub(crate) fn refresh_durable_operation(&self, row: &ProviderOperationRecord) {
        if let ConversationBindingIdentity::ExternalProvider { binding } = &row.binding {
            self.uncertainty
                .slot(&binding.endpoint)
                .refresh_durable_row(row, None);
        }
    }

    /// The binding's uncertainty cell, seeded on first use from its durable
    /// Unknown rows (design note §14.1).
    pub(super) async fn binding_uncertainty(
        &self,
        binding: &ProviderBindingIdentity,
    ) -> Result<Arc<crate::binding_dispatch_permit::BindingUncertainty>, ()> {
        use crate::binding_dispatch_permit::{BindingOutcomes, UnknownRecovery};
        let cell = self.uncertainty.slot(&binding.endpoint);
        if cell.outcomes.get().is_none() {
            let mut store = self.store.lock().await;
            if cell.outcomes.get().is_none() {
                let rows = store
                    .stored_uncertain_operations(binding)
                    .await
                    .map_err(|_| ())?;
                let mut unknown = BindingOutcomes::default();
                for row in rows {
                    use crate::session_close_evidence::{
                        RestoreCloseEvidence, RestoreUncertainty, classify_restore_uncertainty,
                    };
                    let recovery = if row.unreadable {
                        UnknownRecovery::Blocks
                    } else {
                        match classify_restore_uncertainty(
                        &row,
                        RestoreCloseEvidence::ReopenedStore,
                    ) {
                        RestoreUncertainty::EarlierRestoreRetired => {
                            UnknownRecovery::RetiredRestore
                        }
                        RestoreUncertainty::EarlierCloseIncomplete => UnknownRecovery::RetiredClose,
                        RestoreUncertainty::BlocksRestore if row.kind == collaboration_protocol::ProviderOperationKind::ConversationReopen => UnknownRecovery::SavedChange,
                        RestoreUncertainty::BlocksRestore => UnknownRecovery::Blocks,
                    }
                    };
                    unknown.record_scoped_unknown(
                        row.operation,
                        row.kind,
                        row.target,
                        row.antigravity_account_id,
                        recovery,
                    );
                }
                let _ = cell.outcomes.set(std::sync::Mutex::new(unknown));
            }
        }
        Ok(cell)
    }

    /// The binding's identity, for its uncertainty cell's seed.
    fn binding_identity(
        &self,
        endpoint: &collaboration_protocol::EndpointRef,
    ) -> Option<ProviderBindingIdentity> {
        self.endpoints
            .get(endpoint)
            .map(|binding| binding.identity.clone())
    }

    /// Record the unknown outcome before releasing row custody. Later
    /// admissions need to see either the live writer or the uncertainty.
    pub(crate) async fn record_became_unknown(
        &self,
        operation_id: &OperationId,
        live: &LiveOperation,
        target: Option<SessionRef>,
    ) {
        // Without a kind it blocks, as any work on a session does.
        let kind = live
            .kind()
            .unwrap_or(collaboration_protocol::ProviderOperationKind::ConversationPrompt);
        if !kind.unknown_outcome_blocks() {
            live.uncertainty_recorded();
            return;
        }
        let Some(identity) = live
            .binding()
            .and_then(|endpoint| self.binding_identity(endpoint))
        else {
            return;
        };
        let Ok(cell) = self.binding_uncertainty(&identity).await else {
            return;
        };
        let Some(record) = cell.outcomes.get() else {
            return;
        };
        crate::binding_dispatch_permit::lock(record).record_scoped_unknown(
            operation_id.clone(),
            kind,
            target.or_else(|| live.target()),
            live.account,
            crate::binding_dispatch_permit::UnknownRecovery::Blocks,
        );
        live.uncertainty_recorded();
    }
}
