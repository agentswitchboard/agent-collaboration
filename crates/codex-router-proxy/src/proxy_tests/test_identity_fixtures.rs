use super::*;

pub(super) fn local_auth_gate() -> ProxyLocalAuthGate {
    let current =
        LocalRouterTokenRecord::new(SecretString::new("current-token"), TokenGeneration::new(1));
    ProxyLocalAuthGate::new(LocalRouterAuth::new(current, Vec::new()))
}

pub(super) fn account_id(value: &str) -> codex_router_core::ids::AccountId {
    match codex_router_core::ids::AccountId::new(value) {
        Ok(account_id) => account_id,
        Err(error) => panic!("account id should parse: {error}"),
    }
}

pub(super) fn test_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub(super) fn selector_reset_seconds(limit_window_seconds: u64) -> u64 {
    test_unix_seconds().saturating_add(limit_window_seconds)
}

pub(super) struct ProxyTestTempDir {
    path: PathBuf,
    _directory: tempfile::TempDir,
}

impl ProxyTestTempDir {
    pub(super) fn new(_name: &str) -> Self {
        let directory = tempfile::tempdir().expect("private test directory");
        Self {
            path: directory.path().to_owned(),
            _directory: directory,
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

pub(super) fn must_ok<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("expected Ok, got error: {error}"),
    }
}
