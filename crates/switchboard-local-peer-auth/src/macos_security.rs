use super::{Check, PeerAuthError::Rejected, PeerPolicy, ReleaseVersion, VerifiedPeer};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::ptr::{null, null_mut};
pub(crate) type Ref = *const std::ffi::c_void;
type Output = *mut Ref;
type Hash = [u8; 20];
#[link(name = "Security", kind = "framework")]
#[expect(unsafe_code, reason = "SecCode.h ABI")]
unsafe extern "C" {
    static kSecGuestAttributeAudit: Ref;
    static kSecCodeInfoStatus: Ref;
    static kSecCodeInfoFlags: Ref;
    fn SecRequirementCreateWithString(text: Ref, flags: u32, out: Output) -> i32;
    static kSecCodeInfoUnique: Ref;
    static kSecCodeInfoEntitlements: Ref;
    static kSecCodeInfoEntitlementsDict: Ref;
    static kSecCodeInfoPList: Ref;
    #[cfg(any(debug_assertions, test))]
    fn SecCodeCopySelf(flags: u32, out: Output) -> i32;
    fn SecCodeCopyGuestWithAttributes(host: Ref, attrs: Ref, flags: u32, out: Output) -> i32;
    fn SecCodeCheckValidityWithErrors(code: Ref, flags: u32, req: Ref, error: Output) -> i32;
    fn SecStaticCodeCreateWithPath(url: Ref, flags: u32, out: Output) -> i32;
    fn SecStaticCodeCheckValidity(code: Ref, flags: u32, req: Ref) -> i32;
    fn SecCodeCopySigningInformation(code: Ref, flags: u32, out: Output) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
#[expect(unsafe_code, reason = "CoreFoundation ABI")]
unsafe extern "C" {
    pub(crate) fn CFRelease(value: Ref);
    pub(crate) fn CFDataCreate(a: Ref, p: *const u8, n: isize) -> Ref;
    fn CFURLCreateFromFileSystemRepresentation(a: Ref, p: *const u8, n: isize, dir: u8) -> Ref;
    fn CFStringCreateWithCString(a: Ref, p: *const std::ffi::c_char, enc: u32) -> Ref;
    fn CFDictionaryCreate(a: Ref, k: *const Ref, v: *const Ref, n: isize, kc: Ref, vc: Ref) -> Ref;
    fn CFDictionaryGetValue(d: Ref, k: Ref) -> Ref;
    pub(crate) fn CFDictionaryGetCount(d: Ref) -> isize;
    fn CFNumberGetValue(n: Ref, kind: isize, out: *mut i64) -> u8;
    fn CFDataGetLength(d: Ref) -> isize;
    fn CFDataGetBytePtr(d: Ref) -> *const Hash;
    pub(crate) fn CFGetTypeID(value: Ref) -> usize;
    pub(crate) fn CFDictionaryGetTypeID() -> usize;
    pub(crate) fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(s: Ref, buf: *mut std::ffi::c_char, n: isize, enc: u32) -> u8;
    pub(crate) fn CFPropertyListCreateWithData(
        allocator: Ref,
        data: Ref,
        options: usize,
        format: *mut isize,
        error: Output,
    ) -> Ref;
}
pub(crate) struct Owned(pub(crate) Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        #[expect(unsafe_code, reason = "one retain per Create or Copy")]
        unsafe {
            CFRelease(self.0)
        }
    }
}
pub(crate) fn owned(value: Ref) -> Check<Owned> {
    require(!value.is_null())?;
    Ok(Owned(value))
}
fn copied(call: impl FnOnce(Output) -> i32) -> Check<Owned> {
    let mut out = null();
    require(call(&mut out) == 0)?;
    owned(out)
}
fn require(valid: bool) -> Check<()> {
    valid.then_some(()).ok_or(Rejected)
}
const UTF8: u32 = 0x0800_0100;
fn string(text: &str) -> Check<Owned> {
    #[expect(unsafe_code, reason = "copies UTF-8 slice")]
    unsafe {
        let key = std::ffi::CString::new(text).map_err(|_| Rejected)?;
        owned(CFStringCreateWithCString(null(), key.as_ptr(), UTF8))
    }
}
/// Reads `CFBundleShortVersionString` from the signing dictionary's
/// `kSecCodeInfoPList`, which the signature's Info.plist slot seals.
fn sealed_bundle_version(info: &Owned) -> Check<ReleaseVersion> {
    let mut text = [0u8; 64];
    #[expect(unsafe_code, reason = "CF values borrowed from info; text copied")]
    unsafe {
        let plist = CFDictionaryGetValue(info.0, kSecCodeInfoPList);
        require(!plist.is_null() && CFGetTypeID(plist) == CFDictionaryGetTypeID())?;
        let key = string("CFBundleShortVersionString")?;
        let raw = CFDictionaryGetValue(plist, key.0);
        require(!raw.is_null() && CFGetTypeID(raw) == CFStringGetTypeID())?;
        let (buf, n) = (text.as_mut_ptr().cast(), text.len().cast_signed());
        require(CFStringGetCString(raw, buf, n, UTF8) != 0)?;
    }
    let text = std::ffi::CStr::from_bytes_until_nul(&text).map_err(|_| Rejected)?;
    text.to_str()
        .map_err(|_| Rejected)?
        .parse()
        .map_err(|_| Rejected)
}
fn requirement(id: &str, team: &str) -> Check<Owned> {
    let valid_id = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    let valid_team = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit();
    require(!id.is_empty() && id.bytes().all(valid_id))?;
    require(team.len() == 10 && team.bytes().all(valid_team))?;
    let text = string(&format!(
        r#"anchor apple generic and identifier "{id}" and certificate leaf[subject.OU] = "{team}" and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13]"#
    ))?;
    #[expect(unsafe_code, reason = "text held through Security.framework Create")]
    unsafe {
        copied(|out| SecRequirementCreateWithString(text.0, 0, out))
    }
}

#[cfg(debug_assertions)]
pub fn verify_current_process(rule: &PeerPolicy<'_>) -> Check<Hash> {
    let req = requirement(rule.identifier, rule.team_id)?;
    #[expect(
        unsafe_code,
        reason = "Self code and requirement held through live validation"
    )]
    unsafe {
        let code = copied(|out| SecCodeCopySelf(0, out))?;
        require(SecCodeCheckValidityWithErrors(code.0, 0, req.0, null_mut()) == 0)?;
        signing_identity(&code, true, rule)
    }
}

pub fn verify_file(path: &[u8], rule: &PeerPolicy<'_>) -> Check<Hash> {
    #[expect(unsafe_code, reason = "URL and code held through check")]
    unsafe {
        let (bytes, n) = (path.as_ptr(), path.len().cast_signed());
        let url = owned(CFURLCreateFromFileSystemRepresentation(null(), bytes, n, 0))?;
        let code = copied(|out| SecStaticCodeCreateWithPath(url.0, 0, out))?;
        let req = requirement(rule.identifier, rule.team_id)?;
        require(SecStaticCodeCheckValidity(code.0, CHECK_ALL_ARCHITECTURES, req.0) == 0)?;
        signing_identity(&code, false, rule)
    }
}
pub(crate) fn check_token_uids([_, e, _, r, ..]: [u32; 8], uid: u32) -> Check<(u32, u32)> {
    (e == uid && r == uid).then_some((e, r)).ok_or(Rejected)
}
pub fn verify_connected_peer(fd: BorrowedFd<'_>, rule: &PeerPolicy<'_>) -> Check<VerifiedPeer> {
    let mut token = [0u32; 8];
    let mut len = size_of_val(&token).try_into().map_err(|_| Rejected)?;
    #[expect(unsafe_code, reason = "fixed token and live CF inputs")]
    unsafe {
        use libc::{LOCAL_PEERTOKEN, SOL_LOCAL, getsockopt};
        let buf = token.as_mut_ptr().cast();
        let rc = getsockopt(fd.as_raw_fd(), SOL_LOCAL, LOCAL_PEERTOKEN, buf, &mut len);
        require(rc == 0 && usize::try_from(len) == Ok(size_of_val(&token)))?;
        let (euid, ruid) = check_token_uids(token, libc::geteuid())?;
        let data = owned(CFDataCreate(null(), token.as_ptr().cast(), 32))?;
        let key = &kSecGuestAttributeAudit;
        let attrs = owned(CFDictionaryCreate(null(), key, &data.0, 1, null(), null()))?;
        let guest = copied(|out| SecCodeCopyGuestWithAttributes(null(), attrs.0, 0, out))?;
        let req = requirement(rule.identifier, rule.team_id)?;
        require(SecCodeCheckValidityWithErrors(guest.0, 0, req.0, null_mut()) == 0)?;
        let cdhash = signing_identity(&guest, true, rule)?;
        Ok(VerifiedPeer { euid, ruid, cdhash })
    }
}
const CHECK_ALL_ARCHITECTURES: u32 = 1;
const CS_VALID: i64 = 0x1;
const CS_ADHOC: i64 = 0x2;
const CS_GET_TASK_ALLOW: i64 = 0x4;
const CS_INVALID_ALLOWED: i64 = 0x20;
const CS_RUNTIME: i64 = 0x10000;
const CS_LINKER_SIGNED: i64 = 0x20000;
const CS_DEBUGGED: i64 = 0x10000000;

const FORBIDDEN_SIG: i64 = CS_ADHOC | CS_LINKER_SIGNED;
const FORBIDDEN_STATUS: i64 = FORBIDDEN_SIG | CS_GET_TASK_ALLOW | CS_INVALID_ALLOWED | CS_DEBUGGED;
// Keep runtime-only peers usable until both signing pipelines ship hard and kill.
const REQUIRED_HARDENED: i64 = CS_RUNTIME;
pub(crate) fn kernel_status_allowed(status: u32, hardened: bool) -> bool {
    let status = i64::from(status);
    let hardened_ok = !hardened || status & REQUIRED_HARDENED == REQUIRED_HARDENED;
    status & CS_VALID == CS_VALID && status & FORBIDDEN_STATUS == 0 && hardened_ok
}
fn flags_allowed(signature: i64, status: Option<i64>, hardened: bool) -> bool {
    let hardened_ok = |word: i64| !hardened || word & REQUIRED_HARDENED == REQUIRED_HARDENED;
    signature & FORBIDDEN_SIG == 0
        && hardened_ok(signature)
        && status
            .is_none_or(|s| s & CS_VALID == CS_VALID && s & FORBIDDEN_STATUS == 0 && hardened_ok(s))
}
fn signing_identity(code: &Owned, live: bool, rule: &PeerPolicy<'_>) -> Check<Hash> {
    let options = if live { 2 | 8 } else { 2 };
    #[expect(unsafe_code, reason = "SecCode.h types owned by info")]
    unsafe {
        let info = copied(|out| SecCodeCopySigningInformation(code.0, options, out))?;
        let get = |key| CFDictionaryGetValue(info.0, key);
        let number = |key| -> Check<i64> {
            let value = get(key);
            let mut bits = 0;
            require(!value.is_null() && CFNumberGetValue(value, 4, &mut bits) != 0)?;
            Ok(bits)
        };
        let sig = number(kSecCodeInfoFlags)?;
        let status = live.then(|| number(kSecCodeInfoStatus)).transpose()?;
        require(flags_allowed(sig, status, rule.require_hardened_runtime))?;
        let ent = get(kSecCodeInfoEntitlementsDict);
        if ent.is_null() {
            let raw = get(kSecCodeInfoEntitlements);
            require(raw.is_null() || CFDataGetLength(raw) == 0)?;
        } else {
            let mut remaining = CFDictionaryGetCount(ent);
            require(remaining >= 0)?;
            if !rule.require_empty_entitlements {
                for (i, key) in rule.allowed_entitlements.iter().enumerate() {
                    if !rule.allowed_entitlements.iter().take(i).any(|k| k == key)
                        && !CFDictionaryGetValue(ent, string(key)?.0).is_null()
                    {
                        remaining -= 1
                    }
                }
            }
            require(remaining == 0)?;
        }
        let digest = get(kSecCodeInfoUnique);
        require(!digest.is_null() && CFDataGetLength(digest) == 20)?;
        let hash = *CFDataGetBytePtr(digest).as_ref().ok_or(Rejected)?;
        let pins = rule.allowed_cdhashes;
        require(pins.is_none_or(|set| set.contains(&hash)))?;
        if let Some(min) = rule.min_version {
            require(sealed_bundle_version(&info)? >= min)?;
        }
        Ok(hash)
    }
}
#[cfg(test)]
#[path = "sealed_bundle_version_test.rs"]
mod sealed_bundle_version_tests;
#[cfg(test)]
#[path = "macos_security_test.rs"]
mod tests;
