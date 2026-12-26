//! Switchboard account calls on the admitted Person link.
use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};

// Serde also accepts unit variants as single-key maps. The UI contract
// admits only literal strings, including for the handoff algorithm.
macro_rules! wire_tags {
    ($name:ident { $($(#[$attribute:meta])* $tag:ident),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
        pub enum $name { $($(#[$attribute])* $tag),+ }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                enum Tag { $($(#[$attribute])* $tag),+ }
                let name = <String as serde::Deserialize>::deserialize(input)?;
                let tag: Tag = serde::Deserialize::deserialize(
                    serde::de::value::StringDeserializer::<D::Error>::new(name)
                )?;
                Ok(match tag { $(Tag::$tag => Self::$tag),+ })
            }
        }
    };
}

mod onboarding;
mod policy;
mod snapshots;
mod values;
mod workspace_skills;
pub use onboarding::*;
pub use policy::*;
pub use snapshots::*;
pub use values::*;
pub use workspace_skills::*;

macro_rules! person_calls {
    ($($marker:ident: $request:ty => $reply:ty),+ $(,)?) => {$(
        pub struct $marker;
        impl IndependentReplyRpc for $marker {}
        impl Rpc for $marker {
            type Target = OrganizationId;
            type Request = $request;
            type Reply = $reply;
        }
    )+};
}
person_calls! {
    ListMachineHarnessSnapshotsRpc: ListMachineHarnessSnapshots => ListMachineHarnessSnapshotsReply,
    SetMachineProfilePolicyRpc: SetMachineProfilePolicy => SetMachineProfilePolicyReply,
    MachineOnboardingRpc: MachineOnboardingOp => MachineOnboardingReply,
    ReadWorkspaceHarnessUsageRpc: ReadWorkspaceHarnessUsage => ReadWorkspaceHarnessUsageReply,
    WorkspaceExtensionsRpc: WorkspaceExtensionsOp => WorkspaceExtensionsReply,
}

#[cfg(test)]
#[path = "harness_accounts/harness_accounts_test.rs"]
mod tests;
