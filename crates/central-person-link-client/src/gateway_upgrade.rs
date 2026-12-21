//! Consistency checks on Sign-in's response. Only Central verifies the signature and grants access.
use crate::{FleetTarget, PersonLinkError, fleet_credential::CliWsUpgrade};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use uuid::Uuid;
use workspace_ids::{MachineId, PersonId};
use zeroize::Zeroizing;

pub struct GatewayUpgrade {
    pub bearer: Zeroizing<String>,
    pub url: String,
    pub organization_id: Uuid,
    pub person_id: Uuid,
    pub target_machine_id: Uuid,
    pub jti: Uuid,
}

#[derive(Deserialize)]
struct GatewayClaims {
    organization_id: String,
    target_machine_id: MachineId,
    token_profile: String,
    sub: PersonId,
    jti: String,
}

fn canonical_uuid(text: &str) -> Result<Uuid, PersonLinkError> {
    text.parse::<Uuid>()
        .ok()
        .filter(|id| {
            id.get_version_num() == 7
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == text
        })
        .ok_or(PersonLinkError::InvalidMintResponse)
}

impl GatewayUpgrade {
    pub(crate) fn validate(
        upgrade: CliWsUpgrade,
        target: &FleetTarget,
        machine: &MachineId,
    ) -> Result<Self, PersonLinkError> {
        const INVALID: PersonLinkError = PersonLinkError::InvalidMintResponse;
        let mut segments = upgrade.token.split('.');
        let (Some(header), Some(payload), Some(signature), None) = (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ) else {
            return Err(INVALID);
        };
        if header.is_empty() || signature.is_empty() {
            return Err(INVALID);
        }
        let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(payload).map_err(|_| INVALID)?);
        let claims: GatewayClaims = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if claims.organization_id != target.organization().as_str()
            || &claims.target_machine_id != machine
            || claims.token_profile != "person-ws-tui-gateway"
        {
            return Err(INVALID);
        }
        Ok(Self {
            organization_id: canonical_uuid(&claims.organization_id)?,
            target_machine_id: canonical_uuid(machine.as_str())?,
            person_id: canonical_uuid(claims.sub.as_str())?,
            jti: canonical_uuid(&claims.jti)?,
            bearer: upgrade.token,
            url: upgrade.url.into(),
        })
    }
}

#[cfg(test)]
#[path = "gateway_upgrade_test.rs"]
mod tests;
