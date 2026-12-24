/// A peer's sealed `CFBundleShortVersionString`, compared numerically.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ReleaseVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl ReleaseVersion {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct MalformedReleaseVersion;

/// Accepts exactly `major.minor.patch` in plain decimal. Pre-release or build
/// suffixes, leading zeros, signs and missing parts are refused, so ordering
/// never depends on Apple's string comparison.
impl std::str::FromStr for ReleaseVersion {
    type Err = MalformedReleaseVersion;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let mut parts = raw.split('.');
        let mut next = || {
            let part = parts.next().ok_or(MalformedReleaseVersion)?;
            let canonical = !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'));
            canonical
                .then(|| part.parse::<u64>().ok())
                .flatten()
                .ok_or(MalformedReleaseVersion)
        };
        let version = Self::new(next()?, next()?, next()?);
        match parts.next() {
            None => Ok(version),
            Some(_) => Err(MalformedReleaseVersion),
        }
    }
}

#[cfg(test)]
#[path = "release_version_test.rs"]
mod tests;
