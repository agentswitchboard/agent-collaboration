//! Test-only storage secret detector shared by Tokio DB/`-wal`/`-shm` scans
//! and Cloudflare DO logical-dump scans (Track 1 §4.7, V5, Disposition F10).

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretFormKind {
    RawSeed,
    ExpandedPrivateKey,
    Pkcs8SeedForm,
    Plaintext,
    KemCiphertext,
    AeadCiphertext,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretEncodingKind {
    RawBytes,
    Base64Url,
    Base64Standard,
    LowercaseHex,
    JsonEscaped,
    UrlEncoded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretScanHit {
    pub location: String,
    pub form: SecretFormKind,
    pub encoding: SecretEncodingKind,
}

/// The three secret material representations scanned across persisted state (F10).
#[derive(Clone, Debug)]
pub struct SecretScanTargets {
    pub raw_seed: [u8; 32],
    pub expanded_private_key: Vec<u8>,
    pub pkcs8_seed_form: Vec<u8>,
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn lowercase_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }
    out
}

/// Scans arbitrary persisted bytes (SQLite file, `-wal`, `-shm`, or DO BLOB/TEXT
/// cell bytes) for raw, base64url, base64, and lowercase hex representations of
/// all three secret forms.
#[must_use]
pub fn scan_bytes_for_secrets(
    location: &str,
    haystack: &[u8],
    targets: &SecretScanTargets,
) -> Vec<SecretScanHit> {
    // For the 4,032-byte FIPS 204 ML-DSA-65 expanded private key
    // (`rho[32] || K[32] || tr[64] || s1 || s2 || t0`), SQLite's 4,096-byte
    // pages split the BLOB across overflow pages, so a contiguous 4,032-byte
    // scan misses a real leak. Scan high-entropy secret 32-byte interior
    // slices (`K = [32..64]`, `s1 = [128..160]`, `t0 = [2048..2080]`, avoiding
    // public `rho = [0..32]` and `tr = [64..128]`) in addition to the full key.
    let mut probes: Vec<(SecretFormKind, &[u8])> = vec![
        (SecretFormKind::RawSeed, &targets.raw_seed),
        (
            SecretFormKind::ExpandedPrivateKey,
            &targets.expanded_private_key,
        ),
        (SecretFormKind::Pkcs8SeedForm, &targets.pkcs8_seed_form),
    ];
    for range in [32..64, 128..160, 2048..2080] {
        if let Some(slice) = targets.expanded_private_key.get(range) {
            probes.push((SecretFormKind::ExpandedPrivateKey, slice));
        }
    }

    let mut hits = Vec::new();
    for (form, secret) in probes {
        if contains_subslice(haystack, secret) {
            hits.push(SecretScanHit {
                location: location.to_owned(),
                form,
                encoding: SecretEncodingKind::RawBytes,
            });
        }
        let b64url = URL_SAFE_NO_PAD.encode(secret);
        if contains_subslice(haystack, b64url.as_bytes()) {
            hits.push(SecretScanHit {
                location: location.to_owned(),
                form,
                encoding: SecretEncodingKind::Base64Url,
            });
        }
        let b64std = STANDARD.encode(secret);
        if contains_subslice(haystack, b64std.as_bytes()) {
            hits.push(SecretScanHit {
                location: location.to_owned(),
                form,
                encoding: SecretEncodingKind::Base64Standard,
            });
        }
        let hex = lowercase_hex(secret);
        if contains_subslice(haystack, hex.as_bytes()) {
            hits.push(SecretScanHit {
                location: location.to_owned(),
                form,
                encoding: SecretEncodingKind::LowercaseHex,
            });
        }
    }
    hits
}

// A SQLite overflow page interrupts a record with a page pointer. Any
// contiguous 32-byte interior witness suffices, regardless of page offset.
fn planted(bytes: &[u8], probe: &[u8]) -> bool {
    if probe.len() <= 32 {
        return contains_subslice(bytes, probe);
    }
    let mut prefixes = vec![false; 65536];
    let prefix = |slice: &[u8]| {
        slice
            .first_chunk::<2>()
            .map(|pair| usize::from(u16::from_be_bytes(*pair)))
    };
    let windows: std::collections::BTreeSet<_> = probe
        .windows(32)
        .inspect(|window| {
            if let Some(slot) = prefix(window).and_then(|index| prefixes.get_mut(index)) {
                *slot = true;
            }
        })
        .collect();
    bytes.windows(32).any(|window| {
        prefix(window).and_then(|index| prefixes.get(index)) == Some(&true)
            && windows.contains(window)
    })
}

fn inspect(
    location: &str,
    bytes: &[u8],
    secret: &[u8],
    form: SecretFormKind,
) -> Vec<SecretScanHit> {
    use SecretEncodingKind::{
        Base64Standard, Base64Url, JsonEscaped, LowercaseHex, RawBytes, UrlEncoded,
    };
    if secret.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let mut check = |encoding, probe: &[u8]| {
        if !hits.iter().any(|h: &SecretScanHit| h.encoding == encoding) && planted(bytes, probe) {
            hits.push(SecretScanHit {
                location: location.to_owned(),
                form,
                encoding,
            });
        }
    };
    check(RawBytes, secret);
    check(LowercaseHex, lowercase_hex(secret).as_bytes());
    if let Ok(value) = std::str::from_utf8(secret)
        && let Ok(json) = serde_json::to_vec(value)
        && let Some(escaped) = json.get(1..json.len() - 1)
        && escaped != secret
    {
        check(JsonEscaped, escaped);
    }
    for all in [true, false] {
        let mut encoded = String::new();
        for &byte in secret {
            if !all && (byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)) {
                encoded.push(char::from(byte));
            } else {
                use std::fmt::Write;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
        check(UrlEncoded, encoded.as_bytes());
    }
    for (engine, kind) in [(STANDARD, Base64Standard), (URL_SAFE_NO_PAD, Base64Url)] {
        check(kind, engine.encode(secret).as_bytes());
        for prefix in 0usize..3 {
            let mut aligned = vec![0; prefix];
            aligned.extend_from_slice(secret);
            let encoded = engine.encode(&aligned);
            // Drop sextets containing even one unknown prefix/suffix bit.
            if let Some(probe) = encoded
                .as_bytes()
                .get((prefix * 8).div_ceil(6)..aligned.len() * 8 / 6)
                && probe.len() >= 4
            {
                check(kind, probe);
            }
        }
    }
    hits
}

#[must_use]
pub fn scan_bytes_for_arbitrary_secret(
    location: &str,
    haystack: &[u8],
    secret_bytes: &[u8],
) -> Vec<SecretScanHit> {
    inspect(location, haystack, secret_bytes, SecretFormKind::Plaintext)
}

/// Accept the raw ciphertext bytes. The scanner also probes their wire encodings.
#[must_use]
pub fn scan_bytes_for_secret_and_ciphertext(
    location: &str,
    haystack: &[u8],
    secret: &[u8],
    kem: &[u8],
    aead: &[u8],
) -> Vec<SecretScanHit> {
    [
        (secret, SecretFormKind::Plaintext),
        (kem, SecretFormKind::KemCiphertext),
        (aead, SecretFormKind::AeadCiphertext),
    ]
    .into_iter()
    .flat_map(|(value, form)| inspect(location, haystack, value, form))
    .collect()
}

#[cfg(test)]
#[path = "storage_secret_scanner_test.rs"]
mod tests;
