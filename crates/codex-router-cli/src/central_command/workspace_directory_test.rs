use std::{
    ffi::OsString,
    io,
    pin::pin,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use central_person_link_client::{
    PersonLinkError,
    test_support::{fixture_signin::RefreshGate, hung_successor_save::HungSuccessorSave},
    workspaces::{CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult},
};
use router_clock::{ManualClock, RuntimeClock};
use tokio::sync::Notify;

use super::*;
use crate::central_command::{
    CentralCommand, arguments::WorkspaceCommand, login_ready_marker::announce_saved_login,
    person_connection::with_drained_person_client,
    real_central_fixture_test::RealCentralFixture as WorkspaceFixture,
};

fn parse_workspaces(extra: &[&str]) -> WorkspacesListArguments {
    let args = ["workspaces", "--target", "fleet.json"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(OsString::from)
        .collect();
    match CentralCommand::parse(args).unwrap() {
        CentralCommand::Workspaces(arguments) => arguments,
        other => panic!("expected workspaces command, got {other:?}"),
    }
}

fn parse_create(extra: &[&str]) -> WorkspaceCreateArguments {
    let args = ["workspace", "create", "--target", "fleet.json"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(OsString::from)
        .collect();
    match CentralCommand::parse(args).unwrap() {
        CentralCommand::Workspace(WorkspaceCommand::Create(arguments)) => arguments,
        other => panic!("expected workspace create command, got {other:?}"),
    }
}

#[tokio::test]
async fn workspace_create_renders_text_and_json_and_handles_refusals_on_real_central() {
    let fixture = WorkspaceFixture::start(|_| {}).await;
    let mut client = fixture.client();

    let mut stdout = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering", "--description", "Core engineering"]),
        &mut client,
        &mut stdout,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Created);
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("Created workspace: Engineering\n"), "{text}");
    assert!(text.contains("Workspace ID: "), "{text}");
    assert!(text.contains("State: active\n"), "{text}");
    assert!(text.contains("Description: Core engineering\n"), "{text}");

    let mut json_stdout = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Operations", "--json"]),
        &mut client,
        &mut json_stdout,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Created);
    let created: CreateOrganizationWorkspaceResult = serde_json::from_slice(&json_stdout).unwrap();
    assert!(
        matches!(
            &created,
            CreateOrganizationWorkspaceResult::Created { workspace }
                if workspace.name.as_str() == "Operations" && workspace.description.as_str().is_empty()
        ),
        "{created:?}"
    );

    let mut duplicate_text = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering"]),
        &mut client,
        &mut duplicate_text,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Refused);
    assert_eq!(
        String::from_utf8(duplicate_text).unwrap(),
        "Central refused workspace creation: workspace name is already in use.\n"
    );

    let mut duplicate_json = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering", "--json"]),
        &mut client,
        &mut duplicate_json,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Refused);
    assert_eq!(
        serde_json::from_slice::<CreateOrganizationWorkspaceResult>(&duplicate_json).unwrap(),
        CreateOrganizationWorkspaceResult::Refused {
            reason: CreateOrganizationWorkspaceRefusal::NameInUse {},
        }
    );

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn workspace_create_reports_second_factor_refusal_cleanly() {
    let fixture = WorkspaceFixture::start(|person| {
        person.second_factor_at = None;
    })
    .await;
    let mut client = fixture.client();

    let mut stdout = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "NeedsTwoFactor"]),
        &mut client,
        &mut stdout,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Refused);
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("recent second-factor sign-in required"),
        "{text}"
    );

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn workspaces_list_prints_id_name_state_and_json_on_real_central() {
    let fixture = WorkspaceFixture::start(|_| {}).await;
    let mut client = fixture.client();

    let mut create_out = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering", "--description", "Core engineering"]),
        &mut client,
        &mut create_out,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Created);

    let mut text_stdout = Vec::new();
    list_with_client(&parse_workspaces(&[]), &mut client, &mut text_stdout)
        .await
        .unwrap();
    let text = String::from_utf8(text_stdout).unwrap();
    assert!(text.contains("Workspace ID: "), "{text}");
    assert!(text.contains("Name: Engineering\n"), "{text}");
    assert!(text.contains("State: active\n"), "{text}");
    // The creator is the workspace's first manager.
    assert!(text.contains("Membership: manager\n"), "{text}");
    assert!(text.contains("Description: Core engineering\n"), "{text}");
    assert!(
        !text.contains("Press Return to refresh"),
        "default workspaces output must exit cleanly without watch prompt: {text}"
    );

    let mut json_stdout = Vec::new();
    list_with_client(
        &parse_workspaces(&["--json"]),
        &mut client,
        &mut json_stdout,
    )
    .await
    .unwrap();
    let payload: serde_json::Value = serde_json::from_slice(&json_stdout).unwrap();
    let workspaces = payload["workspaces"].as_array().unwrap();
    assert!(
        workspaces.iter().any(|entry| {
            entry["workspace"]["name"] == "Engineering"
                && entry["workspace"]["state"] == "active"
                && entry["workspace"]["workspaceId"].as_str().is_some()
                && entry["callerMembership"] == "activeManager"
        }),
        "{payload}"
    );

    drop(client);
    fixture.close().await;
}

/// `central workspaces` with a saved access token that Sign-in refuses after five seconds, and
/// a Keychain that then hangs while saving the new login. The refresh so has five seconds more
/// than the call that started it.
struct ListingWithHungSave {
    refusal: Arc<RefreshGate>,
    store: Arc<HungSuccessorSave>,
    refreshes_before: usize,
    call_ended: Notify,
}

impl ListingWithHungSave {
    async fn prepare(fixture: &WorkspaceFixture) -> (Self, mpsc::Sender<()>) {
        // An earlier command leaves an access token that Sign-in and Central accept.
        list_with_client(
            &parse_workspaces(&[]),
            &mut fixture.client(),
            &mut Vec::new(),
        )
        .await
        .unwrap();
        let (store, release) = HungSuccessorSave::around(fixture.signin.login_item());
        let listing = Self {
            refusal: fixture.signin.relay.hold_next_access_rejection(),
            store,
            refreshes_before: refresh_attempts(fixture),
            call_ended: Notify::new(),
        };
        (listing, release)
    }

    async fn run(&self, client: PersonLinkClient, clock: &ManualClock) -> CentralCommandError {
        with_drained_person_client(client, clock, async |client| {
            let listed = list_with_client(&parse_workspaces(&[]), client, &mut Vec::new()).await;
            self.call_ended.notify_one();
            listed
        })
        .await
        .unwrap_err()
    }

    /// Ends the call at its 30 seconds, while Sign-in has rotated the login and the save hangs.
    async fn reach_the_call_deadline(&self, clock: &ManualClock) {
        self.refusal.committed.notified().await;
        clock.advance(Duration::from_secs(5)).unwrap();
        self.refusal.release.notify_one();
        self.store.started.notified().await;
        clock.advance(Duration::from_secs(25)).unwrap();
        self.call_ended.notified().await;
    }
}

fn refresh_attempts(fixture: &WorkspaceFixture) -> usize {
    fixture
        .signin
        .relay
        .evidence
        .lock()
        .unwrap()
        .refresh_attempts
}

fn assert_call_deadline(error: &CentralCommandError) {
    assert!(
        matches!(
            error,
            CentralCommandError::PersonLink(PersonLinkError::Deadline)
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_command_past_its_deadline_returns_only_after_its_refresh_saved_the_new_login() {
    let fixture = WorkspaceFixture::start(|_| {}).await;
    let clock = fixture.clock.clone();
    let (listing, release) = ListingWithHungSave::prepare(&fixture).await;
    let client = fixture.signin.client_storing_through(listing.store.clone());

    let mut command = pin!(listing.run(client, &clock));
    // The command is polled first, so it is still running after its call ended.
    tokio::select! {
        biased;
        error = &mut command => panic!("returned with the save still running: {error:?}"),
        () = listing.reach_the_call_deadline(&clock) => {}
    }
    assert!(!fixture.signin.relay.rotation_saved());
    clock.advance(Duration::from_secs(1)).unwrap();
    release.send(()).unwrap();
    assert_call_deadline(&command.await);

    // The next process uses the saved login, on the real Central.
    assert!(fixture.signin.relay.rotation_saved());
    let mut stdout = Vec::new();
    let mut reopened = fixture.client();
    list_with_client(&parse_workspaces(&[]), &mut reopened, &mut stdout)
        .await
        .unwrap();
    assert_eq!(String::from_utf8(stdout).unwrap(), "No workspaces.\n");
    assert_eq!(refresh_attempts(&fixture), listing.refreshes_before + 1);

    drop(reopened);
    fixture.close().await;
}

#[tokio::test]
async fn a_command_whose_save_never_ends_returns_30_seconds_after_its_deadline() {
    let fixture = WorkspaceFixture::start(|_| {}).await;
    let clock = fixture.clock.clone();
    let (listing, release) = ListingWithHungSave::prepare(&fixture).await;
    let client = fixture.signin.client_storing_through(listing.store.clone());
    let started = clock.monotonic_now();
    let refresh_deadline = started.after(Duration::from_secs(35));
    let drain_deadline = started.after(Duration::from_secs(60));

    let mut command = pin!(listing.run(client, &clock));
    tokio::select! {
        biased;
        error = &mut command => panic!("returned with the save still running: {error:?}"),
        () = async {
            listing.reach_the_call_deadline(&clock).await;
            // The refresh gives up on the save and ends in the poll that drops its last wait.
            clock.advance(Duration::from_secs(5)).unwrap();
            for wait in clock.wait_registrations_since(0) {
                if wait.deadline == refresh_deadline {
                    clock.wait_until_dropped(wait.id).await;
                }
            }
            clock.advance(Duration::from_millis(24_999)).unwrap();
            clock.not_due_check_now(drain_deadline).await;
        } => {}
    }
    clock.advance(Duration::from_millis(1)).unwrap();
    assert_call_deadline(&command.await);

    // The process ends here, and the hung save with it. The login it could not replace is
    // still saved, and Sign-in gives its successor again.
    drop(release);
    let mut reopened = fixture.client();
    let mut stdout = Vec::new();
    list_with_client(&parse_workspaces(&[]), &mut reopened, &mut stdout)
        .await
        .unwrap();
    assert_eq!(String::from_utf8(stdout).unwrap(), "No workspaces.\n");
    assert_eq!(refresh_attempts(&fixture), listing.refreshes_before + 2);
    assert_eq!(fixture.signin.relay.evidence.lock().unwrap().replays, 1);
    assert!(fixture.signin.relay.rotation_saved());

    drop(reopened);
    fixture.close().await;
}

const SIGN_IN_ADDRESS: &str = "https://sign-in.example.invalid/device";

#[derive(Clone, Default)]
struct FlushTrackingOutput {
    buffer: Arc<Mutex<Vec<u8>>>,
    flushes: Arc<Mutex<usize>>,
}

impl FlushTrackingOutput {
    fn text(&self) -> String {
        String::from_utf8(self.buffer.lock().unwrap().clone()).unwrap()
    }

    fn flush_count(&self) -> usize {
        *self.flushes.lock().unwrap()
    }
}

impl Write for FlushTrackingOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer
            .lock()
            .map_err(|_| io::Error::other("output lock poisoned"))?
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        *self
            .flushes
            .lock()
            .map_err(|_| io::Error::other("flush lock poisoned"))? += 1;
        Ok(())
    }
}

struct StubLoginSession {
    output_observer: FlushTrackingOutput,
    text_during_wait: Option<String>,
    flushes_during_wait: usize,
    should_fail: bool,
}

impl StubLoginSession {
    fn succeeding(output_observer: FlushTrackingOutput) -> Self {
        Self {
            output_observer,
            text_during_wait: None,
            flushes_during_wait: 0,
            should_fail: false,
        }
    }

    fn failing(output_observer: FlushTrackingOutput) -> Self {
        Self {
            should_fail: true,
            ..Self::succeeding(output_observer)
        }
    }
}

impl PersonLoginSession for StubLoginSession {
    async fn login(
        &mut self,
        show_instructions: impl FnOnce(&DeviceLoginInstructions, std::time::Duration) -> io::Result<()>,
        mut progress: impl FnMut(DeviceLoginProgress),
    ) -> Result<(), CentralCommandError> {
        show_instructions(
            &DeviceLoginInstructions {
                verification_uri: SIGN_IN_ADDRESS.parse().unwrap(),
                user_code: "TEST-ONLY".to_owned(),
            },
            std::time::Duration::from_secs(659),
        )?;
        progress(DeviceLoginProgress::Unavailable);
        progress(DeviceLoginProgress::Recovered);
        self.text_during_wait = Some(self.output_observer.text());
        self.flushes_during_wait = self.output_observer.flush_count();
        if self.should_fail {
            return Err(central_person_link_client::FleetLoginError::Denied.into());
        }
        Ok(())
    }
}

fn parse_login(extra: &[&str]) -> LoginArguments {
    let args = ["login", "--target", "fleet.json"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(OsString::from)
        .collect();
    match CentralCommand::parse(args).unwrap() {
        CentralCommand::Login(arguments) => arguments,
        other => panic!("expected login command, got {other:?}"),
    }
}

const WAITING: &str = "Open this address in a browser, on any device:\n  https://sign-in.example.invalid/device\nand type this code:\n  TEST-ONLY\nThe code works for 10 minutes. Waiting for your approval...\n";

#[tokio::test]
async fn central_login_flushes_manual_instructions_and_opens_only_the_bare_uri_locally() {
    for (flags, over_ssh, opener_fails, should_open) in [
        (&[][..], false, false, true),
        (&["--no-browser"][..], false, false, false),
        (&[][..], true, false, false),
        (&[][..], false, true, true),
    ] {
        let mut stdout = FlushTrackingOutput::default();
        let mut session = StubLoginSession::succeeding(stdout.clone());
        let mut stderr = Vec::new();
        let mut opened = None;
        let mut announced_after = Vec::new();
        let printed = stdout.clone();
        login_with_session(
            &parse_login(flags),
            &mut session,
            over_ssh,
            |address| {
                opened = Some(address.to_owned());
                if opener_fails {
                    Err(io::ErrorKind::NotFound.into())
                } else {
                    Ok(())
                }
            },
            || announced_after.push(printed.text()),
            &mut stdout,
            &mut stderr,
        )
        .await
        .unwrap();

        assert_eq!(opened.as_deref(), should_open.then_some(SIGN_IN_ADDRESS));
        assert_eq!(session.flushes_during_wait, 1);
        assert!(session.text_during_wait.as_deref() == Some(WAITING));
        // Gateways hear of the login once, when it is saved and before the owner does.
        assert!(announced_after == [WAITING]);
        assert_eq!(stdout.flush_count(), 2);
        assert!(stdout.text() == format!("{WAITING}Central login saved.\n"));
        assert_eq!(
            String::from_utf8(stderr).unwrap(),
            "Sign-in does not answer at the moment. Still trying until the code ends.\nSign-in is answering again.\n"
        );
    }
}

#[tokio::test]
async fn central_login_never_reports_success_after_denial() {
    let mut stdout = FlushTrackingOutput::default();
    let mut session = StubLoginSession::failing(stdout.clone());
    let error = login_with_session(
        &parse_login(&["--no-browser"]),
        &mut session,
        false,
        |_| Ok(()),
        || panic!("a denied login was announced to gateways"),
        &mut stdout,
        &mut Vec::new(),
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("denied"));
    assert!(stdout.text() == WAITING);
}

/// Wrong behavior rejected: a login that was saved is reported as failed because the file that
/// wakes gateways could not be written.
#[tokio::test]
async fn a_saved_login_succeeds_whatever_state_the_broker_directory_is_in() {
    let never_ran = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    std::fs::create_dir(shared.path().join("broker")).unwrap();
    for router_root in [Some(never_ran.path()), Some(shared.path()), None] {
        let mut stdout = FlushTrackingOutput::default();
        let mut session = StubLoginSession::succeeding(stdout.clone());
        let clock = ManualClock::new(chrono::DateTime::UNIX_EPOCH);
        login_with_session(
            &parse_login(&["--no-browser"]),
            &mut session,
            false,
            |_| Ok(()),
            || announce_saved_login(router_root, &clock),
            &mut stdout,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert!(stdout.text().ends_with("Central login saved.\n"));
    }
    assert!(!never_ran.path().join("broker").exists());
}

#[test]
fn keychain_retry_explains_approval_and_how_to_stop() {
    let mut stderr = Vec::new();
    show_login_progress(DeviceLoginProgress::RetryingSave, &mut stderr);
    let message = String::from_utf8(stderr).unwrap();
    for required in [
        "approved",
        "could not be saved",
        "Unlock the Keychain",
        "Retrying",
        "Ctrl-C",
    ] {
        assert!(message.contains(required));
    }
}
