use super::{
    AccountAuthState, AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome,
    DateTime, EnrolledPrincipal, ReauthResult, RegistryError, new_identity,
};
use crate::sqlite::AsyncSqliteStateStore;
#[tokio::test]
async fn principal_uniqueness_and_recovery_fence_survive_reopen() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("accounts.sqlite");
    let store = AsyncSqliteStateStore::open(&file).await.unwrap();
    let now = DateTime::from_timestamp(100, 0).unwrap();
    let id = AntigravityAccountId::new(now).unwrap();
    let label = AntigravityAccountLabel::parse("first").unwrap();
    let home = AntigravityProfileHome::parse(root.path()).unwrap();
    let principal = EnrolledPrincipal::from_status(" Example ").unwrap();
    store
        .register_antigravity_account(id, &label, &home, &principal, now)
        .await
        .unwrap();
    for (name, path, identity) in [
        ("first", "other", "different"),
        ("second", "", "different"),
        ("second", "other", "example"),
    ] {
        let path = if path.is_empty() {
            root.path().to_owned()
        } else {
            root.path().join(path)
        };
        let result = store
            .register_antigravity_account(
                AntigravityAccountId::new(now).unwrap(),
                &AntigravityAccountLabel::parse(name).unwrap(),
                &AntigravityProfileHome::parse(&path).unwrap(),
                &EnrolledPrincipal::from_status(identity).unwrap(),
                now,
            )
            .await;
        assert!(matches!(result, Err(RegistryError::Duplicate)));
    }
    let first = new_identity(now).unwrap();
    let second = new_identity(now).unwrap();
    store.begin_reauth(id, first, false, now).await.unwrap();
    assert!(matches!(
        store.begin_reauth(id, second, false, now).await,
        Err(RegistryError::Conflict)
    ));
    store.close().await.unwrap();
    let store = AsyncSqliteStateStore::open(&file).await.unwrap();
    store.begin_reauth(id, second, true, now).await.unwrap();
    assert!(matches!(
        store
            .finish_reauth(id, first, ReauthResult::Valid, now)
            .await,
        Err(RegistryError::Conflict)
    ));
    store
        .finish_reauth(id, second, ReauthResult::PrincipalMismatch, now)
        .await
        .unwrap();
    let fence = store.read_auth_fence(id).await.unwrap();
    assert_eq!(fence.state, AccountAuthState::PrincipalMismatch);
    assert_eq!(fence.revision, 3);
    sqlx::query("UPDATE antigravity_accounts SET auth_state='reauthenticating'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(matches!(
        store.antigravity_accounts().await,
        Err(RegistryError::Invalid("auth_state"))
    ));
    assert!(store.read_auth_fence(id).await.is_err());
}

#[test]
fn temporary_profiles_cannot_be_enrolled_but_remain_readable() {
    for path in ["/private/tmp", "/private/tmp/home", "/tmp", "/tmp/home"] {
        let home = std::path::Path::new(path);
        assert_eq!(
            AntigravityProfileHome::parse(home).is_err(),
            path.starts_with("/private/") || cfg!(target_os = "macos")
        );
        assert_eq!(
            AntigravityProfileHome::from_stored(home).unwrap().path(),
            home
        );
    }
    assert!(AntigravityProfileHome::parse(std::path::Path::new("/private/tmp-safe")).is_ok());
}
