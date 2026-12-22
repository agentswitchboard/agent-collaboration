//! Central's person-link verifier adapts the shared checked person proof.
use super::refusal::PersonRequestRefusal;
use fleet_runtime_ports::{Clock, IssuerKeySource, MlDsa65Verification};
pub use fleet_signin::person_proof::PersonRequestPolicy;
use fleet_signin::{IssuerSignatureVerifier, person_proof::PersonProofVerifier};
use std::sync::Arc;

pub struct PersonRequestVerifier<Ml, Keys>(PersonProofVerifier<Ml, Keys>);

impl<Ml: MlDsa65Verification, Keys: IssuerKeySource> PersonRequestVerifier<Ml, Keys> {
    #[must_use]
    pub fn new(
        signatures: IssuerSignatureVerifier<Ml, Keys>,
        clock: Arc<dyn Clock>,
        policy: PersonRequestPolicy,
    ) -> Self {
        Self(PersonProofVerifier::new(signatures, clock, policy))
    }

    pub async fn verify_person_link(
        &self,
        token: &str,
        expected: fleet_signin::person_proof::PersonLinkExpectation<'_>,
    ) -> Result<fleet_signin::person_proof::CheckedPersonLink, PersonRequestRefusal> {
        self.0.verify_person_link(token, expected).await
    }
}
