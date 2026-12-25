use super::*;
use collaboration_protocol::SessionId;
use switchboard_session_store_contracts::SessionStoreError;

#[test]
fn setting_save_receipt_distinguishes_lost_replies_from_definite_failures() {
    use SessionStoreWaitError::{EarlierOutcomeUnknown, Elapsed, Stopped, Store};

    let session_id = SessionId::try_from("choice-session".to_owned()).expect("session id");
    let operation = uuid::Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_0001);
    for (receipt, expected) in [
        (Ok(SessionStoreSettlement::ChoiceSaved), SettingSave::Saved),
        (Ok(SessionStoreSettlement::ModeSaved), SettingSave::Saved),
        (
            Err(Elapsed),
            SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
        ),
        (
            Err(Stopped),
            SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
        ),
        (
            Err(EarlierOutcomeUnknown { operation }),
            SettingSave::NotSaved(SettingSaveRefusal::EarlierOutcomeUnknown),
        ),
        (
            Err(Store(SessionStoreError::CommitOutcomeUnknown)),
            SettingSave::Unconfirmed(SettingSavePending::Database),
        ),
        (
            Err(Store(SessionStoreError::InvalidIdentity)),
            SettingSave::NotSaved(SettingSaveRefusal::DamagedRecord),
        ),
        (
            Err(Store(SessionStoreError::InvalidRecord)),
            SettingSave::NotSaved(SettingSaveRefusal::DamagedRecord),
        ),
        (
            Err(Store(SessionStoreError::NotFound)),
            SettingSave::NotSaved(SettingSaveRefusal::MissingRecord),
        ),
        (
            Err(Store(SessionStoreError::TransitionConflict)),
            SettingSave::NotSaved(SettingSaveRefusal::ChangedRecord),
        ),
        (
            Err(Store(SessionStoreError::SessionIdCollision)),
            SettingSave::NotSaved(SettingSaveRefusal::ChangedRecord),
        ),
    ] {
        let case = format!("{receipt:?}");
        let save = setting_save_receipt(session_id.clone(), ProviderSettingKind::Model, receipt);
        assert_eq!(save, expected, "{case}");
    }
}
