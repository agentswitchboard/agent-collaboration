use crate::loopback_caller::{CallerUnknown, ProgramRun};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignatureCategory {
    Platform,
    DeveloperId,
    Other(u32),
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessSignature {
    pub status_flags: u32,
    pub category: SignatureCategory,
    pub team_id: Option<String>,
    pub identifier: Option<String>,
    pub cdhash: Option<[u8; 20]>,
    pub entitlement_keys: Vec<String>,
    pub has_non_empty_der_entitlements: bool,
}

/// Reads the kernel's view of this run even if the installed file has changed.
pub fn process_signature(run: ProgramRun) -> Result<ProcessSignature, CallerUnknown> {
    #[cfg(target_os = "macos")]
    return crate::macos_process_signature::process_signature(run);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = run;
        Err(CallerUnknown::UnsupportedPlatform)
    }
}
