use aws_lc_rs::{
    digest::{Context, SHA512, digest},
    signature::{ML_DSA_65, UnparsedPublicKey},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustix::{
    fs::{CWD, FileType, Mode, OFlags, fstat, openat},
    process::geteuid,
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    os::fd::OwnedFd,
    path::{Component, Path},
};

pub const MAX_MANIFEST_FILE_BYTES: usize = 65_536;

#[derive(Clone, Copy)]
pub enum ManifestDirAccess {
    OwnerPrivate0700,
    SameUserOrRootNonWritableDir,
}

fn normalize_manifest_directory(path: &Path) -> Cow<'_, Path> {
    // Expand only Apple's system aliases. The descriptor walk must reject all other symlinks.
    #[cfg(target_vendor = "apple")]
    for (alias, directory) in [("/tmp", "/private/tmp"), ("/var", "/private/var")] {
        if let Ok(rest) = path.strip_prefix(alias) {
            return Cow::Owned(Path::new(directory).join(rest));
        }
    }
    Cow::Borrowed(path)
}

impl ManifestDirAccess {
    fn permits_owner(self, uid: u32) -> bool {
        uid == geteuid().as_raw()
            || (matches!(self, Self::SameUserOrRootNonWritableDir) && uid == 0)
    }

    pub(crate) fn open_directory(self, path: &Path) -> io::Result<OwnedFd> {
        let path = normalize_manifest_directory(path);
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut dir = openat(CWD, "/", flags, Mode::empty())?;
        for component in path.components().skip(1) {
            let Component::Normal(name) = component else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            dir = openat(&dir, name, flags, Mode::empty())?;
        }
        let stat = fstat(&dir)?;
        let mode_ok = match self {
            Self::OwnerPrivate0700 => stat.st_mode & 0o777 == 0o700,
            Self::SameUserOrRootNonWritableDir => stat.st_mode & 0o022 == 0,
        };
        if !self.permits_owner(stat.st_uid) || !mode_ok {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(dir)
    }

    pub(crate) fn read_bounded_manifest_file(
        self,
        dir: &OwnedFd,
        name: &str,
    ) -> io::Result<Vec<u8>> {
        let fd = openat(dir, name, READ_FLAGS, Mode::empty())?;
        let stat = fstat(&fd)?;
        let limit = MAX_MANIFEST_FILE_BYTES as u64;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || !self.permits_owner(stat.st_uid)
            || stat.st_mode & 0o022 != 0
            || !u64::try_from(stat.st_size).is_ok_and(|size| size <= limit)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::new();
        File::from(fd).take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_MANIFEST_FILE_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bytes)
    }
}

const READ_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

pub const TEAM: &str = "974QD84WVC";
pub const TUI_CDHASH_MANIFEST_FILE: &str = "tui-cdhash-manifest.json";
pub const TUI_CDHASH_MANIFEST_SIG_FILE: &str = "tui-cdhash-manifest.sig.json";
pub const ML_DSA_65_SEED_BYTES: usize = 32;
pub const ML_DSA_65_PUBLIC_KEY_BYTES: usize = 1_952;
pub const ML_DSA_65_SIGNATURE_BYTES: usize = 3_309;
pub const MANIFEST_SIGNATURE_ALGORITHM: &str = "ml-dsa-65";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReleaseVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}
pub const MIN_TUI_RELEASE_VERSION: ReleaseVersion = ReleaseVersion {
    major: 0,
    minor: 1,
    patch: 0,
};
#[derive(Debug, thiserror::Error)]
#[error("release manifest verification failed")]
pub struct InvalidManifest;
impl std::str::FromStr for ReleaseVersion {
    type Err = InvalidManifest;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split('.');
        let mut number = || {
            let part = parts.next().ok_or(InvalidManifest)?;
            let value = part.parse::<u64>().map_err(|_| InvalidManifest)?;
            if value.to_string() != part {
                return Err(InvalidManifest);
            }
            Ok(value)
        };
        let version = Self {
            major: number()?,
            minor: number()?,
            patch: number()?,
        };
        if parts.next().is_some() {
            return Err(InvalidManifest);
        }
        Ok(version)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestEntry {
    pub binary: String,
    pub identifier: String,
    pub sha512_hex: String,
    pub cdhash_hex: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestFile {
    pub schema_version: u8,
    pub release_version: String,
    pub target_triple: String,
    pub team_id: String,
    pub entries: Vec<ManifestEntry>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DetachedSignature {
    pub schema_version: u8,
    pub algorithm: String,
    pub key_id: String,
    pub signature_base64: String,
}

pub fn signed_message(raw: &[u8]) -> Vec<u8> {
    [b"switchboard-tui-cdhash-manifest-v1\0".as_slice(), raw].concat()
}
pub fn lowercase_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
pub fn key_id(public: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES]) -> String {
    lowercase_hex(digest(&SHA512, public).as_ref())
        .chars()
        .take(16)
        .collect()
}
pub fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

pub struct BinaryPin {
    pub cdhash: [u8; 20],
    pub sha512: [u8; 64],
}

pub struct CdhashManifest {
    pins: BTreeMap<String, BinaryPin>,
    release_version: ReleaseVersion,
}
impl CdhashManifest {
    pub fn verify(
        raw: &[u8],
        detached: &[u8],
        public: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES],
        floor: ReleaseVersion,
    ) -> Result<Self, InvalidManifest> {
        let signature: DetachedSignature =
            serde_json::from_slice(detached).map_err(|_| InvalidManifest)?;
        if signature.schema_version != 1
            || signature.algorithm != MANIFEST_SIGNATURE_ALGORITHM
            || signature.key_id != key_id(public)
        {
            return Err(InvalidManifest);
        }
        let bytes = STANDARD
            .decode(signature.signature_base64)
            .map_err(|_| InvalidManifest)?;
        if bytes.len() != ML_DSA_65_SIGNATURE_BYTES {
            return Err(InvalidManifest);
        }
        UnparsedPublicKey::new(&ML_DSA_65, public.as_slice())
            .verify(&signed_message(raw), &bytes)
            .map_err(|_| InvalidManifest)?;
        let manifest: ManifestFile = serde_json::from_slice(raw).map_err(|_| InvalidManifest)?;
        let release_version = manifest.release_version.parse::<ReleaseVersion>()?;
        if manifest.schema_version != 1
            || release_version < floor.max(MIN_TUI_RELEASE_VERSION)
            || manifest.team_id != TEAM
            || manifest.entries.is_empty()
            || manifest.target_triple != "aarch64-apple-darwin"
        {
            return Err(InvalidManifest);
        }
        let mut pins = BTreeMap::new();
        let mut names = BTreeSet::new();
        for entry in manifest.entries {
            let pin = BinaryPin {
                cdhash: decode_hex(&entry.cdhash_hex).ok_or(InvalidManifest)?,
                sha512: decode_hex(&entry.sha512_hex).ok_or(InvalidManifest)?,
            };
            if entry.binary.is_empty()
                || entry.identifier != format!("dev.shravansunder.{}", entry.binary)
                || !names.insert(entry.binary)
                || pins.insert(entry.identifier, pin).is_some()
            {
                return Err(InvalidManifest);
            }
        }
        Ok(Self {
            pins,
            release_version,
        })
    }
    pub fn pin(&self, id: &str) -> Option<&[u8; 20]> {
        self.pins.get(id).map(|pin| &pin.cdhash)
    }

    pub fn sha512(&self, id: &str) -> Option<&[u8; 64]> {
        self.pins.get(id).map(|pin| &pin.sha512)
    }

    pub fn release_version(&self) -> ReleaseVersion {
        self.release_version
    }

    pub fn verify_binary_file_sha512(&self, id: &str, path: &Path) -> Result<(), InvalidManifest> {
        let expected = self.sha512(id).ok_or(InvalidManifest)?;
        let fd = openat(CWD, path, READ_FLAGS, Mode::empty()).map_err(|_| InvalidManifest)?;
        let stat = fstat(&fd).map_err(|_| InvalidManifest)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(InvalidManifest);
        }
        let mut file = File::from(fd);
        let mut hash = Context::new(&SHA512);
        let mut buffer = [0; 8192];
        loop {
            let count = file.read(&mut buffer).map_err(|_| InvalidManifest)?;
            if count == 0 {
                break;
            }
            hash.update(buffer.get(..count).ok_or(InvalidManifest)?);
        }
        aws_lc_rs::constant_time::verify_slices_are_equal(expected, hash.finish().as_ref())
            .map_err(|_| InvalidManifest)
    }
}
#[cfg(test)]
#[path = "cdhash_manifest_test.rs"]
pub(crate) mod tests;
