use crate::{
    custody_backend::{
        CustodyAccountKey, CustodyDurability, CustodyStoreId, SecretCustodyBackend, WriteOutcome,
    },
    data_key::DataKeyCreation,
    error::CustodyError,
    private_directory::PrivateDirectory,
    sealed_envelope::{self, derive_key, digest_prefix, encode_lp_fields, random_bytes},
};
use std::path::Path;
use zeroize::Zeroizing;

pub struct SealedStoreRootKey(Zeroizing<[u8; 32]>);

impl SealedStoreRootKey {
    pub fn new(key: Zeroizing<[u8; 32]>) -> Self {
        Self(key)
    }
}

pub struct SealedFileCustodyBackend {
    directory: PrivateDirectory,
    store_id: CustodyStoreId,
    root_key: SealedStoreRootKey,
}

const STORE_ID: &str = "store-id";
const WRAP_KEY: &str = "wrap-key.bin";

impl SealedFileCustodyBackend {
    /// Provision only on first use. Session restoration uses `open_with_creation`
    /// with `MustExist` so a missing volume stays untouched.
    pub fn open(root: impl AsRef<Path>, now_ms: i64) -> Result<Self, CustodyError> {
        Self::open_with_creation(root, now_ms, DataKeyCreation::MayCreate)
    }

    pub fn open_with_creation(
        root: impl AsRef<Path>,
        now_ms: i64,
        creation: DataKeyCreation,
    ) -> Result<Self, CustodyError> {
        Self::open_store(root.as_ref(), now_ms, creation, None)
    }

    pub fn open_with_root_key(
        root: impl AsRef<Path>,
        root_key: SealedStoreRootKey,
        now_ms: i64,
    ) -> Result<Self, CustodyError> {
        Self::open_with_root_key_and_creation(root, root_key, now_ms, DataKeyCreation::MayCreate)
    }

    /// MustExist requires a provisioned store. Injected keys authenticate on record read.
    pub fn open_with_root_key_and_creation(
        root: impl AsRef<Path>,
        root_key: SealedStoreRootKey,
        now_ms: i64,
        creation: DataKeyCreation,
    ) -> Result<Self, CustodyError> {
        Self::open_store(root.as_ref(), now_ms, creation, Some(root_key))
    }

    fn open_store(
        root: &Path,
        now_ms: i64,
        creation: DataKeyCreation,
        injected: Option<SealedStoreRootKey>,
    ) -> Result<Self, CustodyError> {
        let directory = PrivateDirectory::open(root, now_ms, creation)?;
        let _lock = directory.lock(creation)?;
        let marker = directory.read(STORE_ID)?;
        let store_id = match &marker {
            Some(bytes) => CustodyStoreId::parse_canonical(
                std::str::from_utf8(bytes).map_err(|_| CustodyError::InvalidStoreId)?,
            )?,
            None if creation == DataKeyCreation::MustExist || directory.has_records()? => {
                return Err(CustodyError::KeyMissing);
            }
            None => CustodyStoreId::generate(now_ms)?,
        };
        let root_key = if let Some(key) = injected {
            key
        } else {
            let key = match directory.read(WRAP_KEY)? {
                Some(bytes) => {
                    if bytes.len() != 32 {
                        return Err(CustodyError::InvalidKey);
                    }
                    let mut key = Zeroizing::new([0; 32]);
                    key.copy_from_slice(&bytes);
                    key
                }
                None if marker.is_some() || creation == DataKeyCreation::MustExist => {
                    return Err(CustodyError::KeyMissing);
                }
                None => {
                    let key = random_bytes::<32>()?;
                    if directory.publish(WRAP_KEY, key.as_ref(), false)? != WriteOutcome::Created {
                        return Err(CustodyError::StorageFailure);
                    }
                    key
                }
            };
            SealedStoreRootKey(key)
        };
        if marker.is_none()
            && directory.publish(STORE_ID, store_id.to_string().as_bytes(), false)?
                != WriteOutcome::Created
        {
            return Err(CustodyError::StorageFailure);
        }
        directory.sweep_interrupted_writes()?;
        Ok(Self {
            directory,
            store_id,
            root_key,
        })
    }

    pub fn store_id(&self) -> CustodyStoreId {
        self.store_id
    }

    fn record_key(&self, account: &CustodyAccountKey) -> Result<Zeroizing<[u8; 32]>, CustodyError> {
        let info = encode_lp_fields(
            b"switchboard.sealed-file-custody.subkey.v1\0",
            1,
            &[account.as_str().as_bytes()],
        )?;
        derive_key(self.root_key.0.as_ref(), self.store_id.as_bytes(), &info)
    }

    fn record_aad(&self, account: &CustodyAccountKey) -> Result<Vec<u8>, CustodyError> {
        encode_lp_fields(
            b"switchboard.sealed-file-custody.record.v1\0",
            1,
            &[
                self.store_id.to_string().as_bytes(),
                account.as_str().as_bytes(),
            ],
        )
    }

    fn write_record(
        &self,
        account: &CustodyAccountKey,
        secret: &[u8],
        replace: bool,
    ) -> Result<WriteOutcome, CustodyError> {
        let sealed = sealed_envelope::seal(
            &*self.record_key(account)?,
            &self.record_aad(account)?,
            secret,
        )?;
        let _lock = self.directory.lock(DataKeyCreation::MustExist)?;
        self.directory
            .publish(&record_name(account), &sealed, replace)
    }
}

fn record_name(account: &CustodyAccountKey) -> String {
    format!(
        "{}.sealed.v1",
        digest_prefix(account.as_str().as_bytes(), 24)
    )
}

impl SecretCustodyBackend for SealedFileCustodyBackend {
    fn read_secret(
        &self,
        account: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        let Some(sealed) = self.directory.read(&record_name(account))? else {
            return Ok(None);
        };
        sealed_envelope::open(
            &*self.record_key(account)?,
            &self.record_aad(account)?,
            &sealed,
        )
        .map(Some)
    }
    fn write_secret_if_absent(
        &self,
        account: &CustodyAccountKey,
        secret: &[u8],
    ) -> Result<WriteOutcome, CustodyError> {
        self.write_record(account, secret, false)
    }
    fn put_secret(&self, account: &CustodyAccountKey, secret: &[u8]) -> Result<(), CustodyError> {
        self.write_record(account, secret, true).map(|_| ())
    }
    fn delete_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError> {
        let _lock = self.directory.lock(DataKeyCreation::MustExist)?;
        self.directory.delete(&record_name(account))
    }
    fn durability(&self) -> CustodyDurability {
        CustodyDurability::SealedLinuxDataVolume
    }
}
