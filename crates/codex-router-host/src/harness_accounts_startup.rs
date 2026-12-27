//! Local startup inputs shared by the Host's configured account adapters.
use claude_account_adapter::{ClaudeAccountAdapter, ClaudeSessionCoordinator, NativeClaudeCli};
use router_clock::RuntimeClock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyError, CustodyStoreId, DataKeyCreation, HarnessTokenSealer,
    SecretCustodyBackend,
};

type ClaudeAdapter = ClaudeAccountAdapter<NativeClaudeCli>;

/// Sealed harness tokens live in their own private directory under the Router root.
pub(crate) const HARNESS_TOKEN_CUSTODY: &str = "harness-token-custody";
pub(crate) const CLAUDE_EXECUTABLE: &str = "claude";

/// Each adapter removes its own conflicting variables from the full UTF-8 environment.
pub(crate) fn harness_launch_ambient() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// One harness token store serves every harness: Claude seals its setup tokens
/// under the store's core data key, and Grok and Cursor seal theirs with the
/// token sealer built from that same key.
pub(crate) struct HarnessTokenCustody {
    pub(crate) backend: Arc<dyn SecretCustodyBackend>,
    pub(crate) store: CustodyStoreId,
    pub(crate) sealer: Arc<HarnessTokenSealer>,
}

/// D6: a macOS Host keeps harness tokens in the Keychain; any other Host keeps
/// them in a sealed file store. Test builds always use the sealed file store
/// inside their own temporary root and never reach the login Keychain.
pub(crate) fn open_harness_backend(
    root: PathBuf,
    now_ms: i64,
) -> Result<(Arc<dyn SecretCustodyBackend>, CustodyStoreId), CustodyError> {
    #[cfg(all(target_os = "macos", not(any(test, feature = "runtime-test-support"))))]
    let (backend, store) =
        switchboard_credential_custody::open_platform_keychain_custody_for_production(
            root, now_ms,
        )?;
    #[cfg(not(all(target_os = "macos", not(any(test, feature = "runtime-test-support")))))]
    let (backend, store) = {
        let custody = switchboard_credential_custody::SealedFileCustodyBackend::open(root, now_ms)?;
        let store = custody.store_id();
        (Arc::new(custody) as Arc<dyn SecretCustodyBackend>, store)
    };
    Ok((backend, store))
}

pub(crate) fn open_harness_token_custody(
    root: PathBuf,
    now_ms: i64,
) -> Result<HarnessTokenCustody, CustodyError> {
    let (backend, store) = open_harness_backend(root, now_ms)?;
    let key = CoreDataKeyCustody::new(backend.as_ref(), store).load(DataKeyCreation::MayCreate)?;
    Ok(HarnessTokenCustody {
        backend,
        store,
        sealer: Arc::new(HarnessTokenSealer::from_key(key)),
    })
}

pub(crate) fn compose_claude(
    root: &Path,
    default_claude_home: PathBuf,
    router: Option<switchboard_harness_baseline::RouterEndpoints>,
    claude_cli: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    backend: Arc<dyn SecretCustodyBackend>,
    store: CustodyStoreId,
) -> std::io::Result<ClaudeSessionCoordinator<NativeClaudeCli>> {
    let adapter = ClaudeAdapter::for_router_root(
        root,
        default_claude_home,
        NativeClaudeCli::new(
            claude_cli,
            clock.clone(),
            Duration::from_secs(10),
            harness_launch_ambient(),
        ),
        backend,
        store,
        clock.clone(),
    )
    .map_err(std::io::Error::other)?
    .with_router(router);
    Ok(ClaudeSessionCoordinator::new(
        adapter,
        clock,
        Duration::from_secs(1),
    ))
}
