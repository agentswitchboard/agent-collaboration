use super::{
    KeyAlgorithm, KeyPurpose, KeyState, KeyValidationStatus, TicketKeyEntry, TicketKeySetError,
    ValidatedTicketKeySet,
};
use crate::identifiers::TicketKeyId;
use crate::ticket::{ML_DSA_65_PUBLIC_KEY_BYTES, TicketAlgorithm};

fn kid(tail: u8) -> TicketKeyId {
    TicketKeyId::from_bytes([
        0x01, 0xa2, 0x57, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        tail,
    ])
    .unwrap()
}

fn valid_entry(id: TicketKeyId, state: KeyState) -> TicketKeyEntry {
    TicketKeyEntry {
        kid: id,
        algorithm: KeyAlgorithm::MlDsa65,
        purpose: KeyPurpose::WorkspaceCapabilityTicket,
        state,
        public_key: vec![0x42; ML_DSA_65_PUBLIC_KEY_BYTES],
        validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
    }
}

#[test]
fn atomic_key_set_validation_rejects_whole_set_on_any_bad_entry() {
    let k1 = kid(1);
    let k2 = kid(2);

    let ok = ValidatedTicketKeySet::try_new(
        9,
        [
            valid_entry(k1, KeyState::Active),
            valid_entry(k2, KeyState::Staged),
        ],
    )
    .unwrap();
    assert_eq!(ok.generation(), 9);
    assert_eq!(ok.len(), 2);
    assert!(!ok.is_empty());

    assert_eq!(
        ValidatedTicketKeySet::try_new(
            10,
            [
                valid_entry(k1, KeyState::Active),
                valid_entry(k1, KeyState::Grace)
            ],
        ),
        Err(TicketKeySetError::DuplicateKeyId { kid: k1 })
    );

    let mut non_ml_dsa = valid_entry(k2, KeyState::Active);
    non_ml_dsa.algorithm = KeyAlgorithm::Unsupported(0x02);
    assert_eq!(
        ValidatedTicketKeySet::try_new(10, [valid_entry(k1, KeyState::Active), non_ml_dsa]),
        Err(TicketKeySetError::UnsupportedAlgorithm { kid: k2 })
    );

    let mut unvalidated = valid_entry(k2, KeyState::Active);
    unvalidated.validation = KeyValidationStatus::Unvalidated;
    assert_eq!(
        ValidatedTicketKeySet::try_new(10, [valid_entry(k1, KeyState::Active), unvalidated]),
        Err(TicketKeySetError::UnvalidatedKey { kid: k2 })
    );

    for bad_len in [
        0,
        32,
        ML_DSA_65_PUBLIC_KEY_BYTES - 1,
        ML_DSA_65_PUBLIC_KEY_BYTES + 1,
    ] {
        let mut wrong_len = valid_entry(k2, KeyState::Active);
        wrong_len.public_key = vec![0x11; bad_len];
        assert_eq!(
            ValidatedTicketKeySet::try_new(10, [valid_entry(k1, KeyState::Active), wrong_len]),
            Err(TicketKeySetError::InvalidPublicKeyLength {
                kid: k2,
                actual: bad_len,
            })
        );
    }
}

#[test]
fn downgrade_fence_permits_only_staged_active_or_grace_ticket_keys() {
    let states = [
        (KeyState::Staged, true),
        (KeyState::Active, true),
        (KeyState::Grace, true),
        (KeyState::Retired, false),
        (KeyState::Revoked, false),
    ];
    for (index, (state, expected_usable)) in states.into_iter().enumerate() {
        let id = kid(u8::try_from(index + 1).unwrap());
        let set = ValidatedTicketKeySet::try_new(1, [valid_entry(id, state)]).unwrap();
        let key = set.get(id).unwrap();
        assert_eq!(
            key.is_usable_for_ticket(TicketAlgorithm::MlDsa65),
            expected_usable,
            "state {state:?}"
        );

        let mut wrong_purpose = valid_entry(id, state);
        wrong_purpose.purpose = KeyPurpose::Other;
        let wrong_set = ValidatedTicketKeySet::try_new(1, [wrong_purpose]).unwrap();
        assert!(
            !wrong_set
                .get(id)
                .unwrap()
                .is_usable_for_ticket(TicketAlgorithm::MlDsa65),
            "wrong purpose must always be refused even in {state:?}"
        );
    }
}
