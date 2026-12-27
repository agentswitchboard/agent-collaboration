//! Signing in again on a Codex account whose server runs, with real servers and the real
//! pool. Only the installed Codex is a stand-in, which the tests control.
use super::*;
use crate::{
    codex_managed_workers::tests::{Rig, id},
    codex_stand_in_test_support::{StandInServer, drive},
};
use collaboration_runtime::{CodexAccountServers as _, NativeControlBackend};
use switchboard_account_contracts::{AccountProfileStorePort as _, HarnessAuthMethod};
use switchboard_credential_custody::{
    MachineHandoffKeyCustody, OnboardingEnvelopeOpener, OnboardingSecretPlaintext,
    seal_onboarding_secret_for_challenge,
};
use switchboard_harness_account_link::{OnboardingMethod, ProfileSignIn, Started};

/// How often a sign-in looks whether the running work is over.
const IDLE_LOOK: Duration = Duration::from_millis(500);

struct SigningIn {
    rig: Rig,
    ports: super::super::Ports,
    session: collaboration_protocol::SessionRef,
    server: StandInServer,
}

impl SigningIn {
    /// A session whose turn runs on its account's server.
    async fn beside_a_turn(auth_method: HarnessAuthMethod) -> Self {
        let rig = Rig::signed_in_with(auth_method, &[3]).await;
        let session = rig.stored_session("one", Some(3)).await;
        let servers = rig.servers.clone();
        let (account, placed) = (id(3).as_uuid(), session.clone());
        let place =
            tokio::spawn(async move { servers.start_for(account, &placed).await.map(drop) });
        let mut server = rig.codex.next_server().await;
        server.listen().await;
        rig.finish(place).await.unwrap().unwrap();
        server.thread("one", true).await;
        Self {
            ports: super::super::Ports {
                runtime: rig.accounts.clone(),
                clock: rig.clock.clone(),
            },
            rig,
            session,
            server,
        }
    }

    async fn account(&self) -> AccountProfile {
        let store = self.rig.accounts.controller().store();
        store.load_profile(id(3)).await.unwrap().unwrap()
    }

    async fn work(&self) -> Result<NativeControlBackend, String> {
        let work = self.rig.servers.start_for(id(3).as_uuid(), &self.session);
        work.await.map_err(|refused| refused.to_string())
    }

    /// The sign-in looks several times and the turn is left alone.
    async fn looks_and_waits(&mut self) {
        for _ in 0..3 {
            let clock = &self.rig.clock;
            clock
                .not_due_check_now(clock.monotonic_now() + IDLE_LOOK)
                .await;
            clock.advance(IDLE_LOOK).unwrap();
        }
        self.server.thread("another", false).await;
        assert_eq!(self.server.told_to_stop, 0);
        let refused = self.work().await.err().unwrap();
        assert!(refused.contains("signing in"), "{refused}");
    }
}

async fn begun(
    ports: &super::super::Ports,
    account: AccountProfile,
    method: OnboardingMethod,
) -> Started {
    ports
        .start(account, method, CeremonyId::new_v7(1, [9; 10]))
        .await
}

/// The device sign-in stops the server before it shows its code, because it needs the
/// account's folder and socket for a server of its own.
#[tokio::test]
async fn a_device_sign_in_waits_for_the_running_turn_and_then_owns_the_account() {
    let mut journey = SigningIn::beside_a_turn(HarnessAuthMethod::OAuth).await;
    let (ports, account) = (journey.ports.clone(), journey.account().await);
    let sign_in =
        tokio::spawn(async move { begun(&ports, account, OnboardingMethod::DeviceCode).await });
    journey.looks_and_waits().await;
    journey.server.thread("one", false).await;
    let codex = &journey.rig.codex;
    let mut login = drive(&journey.rig.clock, IDLE_LOOK, codex.next_server()).await;
    assert_eq!(login.started.socket, journey.server.started.socket);
    login.listen().await;
    let (_, sign_in) = journey.rig.finish(sign_in).await.unwrap().unwrap();
    while journey.server.next().await.is_some() {}
    assert_eq!(journey.server.told_to_stop, 1);

    // The person takes their time. The account still belongs to the sign-in.
    journey.rig.clock.advance(Duration::from_secs(600)).unwrap();
    assert!(journey.work().await.is_err());
    let finish = tokio::spawn(sign_in.finish(None, CancellationToken::new()));
    login.complete_login().await;
    assert!(finish.await.unwrap().is_ok());
    while login.next().await.is_some() {}
    journey.takes_work_on_a_new_server().await;
}

impl SigningIn {
    async fn takes_work_on_a_new_server(self) {
        let servers = self.rig.servers.clone();
        let session = self.session.clone();
        let work =
            tokio::spawn(
                async move { servers.start_for(id(3).as_uuid(), &session).await.map(drop) },
            );
        let mut work = work;
        let mut next = tokio::select! {
            ended = &mut work => panic!("no server was started: {ended:?}"),
            next = self.rig.codex.next_server() => next,
        };
        assert_ne!(next.started.pid, self.server.started.pid);
        next.listen().await;
        self.rig.finish(work).await.unwrap().unwrap();
        self.rig.servers.shutdown().await;
    }
}

/// What the person typed on the page, as it reaches this Mac.
fn entered(rig: &Rig, secret: &str) -> OnboardingSecretPlaintext {
    let custody = &rig.accounts.link_custody;
    let identity = MachineHandoffKeyCustody::new(custody.backend.as_ref(), custody.store);
    let identity = Arc::new(identity.load_or_create().unwrap());
    let mut opener = OnboardingEnvelopeOpener::new(identity.clone());
    let challenge = opener.begin_ceremony(
        CeremonyId::new_v7(1, [9; 10]),
        String::from(id(1)).parse().unwrap(),
        switchboard_account_contracts::AccountHarnessKind::Codex,
        OnboardingMethod::NativeApiKey,
        None,
        10,
        0,
    );
    let challenge = challenge.unwrap();
    let sealed =
        seal_onboarding_secret_for_challenge(identity.public_key_bytes(), &challenge, secret);
    opener.open_envelope(&sealed.unwrap(), 1).unwrap()
}

/// A key is read once, when a server starts.
#[tokio::test]
async fn an_api_key_is_written_only_after_the_running_turn_and_its_server() {
    let mut journey = SigningIn::beside_a_turn(HarnessAuthMethod::ApiKey).await;
    let account = journey.account().await;
    let (_, sign_in) = begun(&journey.ports, account, OnboardingMethod::NativeApiKey)
        .await
        .unwrap();
    let key = entered(&journey.rig, "a-new-key");
    let finish = tokio::spawn(sign_in.finish(Some(key), CancellationToken::new()));
    let login = journey.server.started.codex_home.join("auth.json");
    journey.looks_and_waits().await;
    let written = std::fs::read_to_string(&login).unwrap();
    assert!(written.contains("an-old-key"));
    journey.server.thread("one", false).await;
    let finished = drive(&journey.rig.clock, IDLE_LOOK, finish).await.unwrap();
    assert!(finished.is_ok());
    // Its result keeps the account's folder locked until the page saved it.
    drop(finished);
    let written = std::fs::read_to_string(&login).unwrap();
    assert!(written.contains("a-new-key"));
    while journey.server.next().await.is_some() {}
    assert_eq!(journey.server.told_to_stop, 1);
    journey.takes_work_on_a_new_server().await;
}

/// A person signs in again because the account hangs. No work is on a server that never
/// became ready, so the sign-in does not wait for it.
#[tokio::test]
async fn a_sign_in_ends_a_server_that_never_becomes_ready() {
    let rig = Rig::with_accounts(&[3]).await;
    let session = rig.stored_session("one", Some(3)).await;
    let servers = rig.servers.clone();
    let work =
        tokio::spawn(async move { servers.start_for(id(3).as_uuid(), &session).await.map(drop) });
    let mut silent = rig.codex.next_server().await;
    let ports = super::super::Ports {
        runtime: rig.accounts.clone(),
        clock: rig.clock.clone(),
    };
    let store = rig.accounts.controller().store();
    let account = store.load_profile(id(3)).await.unwrap().unwrap();
    let sign_in =
        tokio::spawn(async move { begun(&ports, account, OnboardingMethod::DeviceCode).await });
    // The clock stands until the server says that it was told. Time that passed meanwhile
    // would be its grace, and it would be killed before it could say so.
    silent
        .until(|event| *event == crate::codex_stand_in_test_support::Event::ToldToStop)
        .await;
    let mut login = drive(&rig.clock, IDLE_LOOK, rig.codex.next_server()).await;
    let refused = work.await.unwrap().err().unwrap().to_string();
    assert!(refused.contains("sign"), "{refused}");
    login.listen().await;
    let (_, sign_in) = rig.finish(sign_in).await.unwrap().unwrap();
    sign_in.cancel().await;
    rig.servers.shutdown().await;
}

/// Nothing was changed yet, so the same server goes on.
#[tokio::test]
async fn a_sign_in_that_is_given_up_while_it_waits_leaves_the_server_alone() {
    let mut journey = SigningIn::beside_a_turn(HarnessAuthMethod::OAuth).await;
    let (ports, account) = (journey.ports.clone(), journey.account().await);
    let sign_in =
        tokio::spawn(async move { begun(&ports, account, OnboardingMethod::DeviceCode).await });
    journey.looks_and_waits().await;
    sign_in.abort();
    assert!(sign_in.await.is_err_and(|ended| ended.is_cancelled()));
    while journey.work().await.is_err() {
        tokio::task::yield_now().await;
    }
    journey.server.thread("one", false).await;
    assert_eq!(journey.server.told_to_stop, 0);
    journey.rig.servers.shutdown().await;
}

/// The person closes the page while the login's own server starts. Another sign-in, or work,
/// comes only after that server is gone, because all of them use one socket.
#[tokio::test]
async fn a_sign_in_that_is_given_up_frees_the_account_after_its_program_is_gone() {
    let rig = Rig::with_accounts(&[3]).await;
    let session = rig.stored_session("one", Some(3)).await;
    let ports = super::super::Ports {
        runtime: rig.accounts.clone(),
        clock: rig.clock.clone(),
    };
    let store = rig.accounts.controller().store();
    let account = store.load_profile(id(3)).await.unwrap().unwrap();
    let sign_in =
        tokio::spawn(async move { begun(&ports, account, OnboardingMethod::DeviceCode).await });
    let login = rig.codex.next_server().await;
    sign_in.abort();
    assert!(sign_in.await.is_err_and(|ended| ended.is_cancelled()));
    let servers = rig.servers.clone();
    let work = tokio::spawn(async move {
        loop {
            match servers.start_for(id(3).as_uuid(), &session).await {
                Err(refused) if refused.to_string().contains("signing in") => {
                    tokio::task::yield_now().await;
                }
                ended => return ended.map(drop),
            }
        }
    });
    let mut next = rig.codex.next_server().await;
    let pid = i32::try_from(login.started.pid).unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    assert!(rustix::process::test_kill_process(pid).is_err());
    next.listen().await;
    rig.finish(work).await.unwrap().unwrap();
    rig.servers.shutdown().await;
}
