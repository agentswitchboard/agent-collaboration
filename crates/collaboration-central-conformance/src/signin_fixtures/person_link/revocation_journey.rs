//! A shared revocation step for journeys on either host: the owner ends a
//! machine's enrollment with a typed call on a fresh person link.
use super::{Person, machine_revocation::revoke_on_person_link};
use crate::ConformanceResult as Result;
use serde_json::{Value, json};

const REVISIONS: &str = "/internal/organization-authorization-revisions";

pub struct RevocationJourney<'fixture> {
    /// The private sign-in entry, which installs the owner's floors.
    pub private_client: &'fixture reqwest::Client,
    pub private_origin: &'fixture str,
    /// The public listener that serves `/v1/organizations/{id}/person-link`.
    pub person_client: &'fixture reqwest::Client,
    pub person_url: &'fixture str,
    pub organization: &'fixture str,
    /// The host's injected clock, in seconds; the person-link token is issued at it.
    pub now: i64,
}

impl RevocationJourney<'_> {
    /// Installs the owner's floors and returns the owner allowed to revoke.
    pub async fn prepare(&self) -> Result<Person> {
        for floor in [
            json!({"kind":"organization","organizationId":self.organization,"revision":3,"state":"active","permissionPolicyDigest":super::POLICY}),
            json!({"kind":"person","organizationId":self.organization,"personId":super::OWNER,"subjectId":super::OWNER_SUBJECT,"revision":4,"state":"active"}),
        ] {
            let response = self
                .private_client
                .post(format!("{}{REVISIONS}", self.private_origin))
                .json(&floor)
                .send()
                .await?;
            if response.status().as_u16() != 200 {
                return Err(format!("fixture floor refused: {}", response.status()).into());
            }
        }
        let mut owner = Person::owner(self.organization, self.now)?;
        owner.permissions = vec!["machine:revoke".to_owned()];
        Ok(owner)
    }

    /// Sends one revoke under a fresh operation id and compares its typed answer.
    pub async fn expect(&self, person: &Person, enrollment: &str, expected: Value) -> Result<()> {
        let operation = super::fresh_request_id(self.now)?;
        let answer = revoke_on_person_link(
            self.person_client,
            self.person_url,
            person,
            self.now,
            enrollment,
            &operation,
        )
        .await?;
        let actual = serde_json::to_value(answer)?;
        if actual != expected {
            return Err(
                format!("revocation reply mismatch: expected {expected}, got {actual}").into(),
            );
        }
        Ok(())
    }
}
