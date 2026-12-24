use super::{HostResult, host_context::private_file, launch_options::LaunchMode};
use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};
use zeroize::Zeroizing;
struct FileFixtureKey(Zeroizing<[u8; 32]>);
impl KeychainAccess for FileFixtureKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(self.0.to_vec()))
    }
    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}
pub(super) fn session_custody(run: &Path, mode: LaunchMode) -> HostResult<KeychainDataKeyCustody> {
    let path = run.join("fixture-data-key.bin");
    let mut bytes = Zeroizing::new([0; 32]);
    match mode {
        LaunchMode::Fresh => {
            getrandom::fill(bytes.as_mut()).map_err(|_| "fixture randomness unavailable")?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            file.write_all(bytes.as_ref())?;
            file.sync_all()?;
        }
        LaunchMode::Resume => {
            let mut file = private_file(&path)?;
            if file.metadata()?.len() != 32 {
                return Err("invalid fixture key size".into());
            }
            file.read_exact(bytes.as_mut())?;
        }
    }
    Ok(KeychainDataKeyCustody::with_keychain(
        run.join("router-root/secrets"),
        Arc::new(FileFixtureKey(bytes)),
    ))
}
#[cfg(test)]
#[path = "fixture_keychain_test.rs"]
mod tests;
