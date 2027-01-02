use super::{
    ClaudeAccountAdapter, Fixture, HeldVaultCustodyPort, NativeClaudeCli, manual_clock, person,
    personal,
};
use claude_account_adapter::{ClaudeAdapterError, ClaudeSessionCoordinator};
use router_clock::ClockNow as _;
use std::{
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::Duration,
};
use switchboard_credential_custody::{
    CustodyAccountKey, CustodyDurability, CustodyError, CustodyStoreId, SecretCustodyBackend,
    WriteOutcome,
};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

struct LockedKeychain(mpsc::UnboundedSender<oneshot::Sender<()>>);

impl SecretCustodyBackend for LockedKeychain {
    fn read_secret(
        &self,
        _: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        let (release, wait) = oneshot::channel();
        self.0
            .send(release)
            .map_err(|_| CustodyError::KeyUnavailable)?;
        let _ = wait.blocking_recv();
        Ok(None)
    }

    fn write_secret_if_absent(
        &self,
        _: &CustodyAccountKey,
        _: &[u8],
    ) -> Result<WriteOutcome, CustodyError> {
        Err(CustodyError::KeyUnavailable)
    }

    fn put_secret(&self, _: &CustodyAccountKey, _: &[u8]) -> Result<(), CustodyError> {
        Err(CustodyError::KeyUnavailable)
    }

    fn delete_secret(&self, _: &CustodyAccountKey) -> Result<bool, CustodyError> {
        Err(CustodyError::KeyUnavailable)
    }

    fn durability(&self) -> CustodyDurability {
        CustodyDurability::MemoryOnly
    }
}

#[tokio::test]
async fn startup_reports_a_locked_keychain_at_five_seconds_without_a_login_fallback() {
    let fixture = Fixture::new();
    let clock = manual_clock();
    let (entered, mut started) = mpsc::unbounded_channel();
    let adapter = ClaudeAccountAdapter::new(
        fixture.homes(),
        NativeClaudeCli::new(
            fixture.fake_claude(),
            clock.clone(),
            Duration::from_secs(20),
            Vec::new(),
        ),
        Arc::new(LockedKeychain(entered)),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        HeldVaultCustodyPort,
        clock.clone(),
    );
    let coordinator = ClaudeSessionCoordinator::new(adapter, clock.clone(), Duration::from_secs(1));
    let profiles = [personal(1, 1)];
    let owner = person(1);
    let deadline = clock.monotonic_now().after(Duration::from_secs(5));
    let mut launch = pin!(coordinator.prepare_startup_launch(&profiles, &owner));
    let release = tokio::select! {
        result = &mut launch => panic!("startup ended before the custody read: {result:?}"),
        release = started.recv() => release.unwrap(),
    };

    let mut context = Context::from_waker(Waker::noop());
    clock.advance(Duration::from_millis(4_999)).unwrap();
    assert!(launch.as_mut().poll(&mut context).is_pending());
    assert!(clock.has_not_due_check_now(deadline));
    clock.advance(Duration::from_millis(1)).unwrap();
    assert!(matches!(
        launch.as_mut().poll(&mut context),
        Poll::Ready(Err(ClaudeAdapterError::KeychainTimedOut))
    ));
    assert!(!fixture.base.join("probe-env").exists());
    release.send(()).unwrap();
}
