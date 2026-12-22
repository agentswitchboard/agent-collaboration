use std::path::{Path, PathBuf};

use aws_lc_rs::digest::{self, SHA512};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use core_foundation::data::CFData;
use security_framework::{
    item::{
        ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, ItemUpdateOptions,
        ItemUpdateValue, Location, SearchResult, update_item,
    },
    os::macos::keychain::{SecKeychain, SecPreferencesDomain},
};
use zeroize::Zeroizing;

use crate::{
    ExpectedCredential, FleetCredentialError, FleetCredentialStore, FleetTarget, LoadedCredential,
};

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
const MAX_CONSISTENT_LOAD_ATTEMPTS: usize = 4;

enum ItemLabel {
    MissingItem,
    Unlabeled,
    Labeled(String),
}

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

    fn item_search(&self, keychain: &SecKeychain) -> ItemSearchOptions {
        let mut search = ItemSearchOptions::new();
        search
            .keychains(std::slice::from_ref(keychain))
            .class(ItemClass::generic_password())
            .service(FLEET_SERVICE)
            .account(&self.account);
        search
    }

    fn item_label(&self, keychain: &SecKeychain) -> Result<ItemLabel, FleetCredentialError> {
        // Keep password data out of the plain strings produced by simplify_dict.
        let results = match self.item_search(keychain).load_attributes(true).search() {
            Ok(results) => results,
            Err(error) if error.code() == ITEM_NOT_FOUND => return Ok(ItemLabel::MissingItem),
            Err(_) => return Err(FleetCredentialError::Read),
        };
        let attributes = results
            .iter()
            .find_map(SearchResult::simplify_dict)
            .ok_or(FleetCredentialError::Read)?;
        // macOS defaults an omitted kSecAttrLabel to kSecAttrService. Only
        // {FLEET_SERVICE}:<digest> identifies a CAS version. Observed refuses
        // other labels as unlabeled, so only explicit login can replace them.
        let version = attributes
            .get("labl")
            .filter(|label| is_version_label(label));
        Ok(match version {
            Some(label) => ItemLabel::Labeled(label.clone()),
            None => ItemLabel::Unlabeled,
        })
    }

    fn load_from(
        &self,
        keychain: &SecKeychain,
    ) -> Result<Option<LoadedCredential>, FleetCredentialError> {
        for _ in 0..MAX_CONSISTENT_LOAD_ATTEMPTS {
            match self.item_label(keychain)? {
                ItemLabel::MissingItem => return Ok(None),
                ItemLabel::Labeled(label) => {
                    // Bind the data read to the observed version, retrying if it changed.
                    let mut search = self.item_search(keychain);
                    let results = match search.label(&label).load_data(true).search() {
                        Ok(results) => results,
                        Err(error) if error.code() == ITEM_NOT_FOUND => continue,
                        Err(_) => return Err(FleetCredentialError::Read),
                    };
                    let bytes = results
                        .into_iter()
                        .find_map(|result| match result {
                            SearchResult::Data(bytes) => Some(Zeroizing::new(bytes)),
                            _ => None,
                        })
                        .ok_or(FleetCredentialError::Read)?;
                    return Ok(Some(LoadedCredential {
                        bytes,
                        observed_label: Some(label),
                    }));
                }
                ItemLabel::Unlabeled => {
                    let (secret, _) =
                        match keychain.find_generic_password(FLEET_SERVICE, &self.account) {
                            Ok(found) => found,
                            Err(error) if error.code() == ITEM_NOT_FOUND => return Ok(None),
                            Err(_) => return Err(FleetCredentialError::Read),
                        };
                    if !matches!(self.item_label(keychain)?, ItemLabel::Unlabeled) {
                        continue;
                    }
                    return Ok(Some(LoadedCredential {
                        bytes: Zeroizing::new(secret.as_ref().to_vec()),
                        observed_label: None,
                    }));
                }
            }
        }
        Err(FleetCredentialError::Changed)
    }

    fn save_in(
        &self,
        keychain: &SecKeychain,
        expected: ExpectedCredential<'_>,
        replacement: &[u8],
    ) -> Result<LoadedCredential, FleetCredentialError> {
        let replacement_label = version_label(replacement);
        let replacement_data = CFData::from_buffer(replacement);
        let result = match expected {
            ExpectedCredential::Observed(loaded) if loaded.observed_label.is_none() => {
                return Err(FleetCredentialError::Changed);
            }
            ExpectedCredential::Observed(loaded) | ExpectedCredential::ReplaceExisting(loaded) => {
                let mut search = self.item_search(keychain);
                if let Some(label) = loaded.observed_label.as_deref() {
                    search.label(label);
                }
                let mut update = ItemUpdateOptions::new();
                update
                    .set_label(replacement_label.clone())
                    .set_value(ItemUpdateValue::Data(replacement_data));
                update_item(&search, &update)
            }
            ExpectedCredential::Absent => ItemAddOptions::new(ItemAddValue::Data {
                class: ItemClass::generic_password(),
                data: replacement_data,
            })
            .set_location(Location::FileKeychain(keychain.clone()))
            .set_service(FLEET_SERVICE)
            .set_account_name(&self.account)
            .set_label(replacement_label.as_str())
            .add(),
        };
        result.map_err(|error| match error.code() {
            ITEM_NOT_FOUND | DUPLICATE_ITEM => FleetCredentialError::Changed,
            _ => FleetCredentialError::Save,
        })?;
        Ok(LoadedCredential {
            bytes: Zeroizing::new(replacement.to_vec()),
            observed_label: Some(replacement_label),
        })
    }
}

impl FleetCredentialStore for LoginKeychainCredential {
    fn load(&self) -> Result<Option<LoadedCredential>, FleetCredentialError> {
        self.load_from(&login_keychain().map_err(|_| FleetCredentialError::Read)?)
    }

    fn compare_and_save(
        &self,
        expected: ExpectedCredential<'_>,
        replacement: &[u8],
    ) -> Result<LoadedCredential, FleetCredentialError> {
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

fn is_version_label(label: &str) -> bool {
    label
        .strip_prefix(FLEET_SERVICE)
        .and_then(|rest| rest.strip_prefix(':'))
        .is_some_and(|digest| {
            !digest.is_empty()
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
}

fn login_keychain() -> security_framework::base::Result<SecKeychain> {
    SecKeychain::default_for_domain(SecPreferencesDomain::User)
}

#[cfg(test)]
#[path = "login_keychain_test.rs"]
mod tests;
