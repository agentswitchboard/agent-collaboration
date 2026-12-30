//! Kernel code-signing inspection of a live Unix-socket peer via `csops_audittoken`.
//!
//! Queries the kernel's retained code-signing state using the connection's
//! `LOCAL_PEERTOKEN` audit token rather than reading the peer's on-disk file, so a
//! signed program whose executable was replaced or removed while running still
//! authenticates cleanly.
//!
//! Operation selectors, validation category values and blob header magics come from
//! Apple's open-source XNU kernel (`xnu-11215.1.10`, `bsd/sys/codesign.h`,
//! `bsd/kern/kern_proc.c` and `osfmk/kern/cs_blobs.h`).

use crate::macos_security::{
    CFDataCreate, CFDictionaryGetCount, CFDictionaryGetTypeID, CFGetTypeID,
    CFPropertyListCreateWithData, check_token_uids, kernel_status_allowed, owned,
    verify_connected_peer,
};
use crate::own_programs::{
    OwnProgram, OwnProgramPolicy, RunningPeerError, RunningPeerRejectionReason,
    SWITCHBOARD_TEAM_ID, VerifiedRunningPeer,
};
use std::ffi::{CStr, c_void};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::ptr::{null, null_mut};

// XNU `bsd/sys/codesign.h` (`xnu-11215.1.10`).
pub(crate) const CS_OPS_STATUS: u32 = 0;
pub(crate) const CS_OPS_CDHASH: u32 = 5;
pub(crate) const CS_OPS_ENTITLEMENTS_BLOB: u32 = 7;
pub(crate) const CS_OPS_IDENTITY: u32 = 11;
pub(crate) const CS_OPS_TEAMID: u32 = 14;
pub(crate) const CS_OPS_DER_ENTITLEMENTS_BLOB: u32 = 16;
pub(crate) const CS_OPS_VALIDATION_CATEGORY: u32 = 17;

// XNU `osfmk/kern/cs_blobs.h` (`xnu-11215.1.10`).
pub(crate) const CS_VALIDATION_CATEGORY_DEVELOPER_ID: u32 = 6;
pub(crate) const CSMAGIC_EMBEDDED_ENTITLEMENTS: u32 = 0xfade_7171;
pub(crate) const CSMAGIC_EMBEDDED_DER_ENTITLEMENTS: u32 = 0xfade_7172;

// Upper bounds for kernel-copied strings and empty entitlement blobs.
pub(crate) const IDENTITY_BUFFER_LEN: usize = 512;
pub(crate) const TEAM_ID_BUFFER_LEN: usize = 64;
const ENTITLEMENTS_BUFFER_LEN: usize = 1024;
pub(crate) const BLOB_HEADER_LEN: usize = 8;

#[expect(unsafe_code, reason = "Darwin libSystem csops_audittoken ABI")]
unsafe extern "C" {
    fn csops_audittoken(
        pid: libc::pid_t,
        ops: u32,
        useraddr: *mut c_void,
        usersize: libc::size_t,
        token: *const [u32; 8],
    ) -> libc::c_int;
}

pub(crate) fn verify_running_peer(
    fd: BorrowedFd<'_>,
    policy: &OwnProgramPolicy,
    allowed: &[OwnProgram],
) -> Result<VerifiedRunningPeer, RunningPeerError> {
    let token = read_peer_audit_token(fd)?;
    let pid = token[5].cast_signed();
    let reject = |reason| RunningPeerError {
        reason,
        pid: Some(pid),
    };
    #[expect(unsafe_code, reason = "read current process effective UID")]
    let current_uid = unsafe { libc::geteuid() };
    let (euid, ruid) = check_token_uids(token, current_uid)
        .map_err(|_| reject(RunningPeerRejectionReason::UidMismatch))?;

    let status = read_u32_op(pid, &token, CS_OPS_STATUS)
        .map_err(|_| reject(RunningPeerRejectionReason::KernelStatusRejected))?;
    if !kernel_status_allowed(status, true) {
        return Err(reject(RunningPeerRejectionReason::KernelStatusRejected));
    }

    match read_u32_op(pid, &token, CS_OPS_VALIDATION_CATEGORY) {
        Ok(category) => {
            if category != CS_VALIDATION_CATEGORY_DEVELOPER_ID {
                return Err(reject(
                    RunningPeerRejectionReason::ValidationCategoryRejected,
                ));
            }
        }
        Err(errno) if validation_category_unsupported(errno) => {
            return verify_via_file_fallback(fd, policy, allowed, pid);
        }
        Err(_) => {
            return Err(reject(
                RunningPeerRejectionReason::ValidationCategoryRejected,
            ));
        }
    }

    let team = read_blob_string(pid, &token, CS_OPS_TEAMID, TEAM_ID_BUFFER_LEN)
        .map_err(|_| reject(RunningPeerRejectionReason::TeamMismatch))?;
    if team != SWITCHBOARD_TEAM_ID {
        return Err(reject(RunningPeerRejectionReason::TeamMismatch));
    }

    let identity = read_blob_string(pid, &token, CS_OPS_IDENTITY, IDENTITY_BUFFER_LEN)
        .map_err(|_| reject(RunningPeerRejectionReason::IdentityUnavailable))?;

    verify_empty_kernel_entitlements(pid, &token)
        .map_err(|()| reject(RunningPeerRejectionReason::EntitlementsNotEmpty))?;

    let cdhash = read_cdhash(pid, &token)
        .map_err(|_| reject(RunningPeerRejectionReason::CdHashUnavailable))?;

    let matched = policy
        .match_kernel_identity(&identity, cdhash, allowed)
        .map_err(reject)?;

    Ok(VerifiedRunningPeer {
        program: Some(matched),
        pid: Some(pid),
        euid,
        ruid,
        cdhash: Some(cdhash),
        used_file_fallback: false,
    })
}

#[cfg(any(debug_assertions, test))]
pub(crate) fn inspect_current_process_identity_and_cdhash()
-> Result<(String, [u8; 20]), crate::PeerAuthError> {
    use crate::PeerAuthError::Rejected;
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;

    let (client, _server) = UnixStream::pair().map_err(|_| Rejected)?;
    let token = read_peer_audit_token(client.as_fd()).map_err(|_| Rejected)?;
    let pid = token[5].cast_signed();
    let status = read_u32_op(pid, &token, CS_OPS_STATUS).map_err(|_| Rejected)?;
    if !kernel_status_allowed(status, true) {
        return Err(Rejected);
    }
    if let Ok(category) = read_u32_op(pid, &token, CS_OPS_VALIDATION_CATEGORY)
        && category != CS_VALIDATION_CATEGORY_DEVELOPER_ID
    {
        return Err(Rejected);
    }
    let team =
        read_blob_string(pid, &token, CS_OPS_TEAMID, TEAM_ID_BUFFER_LEN).map_err(|_| Rejected)?;
    if team != SWITCHBOARD_TEAM_ID {
        return Err(Rejected);
    }
    verify_empty_kernel_entitlements(pid, &token).map_err(|()| Rejected)?;
    let identity = read_blob_string(pid, &token, CS_OPS_IDENTITY, IDENTITY_BUFFER_LEN)
        .map_err(|_| Rejected)?;
    let cdhash = read_cdhash(pid, &token).map_err(|_| Rejected)?;
    Ok((identity, cdhash))
}

fn verify_via_file_fallback(
    fd: BorrowedFd<'_>,
    policy: &OwnProgramPolicy,
    allowed: &[OwnProgram],
    pid: i32,
) -> Result<VerifiedRunningPeer, RunningPeerError> {
    for candidate in policy.peer_policies(allowed) {
        if let Ok(verified) = verify_connected_peer(fd, &candidate.as_peer_policy()) {
            return Ok(VerifiedRunningPeer {
                program: Some(candidate.program),
                pid: Some(pid),
                euid: verified.euid,
                ruid: verified.ruid,
                cdhash: Some(verified.cdhash),
                used_file_fallback: true,
            });
        }
    }
    Err(RunningPeerError {
        reason: RunningPeerRejectionReason::FileCheckFallbackRejected,
        pid: Some(pid),
    })
}

pub(crate) fn validation_category_unsupported(errno: i32) -> bool {
    matches!(errno, libc::EINVAL | libc::ENOTSUP | libc::ENOSYS)
}

fn read_peer_audit_token(fd: BorrowedFd<'_>) -> Result<[u32; 8], RunningPeerError> {
    let mut token = [0u32; 8];
    let mut len: libc::socklen_t =
        size_of_val(&token)
            .try_into()
            .map_err(|_| RunningPeerError {
                reason: RunningPeerRejectionReason::AuditTokenUnavailable,
                pid: None,
            })?;
    #[expect(unsafe_code, reason = "read fixed-size LOCAL_PEERTOKEN audit token")]
    let rc = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if rc != 0 || usize::try_from(len) != Ok(size_of_val(&token)) {
        return Err(RunningPeerError {
            reason: RunningPeerRejectionReason::AuditTokenUnavailable,
            pid: None,
        });
    }
    Ok(token)
}

fn read_u32_op(pid: libc::pid_t, token: &[u32; 8], op: u32) -> Result<u32, i32> {
    let mut value: u32 = 0;
    #[expect(unsafe_code, reason = "fixed u32 out-buffer for csops_audittoken")]
    let rc =
        unsafe { csops_audittoken(pid, op, (&raw mut value).cast(), size_of_val(&value), token) };
    if rc == 0 {
        Ok(value)
    } else {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    }
}

fn read_cdhash(pid: libc::pid_t, token: &[u32; 8]) -> Result<[u8; 20], i32> {
    let mut cdhash = [0u8; 20];
    #[expect(
        unsafe_code,
        reason = "fixed 20-byte cdhash buffer for csops_audittoken"
    )]
    let rc = unsafe {
        csops_audittoken(
            pid,
            CS_OPS_CDHASH,
            cdhash.as_mut_ptr().cast(),
            cdhash.len(),
            token,
        )
    };
    if rc == 0 {
        Ok(cdhash)
    } else {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    }
}

fn read_blob_string(
    pid: libc::pid_t,
    token: &[u32; 8],
    op: u32,
    capacity: usize,
) -> Result<String, i32> {
    let mut buf = vec![0u8; capacity];
    #[expect(unsafe_code, reason = "heap buffer passed to csops_audittoken")]
    let rc = unsafe { csops_audittoken(pid, op, buf.as_mut_ptr().cast(), buf.len(), token) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    }
    parse_blob_string(&buf).ok_or(libc::EINVAL)
}

pub(crate) fn parse_blob_string(buf: &[u8]) -> Option<String> {
    let len_bytes: [u8; 4] = buf.get(4..BLOB_HEADER_LEN)?.try_into().ok()?;
    let total_len = usize::try_from(u32::from_be_bytes(len_bytes)).ok()?;
    if total_len <= BLOB_HEADER_LEN || total_len > buf.len() {
        return None;
    }
    let payload = buf.get(BLOB_HEADER_LEN..total_len)?;
    let cstr = CStr::from_bytes_with_nul(payload).ok()?;
    let text = cstr.to_str().ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn verify_empty_kernel_entitlements(pid: libc::pid_t, token: &[u32; 8]) -> Result<(), ()> {
    verify_empty_xml_entitlements(pid, token)?;
    verify_empty_der_entitlements(pid, token)?;
    Ok(())
}

fn verify_empty_xml_entitlements(pid: libc::pid_t, token: &[u32; 8]) -> Result<(), ()> {
    let mut buf = vec![0u8; ENTITLEMENTS_BUFFER_LEN];
    #[expect(unsafe_code, reason = "heap buffer for CS_OPS_ENTITLEMENTS_BLOB")]
    let rc = unsafe {
        csops_audittoken(
            pid,
            CS_OPS_ENTITLEMENTS_BLOB,
            buf.as_mut_ptr().cast(),
            buf.len(),
            token,
        )
    };
    if rc != 0 {
        return Err(());
    }
    let Some((magic, total_len)) = parse_blob_header(&buf) else {
        return Err(());
    };
    if magic == 0 && total_len == 0 {
        return Ok(());
    }
    if magic != CSMAGIC_EMBEDDED_ENTITLEMENTS
        || total_len < BLOB_HEADER_LEN
        || total_len > buf.len()
    {
        return Err(());
    }
    let Some(payload) = buf.get(BLOB_HEADER_LEN..total_len) else {
        return Err(());
    };
    if payload.is_empty() {
        return Ok(());
    }
    is_empty_plist_dictionary(payload).then_some(()).ok_or(())
}

fn verify_empty_der_entitlements(pid: libc::pid_t, token: &[u32; 8]) -> Result<(), ()> {
    let mut buf = vec![0u8; ENTITLEMENTS_BUFFER_LEN];
    #[expect(unsafe_code, reason = "heap buffer for CS_OPS_DER_ENTITLEMENTS_BLOB")]
    let rc = unsafe {
        csops_audittoken(
            pid,
            CS_OPS_DER_ENTITLEMENTS_BLOB,
            buf.as_mut_ptr().cast(),
            buf.len(),
            token,
        )
    };
    if rc != 0 {
        return Err(());
    }
    let Some((magic, total_len)) = parse_blob_header(&buf) else {
        return Err(());
    };
    if magic == 0 && total_len == 0 {
        return Ok(());
    }
    if magic != CSMAGIC_EMBEDDED_DER_ENTITLEMENTS
        || total_len < BLOB_HEADER_LEN
        || total_len > buf.len()
    {
        return Err(());
    }
    let Some(payload) = buf.get(BLOB_HEADER_LEN..total_len) else {
        return Err(());
    };
    is_empty_der_entitlements(payload).then_some(()).ok_or(())
}

pub(crate) fn parse_blob_header(buf: &[u8]) -> Option<(u32, usize)> {
    let magic_bytes: [u8; 4] = buf.get(0..4)?.try_into().ok()?;
    let len_bytes: [u8; 4] = buf.get(4..BLOB_HEADER_LEN)?.try_into().ok()?;
    let magic = u32::from_be_bytes(magic_bytes);
    let len = usize::try_from(u32::from_be_bytes(len_bytes)).ok()?;
    Some((magic, len))
}

fn is_empty_plist_dictionary(payload: &[u8]) -> bool {
    let Ok(len) = isize::try_from(payload.len()) else {
        return false;
    };
    #[expect(
        unsafe_code,
        reason = "parse XML entitlements plist with CoreFoundation"
    )]
    unsafe {
        let Ok(data) = owned(CFDataCreate(null(), payload.as_ptr(), len)) else {
            return false;
        };
        let Ok(plist) = owned(CFPropertyListCreateWithData(
            null(),
            data.0,
            0,
            null_mut(),
            null_mut(),
        )) else {
            return false;
        };
        CFGetTypeID(plist.0) == CFDictionaryGetTypeID() && CFDictionaryGetCount(plist.0) == 0
    }
}

/// CoreEntitlements DER representation of an empty entitlements dictionary,
/// verified against macOS `codesign --entitlements` with `<dict/>`:
/// APPLICATION 16 (`0x70`) length 5 containing `INTEGER 1` (`02 01 01`) and an
/// empty CoreEntitlements dictionary (`b0 00`). Anything else fails closed.
pub(crate) fn is_empty_der_entitlements(payload: &[u8]) -> bool {
    payload.is_empty() || payload == [0x70, 0x05, 0x02, 0x01, 0x01, 0xb0, 0x00]
}

#[cfg(test)]
#[path = "macos_running_peer_test.rs"]
pub(crate) mod tests;
