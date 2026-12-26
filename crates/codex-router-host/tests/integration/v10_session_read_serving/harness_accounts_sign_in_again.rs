//! Signing in again on an account whose worker runs, through Central and the page's own
//! calls: the login changes only while no worker uses it.
use super::*;
use crate::v10_session_read_serving::{
    harness_accounts_enrollment::{machine_handoff_key, owner_call},
    publisher_clock::until,
};
use central_link_protocol::person_link_rpc::{
    CeremonyIdWire, MachineOnboardingReply, OnboardingCeremonyStateWire as State,
};
use serde_json::json;
use std::time::Duration;

const LOOK: Duration = Duration::from_millis(500);

struct SigningIn {
    host: Accounts,
    target: SessionRef,
    root: PathBuf,
}

impl SigningIn {
    /// A Host with one account, whose worker holds one session.
    async fn new(operation: &str) -> Self {
        let mut host = Accounts::new(AccountHarnessKind::Claude).await;
        host.start(true).await;
        let target = host.create(operation).await;
        host.prompt(&target).await.expect("a first turn");
        let root = host.stack.router_root.clone();
        Self { host, target, root }
    }

    fn worker(&self) -> String {
        fs::read_to_string(self.root.join("last-program")).expect("a program ran")
    }

    fn worker_runs(&self) -> bool {
        let pid = rustix::process::Pid::from_raw(self.worker().parse().expect("pid"));
        rustix::process::test_kill_process(pid.expect("child")).is_ok()
    }

    /// What each sign-in saw of the account's worker when it changed the login.
    fn worker_at_sign_in(&self) -> Vec<String> {
        let seen = fs::read_to_string(self.root.join("worker-at-sign-in"));
        let seen = seen.unwrap_or_default();
        seen.lines().map(str::to_owned).collect()
    }

    /// Ask for a new sign-in on the account and paste the code of `person`.
    async fn begin(&self, person: &str, serial: u32) -> CeremonyIdWire {
        fs::write(self.root.join("next-person"), person).expect("next person");
        let central = &self.host.stack.central;
        let machine = &self.host.stack.machine;
        let begun = owner_call(
            central,
            json!({"operation":"begin","operationId":format!("019f0000-0000-7000-8000-{serial:012x}"),
                "machineId":machine,"harness":"claude","method":"browserCodePaste",
                "profileLabel":"reopen","targetProfileId":String::from(account_id()),"expiresInSeconds":60}),
        )
        .await;
        let MachineOnboardingReply::Status { ceremony_id, .. } = begun else {
            panic!("the sign-in was refused: {begun:?}")
        };
        let challenge = loop {
            let status = self.status(&ceremony_id).await;
            if let MachineOnboardingReply::Status {
                challenge: Some(challenge),
                ..
            } = status
            {
                break challenge;
            }
            tokio::task::yield_now().await;
        };
        let envelope = switchboard_harness_account_link::test_support::answer(
            &machine_handoff_key(central, machine).await,
            &challenge,
            "again-fixture",
        )
        .expect("authenticate challenge")
        .expect("a sealed answer");
        let answered = owner_call(
            central,
            json!({"operation":"submitEnvelope","operationId":format!("019f0000-0000-7000-8001-{serial:012x}"),
                "ceremonyId":ceremony_id,"envelope":envelope}),
        )
        .await;
        assert!(matches!(answered, MachineOnboardingReply::Status { .. }));
        ceremony_id
    }

    async fn status(&self, id: &CeremonyIdWire) -> MachineOnboardingReply {
        let read = json!({"operation":"readStatus","ceremonyId":id});
        owner_call(&self.host.stack.central, read).await
    }

    /// The sign-in looks for idle work; the clock moves from one look to the next.
    async fn next_look(&self) {
        let clock = &self.host.stack.clock;
        clock.not_due_check_now(clock.monotonic_now() + LOOK).await;
        clock.advance(LOOK).expect("next look");
    }

    async fn ended(&self, id: &CeremonyIdWire) -> State {
        loop {
            if let MachineOnboardingReply::Status { state, .. } = self.status(id).await
                && matches!(state, State::Completed | State::Failed | State::Cancelled)
            {
                return state;
            }
            tokio::task::yield_now().await;
        }
    }
}

#[tokio::test]
async fn a_new_sign_in_waits_for_the_running_turn_and_the_session_goes_on_after_it() {
    let journey = SigningIn::new("019f0000-0000-7000-8000-00000000df21").await;
    let SigningIn { host, target, root } = &journey;
    let old_worker = journey.worker();
    fs::write(root.join("hold-turn"), []).expect("hold the turn");
    let mut turn = Box::pin(host.prompt(target));
    tokio::select! {
        early = &mut turn => panic!("the turn ended before it was released: {early:?}"),
        () = until(|| root.join("turn-held").exists()) => {}
    }
    let sign_in = journey.begin("first", 0xa1).await;
    for _look in 0..3 {
        journey.next_look().await;
    }
    assert!(journey.worker_runs(), "its turn still runs");
    assert!(journey.worker_at_sign_in().is_empty());
    assert!(host.load(target).await.is_err(), "no new work meanwhile");

    fs::remove_file(root.join("hold-turn")).expect("release the turn");
    turn.await.expect("the running turn finished");
    while journey.worker_runs() {
        tokio::select! {
            () = journey.next_look() => {}
            () = until(|| !journey.worker_runs()) => {}
        }
    }
    assert_eq!(journey.ended(&sign_in).await, State::Completed);
    assert_eq!(journey.worker_at_sign_in(), ["gone"]);

    host.load(target).await.expect("the same session goes on");
    host.prompt(target).await.expect("on a new worker");
    assert_ne!(journey.worker(), old_worker);
    let account = Some(account_id().as_uuid());
    assert_eq!(host.row(target).await, (SessionDesiredState::Open, account));

    // Somebody else on the same account: the session stays with it and is refused.
    let other = journey.begin("second", 0xa2).await;
    assert_eq!(journey.ended(&other).await, State::Failed);
    assert_eq!(journey.worker_at_sign_in(), ["gone", "gone"]);
    let programs = host.programs();
    assert!(host.load(target).await.is_err());
    assert_eq!(host.programs(), programs, "nothing ran as the other person");
    assert_eq!(host.row(target).await, (SessionDesiredState::Open, account));
    let mut host = journey.host;
    host.stop().await;
    host.stack.central.close().await.expect("stop Central");
}

#[tokio::test]
async fn a_cancelled_new_sign_in_leaves_the_running_worker_and_its_login() {
    let journey = SigningIn::new("019f0000-0000-7000-8000-00000000df22").await;
    let SigningIn { host, target, root } = &journey;
    let worker = journey.worker();
    fs::write(root.join("hold-turn"), []).expect("hold the turn");
    let mut turn = Box::pin(host.prompt(target));
    tokio::select! {
        early = &mut turn => panic!("the turn ended before it was released: {early:?}"),
        () = until(|| root.join("turn-held").exists()) => {}
    }
    let sign_in = journey.begin("first", 0xb1).await;
    journey.next_look().await;
    let cancelled = owner_call(
        &host.stack.central,
        json!({"operation":"cancel","operationId":"019f0000-0000-7000-8000-00000000db88","ceremonyId":sign_in}),
    )
    .await;
    assert!(matches!(
        cancelled,
        MachineOnboardingReply::Status {
            state: State::Cancelled,
            ..
        }
    ));
    fs::remove_file(root.join("hold-turn")).expect("release the turn");
    turn.await.expect("the running turn finished");
    // The account takes work again as soon as the Mac heard of it.
    while host.prompt(target).await.is_err() {
        tokio::task::yield_now().await;
    }
    assert_eq!(journey.worker(), worker);
    assert!(journey.worker_runs());
    assert!(journey.worker_at_sign_in().is_empty());
    let mut host = journey.host;
    host.stop().await;
    host.stack.central.close().await.expect("stop Central");
}
