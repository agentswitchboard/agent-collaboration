use super::{KeychainAccessError, validate_item};
use security_framework::os::macos::keychain::SecKeychain;

fn unavailable(error: security_framework::base::Error) -> KeychainAccessError {
    tracing::warn!(
        failure_class = "keychain_operation",
        os_status = error.code(),
        "Keychain unavailable"
    );
    KeychainAccessError::Unavailable
}

fn write_item(
    keychain: &SecKeychain,
    service: &str,
    account: &str,
    secret: &[u8],
    replace: bool,
) -> Result<(), KeychainAccessError> {
    validate_item(service, account)?;
    u32::try_from(secret.len()).map_err(|_| KeychainAccessError::Unavailable)?;
    match keychain.add_generic_password(service, account, secret) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == -25299 => {
            if !replace {
                return Err(KeychainAccessError::AlreadyExists);
            }
            let (_, mut item) = keychain
                .find_generic_password(service, account)
                .map_err(unavailable)?;
            item.set_password(secret).map_err(unavailable)
        }
        Err(e) => Err(unavailable(e)),
    }
}

fn delete_item(
    keychain: &SecKeychain,
    service: &str,
    account: &str,
) -> Result<bool, KeychainAccessError> {
    validate_item(service, account)?;
    use security_framework::item::{ItemClass, ItemSearchOptions};
    let mut query = ItemSearchOptions::new();
    let keys = [keychain.clone()];
    query
        .keychains(&keys)
        .class(ItemClass::generic_password())
        .service(service)
        .account(account);
    match query.delete() {
        Ok(()) => Ok(true),
        Err(e) if e.code() == -25300 => Ok(false),
        Err(e) => Err(unavailable(e)),
    }
}

#[cfg(not(any(test, feature = "keychain-test-guard")))]
mod platform {
    use super::{SecKeychain, delete_item, unavailable, validate_item, write_item};
    use crate::{
        error::KeychainAccessError,
        keychain_backend::{KeychainAccess, PlatformKeychainAccess},
    };
    use apple_native_keyring_store::keychain::{Cred, MacKeychainDomain};
    use security_framework::os::macos::keychain::SecPreferencesDomain;
    use zeroize::Zeroizing;

    fn user_keychain(service: &str, account: &str) -> Result<SecKeychain, KeychainAccessError> {
        validate_item(service, account)?;
        SecKeychain::default_for_domain(SecPreferencesDomain::User).map_err(unavailable)
    }

    fn read_failure(error: keyring_core::Error) -> KeychainAccessError {
        let status = if let keyring_core::Error::PlatformFailure(inner)
        | keyring_core::Error::NoStorageAccess(inner) = &error
        {
            inner
                .as_ref()
                .downcast_ref::<security_framework::base::Error>()
                .map(|e| e.code())
        } else {
            None
        };
        tracing::warn!(
            failure_class = "keychain_read",
            os_status = status,
            "Keychain unavailable"
        );
        KeychainAccessError::Unavailable
    }

    impl KeychainAccess for PlatformKeychainAccess {
        fn read_secret(
            &self,
            service: &str,
            account: &str,
        ) -> Result<Option<Zeroizing<Vec<u8>>>, KeychainAccessError> {
            validate_item(service, account)?;
            let entry =
                Cred::build(MacKeychainDomain::User, service, account).map_err(read_failure)?;
            match entry.get_secret() {
                Ok(secret) => Ok(Some(Zeroizing::new(secret))),
                Err(keyring_core::Error::NoEntry) => Ok(None),
                Err(error) => Err(read_failure(error)),
            }
        }
        fn add_secret(
            &self,
            service: &str,
            account: &str,
            secret: &[u8],
        ) -> Result<(), KeychainAccessError> {
            write_item(
                &user_keychain(service, account)?,
                service,
                account,
                secret,
                false,
            )
        }
        fn put_secret(
            &self,
            service: &str,
            account: &str,
            secret: &[u8],
        ) -> Result<(), KeychainAccessError> {
            write_item(
                &user_keychain(service, account)?,
                service,
                account,
                secret,
                true,
            )
        }
        fn delete_secret(&self, service: &str, account: &str) -> Result<bool, KeychainAccessError> {
            delete_item(&user_keychain(service, account)?, service, account)
        }
    }
}

#[cfg(test)]
#[path = "macos_keychain_test.rs"]
mod tests;
