use super::{
    AccountProfileIdWire, AeadCiphertext, CeremonyIdWire, DeviceUserCode, HandoffNonce,
    HarnessAccountKindWire, KemCiphertext, MachineKeyIdWire, MlDsaPublicKey, MlDsaSignature,
    MlKemEncapsulationKey, ProfileLabelWire, person_wire_record, person_wire_union,
};
use fleet_identity_protocol::{EnrollmentId, UnixMillis};
use std::num::NonZeroU32;
use workspace_ids::{MachineId, RequestId};

wire_tags!(OnboardingMethodWire {
    DeviceCode,
    BrowserCodePaste,
    SetupToken,
    NativeApiKey
});
wire_tags!(OnboardingCeremonyStateWire {
    PendingChallenge,
    ChallengeReady,
    EnvelopeRelayed,
    Completed,
    Cancelled,
    Expired,
    Failed,
    MacOffline,
    UnknownOutcome
});
wire_tags!(HandoffAlgorithmWire {
    #[serde(rename = "ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2")]
    V2,
});

person_wire_record! {
    pub struct MachineHandoffPublicKeyWire {
        pub enrollment_id: EnrollmentId,
        pub kid: MachineKeyIdWire,
        pub ml_dsa_65_public_key_b64: MlDsaPublicKey,
    }
}

person_wire_record! {
    pub struct SealedHandoffEnvelopeWire {
        pub ceremony_id: CeremonyIdWire,
        pub algorithm: HandoffAlgorithmWire,
        pub kem_ciphertext_b64: KemCiphertext,
        pub nonce_b64: HandoffNonce,
        pub aead_ciphertext_b64: AeadCiphertext,
    }
}

person_wire_union! {
    tag = "kind";
    pub enum OnboardingChallengeWire {
        SealedMachineHandoff {
            ceremony_id: CeremonyIdWire,
            machine_id: MachineId,
            harness: HarnessAccountKindWire,
            kid: MachineKeyIdWire,
            method: OnboardingMethodWire,
            authorization_uri: Option<String> => "serde::Deserialize::deserialize",
            expires_at_ms: UnixMillis,
            algorithm: HandoffAlgorithmWire,
            ephemeral_ml_kem_768_ek_b64: MlKemEncapsulationKey,
            ml_dsa_65_signature_b64: MlDsaSignature,
        },
        SignedDeviceCode {
            ceremony_id: CeremonyIdWire,
            machine_id: MachineId,
            harness: HarnessAccountKindWire,
            kid: MachineKeyIdWire,
            verification_uri: String,
            user_code: DeviceUserCode,
            expires_at_ms: UnixMillis,
            ml_dsa_65_signature_b64: MlDsaSignature,
        },
        LocalCliInstruction { command_hint: String },
    }
}

person_wire_union! {
    tag = "operation";
    pub enum MachineOnboardingOp {
        Begin {
            operation_id: RequestId,
            machine_id: MachineId,
            harness: HarnessAccountKindWire,
            method: OnboardingMethodWire,
            profile_label: ProfileLabelWire,
            target_profile_id: Option<AccountProfileIdWire> => "serde::Deserialize::deserialize",
            expires_in_seconds: Option<u32> => "serde::Deserialize::deserialize",
        },
        SubmitEnvelope {
            operation_id: RequestId,
            ceremony_id: CeremonyIdWire,
            envelope: SealedHandoffEnvelopeWire,
        },
        Cancel {
            operation_id: RequestId,
            ceremony_id: CeremonyIdWire,
        },
        ReadStatus { ceremony_id: CeremonyIdWire },
    }
}

person_wire_union! {
    tag = "kind";
    pub enum MachineOnboardingRefusal {
        NotPermitted {},
        AuthorityLapsed {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        NotMachineOwner {},
        MachineNotFound {},
        MachineOffline {},
        MachineCapabilityUnsupported {},
        CeremonyAlreadyActive {},
        CeremonyNotFound {},
        CeremonyExpired {},
        CeremonyNotReady {},
        InvalidEnvelope {},
        UnsupportedAlgorithm {},
        HandoffKeyNotRegistered {},
    }
}

person_wire_union! {
    tag = "result";
    pub enum MachineOnboardingReply {
        Status {
            ceremony_id: CeremonyIdWire,
            state: OnboardingCeremonyStateWire,
            expires_at_ms: UnixMillis,
            challenge: Option<Box<OnboardingChallengeWire>> => "serde::Deserialize::deserialize",
            last_error_code: Option<String> => "serde::Deserialize::deserialize",
        },
        Refused { reason: MachineOnboardingRefusal },
    }
}
