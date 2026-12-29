use super::{
    BeginMachineOnboarding, BeginMachineOnboardingReply, BeginMachineOnboardingRpc, CallFailure,
    CancelMachineOnboarding, CancelMachineOnboardingRpc, CentralStore, CeremonyIdWire,
    GovernanceCaller, HandoffAlgorithmWire, HarnessAccounts, HarnessMachineTarget, MacCallKind,
    MachineOnboardingOp, MachineOnboardingRefusal, MachineOnboardingReply,
    OnboardingCeremonyStateWire, OnboardingChallengeWire, OnboardingSettlementWire, PersonId,
    ReportMachineOnboardingChallenge, ReportMachineOnboardingChallengeRefusal,
    ReportMachineOnboardingChallengeReply, SettleMachineOnboardingCeremony,
    SettleMachineOnboardingCeremonyRefusal, SettleMachineOnboardingCeremonyReply, StoreFailure,
    StoreResult, SubmitMachineOnboardingEnvelope, SubmitMachineOnboardingEnvelopeReply,
    SubmitMachineOnboardingEnvelopeRpc, TargetUnavailable, TurnGuard, UnixMillis, WorkspaceStores,
    ceremony_store, second_factor_window,
};
use MachineOnboardingRefusal as Refusal;
use MachineOnboardingReply as Reply;
use OnboardingCeremonyStateWire as State;
use ceremony_store::{Ceremony, Change, public_code};

const MAX_ONBOARDING_EXPIRY_SECONDS: u32 = 900;

fn refuse(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}
fn unavailable(error: TargetUnavailable) -> Reply {
    refuse(match error {
        TargetUnavailable::Offline => Refusal::MachineOffline {},
        TargetUnavailable::Unsupported => Refusal::MachineCapabilityUnsupported {},
    })
}
impl<H: CentralStore, S: WorkspaceStores> HarnessAccounts<'_, H, S> {
    pub(super) async fn report_challenge(
        &self,
        target: &HarnessMachineTarget,
        owner: &PersonId,
        report: ReportMachineOnboardingChallenge,
    ) -> StoreResult<ReportMachineOnboardingChallengeReply> {
        use ReportMachineOnboardingChallengeRefusal as Denied;
        use ReportMachineOnboardingChallengeReply::{Accepted, Refused};
        let Some(mut row) = self
            .read_ceremony(&report.ceremony_id)
            .await?
            .filter(|r| r.belongs(target, owner))
        else {
            return Ok(Refused {
                reason: Denied::CeremonyNotFound {},
            });
        };
        if self.expire_if_due(&mut row).await? {
            return Ok(Refused {
                reason: Denied::CeremonyExpired {},
            });
        }
        if row.state != State::PendingChallenge {
            return Ok(Refused {
                reason: Denied::CeremonyNotReady {},
            });
        }
        let key = self.registered_key(&row.machine, &row.enrollment).await?;
        if key.is_none() || row.challenge_key(&report.challenge) != key.as_ref().map(|k| &k.kid) {
            return Ok(Refused {
                reason: Denied::InvalidChallenge {},
            });
        }
        self.move_ceremony(&mut row, Change::Ready(Box::new(report.challenge)))
            .await?;
        Ok(Accepted {})
    }
    pub(super) async fn settle_ceremony(
        &self,
        target: &HarnessMachineTarget,
        owner: &PersonId,
        report: SettleMachineOnboardingCeremony,
    ) -> StoreResult<SettleMachineOnboardingCeremonyReply> {
        use SettleMachineOnboardingCeremonyRefusal as Denied;
        use SettleMachineOnboardingCeremonyReply::{Accepted, Refused};
        let Some(mut row) = self
            .read_ceremony(&report.ceremony_id)
            .await?
            .filter(|r| r.belongs(target, owner))
        else {
            return Ok(Refused {
                reason: Denied::CeremonyNotFound {},
            });
        };
        let change = match report.outcome {
            OnboardingSettlementWire::Completed { .. } => Change::Complete,
            OnboardingSettlementWire::Failed { error_code } if public_code(&error_code) => {
                Change::Fail(error_code)
            }
            OnboardingSettlementWire::Failed { .. } => {
                return Ok(Refused {
                    reason: Denied::NotPermitted {},
                });
            }
            OnboardingSettlementWire::Expired {} => Change::Expire,
            OnboardingSettlementWire::Cancelled {} => Change::Cancel,
            OnboardingSettlementWire::UnknownOutcome {} => Change::Unknown,
        };
        if self.move_ceremony(&mut row, change).await? {
            Ok(Accepted {})
        } else if row.state == State::Expired {
            Ok(Refused {
                reason: Denied::CeremonyExpired {},
            })
        } else {
            Ok(Refused {
                reason: Denied::CeremonyNotReady {},
            })
        }
    }

    pub(super) async fn onboarding(
        &self,
        caller: &GovernanceCaller,
        op: MachineOnboardingOp,
        turn: TurnGuard<'_>,
    ) -> StoreResult<Reply> {
        use MachineOnboardingOp::{Begin, Cancel, ReadStatus, SubmitEnvelope};
        if !matches!(op, ReadStatus { .. }) && !caller.has_fresh_passkey() {
            return Ok(refuse(Refusal::SecondFactorRequired {
                within_seconds: second_factor_window()?,
            }));
        }
        let id = match op {
            Begin {
                machine_id,
                harness,
                method,
                profile_label,
                target_profile_id,
                expires_in_seconds,
                ..
            } => {
                let Some(enrollment) = self.enrollment(&machine_id).await? else {
                    return Ok(refuse(Refusal::MachineNotFound {}));
                };
                if &enrollment.owner != caller.person() {
                    return Ok(refuse(Refusal::NotMachineOwner {}));
                }
                if self
                    .registered_key(&machine_id, &enrollment.id)
                    .await?
                    .is_none()
                {
                    return Ok(refuse(Refusal::HandoffKeyNotRegistered {}));
                }
                let target = match self.harness_target(
                    &machine_id,
                    &enrollment.id,
                    Some(MacCallKind::BeginMachineOnboarding),
                ) {
                    Ok(t) => t,
                    Err(e) => return Ok(unavailable(e)),
                };
                let seconds = expires_in_seconds.unwrap_or(300);
                if seconds == 0 {
                    return Ok(refuse(Refusal::CeremonyExpired {}));
                }
                let seconds = seconds.min(MAX_ONBOARDING_EXPIRY_SECONDS);
                let expires = self
                    .execution
                    .now()?
                    .timestamp_millis()
                    .checked_add(i64::from(seconds) * 1000)
                    .ok_or(StoreFailure::Unavailable)?;
                let ceremony_id = self.execution.mint::<CeremonyIdWire>()?;
                let request = BeginMachineOnboarding {
                    ceremony_id: ceremony_id.clone(),
                    harness,
                    method,
                    profile_label,
                    target_profile_id,
                    expires_at_ms: UnixMillis::try_from(expires)
                        .map_err(|_| StoreFailure::Unavailable)?,
                };
                if !self
                    .insert_ceremony(&target, caller.person(), &request)
                    .await?
                {
                    return Ok(refuse(Refusal::CeremonyAlreadyActive {}));
                }
                drop(turn);
                let change = match self
                    .call_harness::<BeginMachineOnboardingRpc>(target, request)
                    .await
                {
                    Ok(BeginMachineOnboardingReply::Accepted {}) => None,
                    Ok(BeginMachineOnboardingReply::Refused { .. }) => {
                        Some(Change::Fail("begin_refused".into()))
                    }
                    Err(_) => Some(Change::Offline),
                };
                return self
                    .after_mac(caller, &ceremony_id, State::PendingChallenge, change)
                    .await;
            }
            SubmitEnvelope {
                ref ceremony_id, ..
            }
            | Cancel {
                ref ceremony_id, ..
            }
            | ReadStatus { ref ceremony_id } => ceremony_id,
        };
        let Some(mut row) = self.owned_ceremony(caller, id).await? else {
            return Ok(refuse(Refusal::CeremonyNotFound {}));
        };
        let expired = self.expire_if_due(&mut row).await?;
        if matches!(op, ReadStatus { .. }) {
            if row.state == State::EnvelopeRelayed
                && let Ok(target) = self.harness_target(&row.machine, &row.enrollment, None)
                && target.router_run_id != row.run
            {
                self.move_ceremony(&mut row, Change::Unknown).await?;
            }
            return Ok(row.status());
        }
        if expired {
            return Ok(refuse(Refusal::CeremonyExpired {}));
        }
        if !row.active() {
            return Ok(refuse(Refusal::CeremonyNotReady {}));
        }
        if let SubmitEnvelope { envelope, .. } = op {
            if row.state != State::ChallengeReady
                || !matches!(
                    row.challenge.as_deref(),
                    Some(OnboardingChallengeWire::SealedMachineHandoff { .. })
                )
            {
                return Ok(refuse(Refusal::CeremonyNotReady {}));
            }
            if envelope.ceremony_id != row.id || envelope.algorithm != HandoffAlgorithmWire::V2 {
                return Ok(refuse(Refusal::InvalidEnvelope {}));
            }
            let target = match self.harness_target(
                &row.machine,
                &row.enrollment,
                Some(MacCallKind::SubmitMachineOnboardingEnvelope),
            ) {
                Ok(t) => t,
                Err(e) => return Ok(unavailable(e)),
            };
            // Commit the one-shot claim before handing any ciphertext to the transport.
            self.move_ceremony(&mut row, Change::Relay).await?;
            drop(turn);
            let change = match self
                .call_harness::<SubmitMachineOnboardingEnvelopeRpc>(
                    target,
                    SubmitMachineOnboardingEnvelope { envelope },
                )
                .await
            {
                Ok(SubmitMachineOnboardingEnvelopeReply::Accepted {}) => None,
                Ok(SubmitMachineOnboardingEnvelopeReply::Refused { .. }) => {
                    Some(Change::Fail("envelope_refused".into()))
                }
                Err(CallFailure::AnswerLost) => Some(Change::Unknown),
                Err(CallFailure::NeverReached) => Some(Change::Offline),
                Err(CallFailure::VocabularyTooOld) => {
                    Some(Change::Fail("machine_capability_unsupported".into()))
                }
            };
            return self
                .after_mac(caller, &row.id, State::EnvelopeRelayed, change)
                .await;
        }
        let target = match self.harness_target(
            &row.machine,
            &row.enrollment,
            Some(MacCallKind::CancelMachineOnboarding),
        ) {
            Ok(t) => t,
            Err(e) => return Ok(unavailable(e)),
        };
        self.move_ceremony(&mut row, Change::Cancel).await?;
        drop(turn);
        let _ = self
            .call_harness::<CancelMachineOnboardingRpc>(
                target,
                CancelMachineOnboarding {
                    ceremony_id: row.id.clone(),
                },
            )
            .await;
        Ok(row.status())
    }

    async fn owned_ceremony(
        &self,
        caller: &GovernanceCaller,
        id: &CeremonyIdWire,
    ) -> StoreResult<Option<Ceremony>> {
        let Some(row) = self.read_ceremony(id).await? else {
            return Ok(None);
        };
        if &row.owner != caller.person()
            || !self
                .enrollment(&row.machine)
                .await?
                .is_some_and(|a| a.id == row.enrollment && a.owner == row.owner)
        {
            return Ok(None);
        }
        Ok(Some(row))
    }
    // A report from the Mac can win the race with its acknowledgement.
    async fn after_mac(
        &self,
        caller: &GovernanceCaller,
        id: &CeremonyIdWire,
        expected: State,
        change: Option<Change>,
    ) -> StoreResult<Reply> {
        let _turn = self.execution.take_central_turn().await;
        let Some(mut row) = self.owned_ceremony(caller, id).await? else {
            return Ok(refuse(Refusal::CeremonyNotFound {}));
        };
        if row.state == expected
            && let Some(change) = change
        {
            self.move_ceremony(&mut row, change).await?;
        }
        self.expire_if_due(&mut row).await?;
        Ok(row.status())
    }
}
