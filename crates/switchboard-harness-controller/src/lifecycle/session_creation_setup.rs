use super::{
    Arc, CreateAttempt, CreatePreparation, CreateProgress, CreatedSessionFacts, CreatedSetupFact,
    HarnessSessionId, OwnerAddress, OwnerCompletionPort, OwnerCreateFailure, OwnerCreateReport,
    OwnerEvent, OwnerTaskError, ProviderSettingsCatalog, ProvisionalCreate, RemoteEffect, Uuid,
    save,
};

impl ProvisionalCreate {
    pub(super) fn configure(
        &mut self,
        address: OwnerAddress,
        operation: Uuid,
        session: HarnessSessionId,
        completions: &OwnerCompletionPort,
    ) -> Result<(), OwnerTaskError> {
        let prepared = self.prepared.clone();
        let completion = completions.reserve(address)?.map_if(move |fact| {
            let (report, settings_failure) = match fact {
                CreatedSetupFact::Configured { attempt, report } if attempt.0 == operation => {
                    (report, None)
                }
                CreatedSetupFact::RemainsCreated {
                    attempt,
                    report,
                    failure,
                } if attempt.0 == operation => (report, Some(failure)),
                CreatedSetupFact::ClosedAfterInvalidSetting { attempt, failure }
                    if attempt.0 == operation =>
                {
                    save(
                        &prepared,
                        Some(Err(OwnerCreateFailure::ClosedAfterInvalidSetting(failure))),
                    );
                    return Some(OwnerEvent::Create(CreateProgress::Failed {
                        operation,
                        remote: RemoteEffect::Applied,
                    }));
                }
                _ => return None,
            };
            let facts = Box::new(CreatedSessionFacts {
                capabilities: report.setup.capabilities,
                settings: report.setup.settings,
                catalogue: Arc::new(ProviderSettingsCatalog::from_record(report.catalogue)),
                router_auto_requested: report.router_auto_requested,
                mode_reason: report.permission_mode.reason,
                keep_fast_off: report.keep_fast_off,
                failed_setting: report.failed_setting,
            });
            save(
                &prepared,
                Some(Ok(CreatePreparation::Configured(Box::new(
                    OwnerCreateReport {
                        session,
                        effective_settings: report.effective_settings,
                        permission_mode: report.permission_mode,
                        settings_failure,
                    },
                )))),
            );
            Some(OwnerEvent::Create(CreateProgress::Configured {
                operation,
                facts,
            }))
        });
        let stop = self.stop.child_token();
        self.configuring = Some(stop.clone());
        self.adopted
            .as_ref()
            .ok_or(OwnerTaskError::ExecutorStopped)?
            .configure_created(
                CreateAttempt(operation),
                completion,
                Box::pin(stop.cancelled_owned()),
            )
            .map_err(|_| OwnerTaskError::ExecutorStopped)
    }
}
