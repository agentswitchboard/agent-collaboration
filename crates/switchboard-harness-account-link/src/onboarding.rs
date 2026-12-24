use crate::{
    Failure, SignInPrompt, SignInResult,
    service::Service,
    wire_mapping::{harness, method, text, time},
};
use central_link_protocol::{harness_accounts_mac_rpc::*, person_link_rpc::*};
use state_machine_core::StateMachine;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use switchboard_account_contracts::*;
use switchboard_account_machines::{
    CeremonyAction as Action, CeremonyEvent, CeremonyState as State,
    OnboardingCeremonyMachine as Machine,
};
use switchboard_credential_custody::{
    CustodyError, ONBOARDING_ENVELOPE_ALGORITHM, OnboardingEnvelopeOpener,
    OnboardingSecretPlaintext, sign_device_code_challenge,
};
use switchboard_message_system::harness_accounts::HarnessAccountCallFault as Fault;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio_util::sync::CancellationToken;

struct Running {
    id: CeremonyId,
    expires: i64,
    stop: CancellationToken,
    state: State,
    input: Option<(
        OnboardingEnvelopeOpener,
        oneshot::Sender<OnboardingSecretPlaintext>,
    )>,
}
impl Running {
    fn advance(&mut self, action: Action, now_ms: i64) -> Result<(), Failure> {
        let event = CeremonyEvent {
            action,
            ceremony_id: self.id,
            now_ms,
        };
        self.state = Machine::transition(&self.state, event)
            .map_err(|_| Failure::Rejected)?
            .0;
        if self.state == State::Expired {
            self.stop.cancel();
            return Err(Failure::Rejected);
        }
        Ok(())
    }
    fn stop(&mut self, now: i64) {
        if !matches!(self.state, State::Saving { .. } | State::Completed) {
            let _ = self.advance(Action::Cancel, now);
            self.input = None;
            self.stop.cancel();
        }
    }
}
#[derive(Default)]
struct Book {
    active: BTreeMap<AccountHarnessKind, Running>,
    targets: BTreeMap<AccountProfileId, Weak<AsyncMutex<()>>>,
}

#[derive(Default)]
pub(crate) struct Ceremonies(Mutex<Book>);
impl Ceremonies {
    fn with_active<T>(
        &self,
        id: CeremonyId,
        f: impl FnOnce(&mut Running) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut book = self.0.lock().map_err(|_| Failure::Start)?;
        let active = book
            .active
            .values_mut()
            .find(|c| c.id == id && !c.stop.is_cancelled())
            .ok_or(Failure::Rejected)?;
        f(active)
    }
    pub fn submit(
        &self,
        envelope: SealedHandoffEnvelopeWire,
        now: i64,
    ) -> Result<SubmitMachineOnboardingEnvelopeReply, Fault> {
        use SubmitMachineOnboardingEnvelopeRefusal as Denied;
        use SubmitMachineOnboardingEnvelopeReply::{Accepted, Refused};
        let id = CeremonyId::try_from(String::from(envelope.ceremony_id)).map_err(|_| Fault)?;
        let mut book = self.0.lock().map_err(|_| Fault)?;
        let Some(active) = book
            .active
            .values_mut()
            .find(|c| c.id == id && !c.stop.is_cancelled())
        else {
            return Ok(Refused {
                reason: Denied::CeremonyNotFound {},
            });
        };
        if now >= active.expires {
            active.stop(now);
            return Ok(Refused {
                reason: Denied::CeremonyExpired {},
            });
        }
        let Some((mut opener, tx)) = active.input.take() else {
            return Ok(Refused {
                reason: Denied::CeremonyNotFound {},
            });
        };
        let sealed = SealedHandoffEnvelope {
            ceremony_id: id,
            algorithm: ONBOARDING_ENVELOPE_ALGORITHM.to_owned(),
            kem_ciphertext_b64: envelope.kem_ciphertext_b64.into(),
            nonce_b64: envelope.nonce_b64.into(),
            aead_ciphertext_b64: envelope.aead_ciphertext_b64.into(),
        };
        match opener.open_envelope(&sealed, now) {
            Ok(secret) => {
                active.advance(Action::Submit, now).map_err(|_| Fault)?;
                tx.send(secret).map_err(|_| Fault)?;
                Ok(Accepted {})
            }
            Err(error) => {
                active.stop(now);
                let reason = if error == CustodyError::UnsupportedAlgorithm {
                    Denied::UnsupportedAlgorithm {}
                } else {
                    Denied::InvalidEnvelope {}
                };
                Ok(Refused { reason })
            }
        }
    }
    pub fn cancel(
        &self,
        id: CeremonyIdWire,
        now: i64,
    ) -> Result<CancelMachineOnboardingReply, Fault> {
        use CancelMachineOnboardingRefusal as Denied;
        use CancelMachineOnboardingReply::{Accepted, Refused};
        let mut book = self.0.lock().map_err(|_| Fault)?;
        let Some(active) = book
            .active
            .values_mut()
            .find(|c| String::from(c.id) == id.as_str())
        else {
            return Ok(Refused {
                reason: Denied::CeremonyNotFound {},
            });
        };
        active.stop(now);
        if now >= active.expires {
            return Ok(Refused {
                reason: Denied::CeremonyExpired {},
            });
        }
        Ok(Accepted {})
    }
}

struct Job {
    begin: BeginMachineOnboarding,
    id: CeremonyId,
    kind: AccountHarnessKind,
    stop: CancellationToken,
    target: Option<(AccountProfileId, Arc<AsyncMutex<()>>)>,
}
impl Service {
    pub fn begin(
        self: &Arc<Self>,
        begin: BeginMachineOnboarding,
    ) -> Result<BeginMachineOnboardingReply, Fault> {
        use BeginMachineOnboardingRefusal as Denied;
        use BeginMachineOnboardingReply::{Accepted, Refused};
        let now = self.now();
        let expires = begin.expires_at_ms.0;
        if now >= expires {
            return Ok(Refused {
                reason: Denied::CeremonyExpired {},
            });
        }
        if self.key_registered.borrow().is_none()
            || *self.key_registered.borrow() != *self.registered.borrow()
        {
            return Ok(Refused {
                reason: Denied::HandoffKeyNotRegistered {},
            });
        }
        let id =
            CeremonyId::try_from(String::from(begin.ceremony_id.clone())).map_err(|_| Fault)?;
        let kind = harness(begin.harness);
        let mut book = self.ceremonies.0.lock().map_err(|_| Fault)?;
        if book.active.values().any(|c| c.id == id)
            || book
                .active
                .get(&kind)
                .is_some_and(|c| matches!(c.state, State::Saving { .. }))
        {
            return Ok(Refused {
                reason: Denied::CeremonyAlreadyActive {},
            });
        }
        if let Some(old) = book.active.get_mut(&kind) {
            old.stop(now);
        }
        book.targets.retain(|_, v| v.strong_count() != 0);
        let target = if let Some(raw) = begin.target_profile_id.clone() {
            let profile = AccountProfileId::try_from(String::from(raw)).map_err(|_| Fault)?;
            let lock = book
                .targets
                .get(&profile)
                .and_then(Weak::upgrade)
                .unwrap_or_default();
            book.targets.insert(profile, Arc::downgrade(&lock));
            Some((profile, lock))
        } else {
            None
        };
        let stop = self.shutdown.child_token();
        let mut current = Running {
            id,
            expires,
            stop: stop.clone(),
            input: None,
            state: State::Idle,
        };
        current
            .advance(
                Action::Start {
                    expires_at_ms: expires,
                },
                now,
            )
            .map_err(|_| Fault)?;
        book.active.insert(kind, current);
        let service = self.clone();
        self.tasks.spawn(async move {
            let job = Job {
                begin,
                id,
                kind,
                stop,
                target,
            };
            service.run_job(job).await;
            if let Ok(mut book) = service.ceremonies.0.lock() {
                book.active.retain(|_, c| c.id != id);
            }
        });
        Ok(Accepted {})
    }

    async fn resolve(&self, job: &Job) -> Result<AccountProfile, Failure> {
        use AccountHarnessKind as Kind;
        use OnboardingMethod as Method;
        let auth_method = match (job.kind, method(job.begin.method)) {
            (Kind::GrokBuild | Kind::Cursor, _) => return Err(Failure::UnsupportedHarness),
            (Kind::Codex, Method::DeviceCode)
            | (Kind::Claude | Kind::Antigravity, Method::BrowserCodePaste) => {
                HarnessAuthMethod::OAuth
            }
            (Kind::Claude, Method::SetupToken) => HarnessAuthMethod::SetupToken,
            (_, Method::NativeApiKey) => HarnessAuthMethod::ApiKey,
            _ => return Err(Failure::UnsupportedMethod),
        };
        let now = self.now();
        let store = self.accounts.store();
        let slot = || Ok::<_, Failure>(PrincipalSlotId::new_v7(now.unsigned_abs(), self.random()?));
        if let Some((id, _)) = &job.target {
            let mut profile = store
                .load_profile(*id)
                .await
                .map_err(|_| Failure::Save)?
                .filter(|p| p.harness == job.kind && p.owner_person_id == self.owner)
                .ok_or(Failure::Missing)?;
            if profile.auth_method != auth_method {
                return Err(Failure::MethodMismatch);
            }
            if profile.admin_status == ProfileAdminStatus::Retired {
                return Err(Failure::Retired);
            }
            if profile.principal_slot_id.is_none() {
                profile.principal_slot_id = Some(slot()?);
            }
            return Ok(profile);
        }
        let label = ProfileLabel::try_from(String::from(job.begin.profile_label.clone()))
            .map_err(|_| Failure::Start)?;
        if store
            .list_profiles(job.kind)
            .await
            .map_err(|_| Failure::Save)?
            .iter()
            .any(|p| p.label == label)
        {
            return Err(Failure::Label);
        }
        Ok(AccountProfile {
            label,
            profile_id: AccountProfileId::new_v7(now.unsigned_abs(), self.random()?),
            harness: job.kind,
            auth_method,
            owner_person_id: self.owner.clone(),
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: now,
            updated_at_ms: now,
            principal_slot_id: Some(slot()?),
        })
    }

    async fn run_job(self: &Arc<Self>, job: Job) {
        let remaining = job.begin.expires_at_ms.0.saturating_sub(self.now()).max(0);
        let deadline = self.clock.monotonic_now() + Duration::from_millis(remaining.unsigned_abs());
        let _guard = if let Some((_, gate)) = &job.target {
            tokio::select! {()=job.stop.cancelled()=>return,()=self.clock.sleep_until(deadline)=>return,guard=gate.lock()=>Some(guard)}
        } else {
            None
        };
        let run = self.attempt(&job);
        tokio::pin!(run);
        let result = tokio::select! {
            result=&mut run=>result,
            ()=self.clock.sleep_until(deadline)=>{
                let _=self.ceremonies.with_active(job.id,|active|{active.stop(self.now());Ok(())});
                run.await
            }
        };
        let saved = result.is_ok();
        if !job.stop.is_cancelled() && self.now() < job.begin.expires_at_ms.0 {
            let outcome = match result {
                Ok(profile_id) => OnboardingSettlementWire::Completed { profile_id },
                Err(error) => OnboardingSettlementWire::Failed {
                    error_code: error.code().into(),
                },
            };
            let body = SettleMachineOnboardingCeremony {
                ceremony_id: job.begin.ceremony_id.clone(),
                outcome,
            };
            use SettleMachineOnboardingCeremonyReply::Refused;
            tokio::select! {
                ()=job.stop.cancelled()=>{},
                ()=self.clock.sleep_until(deadline)=>{},
                answer=self.report::<SettleMachineOnboardingCeremonyRpc>(body,|v|matches!(v,Refused{reason:SettleMachineOnboardingCeremonyRefusal::AuthorityLapsed{}}))=>{
                    if matches!(answer,Some((Refused{..},_))){tracing::warn!("ceremony settlement refused");}
                }
            }
        }
        if saved {
            self.after_save(job.kind).await;
        }
    }

    async fn attempt(&self, job: &Job) -> Result<AccountProfileIdWire, Failure> {
        let mut profile = self.resolve(job).await?;
        if job.stop.is_cancelled() {
            return Err(Failure::Rejected);
        }
        let result = self.verify(job, &profile).await;
        let result = match result {
            Ok(confirmed) => self.save(job, &mut profile, confirmed).await,
            Err(error) => Err(error),
        };
        if result.is_err() {
            let _ = self.ceremonies.with_active(job.id, |c| {
                c.input = None;
                c.advance(Action::Fail, self.now())
            });
            if job.target.is_none() && self.accounts.discard(profile).await.is_err() {
                tracing::error!("unsaved profile cleanup failed; retained for recovery");
            }
        }
        result
    }

    async fn save(
        &self,
        job: &Job,
        profile: &mut AccountProfile,
        confirmed: SignInResult,
    ) -> Result<AccountProfileIdWire, Failure> {
        if profile
            .local_principal_digest
            .as_ref()
            .is_some_and(|d| d != &confirmed.principal)
        {
            return Err(Failure::Mismatch);
        }
        let id = text(profile.profile_id)?;
        self.ceremonies
            .with_active(job.id, |c| c.advance(Action::Verified, self.now()))?;
        let store = self.accounts.store();
        profile.updated_at_ms = self.now();
        if job.target.is_some() {
            store
                .set_principal_digest_and_slot(
                    profile.profile_id,
                    &confirmed.principal,
                    profile.principal_slot_id.ok_or(Failure::Save)?,
                    profile.updated_at_ms,
                )
                .await
                .map_err(|_| Failure::Save)?;
        } else {
            profile.local_principal_digest = Some(confirmed.principal);
            store
                .save_profile(profile)
                .await
                .map_err(|_| Failure::Save)?;
        }
        if let Some(restore) = confirmed.restore {
            restore.commit();
        }
        let _ = self
            .ceremonies
            .with_active(job.id, |c| c.advance(Action::Saved, self.now()));
        Ok(id)
    }

    async fn verify(&self, job: &Job, profile: &AccountProfile) -> Result<SignInResult, Failure> {
        let (prompt, session) = tokio::select! {
            ()=job.stop.cancelled()=>return Err(Failure::Rejected),
            result=self.accounts.start(profile.clone(),method(job.begin.method),job.id)=>result?,
        };
        let secret = tokio::select! {
            ()=job.stop.cancelled()=>Err(Failure::Rejected),
            result=self.challenge(job,prompt)=>result,
        };
        let Ok(secret) = secret else {
            session.cancel().await;
            return Err(Failure::Start);
        };
        let device = secret.is_none();
        let remaining = job.begin.expires_at_ms.0.saturating_sub(self.now()).max(0);
        let confirmed = session
            .finish(
                secret,
                Duration::from_millis(remaining.unsigned_abs()),
                job.stop.clone(),
            )
            .await?;
        if device {
            self.ceremonies
                .with_active(job.id, |c| c.advance(Action::Submit, self.now()))?;
        }
        Ok(confirmed)
    }

    async fn challenge(
        &self,
        job: &Job,
        prompt: SignInPrompt,
    ) -> Result<Option<OnboardingSecretPlaintext>, Failure> {
        use OnboardingChallengeWire as Wire;
        let expires = job.begin.expires_at_ms;
        let ceremony_id = job.begin.ceremony_id.clone();
        let machine_id = self.machine.clone();
        let harness = job.begin.harness;
        let mut input = None;
        let challenge = if let SignInPrompt::Device { uri, code } = prompt {
            let signed = sign_device_code_challenge(
                &self.identity,
                job.id,
                machine_id.clone(),
                job.kind,
                uri,
                code,
                expires.0,
            )
            .map_err(|_| Failure::Start)?;
            Wire::SignedDeviceCode {
                ceremony_id: ceremony_id.clone(),
                machine_id,
                harness,
                kid: text(signed.kid)?,
                verification_uri: signed.verification_uri,
                user_code: text(signed.user_code.as_str())?,
                expires_at_ms: expires,
                ml_dsa_65_signature_b64: text(signed.ml_dsa_65_signature_b64)?,
            }
        } else {
            let uri = if let SignInPrompt::Browser(uri) = prompt {
                Some(uri)
            } else {
                None
            };
            let mut opener = OnboardingEnvelopeOpener::new(self.identity.clone());
            let OnboardingChallenge::SealedMachineHandoff {
                kid,
                authorization_uri,
                ephemeral_ml_kem_768_ek_b64,
                ml_dsa_65_signature_b64,
                ..
            } = opener
                .begin_ceremony(
                    job.id,
                    self.machine.clone(),
                    job.kind,
                    method(job.begin.method),
                    uri,
                    expires.0,
                    self.now(),
                )
                .map_err(|_| Failure::Start)?
            else {
                return Err(Failure::Start);
            };
            let (tx, rx) = oneshot::channel();
            self.ceremonies.with_active(job.id, |active| {
                active.input = Some((opener, tx));
                Ok(())
            })?;
            input = Some(rx);
            Wire::SealedMachineHandoff {
                ceremony_id: ceremony_id.clone(),
                machine_id,
                harness,
                kid: text(kid)?,
                method: job.begin.method,
                authorization_uri,
                expires_at_ms: time(expires.0)?,
                algorithm: HandoffAlgorithmWire::V2,
                ephemeral_ml_kem_768_ek_b64: text(ephemeral_ml_kem_768_ek_b64)?,
                ml_dsa_65_signature_b64: text(ml_dsa_65_signature_b64)?,
            }
        };
        let body = ReportMachineOnboardingChallenge {
            ceremony_id,
            challenge,
        };
        use ReportMachineOnboardingChallengeRefusal as Denied;
        use ReportMachineOnboardingChallengeReply::Refused;
        let answer = self
            .report::<ReportMachineOnboardingChallengeRpc>(body, |r| {
                matches!(
                    r,
                    Refused {
                        reason: Denied::AuthorityLapsed {}
                    }
                )
            })
            .await;
        if !challenge_delivered(answer) {
            job.stop.cancel();
            return Err(Failure::Rejected);
        }
        match input {
            Some(rx) => rx.await.map(Some).map_err(|_| Failure::Rejected),
            None => Ok(None),
        }
    }
}

fn challenge_delivered(answer: Option<(ReportMachineOnboardingChallengeReply, bool)>) -> bool {
    use ReportMachineOnboardingChallengeReply::{Accepted, Refused};
    matches!(
        answer,
        Some((Accepted {}, _))
            | Some((
                Refused {
                    reason: ReportMachineOnboardingChallengeRefusal::CeremonyNotReady {}
                },
                true
            ))
    )
}

#[cfg(test)]
#[path = "onboarding_test.rs"]
mod tests;
