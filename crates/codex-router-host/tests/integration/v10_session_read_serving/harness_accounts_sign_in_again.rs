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
const CREATE: &str = "019f0000-0000-7000-8000-00000000df21";

struct SigningIn {
    host: Accounts,
    root: PathBuf,
}

impl SigningIn {
    /// A Host with one account.
    async fn new(harness: AccountHarnessKind) -> Self {
        let mut host = Accounts::new(harness).await;
        host.start(true).await;
        let root = host.stack.router_root.clone();
        Self { host, root }
    }

    /// A session on the account's worker, after its first turn.
    async fn session(&self) -> SessionRef {
        let target = self.host.create(CREATE).await;
        self.host.prompt(&target).await.expect("a first turn");
        target
    }

    async fn stop(mut self) {
        self.host.stop().await;
        self.host.stack.central.close().await.expect("stop Central");
    }

    fn hold(&self, what: &str) {
        fs::write(self.root.join(what), []).expect("hold the program");
    }

    /// Look three times while the program still works, let it go on, and let `work` finish.
    /// Then the worker stops.
    async fn waits_for<T>(&self, held: &str, work: impl Future<Output = T>) -> T {
        for _look in 0..3 {
            self.next_look().await;
        }
        assert!(self.worker_runs(), "its work still runs");
        assert!(self.worker_at_sign_in().is_empty());
        fs::remove_file(self.root.join(held)).expect("let the program go on");
        let finished = work.await;
        while self.worker_runs() {
            tokio::select! {
                () = self.next_look() => {}
                () = until(|| !self.worker_runs()) => {}
            }
        }
        finished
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
        self.begin_with(person, "again-fixture", serial).await
    }

    async fn begin_with(&self, person: &str, code: &str, serial: u32) -> CeremonyIdWire {
        let endpoint = self.host.harness.canonical_endpoint_id();
        let harness = endpoint.trim_end_matches("-local");
        fs::write(self.root.join("next-person"), person).expect("next person");
        let central = &self.host.stack.central;
        let machine = &self.host.stack.machine;
        let begun = owner_call(
            central,
            json!({"operation":"begin","operationId":format!("019f0000-0000-7000-8000-{serial:012x}"),
                "machineId":machine,"harness":harness,"method":"browserCodePaste",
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
            code,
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

/// The running turn and the message queued behind it are both answered on the old worker.
/// Then the login changes, and the session goes on under the same account.
async fn a_new_sign_in_waits_for_accepted_work(harness: AccountHarnessKind) {
    let journey = SigningIn::new(harness).await;
    let target = &journey.session().await;
    let SigningIn { host, root } = &journey;
    let old_worker = journey.worker();
    journey.hold("hold-turn");
    let turn = host.prompt(target);
    let queued = async {
        until(|| root.join("turn-held").exists()).await;
        host.prompt(target).await
    };
    let mut both = Box::pin(async { tokio::join!(turn, queued) });
    let supervisor = host.stack.supervisor();
    tokio::select! {
        early = &mut both => panic!("a turn ended before it was released: {early:?}"),
        // The running turn stays in the queue as a started entry.
        () = until(|| {
            root.join("turn-held").exists()
                && supervisor.owner_session_snapshot(target).is_some_and(|session| {
                    session.queue.iter().any(|entry| !entry.started)
                })
        }) => {}
    }
    // The Host's own stop waits for everyone who holds it.
    drop(supervisor);
    let sign_in = journey.begin("first", 0xa1).await;
    journey.next_look().await;
    assert!(host.load(target).await.is_err(), "no new work meanwhile");
    let (turn, queued) = journey.waits_for("hold-turn", both).await;
    turn.expect("the running turn finished");
    queued.expect("the queued message was sent");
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
    journey.stop().await;
}

#[tokio::test]
async fn a_new_claude_sign_in_waits_for_accepted_work_and_the_session_goes_on_after_it() {
    Box::pin(a_new_sign_in_waits_for_accepted_work(
        AccountHarnessKind::Claude,
    ))
    .await;
}
#[tokio::test]
async fn a_new_antigravity_sign_in_waits_for_accepted_work_and_the_session_goes_on_after_it() {
    Box::pin(a_new_sign_in_waits_for_accepted_work(
        AccountHarnessKind::Antigravity,
    ))
    .await;
}

/// A create in progress ends first, on the worker it began on. Then a sign-in with a wrong
/// code fails: the account works again under the login it had.
async fn a_create_ends_first_and_a_failed_sign_in_keeps_the_login(harness: AccountHarnessKind) {
    let journey = SigningIn::new(harness).await;
    let SigningIn { host, root } = &journey;
    journey.hold("hold-create");
    let mut creating = Box::pin(host.create(CREATE));
    tokio::select! {
        early = &mut creating => panic!("the create ended before it was released: {early:?}"),
        () = until(|| root.join("create-held").exists()) => {}
    }
    let sign_in = journey.begin("first", 0xc1).await;
    let target = &journey.waits_for("hold-create", creating).await;
    assert_eq!(journey.ended(&sign_in).await, State::Completed);
    assert_eq!(journey.worker_at_sign_in(), ["gone"]);
    host.load(target).await.expect("the created session");
    host.prompt(target).await.expect("its first turn");

    let failed = journey.begin_with("second", "wrong-code", 0xc2).await;
    assert_eq!(journey.ended(&failed).await, State::Failed);
    assert_eq!(journey.worker_at_sign_in(), ["gone"], "no login changed");
    host.load(target).await.expect("the old login still serves");
    host.prompt(target)
        .await
        .expect("a turn under the old login");
    let account = Some(account_id().as_uuid());
    assert_eq!(host.row(target).await, (SessionDesiredState::Open, account));
    journey.stop().await;
}

/// The program of the account never answers its start. Signing in again does not wait for it.
async fn a_new_sign_in_ends_a_start_that_never_becomes_ready(harness: AccountHarnessKind) {
    let journey = SigningIn::new(harness).await;
    let SigningIn { host, root } = &journey;
    journey.hold("never-ready");
    let mut creating = Box::pin(host.create(CREATE));
    tokio::select! {
        early = &mut creating => panic!("the create ended without a program: {early:?}"),
        () = until(|| root.join("waits-forever").exists()) => {}
    }
    drop(creating);
    let silent = journey.worker();
    let sign_in = journey.begin("first", 0xd1).await;
    until(|| !journey.worker_runs()).await;
    journey.next_look().await;
    assert_eq!(journey.ended(&sign_in).await, State::Completed);
    assert_eq!(journey.worker_at_sign_in(), ["gone"]);
    assert_eq!(journey.worker(), silent, "no other program was started");
    journey.stop().await;
}
#[tokio::test]
async fn a_new_claude_sign_in_ends_a_start_that_never_becomes_ready() {
    a_new_sign_in_ends_a_start_that_never_becomes_ready(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn a_new_antigravity_sign_in_ends_a_start_that_never_becomes_ready() {
    a_new_sign_in_ends_a_start_that_never_becomes_ready(AccountHarnessKind::Antigravity).await;
}

#[tokio::test]
async fn a_claude_create_ends_first_and_a_failed_sign_in_keeps_the_login() {
    a_create_ends_first_and_a_failed_sign_in_keeps_the_login(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_create_ends_first_and_a_failed_sign_in_keeps_the_login() {
    a_create_ends_first_and_a_failed_sign_in_keeps_the_login(AccountHarnessKind::Antigravity).await;
}

#[tokio::test]
async fn a_cancelled_new_sign_in_leaves_the_running_worker_and_its_login() {
    let journey = SigningIn::new(AccountHarnessKind::Claude).await;
    let target = &journey.session().await;
    let SigningIn { host, root } = &journey;
    let worker = journey.worker();
    journey.hold("hold-turn");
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
    journey.stop().await;
}
