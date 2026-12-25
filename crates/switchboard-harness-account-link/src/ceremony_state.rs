use crate::ports::Failure;
use central_link_protocol::{
    harness_accounts_mac_rpc::{
        BeginMachineOnboarding, CancelMachineOnboardingRefusal, CancelMachineOnboardingReply,
        SubmitMachineOnboardingEnvelopeRefusal, SubmitMachineOnboardingEnvelopeReply,
    },
    person_link_rpc::{CeremonyIdWire, SealedHandoffEnvelopeWire},
};
use state_machine_core::StateMachine;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, CeremonyId, SealedHandoffEnvelope,
};
use switchboard_account_machines::{
    CeremonyAction as Action, CeremonyEvent, CeremonyState as State,
    OnboardingCeremonyMachine as Machine,
};
use switchboard_credential_custody::{
    CustodyError, ONBOARDING_ENVELOPE_ALGORITHM, OnboardingEnvelopeOpener,
    OnboardingSecretPlaintext,
};
use switchboard_message_system::harness_accounts::HarnessAccountCallFault as Fault;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio_util::sync::CancellationToken;
pub(crate) struct Running {
    pub(crate) id: CeremonyId,
    pub(crate) expires: i64,
    pub(crate) stop: CancellationToken,
    pub(crate) state: State,
    pub(crate) input: Option<(
        OnboardingEnvelopeOpener,
        oneshot::Sender<OnboardingSecretPlaintext>,
    )>,
}
impl Running {
    pub(crate) fn advance(&mut self, action: Action, now_ms: i64) -> Result<(), Failure> {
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
    pub(crate) fn stop(&mut self, now: i64) {
        if !matches!(self.state, State::Saving { .. } | State::Completed) {
            let _ = self.advance(Action::Cancel, now);
            self.input = None;
            self.stop.cancel();
        }
    }
}
#[derive(Default)]
pub(crate) struct Book {
    pub(crate) active: BTreeMap<AccountHarnessKind, Running>,
    pub(crate) targets: BTreeMap<AccountProfileId, Weak<AsyncMutex<()>>>,
}

#[derive(Default)]
pub(crate) struct Ceremonies(pub(crate) Mutex<Book>);
impl Ceremonies {
    pub(crate) fn with_active<T>(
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
        if now >= active.expires && matches!(active.state, State::AwaitingUserAction { .. }) {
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
        if active.state == State::Expired {
            return Ok(Refused {
                reason: Denied::CeremonyExpired {},
            });
        }
        Ok(Accepted {})
    }
}

pub(crate) struct Job {
    pub(crate) begin: BeginMachineOnboarding,
    pub(crate) id: CeremonyId,
    pub(crate) kind: AccountHarnessKind,
    pub(crate) stop: CancellationToken,
    pub(crate) target: Option<(AccountProfileId, Arc<AsyncMutex<()>>)>,
}
