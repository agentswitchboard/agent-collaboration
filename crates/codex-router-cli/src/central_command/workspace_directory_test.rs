use std::{
    ffi::OsString,
    io,
    sync::{Arc, Mutex},
};

use central_person_link_client::{
    test_support::{
        fixture_authority::{FixturePerson, INITIAL_SECONDS},
        fixture_signin::ApprovalSignIn,
    },
    workspaces::{CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult},
};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use router_clock::ManualClock;
use serde_json::json;

use super::*;
use crate::central_command::{CentralCommand, arguments::WorkspaceCommand};

const PERSON: FixturePerson = FixturePerson {
    organization: ORGANIZATION,
    person: OWNER,
    subject: OWNER_SUBJECT,
    policy: POLICY,
    session: SESSION,
};

struct WorkspaceFixture {
    central: MachineLinkFixture,
    signin: ApprovalSignIn,
}

impl WorkspaceFixture {
    async fn start(configure: impl Fn(&mut Person) + Send + Sync + 'static) -> Self {
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
        ));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        for floor in [
            json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
                "state":"active", "permissionPolicyDigest":POLICY}),
            json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
                .await
                .unwrap();
        }
        let signin = ApprovalSignIn::start(clock, central.origin(), PERSON, move |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            configure(&mut person);
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        })
        .await;
        Self { central, signin }
    }

    async fn close(self) {
        self.signin.close().await;
        self.central.close().await.unwrap();
    }
}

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
    let mut client = fixture.signin.client();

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
    let mut client = fixture.signin.client();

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
    let mut client = fixture.signin.client();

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
            entry["name"] == "Engineering"
                && entry["state"] == "active"
                && entry["workspaceId"].as_str().is_some()
        }),
        "{payload}"
    );

    drop(client);
    fixture.close().await;
}

const SIGN_IN_ADDRESS: &str = "https://sign-in.example.invalid/sign-in?authorize=test";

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
    address: String,
    output_observer: FlushTrackingOutput,
    text_during_wait: Option<String>,
    flushes_during_wait: usize,
    should_fail: bool,
}

impl StubLoginSession {
    fn succeeding(output_observer: FlushTrackingOutput) -> Self {
        Self {
            address: SIGN_IN_ADDRESS.to_owned(),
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
        show_address: impl FnOnce(&str) -> io::Result<()>,
    ) -> Result<(), CentralCommandError> {
        show_address(&self.address)?;
        self.text_during_wait = Some(self.output_observer.text());
        self.flushes_during_wait = self.output_observer.flush_count();
        if self.should_fail {
            return Err(CentralCommandError::InvalidInput("callback failed"));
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

#[tokio::test]
async fn central_login_opens_browser_by_default_and_flushes_progress_before_callback() {
    let mut stdout = FlushTrackingOutput::default();
    let mut session = StubLoginSession::succeeding(stdout.clone());
    let mut opened = Vec::new();

    login_with_session(
        &parse_login(&[]),
        &mut session,
        |address| {
            opened.push(address.to_owned());
            Ok(())
        },
        &mut stdout,
    )
    .await
    .unwrap();

    assert_eq!(opened, vec![SIGN_IN_ADDRESS.to_owned()]);
    assert_eq!(session.flushes_during_wait, 1);
    assert_eq!(
        session.text_during_wait.as_deref(),
        Some(
            "Opening your browser to sign in...\n\
             If it did not open, visit:\n\
             https://sign-in.example.invalid/sign-in?authorize=test\n\
             Waiting for sign-in callback...\n"
        )
    );
    assert_eq!(stdout.flush_count(), 2);
    assert_eq!(
        stdout.text(),
        "Opening your browser to sign in...\n\
         If it did not open, visit:\n\
         https://sign-in.example.invalid/sign-in?authorize=test\n\
         Waiting for sign-in callback...\n\
         Central login saved.\n"
    );
}

#[tokio::test]
async fn central_login_with_no_browser_skips_opener_and_prints_manual_address() {
    let mut stdout = FlushTrackingOutput::default();
    let mut session = StubLoginSession::succeeding(stdout.clone());
    let mut opener_called = false;

    login_with_session(
        &parse_login(&["--no-browser"]),
        &mut session,
        |_address| {
            opener_called = true;
            Ok(())
        },
        &mut stdout,
    )
    .await
    .unwrap();

    assert!(!opener_called, "--no-browser must never invoke opener");
    assert_eq!(session.flushes_during_wait, 1);
    assert_eq!(
        session.text_during_wait.as_deref(),
        Some(
            "Open this address in your browser to sign in:\n\
             https://sign-in.example.invalid/sign-in?authorize=test\n\
             Waiting for sign-in callback...\n"
        )
    );
    assert_eq!(stdout.flush_count(), 2);
    assert_eq!(
        stdout.text(),
        "Open this address in your browser to sign in:\n\
         https://sign-in.example.invalid/sign-in?authorize=test\n\
         Waiting for sign-in callback...\n\
         Central login saved.\n"
    );
}

#[tokio::test]
async fn central_login_falls_back_to_manual_address_when_browser_open_fails() {
    let mut stdout = FlushTrackingOutput::default();
    let mut session = StubLoginSession::succeeding(stdout.clone());
    let mut opened = Vec::new();

    login_with_session(
        &parse_login(&[]),
        &mut session,
        |address| {
            opened.push(address.to_owned());
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "open binary missing",
            ))
        },
        &mut stdout,
    )
    .await
    .unwrap();

    assert_eq!(opened, vec![SIGN_IN_ADDRESS.to_owned()]);
    assert_eq!(session.flushes_during_wait, 1);
    assert_eq!(
        session.text_during_wait.as_deref(),
        Some(
            "Open this address in your browser to sign in:\n\
             https://sign-in.example.invalid/sign-in?authorize=test\n\
             Waiting for sign-in callback...\n"
        )
    );
    assert_eq!(
        stdout.text(),
        "Open this address in your browser to sign in:\n\
         https://sign-in.example.invalid/sign-in?authorize=test\n\
         Waiting for sign-in callback...\n\
         Central login saved.\n"
    );
}

#[tokio::test]
async fn central_login_does_not_print_saved_when_callback_fails() {
    let mut stdout = FlushTrackingOutput::default();
    let mut session = StubLoginSession::failing(stdout.clone());

    let error = login_with_session(
        &parse_login(&["--no-browser"]),
        &mut session,
        |_| Ok(()),
        &mut stdout,
    )
    .await
    .expect_err("failing callback must propagate error");

    assert!(error.to_string().contains("callback failed"), "{error}");
    assert!(
        !stdout.text().contains("Central login saved."),
        "{}",
        stdout.text()
    );
}
