//! Kernel observations for a process incarnation. No executable path is opened.
use crate::macos_running_peer::{
    BLOB_HEADER_LEN, CS_OPS_CDHASH, CS_OPS_DER_ENTITLEMENTS_BLOB, CS_OPS_ENTITLEMENTS_BLOB,
    CS_OPS_IDENTITY, CS_OPS_STATUS, CS_OPS_TEAMID, CS_OPS_VALIDATION_CATEGORY,
    CS_VALIDATION_CATEGORY_DEVELOPER_ID, CSMAGIC_EMBEDDED_DER_ENTITLEMENTS,
    CSMAGIC_EMBEDDED_ENTITLEMENTS, IDENTITY_BUFFER_LEN, TEAM_ID_BUFFER_LEN,
    is_empty_der_entitlements, parse_blob_header, parse_blob_string,
    validation_category_unsupported,
};
use crate::macos_security::{
    CFDataCreate, CFDictionaryGetCount, CFDictionaryGetTypeID, CFGetTypeID,
    CFPropertyListCreateWithData, CFStringGetTypeID, Ref, owned,
};
use crate::{CallerUnknown, ProcessSignature, ProgramRun, SignatureCategory};
use std::ptr::{null, null_mut};

const CS_VALIDATION_CATEGORY_PLATFORM: u32 = 1;
const MAX_ENTITLEMENTS: usize = 65_536;

#[repr(C)]
struct CFRange {
    location: isize,
    length: isize,
}

#[expect(unsafe_code, reason = "Darwin libSystem and CoreFoundation ABIs")]
unsafe extern "C" {
    fn csops(
        pid: libc::pid_t,
        ops: u32,
        useraddr: *mut libc::c_void,
        usersize: libc::size_t,
    ) -> libc::c_int;
    fn CFDictionaryGetKeysAndValues(dictionary: Ref, keys: *mut Ref, values: *mut Ref);
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> u8;
    fn CFStringGetLength(string: Ref) -> isize;
    fn CFStringGetCharacters(string: Ref, range: CFRange, buffer: *mut u16);
}

pub(crate) fn process_signature(run: ProgramRun) -> Result<ProcessSignature, CallerUnknown> {
    let pid = run.process_id();
    let same_run = || crate::macos_processes::run_of(pid) == Some(run);
    if !same_run() {
        return Err(CallerUnknown::Ended);
    }
    let result = read_signature(pid);
    if !same_run() {
        return Err(CallerUnknown::Ended);
    }
    result.map_err(|errno| {
        if errno == libc::ESRCH {
            CallerUnknown::Ended
        } else {
            CallerUnknown::SignatureUnavailable
        }
    })
}

fn read_op(pid: i32, op: u32, buf: &mut [u8]) -> Result<(), i32> {
    #[expect(
        unsafe_code,
        reason = "kernel writes at most the supplied slice length"
    )]
    let rc = unsafe { csops(pid, op, buf.as_mut_ptr().cast(), buf.len()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    }
}

fn optional_op(pid: i32, op: u32, buf: &mut [u8]) -> Result<bool, i32> {
    match read_op(pid, op, buf) {
        Ok(()) => Ok(true),
        Err(libc::ENOENT) => Ok(false),
        Err(error) => Err(error),
    }
}

fn read_signature(pid: i32) -> Result<ProcessSignature, i32> {
    let word = |op| {
        let mut buf = [0; 4];
        read_op(pid, op, &mut buf).map(|()| u32::from_ne_bytes(buf))
    };
    let status_flags = word(CS_OPS_STATUS)?;
    let category = match word(CS_OPS_VALIDATION_CATEGORY) {
        Ok(CS_VALIDATION_CATEGORY_DEVELOPER_ID) => SignatureCategory::DeveloperId,
        Ok(CS_VALIDATION_CATEGORY_PLATFORM) => SignatureCategory::Platform,
        Ok(other) => SignatureCategory::Other(other),
        Err(error) if validation_category_unsupported(error) => SignatureCategory::Unsupported,
        Err(error) => return Err(error),
    };
    let text = |op, len| {
        let mut buf = vec![0; len];
        optional_op(pid, op, &mut buf)?
            .then(|| parse_blob_string(&buf).ok_or(libc::EINVAL))
            .transpose()
    };
    let mut hash = [0; 20];
    let cdhash = optional_op(pid, CS_OPS_CDHASH, &mut hash)?.then_some(hash);
    let mut buf = vec![0; MAX_ENTITLEMENTS];
    let xml = entitlements(
        pid,
        CS_OPS_ENTITLEMENTS_BLOB,
        CSMAGIC_EMBEDDED_ENTITLEMENTS,
        &mut buf,
    )?;
    let entitlement_keys = if xml.is_empty() {
        Vec::new()
    } else {
        enabled_keys(xml).unwrap_or_else(|| vec!["<unparseable-xml-entitlements>".to_owned()])
    };
    buf.fill(0);
    let der = entitlements(
        pid,
        CS_OPS_DER_ENTITLEMENTS_BLOB,
        CSMAGIC_EMBEDDED_DER_ENTITLEMENTS,
        &mut buf,
    )?;
    Ok(ProcessSignature {
        status_flags,
        category,
        cdhash,
        entitlement_keys,
        team_id: text(CS_OPS_TEAMID, TEAM_ID_BUFFER_LEN)?,
        identifier: text(CS_OPS_IDENTITY, IDENTITY_BUFFER_LEN)?,
        has_non_empty_der_entitlements: !is_empty_der_entitlements(der),
    })
}

fn entitlements(pid: i32, op: u32, expected: u32, buf: &mut [u8]) -> Result<&[u8], i32> {
    if !optional_op(pid, op, buf)? {
        return Ok(&[]);
    }
    match parse_blob_header(buf) {
        Some((0, 0)) => Ok(&[]),
        Some((magic, len)) if magic == expected => {
            buf.get(BLOB_HEADER_LEN..len).ok_or(libc::EINVAL)
        }
        _ => Err(libc::EINVAL),
    }
}

fn enabled_keys(payload: &[u8]) -> Option<Vec<String>> {
    let len = isize::try_from(payload.len()).ok()?;
    #[expect(
        unsafe_code,
        reason = "immutable plist owns all borrowed keys and values, copied into buffers sized from the checked CF types"
    )]
    unsafe {
        let data = owned(CFDataCreate(null(), payload.as_ptr(), len)).ok()?;
        let plist = owned(CFPropertyListCreateWithData(
            null(),
            data.0,
            0,
            null_mut(),
            null_mut(),
        ))
        .ok()?;
        if CFGetTypeID(plist.0) != CFDictionaryGetTypeID() {
            return None;
        }
        let count = usize::try_from(CFDictionaryGetCount(plist.0)).ok()?;
        let mut keys = vec![null(); count];
        let mut values = vec![null(); count];
        CFDictionaryGetKeysAndValues(plist.0, keys.as_mut_ptr(), values.as_mut_ptr());
        let mut enabled = Vec::new();
        for (key, value) in keys.into_iter().zip(values) {
            if CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value) == 0 {
                continue;
            }
            if CFGetTypeID(key) != CFStringGetTypeID() {
                return None;
            }
            let length = CFStringGetLength(key);
            let mut units = vec![0; usize::try_from(length).ok()?];
            CFStringGetCharacters(
                key,
                CFRange {
                    location: 0,
                    length,
                },
                units.as_mut_ptr(),
            );
            enabled.push(String::from_utf16(&units).ok()?);
        }
        enabled.sort_unstable();
        enabled.dedup();
        Some(enabled)
    }
}

#[cfg(test)]
#[path = "macos_process_signature_test.rs"]
mod tests;
