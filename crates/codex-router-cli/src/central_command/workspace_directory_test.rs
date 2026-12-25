use std::{
    ffi::OsString,
    io,
    sync::{Arc, Mutex},
};

use central_person_link_client::workspaces::{
    CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult,
};

use super::*;
use crate::central_command::{
    CentralCommand, arguments::WorkspaceCommand,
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
            &mut stdout,
            &mut stderr,
        )
        .await
        .unwrap();

        assert_eq!(opened.as_deref(), should_open.then_some(SIGN_IN_ADDRESS));
        assert_eq!(session.flushes_during_wait, 1);
        assert!(session.text_during_wait.as_deref() == Some(WAITING));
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
        &mut stdout,
        &mut Vec::new(),
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("denied"));
    assert!(stdout.text() == WAITING);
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
