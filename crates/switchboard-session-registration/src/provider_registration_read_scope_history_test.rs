//! Generated histories of the production registration read-scope chain.

use hegel::generators as gs;
use switchboard_session_store_contracts::{
    ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};

use crate::{
    ProviderSessionRegistration, RegistrationFailure,
    registration_fixture::{PARENT_ID, RegistrationFixture, parent},
};

use super::{ObservedBindingChanges, ReconciliationRun, Wake, assert_parent_binding};
use Action::{
    BeginEnrollment, CheckWithoutWaiting, DeleteCredential, Disconnect, DisconnectAfterRequest,
    EndEnrollment, LoadSnapshot, Register, RequestRetirement, SaveCredential, SettleRegistration,
    Validate,
};

const SEED: u64 = 0x71c0_5e22;
const CASES: u64 = 64;
const REACH_LABELS: [&str; 15] = [
    "register link",
    "retire connected link",
    "request retirement",
    "close already withdrawn link",
    "end enrollment",
    "begin enrollment",
    "load startup snapshot",
    "validate waiting session",
    "check session without pending validation",
    "insert credential",
    "delete credential",
    "settle registration",
    "scope reveals binding",
    "scope withdraws binding",
    "credential commit reveals binding",
];

#[derive(Clone, Copy, Debug)]
enum Action {
    Register,
    Disconnect,
    RequestRetirement,
    DisconnectAfterRequest,
    EndEnrollment,
    BeginEnrollment,
    LoadSnapshot,
    Validate,
    CheckWithoutWaiting,
    SaveCredential,
    DeleteCredential,
    SettleRegistration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link {
    Offline,
    Registered,
    Retiring,
    EnrollmentEnded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Custody {
    Pending,
    WaitingForValidation,
    Loaded,
}

#[derive(Debug)]
struct ExpectedBinding {
    link: Link,
    custody: Custody,
    credential: bool,
    registered: bool,
}

impl ExpectedBinding {
    fn visible(&self) -> bool {
        self.registered
            && self.credential
            && self.link == Link::Registered
            && self.custody == Custody::Loaded
    }

    fn available_actions(&self) -> Vec<Action> {
        let mut actions = match self.link {
            Link::Offline => vec![Register, EndEnrollment],
            Link::Registered => vec![Disconnect, RequestRetirement, EndEnrollment],
            Link::Retiring => vec![DisconnectAfterRequest, EndEnrollment],
            Link::EnrollmentEnded => vec![BeginEnrollment],
        };
        match self.custody {
            Custody::Pending => actions.extend([LoadSnapshot, CheckWithoutWaiting]),
            Custody::WaitingForValidation => actions.push(Validate),
            Custody::Loaded => actions.push(CheckWithoutWaiting),
        }
        actions.push(if self.credential {
            DeleteCredential
        } else {
            SaveCredential
        });
        if self.visible() {
            actions.push(SettleRegistration);
        }
        actions
    }

    fn advance(&mut self, action: Action) -> Wake {
        match action {
            Register => self.link = Link::Registered,
            Disconnect | DisconnectAfterRequest | BeginEnrollment => self.link = Link::Offline,
            RequestRetirement => self.link = Link::Retiring,
            EndEnrollment => self.link = Link::EnrollmentEnded,
            LoadSnapshot => {
                self.custody = if self.registered {
                    Custody::WaitingForValidation
                } else {
                    Custody::Loaded
                };
            }
            Validate => self.custody = Custody::Loaded,
            CheckWithoutWaiting => {}
            SaveCredential => self.credential = true,
            DeleteCredential => self.credential = false,
            SettleRegistration => self.registered = false,
        }
        match action {
            DisconnectAfterRequest | CheckWithoutWaiting => Wake::Quiet,
            SaveCredential | DeleteCredential => Wake::Credentials,
            SettleRegistration => Wake::Sessions,
            _ => Wake::ReadScope,
        }
    }
}

#[test]
fn hegel_registration_read_scope_histories_converge_after_each_transition() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = [0_u64; REACH_LABELS.len()];
    hegel::Hegel::new(|case| runtime.block_on(exercise_history(case, &mut reach)))
        .settings(hegel::Settings::new().test_cases(CASES).seed(Some(SEED)))
        .run();
    println!("Registration read-scope seed {SEED:#x}, configured cases {CASES}");
    for (label, count) in REACH_LABELS.into_iter().zip(reach) {
        println!("{label}: {count}");
    }
    assert!(
        reach.into_iter().all(|count| count > 0),
        "unreached registration history labels: {reach:?}"
    );
}

async fn exercise_history(case: hegel::TestCase, reach: &mut [u64; REACH_LABELS.len()]) {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    let credential = case.draw(gs::booleans());
    if credential {
        fixture
            .save_parent_credential(&registrar, None, "claude-local", false)
            .await;
    }
    fixture.disconnect();
    let directory = registrar.saved_read_directory_for_test();
    let mut changes = ObservedBindingChanges::subscribe(&registrar, &directory).await;
    let reconciliation = ReconciliationRun::new();

    // Fail the initial SELECT, then repair the schema before generating any steps. A
    // held status and clock leave the automatic retry parked while a generated step
    // drives the real snapshot load.
    let mut sqlite = fixture.provider_connection().await;
    sqlx::query("ALTER TABLE provider_session_records RENAME TO unavailable_provider_sessions")
        .execute(&mut sqlite)
        .await
        .unwrap();
    assert!(matches!(
        reconciliation.start(&registrar).await,
        Err(RegistrationFailure::Store)
    ));
    sqlx::query("ALTER TABLE unavailable_provider_sessions RENAME TO provider_session_records")
        .execute(&mut sqlite)
        .await
        .unwrap();
    drop(sqlite);
    changes
        .expect(Wake::ReadScope, "predicate installation")
        .await;
    assert_parent_binding(&directory, &fixture, false).await;

    let mut expected = ExpectedBinding {
        link: Link::Offline,
        custody: Custody::Pending,
        credential,
        registered: true,
    };
    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(32));
    for index in 0..steps {
        let action = case.draw(gs::sampled_from(expected.available_actions()));
        let cause = format!("step {index}: {action:?} from {expected:?}");
        let before = expected.visible();
        let wake = expected.advance(action);
        act(&mut fixture, &registrar, action).await;
        changes.expect(wake, &cause).await;
        let after = expected.visible();
        assert_parent_binding(&directory, &fixture, after).await;
        assert_eq!(
            registrar.calls.registered_link().is_ok(),
            expected.link == Link::Registered,
            "{cause}"
        );
        reach[action as usize] += 1;
        match (wake, before, after) {
            (Wake::ReadScope, false, true) => reach[12] += 1,
            (Wake::ReadScope, true, false) => reach[13] += 1,
            (Wake::Credentials, false, true) => reach[14] += 1,
            _ => {}
        }
    }
    reconciliation.stop().await;
}

async fn act(
    fixture: &mut RegistrationFixture,
    registrar: &ProviderSessionRegistration,
    action: Action,
) {
    match action {
        Register => fixture.connect(),
        Disconnect | DisconnectAfterRequest => fixture.disconnect(),
        RequestRetirement => fixture.request_retirement(&fixture.link()),
        EndEnrollment => fixture.end_enrollment(),
        BeginEnrollment => fixture.begin_enrollment(),
        LoadSnapshot => {
            registrar.load_startup_snapshot().await.unwrap();
        }
        Validate | CheckWithoutWaiting => registrar.read_custody.checked(&parent()),
        SaveCredential => {
            fixture
                .save_parent_credential(registrar, None, "claude-local", false)
                .await;
        }
        DeleteCredential => {
            assert!(
                registrar
                    .credentials
                    .lock()
                    .await
                    .delete_session_credential(&PARENT_ID.parse().unwrap())
                    .await
                    .unwrap()
            );
        }
        SettleRegistration => {
            assert!(
                registrar
                    .store
                    .lock()
                    .await
                    .settle_provider_registration(
                        &parent(),
                        &fixture.attachment,
                        &ProviderSessionEnding::Settled {
                            central_session_id: PARENT_ID.parse().unwrap(),
                            settlement: StoredSessionSettlement::Ended {
                                cause: StoredEndCause::GivenUp {},
                                time: "2030-03-17T17:46:40.000Z".to_owned().try_into().unwrap(),
                            },
                        },
                        registrar.now_ms(),
                    )
                    .await
                    .unwrap()
            );
        }
    }
}
