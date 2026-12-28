//! A real Host starts over saved state while the Central socket is held open.

use std::{os::unix::fs::FileTypeExt as _, path::Path, sync::Arc};

use codex_router_host::HostMessageSystemFixture;
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_central_tokio::test_support::{MachineLinkFixture, socket_root};
use router_clock::{ManualClock, RuntimeClock as _};
use switchboard_central_link::{
    DialAddress,
    driver_wait::observe_driver_waits,
    link_driver::{DriverSettings, LinkDriver},
};
use switchboard_machine_enrollment::SecretValue;
use switchboard_machine_enrollment_store::test_support::open_fixture_store;
use switchboard_message_system::test_support::{
    DriverWait, EPOCH, EnrolledFixtureMac, FixtureDiscovery, FixtureRefresh, LinkFixture,
    start_with_link_fixture,
};
use switchboard_session_calls::{
    InspectResponse, MachineReadEnding, SessionReadiness, UnavailableReason,
};
use switchboard_session_registration::{
    ProviderSessionRegistration, RegisteredWorkspace, StoredSessionReadDirectory,
};
use tokio::sync::{mpsc, watch};
use workspace_ids::{MachineId, PersonId, WorkspaceId};

use super::super::read_client::{DirectReader, ticket_credential};
use super::{Exposure, StackSessions, V10Stack, central_with_ticket_key};

#[path = "central_socket_gate.rs"]
mod central_socket_gate;
use central_socket_gate::CentralSocketGate;

/// A Mac enrolled with Central at `<parent>/m` and allowed to serve the session workspace.
pub(in super::super) async fn enroll_mac(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
    owner: Option<PersonId>,
) -> (EnrolledFixtureMac, MachineId) {
    let (enrolled, machine, _) = enroll_mac_with_refresh(central, parent, clock, owner).await;
    (enrolled, machine)
}

pub(in super::super) async fn enroll_mac_with_refresh(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
    owner: Option<PersonId>,
) -> (EnrolledFixtureMac, MachineId, FixtureRefresh) {
    let mut refresh = None;
    let enrolled = EnrolledFixtureMac::enroll_for_owner(
        parent,
        "m",
        clock,
        central
            .organization_id
            .as_str()
            .parse()
            .expect("organization"),
        |machine| {
            let refresh = &mut refresh;
            async move {
                let (enrollment, token) = central
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000da15")
                    .await
                    .expect("machine grant");
                let enrollment_id: switchboard_machine_enrollment::EnrollmentId =
                    enrollment.parse().expect("enrollment");
                let bearer = SecretValue::new(token).expect("bearer");
                *refresh = Some(FixtureRefresh {
                    enrollment_id,
                    bearer: bearer.clone(),
                });
                (enrollment_id, bearer)
            }
        },
        owner,
    )
    .await;
    let machine: MachineId = enrolled
        .address
        .machine_id
        .as_str()
        .parse()
        .expect("machine");
    central
        .allow_session_workspace(machine.as_str())
        .await
        .expect("session workspace allowance");
    (
        enrolled,
        machine,
        refresh.expect("enrollment supplies the refresh grant"),
    )
}

/// Return the message system to the Host while its first socket upgrade is still pending.
fn message_system_fixture_for_gated_link(
    enrolled: &EnrolledFixtureMac,
    link: DialAddress,
    refresh: FixtureRefresh,
    driver_waits: watch::Sender<DriverWait>,
    ticket_ready: watch::Sender<bool>,
) -> HostMessageSystemFixture {
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    HostMessageSystemFixture::new(move |roots, clock, recipients, events| {
        let events = events.with_ticket_readiness(ticket_ready.clone());
        let (root, machine, link, refresh, driver_waits) = (
            root.clone(),
            machine.clone(),
            link.clone(),
            refresh.clone(),
            driver_waits.clone(),
        );
        Box::pin(async move {
            let store = open_fixture_store(&root, machine.clone(), clock.clone()).await;
            let (discovery, _) = mpsc::unbounded_channel();
            start_with_link_fixture(
                roots,
                machine,
                store,
                clock,
                recipients,
                events,
                LinkFixture {
                    discovery: FixtureDiscovery(discovery),
                    refresh,
                    run_driver: move |mut driver: LinkDriver<_, _>| {
                        let link = link.clone();
                        let driver_waits = driver_waits.clone();
                        async move {
                            let settings = {
                                let settings = driver
                                    .settings
                                    .wait_for(|settings| settings.address.is_ok())
                                    .await
                                    .expect("published link settings");
                                DriverSettings {
                                    binding: settings.binding.clone(),
                                    address: Ok(link),
                                }
                            };
                            let (_settings, updates) = watch::channel(settings);
                            driver.settings = updates;
                            Box::pin(observe_driver_waits(driver_waits, driver.run())).await;
                        }
                    },
                },
            )
        })
    })
}

#[tokio::test]
async fn host_reads_saved_session_after_delayed_central_start_and_reconnect() {
    exercise_gated_startup(StackSessions::Saved).await;
}

#[tokio::test]
async fn host_reveals_interactive_binding_on_delayed_central_start_without_startup_custody() {
    exercise_gated_startup(StackSessions::InteractiveOnly).await;
}

async fn exercise_gated_startup(sessions: StackSessions) {
    let interactive_only = matches!(sessions, StackSessions::InteractiveOnly);
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let central = central_with_ticket_key(clock.clone()).await;
    let gate = CentralSocketGate::bind(&central).await;
    let root = socket_root().expect("short root for sockets");
    let (enrolled, machine, refresh) = enroll_mac_with_refresh(
        &central,
        root.path(),
        clock.clone(),
        Some(OWNER.parse().expect("owner")),
    )
    .await;
    let (driver_waits, mut waits) = watch::channel(DriverWait::Busy);
    let (ticket_ready, ready) = watch::channel(false);
    let fixture = message_system_fixture_for_gated_link(
        &enrolled,
        gate.dial_address(),
        refresh,
        driver_waits,
        ticket_ready,
    );
    let mut stack = V10Stack::prepare(
        Exposure::LoopbackOnly,
        sessions,
        clock,
        central,
        root,
        enrolled,
        machine,
    )
    .await;
    stack.ticket_ready = ready;
    stack.start_runtime_with_fixture(fixture).await;

    let broker = stack.work_directory().join("broker/broker.sock");
    assert!(
        broker
            .symlink_metadata()
            .expect("Host bound broker.sock")
            .file_type()
            .is_socket()
    );
    let registrar = stack
        .runtime
        .as_ref()
        .expect("Host started")
        .registration_for_test()
        .expect("Host composed registration");
    assert!(
        registrar.registered_link().is_err(),
        "the gate has forwarded no connection to Central"
    );
    let directory = registrar.saved_read_directory_for_test();
    let mut changes = directory.subscribe_commits().await;
    let store_revisions = || (*changes.sessions.borrow(), *changes.credentials.borrow());
    let before_connect = store_revisions();
    assert!(registered_workspaces(&stack, &directory).await.is_empty());
    let expected_workspace = SESSION_WORKSPACE.parse().expect("seeded workspace");
    let unavailable = InspectResponse::PreTargetEnding {
        ending: MachineReadEnding::Unavailable {
            machine_id: stack.machine.clone(),
            reason: UnavailableReason::AuthorityUnavailable,
        },
    };
    let seeded = registrar
        .registered_central_session_id(&stack.session)
        .await
        .expect("read saved registration");
    let ticket = if interactive_only {
        assert!(seeded.is_none());
        None
    } else {
        assert!(
            seeded.is_some(),
            "the workspace registration predates Host start"
        );
        let ticket = ticket_credential(&stack.owner_ticket().await);
        // With the broker active, the Host accepts tickets on control.sock and refuses them on TCP.
        assert_eq!(stack.inspect(Some(&ticket)).await.status, 401);
        stack.reader = DirectReader::unix_socket(&stack.collaboration.join("control.sock"));
        assert_eq!(inspect(&stack, &ticket).await, unavailable);
        Some(ticket)
    };

    let (first_read, first_link) = gate
        .forward_while(async {
            let link = await_visible_workspace(
                &stack,
                registrar,
                &directory,
                &mut changes.read_scope,
                &expected_workspace,
                "startup read-scope notification",
            )
            .await;
            let answer = if let Some(ticket) = &ticket {
                Some(inspect_saved(&stack, ticket).await)
            } else {
                None
            };
            assert_eq!(store_revisions(), before_connect, "commit on first connect");
            changes.read_scope.borrow_and_update();
            (answer, link)
        })
        .await;

    let DriverWait::SocketlessRetry { until } = *waits
        .wait_for(|wait| matches!(wait, DriverWait::SocketlessRetry { .. }))
        .await
        .expect("driver remains running")
    else {
        panic!("expected a socketless retry");
    };
    assert!(registrar.registered_link().is_err());
    changes
        .read_scope
        .changed()
        .await
        .expect("link loss reaches the read-scope notification");
    assert!(registered_workspaces(&stack, &directory).await.is_empty());
    if let Some(ticket) = &ticket {
        assert_eq!(inspect(&stack, ticket).await, unavailable);
    }
    assert_eq!(store_revisions(), before_connect, "commit on disconnect");
    changes.read_scope.borrow_and_update();
    let now = stack.clock.monotonic_now();
    assert!(until > now);
    stack
        .clock
        .advance(until.saturating_duration_since(now))
        .expect("release the reconnect backoff");

    gate.forward_while(async {
        let next_link = await_visible_workspace(
            &stack,
            registrar,
            &directory,
            &mut changes.read_scope,
            &expected_workspace,
            "reconnect reaches the read-scope notification",
        )
        .await;
        if let Some(ticket) = &ticket {
            assert_eq!(Some(inspect_saved(&stack, ticket).await), first_read);
        }
        assert_ne!(first_link, next_link);
        assert_eq!(first_link.enrollment(), next_link.enrollment());
        assert_eq!(
            registrar
                .registered_central_session_id(&stack.session)
                .await
                .expect("read saved registration"),
            seeded
        );
        assert_eq!(store_revisions(), before_connect, "commit on reconnect");
    })
    .await;
    drop((directory, registrar));
    stack.stop().await;
    stack.central.close().await.expect("Central stops");
}

async fn registered_workspaces(
    stack: &V10Stack,
    directory: &StoredSessionReadDirectory,
) -> Vec<RegisteredWorkspace> {
    directory
        .registered_workspaces(&stack.machine, stack.central.organization_id.as_str())
        .await
        .expect("the Host's workspace directory can be read independently of the ticket feed")
}

fn assert_binding(stack: &V10Stack, row: &RegisteredWorkspace, workspace: &WorkspaceId) {
    assert_eq!(
        row.service_id,
        String::from(stack.session.endpoint.service_id.clone())
    );
    assert_eq!(
        row.endpoint_id,
        String::from(stack.session.endpoint.endpoint_id.clone())
    );
    assert_eq!(
        row.session_id,
        String::from(stack.session.session_id.clone())
    );
    assert_eq!(&row.workspace_id, workspace);
    assert_eq!(row.attachment_generation, 1);
}

async fn inspect(stack: &V10Stack, ticket: &str) -> InspectResponse {
    let answer = stack.inspect(Some(ticket)).await;
    assert_eq!(
        (answer.status, answer.content_type.as_str()),
        (200, "application/json")
    );
    serde_json::from_value(answer.structured()).expect("typed inspect response")
}

async fn await_visible_workspace(
    stack: &V10Stack,
    registrar: &ProviderSessionRegistration,
    directory: &StoredSessionReadDirectory,
    read_scope: &mut watch::Receiver<u64>,
    workspace: &WorkspaceId,
    cause: &str,
) -> switchboard_message_system::RegisteredWorkLink {
    loop {
        read_scope.changed().await.expect(cause);
        let Ok(link) = registrar.registered_link() else {
            continue;
        };
        // Link admission can precede validation of a saved provider credential.
        let rows = registered_workspaces(stack, directory).await;
        match rows.as_slice() {
            [] => continue,
            [row] => assert_binding(stack, row, workspace),
            _ => panic!("expected one readable workspace, got {}", rows.len()),
        }
        return link;
    }
}

async fn inspect_saved(stack: &V10Stack, ticket: &str) -> InspectResponse {
    // The driver admits work before subscribing to the ticket authority feed.
    stack.wait_for_ticket_feed().await;
    let answer = inspect(stack, ticket).await;
    let InspectResponse::Ok { address, body, .. } = &answer else {
        panic!("expected a readable saved session, got {answer:?}");
    };
    assert_eq!(*address, stack.address());
    let SessionReadiness::SavedNotLoaded { saved_head, .. } = &body.readiness else {
        panic!(
            "expected the preseeded saved session, got {:?}",
            body.readiness
        );
    };
    assert_eq!(serde_json::to_value(saved_head).expect("head"), "1");
    answer
}
