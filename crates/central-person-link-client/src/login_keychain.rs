use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use core_foundation::data::CFData;
use ring::digest::{self, SHA512};
use security_framework::{
    item::{
        ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, ItemUpdateOptions,
        ItemUpdateValue, Location, update_item,
    },
    os::macos::keychain::{SecKeychain, SecPreferencesDomain},
};
use zeroize::Zeroizing;

use crate::{FleetCredentialError, FleetCredentialStore, FleetTarget};

#[cfg(debug_assertions)]
const FLEET_SERVICE: &str = "dev.shravansunder.codex-router.central-login.debug";
#[cfg(not(debug_assertions))]
const FLEET_SERVICE: &str = "dev.shravansunder.codex-router.central-login";

/// The home directory holding each build flavour's refresh locks, split like `FLEET_SERVICE`.
#[cfg(debug_assertions)]
const REFRESH_LOCK_DIRECTORY: &str = ".codex-router-debug";
#[cfg(not(debug_assertions))]
const REFRESH_LOCK_DIRECTORY: &str = ".codex-router";

const ITEM_NOT_FOUND: i32 = -25300;
const DUPLICATE_ITEM: i32 = -25299;

pub struct LoginKeychainCredential {
    account: String,
    refresh_lock: PathBuf,
}

impl LoginKeychainCredential {
    /// The item for `target`. Its refresh lock lives under `home`, keyed to the
    /// item alone, so every process using this item takes the same lock.
    pub fn for_target(target: &FleetTarget, home: &Path) -> Self {
        let account = format!("{}|{}", target.issuer(), target.client_id());
        let refresh_lock = home
            .join(REFRESH_LOCK_DIRECTORY)
            .join(format!("central-login-{}.lock", refresh_lock_tag(&account)));
        Self {
            account,
            refresh_lock,
        }
    }

    fn load_from(
        &self,
        keychain: &SecKeychain,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        match keychain.find_generic_password(FLEET_SERVICE, &self.account) {
            Ok((secret, _)) => Ok(Some(Zeroizing::new(secret.as_ref().to_vec()))),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(FleetCredentialError::Read),
        }
    }

    fn save_in(
        &self,
        keychain: &SecKeychain,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        // The label is an equality key for the item value. Security matches and replaces both
        // attributes in a single operation, including across separately running CLI processes.
        let replacement_label = version_label(replacement);
        let replacement_data = CFData::from_buffer(replacement);
        let result = match expected {
            Some(expected) => {
                let mut search = ItemSearchOptions::new();
                search
                    .keychains(std::slice::from_ref(keychain))
                    .class(ItemClass::generic_password())
                    .service(FLEET_SERVICE)
                    .account(&self.account)
                    .label(&version_label(expected));
                let mut update = ItemUpdateOptions::new();
                update
                    .set_label(replacement_label)
                    .set_value(ItemUpdateValue::Data(replacement_data));
                update_item(&search, &update)
            }
            None => ItemAddOptions::new(ItemAddValue::Data {
                class: ItemClass::generic_password(),
                data: replacement_data,
            })
            .set_location(Location::FileKeychain(keychain.clone()))
            .set_service(FLEET_SERVICE)
            .set_account_name(&self.account)
            .set_label(replacement_label)
            .add(),
        };
        result.map_err(|error| match error.code() {
            ITEM_NOT_FOUND | DUPLICATE_ITEM => FleetCredentialError::Changed,
            _ => FleetCredentialError::Save,
        })
    }
}

impl FleetCredentialStore for LoginKeychainCredential {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        self.load_from(&login_keychain().map_err(|_| FleetCredentialError::Read)?)
    }

    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        self.save_in(
            &login_keychain().map_err(|_| FleetCredentialError::Save)?,
            expected,
            replacement,
        )
    }

    fn refresh_lock_path(&self) -> &Path {
        &self.refresh_lock
    }
}

fn refresh_lock_tag(account: &str) -> String {
    let mut hash = digest::Context::new(&SHA512);
    hash.update(b"switchboard/central-login-refresh-lock/v1\0");
    hash.update(account.as_bytes());
    hash.finish()
        .as_ref()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sha512_base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(digest::digest(&SHA512, bytes))
}

fn version_label(credential: &[u8]) -> String {
    format!("{FLEET_SERVICE}:{}", sha512_base64url(credential))
}

fn login_keychain() -> security_framework::base::Result<SecKeychain> {
    SecKeychain::default_for_domain(SecPreferencesDomain::User)
}

#[cfg(test)]
#[path = "login_keychain_test.rs"]
mod tests;
