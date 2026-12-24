use super::{
    AccountProfileIdWire, CreditUsagePolicyWire, HarnessAccountKindWire, person_wire_union,
};
use serde::{Deserialize, Deserializer};
use std::num::NonZeroU32;
use workspace_ids::{MachineId, RequestId};

/// Omitted means unchanged. An explicit null clears the floor.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct SetMachineProfilePolicy {
    pub operation_id: RequestId,
    pub machine_id: MachineId,
    pub harness: HarnessAccountKindWire,
    pub profile_id: AccountProfileIdWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_policy: Option<CreditUsagePolicyWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekly_quota_floor_bps: Option<Option<u16>>,
}

fn floor_patch<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Option<u16>>, D::Error> {
    Option::<u16>::deserialize(input).map(Some)
}
impl<'de> Deserialize<'de> for SetMachineProfilePolicy {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Patch {
            operation_id: RequestId,
            machine_id: MachineId,
            harness: HarnessAccountKindWire,
            profile_id: AccountProfileIdWire,
            credit_policy: Option<CreditUsagePolicyWire>,
            #[serde(default, deserialize_with = "floor_patch")]
            weekly_quota_floor_bps: Option<Option<u16>>,
        }
        let patch: Patch = approval_request_protocol::decode_named_map(input)?;
        if patch.credit_policy.is_none() && patch.weekly_quota_floor_bps.is_none() {
            return Err(D::Error::custom("empty profile policy patch"));
        }
        check_floor(patch.harness, patch.weekly_quota_floor_bps.flatten())
            .map_err(D::Error::custom)?;
        Ok(Self {
            operation_id: patch.operation_id,
            machine_id: patch.machine_id,
            harness: patch.harness,
            profile_id: patch.profile_id,
            credit_policy: patch.credit_policy,
            weekly_quota_floor_bps: patch.weekly_quota_floor_bps,
        })
    }
}

pub(super) fn check_floor(
    harness: HarnessAccountKindWire,
    floor: Option<u16>,
) -> Result<(), &'static str> {
    if floor.is_some_and(|bps| bps > 1500 || (bps > 0 && harness == HarnessAccountKindWire::Cursor))
    {
        return Err("invalid weekly quota floor for harness");
    }
    Ok(())
}
person_wire_union! {
    tag = "result";
    pub enum SetMachineProfilePolicyReply {
        Applied { profile_id: AccountProfileIdWire },
        Refused { reason: SetMachineProfilePolicyRefusal },
    }
}
person_wire_union! {
    tag = "kind";
    pub enum SetMachineProfilePolicyRefusal {
        NotPermitted {},
        AuthorityLapsed {},
        NotMachineOwner {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        MachineNotFound {},
        MachineOffline {},
        MachineCapabilityUnsupported {},
        InvalidWeeklyQuotaFloor {},
        CursorFloorUnsupported {},
        ProfileNotFound {},
    }
}
