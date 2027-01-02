//! Offer one authorized operation to its exact binding.
#[cfg(any(test, feature = "test-support"))]
use super::ControllerPanic;
#[cfg(any(
    test,
    feature = "test-support",
    all(debug_assertions, unix, feature = "harness-work-observation")
))]
use super::DispatchResult;
#[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
use super::WorkObservationKind;
use super::{
    ApprovalLeaseMoment, AuthorizedWork, DispatchAuthorization, OwnerAddress, OwnerCompletionPort,
    OwnerEvent, OwnerTaskError, SessionOwnerExecution, SettingOffer, SteerIdlePolicy, SteerOrigin,
    definitely_unsent, reserve_work_reply, settle_refused_offer,
};
impl SessionOwnerExecution {
    pub(super) fn authorize(
        &mut self,
        owner: OwnerAddress,
        authorization: DispatchAuthorization,
        work: AuthorizedWork,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        #[cfg(any(test, feature = "test-support"))]
        let named_steer = matches!(
            &work,
            AuthorizedWork::Steer {
                origin: SteerOrigin::Named,
                ..
            }
        );
        let notice = match &work {
            AuthorizedWork::Prompt(input) | AuthorizedWork::Steer { input, .. } => {
                self.calls.notice(&input.input)
            }
            AuthorizedWork::Cancel(_) | AuthorizedWork::Setting { .. } => None,
        };
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let witness_kind = if notice.is_some() {
            Some(WorkObservationKind::ManagedNotice)
        } else if matches!(&work, AuthorizedWork::Prompt(_)) {
            Some(WorkObservationKind::Prompt)
        } else {
            None
        };
        let setting_operation = match &work {
            AuthorizedWork::Setting { setting, .. } => Some(setting.change.attempt.0),
            _ => None,
        };
        let offered = match work {
            AuthorizedWork::Cancel(_) => return Err(OwnerTaskError::ExecutorStopped),
            AuthorizedWork::Prompt(input) => {
                // The session log decides whether a new turn may start (R48, D41); a refused
                // Prompt never reaches the harness. Steers, settings and stops are not asked.
                if let Some(reason) = self.publisher.recording_wait() {
                    return Ok(Some(OwnerEvent::PromptRecordingBlocked {
                        authorization,
                        reason,
                    }));
                }
                let Some(content) = self.calls.content(&input.input) else {
                    return Ok(Some(definitely_unsent(authorization)));
                };
                let completion = reserve_work_reply(completions, owner)?;
                self.release_observed_approval(input.generation);
                let Ok(approval) =
                    self.install_approval_for(owner, &input, ApprovalLeaseMoment::BeforeOffer)
                else {
                    return Ok(Some(definitely_unsent(authorization)));
                };
                let offered = self.binding.offer_prompt(
                    authorization.clone(),
                    input.turn,
                    content.as_harness_content(),
                    completion,
                );
                if offered.is_ok()
                    && let Some(run) = self.routes.get_mut(&input.generation)
                {
                    run.approval = approval;
                }
                offered
            }
            AuthorizedWork::Steer { input, origin } => {
                let approver = self
                    .routes
                    .get(&input.generation)
                    .and_then(|run| run.approval.as_ref())
                    .filter(|approval| approval.turn == input.turn)
                    .map(|approval| &approval.approver);
                self.calls.capture_steer_target(&input, approver);
                let Some(content) = self.calls.content(&input.input) else {
                    return Ok(Some(definitely_unsent(authorization)));
                };
                let completion = reserve_work_reply(completions, owner)?;
                let idle = match origin {
                    SteerOrigin::Auto => SteerIdlePolicy::AllowOwnerPrompt,
                    SteerOrigin::Named | SteerOrigin::Notice => SteerIdlePolicy::Refuse,
                };
                self.binding.offer_steer(
                    authorization.clone(),
                    content.as_harness_content(),
                    idle,
                    completion,
                )
            }
            AuthorizedWork::Setting { setting, value, .. } => {
                if !self.calls.settlement_requested(setting.change.attempt.0) {
                    return Ok(Some(definitely_unsent(authorization)));
                }
                match self.binding.offer_setting(
                    authorization.clone(),
                    setting.kind,
                    value,
                    reserve_work_reply(completions, owner)?,
                ) {
                    Ok(SettingOffer::Settled(outcome)) => {
                        return Ok(Some(OwnerEvent::Dispatch(outcome)));
                    }
                    Ok(SettingOffer::Offered) => Ok(()),
                    Err(refusal) => Err(refusal),
                }
            }
        };
        if let Err(refusal) = offered {
            return Ok(Some(settle_refused_offer(
                authorization,
                refusal,
                |authorization| self.binding.take_back(authorization),
            )));
        }
        #[cfg(any(test, feature = "test-support"))]
        if named_steer && let Some(release) = self.preparation_fixture.hold_named_steer_take() {
            // Leave the offer on this binding while the owner consumes the foreground ending.
            let completion = completions.reserve(owner)?;
            let take = self
                .binding
                .detached_take_for_test(authorization)
                .ok_or(OwnerTaskError::ExecutorStopped)?;
            self.tasks.spawn(async move {
                let _released = release.await;
                if let Ok(result) = take() {
                    completion.send(OwnerEvent::Dispatch(result));
                }
            });
            return Ok(None);
        }
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        if let (Some(work_kind), Some(observer)) = (witness_kind, &self.work_observer) {
            observer.offered(&authorization, work_kind);
        }
        #[cfg(any(test, feature = "test-support"))]
        self.preparation_fixture
            .panic_at(ControllerPanic::BeforeTake);
        let handed_over = if let Some(notice) = notice {
            notice.take(&authorization, self.binding.as_ref())
        } else {
            self.binding
                .hand_over(&authorization, &mut || {
                    setting_operation
                        .is_none_or(|operation| self.calls.settlement_requested(operation))
                })
                .ok()
        };
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        if let (Some(work_kind), Some(observer)) = (witness_kind, &self.work_observer)
            && matches!(
                &handed_over,
                Some(DispatchResult::Taken(_) | DispatchResult::Received(_))
            )
        {
            observer.newly_taken(&authorization, work_kind);
        }
        #[cfg(any(test, feature = "test-support"))]
        if matches!(
            &handed_over,
            Some(DispatchResult::Taken(_) | DispatchResult::Received(_))
        ) {
            self.preparation_fixture
                .panic_at(ControllerPanic::AfterTake);
        }
        Ok(handed_over.map(OwnerEvent::Dispatch))
    }
}
