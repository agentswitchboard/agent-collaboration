//! Switchboard machine-link messages. A begin receipt acknowledges dispatch.
//! The Mac reports the signed challenge separately when the provider responds.
use crate::person_link_rpc::{
    AccountProfileIdWire, CeremonyIdWire, HarnessAccountKindWire, MachineHandoffPublicKeyWire,
    MachineHarnessSnapshotWire, OnboardingChallengeWire, OnboardingMethodWire, ProfileLabelWire,
    SealedHandoffEnvelopeWire, SetMachineProfilePolicy, WorkspaceExtensionBundleWire,
    WorkspaceExtensionProjectionRecordWire,
    person_wire_codec::{person_wire_record, person_wire_union},
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId, UnixMillis};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use workspace_ids::{MachineId, RequestId, RouterRunId};

person_wire_record! {
    pub struct HarnessMachineTarget {
        pub organization_id: OrganizationId,
        pub machine_id: MachineId,
        pub enrollment_id: EnrollmentId,
        pub router_run_id: RouterRunId,
    }
}

person_wire_record! {
    pub struct RegisterMachineHandoffKey {
        pub operation_id: RequestId,
        pub key: MachineHandoffPublicKeyWire,
    }
}

person_wire_record! {
    pub struct PublishMachineHarnessSnapshot {
        pub snapshot: MachineHarnessSnapshotWire,
    }
}

person_wire_record! {
    pub struct ReportMachineOnboardingChallenge {
        pub ceremony_id: CeremonyIdWire,
        pub challenge: OnboardingChallengeWire,
    }
}

person_wire_union! {
    tag = "kind";
    pub enum OnboardingSettlementWire {
        Completed { profile_id: AccountProfileIdWire },
        Failed { error_code: String },
        Cancelled {},
        Expired {},
        UnknownOutcome {},
    }
}

person_wire_record! {
    pub struct SettleMachineOnboardingCeremony {
        pub ceremony_id: CeremonyIdWire,
        pub outcome: OnboardingSettlementWire,
    }
}

person_wire_record! {
    pub struct ReportWorkspaceExtensionProjection {
        pub projection: WorkspaceExtensionProjectionRecordWire,
    }
}

person_wire_record! {
    pub struct ApplyMachineProfilePolicy {
        pub policy: SetMachineProfilePolicy,
    }
}

person_wire_record! {
    pub struct BeginMachineOnboarding {
        pub ceremony_id: CeremonyIdWire,
        pub harness: HarnessAccountKindWire,
        pub method: OnboardingMethodWire,
        pub profile_label: ProfileLabelWire,
        pub target_profile_id: Option<AccountProfileIdWire> => "serde::Deserialize::deserialize",
        pub expires_at_ms: UnixMillis,
    }
}

person_wire_record! {
    pub struct SubmitMachineOnboardingEnvelope {
        pub envelope: SealedHandoffEnvelopeWire,
    }
}

person_wire_record! {
    pub struct CancelMachineOnboarding {
        pub ceremony_id: CeremonyIdWire,
    }
}

person_wire_record! {
    pub struct SyncWorkspaceExtensions {
        pub operation_id: RequestId,
        pub harness: HarnessAccountKindWire,
        pub bundle: WorkspaceExtensionBundleWire,
    }
}

macro_rules! machine_calls {
    ($($marker:ident: $request:ident => $reply:ident, $reason:ident { $($case:ident),+ }),+ $(,)?) => {$(
        pub struct $marker;
        impl Rpc for $marker {
            type Target = HarnessMachineTarget;
            type Request = $request;
            type Reply = $reply;
        }
        impl IndependentReplyRpc for $marker {}
        person_wire_union! {
            tag = "kind";
            pub enum $reason {
                NotPermitted {}, AuthorityLapsed {}, $($case {}),+
            }
        }
        person_wire_union! {
            tag = "result";
            pub enum $reply {
                Accepted {},
                Refused { reason: $reason },
            }
        }
    )+};
}
machine_calls! {
    RegisterMachineHandoffKeyRpc: RegisterMachineHandoffKey => RegisterMachineHandoffKeyReply, RegisterMachineHandoffKeyRefusal {
        HandoffKeyAlreadyRegistered, InvalidHandoffKey
    },
    PublishMachineHarnessSnapshotRpc: PublishMachineHarnessSnapshot => PublishMachineHarnessSnapshotReply, PublishMachineHarnessSnapshotRefusal {
        StaleSnapshot, InvalidSnapshot
    },
    ReportMachineOnboardingChallengeRpc: ReportMachineOnboardingChallenge => ReportMachineOnboardingChallengeReply, ReportMachineOnboardingChallengeRefusal {
        CeremonyNotFound, CeremonyExpired, CeremonyNotReady, InvalidChallenge
    },
    SettleMachineOnboardingCeremonyRpc: SettleMachineOnboardingCeremony => SettleMachineOnboardingCeremonyReply, SettleMachineOnboardingCeremonyRefusal {
        CeremonyNotFound, CeremonyExpired, CeremonyNotReady
    },
    ReportWorkspaceExtensionProjectionRpc: ReportWorkspaceExtensionProjection => ReportWorkspaceExtensionProjectionReply, ReportWorkspaceExtensionProjectionRefusal {
        WorkspaceNotFound, MachineNotAllowed, RevisionConflict
    },
    ApplyMachineProfilePolicyRpc: ApplyMachineProfilePolicy => ApplyMachineProfilePolicyReply, ApplyMachineProfilePolicyRefusal {
        ProfileNotFound, InvalidWeeklyQuotaFloor, CursorFloorUnsupported
    },
    BeginMachineOnboardingRpc: BeginMachineOnboarding => BeginMachineOnboardingReply, BeginMachineOnboardingRefusal {
        CeremonyAlreadyActive, CeremonyExpired, HandoffKeyNotRegistered
    },
    SubmitMachineOnboardingEnvelopeRpc: SubmitMachineOnboardingEnvelope => SubmitMachineOnboardingEnvelopeReply, SubmitMachineOnboardingEnvelopeRefusal {
        CeremonyNotFound, CeremonyExpired, InvalidEnvelope, UnsupportedAlgorithm
    },
    CancelMachineOnboardingRpc: CancelMachineOnboarding => CancelMachineOnboardingReply, CancelMachineOnboardingRefusal {
        CeremonyNotFound, CeremonyExpired
    },
    SyncWorkspaceExtensionsRpc: SyncWorkspaceExtensions => SyncWorkspaceExtensionsReply, SyncWorkspaceExtensionsRefusal {
        RevisionConflict, InvalidSkillBundle, MachineCapabilityUnsupported
    },
}
