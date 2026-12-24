use super::ID;
use switchboard_account_contracts::AccountProfileId;
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyAccountKey, CustodyError, CustodyStoreId, DataKeyCreation,
    EnrollmentRowContext, EnrollmentRowCredential, EnrollmentRowSealer, HarnessToken,
    HarnessTokenContext, HarnessTokenSealer, SealedFileCustodyBackend, SecretCustodyBackend,
    SessionSecret, SessionSecretContext, SessionSecretSealer, WriteOutcome,
};
use zeroize::Zeroizing;

const OTHER: &str = "018f0011-2233-7444-8555-66778899aabc";

fn custody(dir: &tempfile::TempDir) -> CoreDataKeyCustody<SealedFileCustodyBackend> {
    let backend = SealedFileCustodyBackend::open(dir.path().join("state"), 123).unwrap();
    let id = backend.store_id();
    CoreDataKeyCustody::new(backend, id)
}

#[test]
fn enrollment_and_session_sealers_require_their_exact_row_and_domain() {
    let dir = tempfile::tempdir().unwrap();
    let custody = custody(&dir);
    assert!(matches!(
        SessionSecretSealer::load(&custody),
        Err(CustodyError::KeyMissing)
    ));
    assert!(matches!(
        custody.load(DataKeyCreation::MustExist),
        Err(CustodyError::KeyMissing)
    ));
    let enrollment =
        EnrollmentRowSealer::from_key(custody.load(DataKeyCreation::MayCreate).unwrap());
    let session = SessionSecretSealer::load(&custody).unwrap();
    let row = EnrollmentRowContext::new(ID, ID, ID, "origin", 1).unwrap();
    let context = SessionSecretContext::new(ID, ID, "agent", ID).unwrap();
    let refresh = EnrollmentRowCredential::copy_from("refresh").unwrap();
    let secret = SessionSecret::copy_from("session").unwrap();
    let sealed = enrollment.seal(&row, &refresh).unwrap();
    let session_bytes = session.seal(&context, &secret).unwrap();
    assert_eq!(sealed[0], 1);
    assert_eq!(sealed.len(), 29 + 7);
    assert_eq!(
        enrollment.open(&row, &sealed).unwrap().expose_bytes(),
        b"refresh"
    );
    assert_eq!(
        session
            .open(&context, &session_bytes)
            .unwrap()
            .expose_secret(),
        "session"
    );
    assert!(session.open(&context, &sealed).is_err());
    assert!(enrollment.open(&row, &session_bytes).is_err());
    for (m, o, e, origin, generation) in [
        (OTHER, ID, ID, "origin", 1),
        (ID, OTHER, ID, "origin", 1),
        (ID, ID, OTHER, "origin", 1),
        (ID, ID, ID, "other", 1),
        (ID, ID, ID, "origin", 2),
    ] {
        assert!(
            enrollment
                .open(
                    &EnrollmentRowContext::new(m, o, e, origin, generation).unwrap(),
                    &sealed
                )
                .is_err()
        );
    }
    for (m, e, a, c) in [
        (OTHER, ID, "agent", ID),
        (ID, OTHER, "agent", ID),
        (ID, ID, "other", ID),
        (ID, ID, "agent", OTHER),
    ] {
        assert!(
            session
                .open(
                    &SessionSecretContext::new(m, e, a, c).unwrap(),
                    &session_bytes
                )
                .is_err()
        );
    }
    assert!(SessionSecretContext::new(ID, ID, "", ID).is_err());
    assert!(SessionSecretContext::new(ID, ID, "agent", &ID.to_uppercase()).is_err());
    assert!(EnrollmentRowContext::new(ID, ID, ID, "", 1).is_err());
    assert!(EnrollmentRowContext::new(ID, "bad", ID, "origin", 1).is_err());
    assert!(EnrollmentRowCredential::copy_from("").is_none());
    assert!(SessionSecret::copy_from("").is_none());
    let account = CustodyAccountKey::core_data_key(custody.backend().store_id());
    custody
        .backend()
        .put_secret(&account, b"truncated")
        .unwrap();
    assert!(matches!(
        custody.load(DataKeyCreation::MayCreate),
        Err(CustodyError::InvalidKey)
    ));
    custody.backend().delete_secret(&account).unwrap();
    assert!(matches!(
        SessionSecretSealer::load(&custody),
        Err(CustodyError::KeyMissing)
    ));
}

#[test]
fn personal_token_binds_profile_harness_kind_and_revision_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let first = custody(&dir);
    let profile = AccountProfileId::try_from(ID.to_owned()).unwrap();
    let other = AccountProfileId::try_from(OTHER.to_owned()).unwrap();
    let context = HarnessTokenContext::new(profile, "claude", "setup", 5).unwrap();
    let sealer = HarnessTokenSealer::from_key(first.load(DataKeyCreation::MayCreate).unwrap());
    let token = HarnessToken::copy_from("personal").unwrap();
    let sealed = sealer.seal(&context, &token).unwrap();
    assert_eq!(
        sealer.open(&context, &sealed).unwrap().expose_secret(),
        "personal"
    );
    for (id, harness, kind, revision) in [
        (other, "claude", "setup", 5),
        (profile, "other", "setup", 5),
        (profile, "claude", "api", 5),
        (profile, "claude", "setup", 6),
    ] {
        assert!(
            sealer
                .open(
                    &HarnessTokenContext::new(id, harness, kind, revision).unwrap(),
                    &sealed
                )
                .is_err()
        );
    }
    assert!(HarnessTokenContext::new(profile, "", "api", 0).is_err());
    assert!(HarnessTokenContext::new(profile, "claude", "", 0).is_err());
    assert!(HarnessToken::copy_from("").is_none());
    assert_eq!(format!("{token:?}"), "[redacted]");
    sealer
        .store_sealed_token(first.backend(), &context, &token)
        .unwrap();
    let raw = first
        .backend()
        .read_secret(&CustodyAccountKey::harness_token(profile))
        .unwrap()
        .unwrap();
    assert_ne!(raw.as_slice(), token.expose_bytes());
    let reopened = custody(&dir);
    let reader = HarnessTokenSealer::from_key(reopened.load(DataKeyCreation::MustExist).unwrap());
    assert_eq!(
        reader
            .load_sealed_token(reopened.backend(), &context)
            .unwrap()
            .unwrap()
            .expose_secret(),
        "personal"
    );
    assert!(
        reader
            .delete_sealed_token(reopened.backend(), profile)
            .unwrap()
    );
    assert!(
        reader
            .load_sealed_token(reopened.backend(), &context)
            .unwrap()
            .is_none()
    );
}

struct ConcurrentWinner(SealedFileCustodyBackend);
impl SecretCustodyBackend for ConcurrentWinner {
    fn read_secret(
        &self,
        account: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        self.0.read_secret(account)
    }
    fn write_secret_if_absent(
        &self,
        account: &CustodyAccountKey,
        _secret: &[u8],
    ) -> Result<WriteOutcome, CustodyError> {
        self.0.put_secret(account, &[42; 32])?;
        Ok(WriteOutcome::AlreadyPresent)
    }
    fn put_secret(&self, account: &CustodyAccountKey, secret: &[u8]) -> Result<(), CustodyError> {
        self.0.put_secret(account, secret)
    }
    fn delete_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError> {
        self.0.delete_secret(account)
    }
    fn durability(&self) -> switchboard_credential_custody::CustodyDurability {
        self.0.durability()
    }
}

#[test]
fn losing_provisioner_uses_the_persisted_key() {
    let dir = tempfile::tempdir().unwrap();
    let backend =
        ConcurrentWinner(SealedFileCustodyBackend::open(dir.path().join("volume"), 123).unwrap());
    let id = CustodyStoreId::generate(123).unwrap();
    let keys = CoreDataKeyCustody::new(backend, id);
    let writer = EnrollmentRowSealer::from_key(keys.load(DataKeyCreation::MayCreate).unwrap());
    let reader = EnrollmentRowSealer::from_key(keys.load(DataKeyCreation::MustExist).unwrap());
    let row = EnrollmentRowContext::new(ID, ID, ID, "origin", 1).unwrap();
    let sealed = writer
        .seal(&row, &EnrollmentRowCredential::copy_from("won").unwrap())
        .unwrap();
    assert_eq!(reader.open(&row, &sealed).unwrap().expose_secret(), "won");
}
