//! The real SQLite enrollment store accepts only HTTPS sign-in origins, while
//! the scripted Sign-in serves the real sign-in client over loopback HTTP. This
//! adapter swaps exactly that one origin at the store boundary: the store seals,
//! versions and conditionally writes the binding as it would in production, and
//! records `https://sign-in.example/`; the refresh owner sees the loopback
//! origin its client was built for. Nothing else crosses it changed.
//!
//! An HTTPS scripted Sign-in (a private trust root and the client's
//! `new_https_fixture`) would remove this adapter; it needs a TLS server in
//! this test crate.

use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStore, CredentialStoreError, EnrollmentBinding,
    EnrollmentEnd, EnrollmentKey, EnrollmentMetadata, KeyedEnrollment, SignInDeployment,
    StoreDurability, StoredEnrollment,
};
use switchboard_machine_enrollment_store::MachineEnrollmentStore;

pub(super) const STORED_ORIGIN: &str = "https://sign-in.example/";

#[derive(Clone)]
pub(super) struct LoopbackOriginStore {
    pub(super) inner: MachineEnrollmentStore,
    loopback: SignInDeployment,
    stored: SignInDeployment,
}

impl LoopbackOriginStore {
    pub(super) fn new(inner: MachineEnrollmentStore, loopback: SignInDeployment) -> Self {
        Self {
            inner,
            loopback,
            stored: SignInDeployment::new(STORED_ORIGIN.parse().unwrap()).unwrap(),
        }
    }

    fn as_loopback(&self, stored: StoredEnrollment) -> StoredEnrollment {
        match stored {
            StoredEnrollment::Active(mut binding) => {
                assert_eq!(binding.context.deployment, self.stored);
                binding.context.deployment = self.loopback.clone();
                StoredEnrollment::Active(binding)
            }
            StoredEnrollment::Ended {
                generation,
                why,
                key,
                deployment,
            } => {
                assert_eq!(deployment, self.stored);
                StoredEnrollment::Ended {
                    generation,
                    why,
                    key,
                    deployment: self.loopback.clone(),
                }
            }
            StoredEnrollment::Empty => StoredEnrollment::Empty,
        }
    }
}

impl CredentialStore for LoopbackOriginStore {
    fn durability(&self) -> StoreDurability {
        self.inner.durability()
    }

    async fn read(&self) -> Result<StoredEnrollment, CredentialStoreError> {
        self.inner
            .read()
            .await
            .map(|stored| self.as_loopback(stored))
    }

    async fn read_for_key(
        &self,
        requested: &EnrollmentKey,
    ) -> Result<KeyedEnrollment, CredentialStoreError> {
        Ok(match self.inner.read_for_key(requested).await? {
            KeyedEnrollment::Snapshot(stored) => {
                KeyedEnrollment::Snapshot(self.as_loopback(stored))
            }
            other @ KeyedEnrollment::DifferentEnrollment => other,
        })
    }

    async fn read_metadata(&self) -> Result<EnrollmentMetadata, CredentialStoreError> {
        self.inner.read_metadata().await
    }

    async fn replace(
        &self,
        expected: BindingGeneration,
        binding: &EnrollmentBinding,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        assert_eq!(binding.context.deployment, self.loopback);
        let mut stored = binding.clone();
        stored.context.deployment = self.stored.clone();
        self.inner.replace(expected, &stored).await
    }

    async fn remove(
        &self,
        expected: BindingGeneration,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.inner.remove(expected, why).await
    }

    async fn mark_unusable(
        &self,
        expected: BindingGeneration,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.inner.mark_unusable(expected, why).await
    }
}
