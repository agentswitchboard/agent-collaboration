//! The first authenticated OAuth identity becomes the profile's sealed comparison key.
//! Only an absent binding can be created. An unreadable binding never permits rebinding.
use crate::{
    AntigravityAdapterError as Error, AntigravityHomeManager, profile_directory::effective_uid,
};
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
};
use switchboard_account_contracts::{AccountProfileId, LocalPrincipalDigest};
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyError, CustodyStoreId, DataKeyCreation, HarnessToken,
    HarnessTokenContext, HarnessTokenSealer, SecretCustodyBackend,
};

const BINDING: &str = ".switchboard-principal.sealed.v1";

fn check_file(file: &File) -> Result<(), Error> {
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != effective_uid()
        || meta.nlink() != 1
        || meta.mode() & 0o7777 != 0o600
    {
        return Err(Error::InvalidProfileDirectory {
            reason: "invalid principal binding",
        });
    }
    Ok(())
}

pub(crate) fn bind_or_load(
    homes: &AntigravityHomeManager,
    backend: &dyn SecretCustodyBackend,
    store: CustodyStoreId,
    profile: AccountProfileId,
    observed: &str,
) -> Result<LocalPrincipalDigest, Error> {
    let directory = homes.binding_directory(profile)?;
    fs2::FileExt::lock_exclusive(&directory)?;
    let context = HarnessTokenContext::new(profile, "antigravity", "oauth-principal", 1)?;
    let keys = CoreDataKeyCustody::new(backend, store);
    let flags = OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let token = match openat(&directory, BINDING, flags | OFlags::RDONLY, Mode::empty()) {
        Ok(fd) => {
            let file = File::from(fd);
            check_file(&file)?;
            let mut bytes = Vec::new();
            file.take(65537).read_to_end(&mut bytes)?;
            if bytes.len() > 65536 {
                return Err(CustodyError::InvalidSecret.into());
            }
            HarnessTokenSealer::from_key(keys.load(DataKeyCreation::MustExist)?)
                .open(&context, &bytes)?
        }
        Err(rustix::io::Errno::NOENT) => {
            let token = HarnessToken::copy_from(observed).ok_or(CustodyError::InvalidSecret)?;
            let bytes = HarnessTokenSealer::from_key(keys.load(DataKeyCreation::MayCreate)?)
                .seal(&context, &token)?;
            if bytes.len() > 65536 {
                return Err(CustodyError::InvalidSecret.into());
            }
            crate::atomic_file::write_atomically(&directory, BINDING, |file| {
                check_file(file)?;
                file.write_all(&bytes)?;
                Ok(())
            })?;
            token
        }
        Err(error) => return Err(std::io::Error::from(error).into()),
    };
    LocalPrincipalDigest::try_from(token.expose_secret().to_owned())
        .map_err(|_| CustodyError::InvalidSecret.into())
}
