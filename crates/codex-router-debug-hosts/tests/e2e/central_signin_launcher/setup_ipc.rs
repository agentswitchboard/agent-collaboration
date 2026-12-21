//! Rows29/31 use actual private setup HTTP and the agreed private fixture observation.
//! Workspace create, lookup, replay and audit travel on the person's direct
//! `/ws/web` and `/ws/cli` sockets; host person-link suites prove them.
use super::{
    TestResult, UNKNOWN,
    child_process::LauncherChild,
    observation_assertions::{assert_empty, assert_record},
    provision, push_floors,
};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::signin_test_observation::SignInObservation;
use serde_json::json;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Private setup observation is compared opaquely against independently named modern rows."
)]
fn assert_setup_observation(observed: &SignInObservation, statement: &str) -> TestResult {
    let expected = json!({
        "statement":statement,
        "stamp":{"digest":signed::digest(statement),"keyId":signed::FIRST_ISSUER_KEY,"expiresAt":signed::NOW_SECONDS - 60 + signed::LIFETIME_SECONDS},
        "records":[
            {"kind":"organizationProvisioned","requestId":signed::ORGANIZATION,"targetId":signed::ORGANIZATION,"createdAtMillis":signed::NOW_SECONDS * 1000}
        ],
        "organizationFloor":{"revision":3,"state":"active"},
        "personFloors":[{"subjectId":signed::OWNER_SUBJECT,"personId":signed::OWNER,"revision":4,"state":"active"}],
        "usedRequests":[],
        "workspaces":[],
        "machines":[],
        "machineApprovals":[],
        "complete":true
    });
    assert!(
        serde_json::to_value(observed).map_err(|_| "setup observation encoding failed")?
            == expected,
        "private observation differs from the exact actual setup contract"
    );
    assert_record(
        observed,
        0,
        signed::ORGANIZATION,
        signed::ORGANIZATION,
        "organizationProvisioned",
        signed::NOW_SECONDS * 1000,
    )
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Actual child restarts preserve durable setup rows and expose an empty external fresh root."
)]
#[tokio::test]
async fn setup_private_observe_matches_provisioning_and_floors_across_owning_reopen() -> TestResult
{
    let keys = signed::SignInKeys::start().await?;
    let root = tempfile::Builder::new().prefix("sil-").tempdir()?;
    let data = root.path().join("data");
    let socket = root.path().join("s.sock");
    let mut child = LauncherChild::start(&data, &socket, &keys).await?;
    assert_empty(&child.observe(UNKNOWN).await?)?;
    assert!(
        !child.organization_file(UNKNOWN).exists(),
        "unknown private observation created storage"
    );
    let statement = signed::stamp(signed::ORGANIZATION, signed::NOW_SECONDS)?;
    provision(&child, signed::ORGANIZATION, &statement).await?;
    push_floors(&child).await?;
    let before = child.observe(signed::ORGANIZATION).await?;
    assert_setup_observation(&before, &statement)?;
    child.terminate_with_stdin_open().await?;

    let mut reopened = LauncherChild::start(&data, &socket, &keys).await?;
    let after = reopened.observe(signed::ORGANIZATION).await?;
    assert!(
        after == before,
        "same owning-store restart changed the raw statement or observed setup rows"
    );
    assert_setup_observation(&after, &statement)?;
    reopened.terminate_with_stdin_open().await?;

    let fresh_root = tempfile::Builder::new().prefix("sil-").tempdir()?;
    let mut fresh = LauncherChild::start(
        &fresh_root.path().join("data"),
        &fresh_root.path().join("s.sock"),
        &keys,
    )
    .await?;
    assert_empty(&fresh.observe(signed::ORGANIZATION).await?)?;
    assert!(
        !fresh.organization_file(signed::ORGANIZATION).exists(),
        "external fresh restart inherited prior setup storage"
    );
    fresh.interrupt_with_stdin_open().await?;
    keys.shutdown().await
}
