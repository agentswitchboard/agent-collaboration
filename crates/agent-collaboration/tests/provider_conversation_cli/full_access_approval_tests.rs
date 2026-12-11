//! `--full-access-approval-id` through the compiled CLI (tmp/acp-fix-plan.md
//! Workstream 1, LUNA-654): the owner-approved id reaches the provider
//! backend exactly on create and on settings set, a Host refusal of the id
//! surfaces as a failure exit, and a malformed id never leaves the CLI. The
//! Host's own check of the id at Central (unapproved, mismatched, used) is
//! proven in codex-router-host's joined_remote_create_stack
//! full_access_approval_cases.
use super::*;

const APPROVAL_ID: &str = "019c6e27-e55b-73d1-87d8-4e01f1f751aa";

/// The Host's answer to a settings set that applied full access.
fn bypass_settings_result() -> Value {
    json!({"target":target(),"effectiveSettings":{
        "requestedPolicy":{"access":"workspace-write"},
        "mappingStatus":"verified","authentication":"authenticated","mode":"bypassPermissions"
    }})
}

fn bypass_create_arguments(approval: Option<&str>) -> Vec<String> {
    let mut arguments: Vec<String> = [
        "conversation",
        "create",
        "--operation-id",
        CREATE_OPERATION,
        "--endpoint",
        &endpoint().to_string(),
        "--from",
        &actor(),
        "--cwd",
        "/tmp/project",
        "--access",
        "workspace-write",
        "--mode",
        "bypassPermissions",
        "--json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if let Some(approval) = approval {
        arguments.extend(["--full-access-approval-id".to_owned(), approval.to_owned()]);
    }
    arguments
}

fn bypass_settings_arguments(approval: &str) -> Vec<String> {
    [
        "conversation",
        "settings",
        "set",
        "--target",
        &target().to_string(),
        "--actor",
        &actor(),
        "--setting",
        "mode",
        "--value",
        "bypassPermissions",
        "--full-access-approval-id",
        approval,
        "--json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Oracle: Workstream 1.3, the approved id is carried on the create as
/// `fullAccessApprovalId`. The wrong build (v0.1.202) has no flag and sends
/// `None`, so the request carries no id and the Host refuses full access.
#[tokio::test]
async fn create_carries_the_approved_full_access_id_to_the_provider() {
    // Arrange
    let fixture = ProviderFixture::start(
        "full-access-create",
        create_steps(|request| {
            assert_eq!(request["fullAccessApprovalId"], APPROVAL_ID, "{request}");
            assert_eq!(request["settings"]["mode"], "bypassPermissions");
        }),
    );

    // Act
    let output = run_cli(fixture.root(), bypass_create_arguments(Some(APPROVAL_ID))).await;

    // Assert
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fixture.finish().await;
}

/// Oracle: Workstream 1.1, `prompt --new` takes the flag "as on conversation
/// create" (Verifier report on ba0fe334e: no compiled-wire case covered
/// it): the create it composes carries `fullAccessApprovalId`, and the
/// prompt that follows carries none. The wrong build drops the id from the
/// composed create.
#[tokio::test]
async fn prompt_new_carries_the_approved_id_on_the_create_it_composes() {
    // Arrange
    let fixture = ProviderFixture::start(
        "full-access-prompt-new",
        [
            create_steps(|request| {
                assert_eq!(request["operationId"], CREATE_OPERATION);
                assert_eq!(request["fullAccessApprovalId"], APPROVAL_ID, "{request}");
                assert_eq!(request["settings"]["mode"], "bypassPermissions");
            }),
            prompt_steps(|request| {
                assert_eq!(request["operationId"], PROMPT_OPERATION);
                assert!(request.get("fullAccessApprovalId").is_none(), "{request}");
            }),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );
    let arguments: Vec<String> = [
        "conversation",
        "prompt",
        "--new",
        "--endpoint",
        &endpoint().to_string(),
        "--operation-id",
        CREATE_OPERATION,
        "--prompt-operation-id",
        PROMPT_OPERATION,
        "--from",
        &actor(),
        "--cwd",
        "/tmp/project",
        "--access",
        "workspace-write",
        "--mode",
        "bypassPermissions",
        "--full-access-approval-id",
        APPROVAL_ID,
        "--text",
        "hello",
        "--json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    // Act
    let output = run_cli(fixture.root(), arguments).await;

    // Assert
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let outcome = common_result(&output.stdout);
    assert_eq!(outcome["kind"], "prompt");
    assert_eq!(outcome["createOperationId"], CREATE_OPERATION);
    fixture.finish().await;
}

/// Oracle: Workstream 1.3, "unapproved / mismatched / expired / missing ID
/// is strictly refused": the Host's authenticationRequired refusal of the
/// create (as `provider_full_access_guard` returns it) is an error exit that
/// names the refusal, and a create without the flag sends no id at all.
#[tokio::test]
async fn a_refused_or_missing_full_access_id_fails_the_create() {
    // Arrange
    let refusal = json!({
        "kind":"authenticationRequired","stage":"validation","effect":"none",
        "message":"Central refused the full-access approval: not approved",
        "operationId":CREATE_OPERATION
    });
    let fixture = ProviderFixture::start(
        "full-access-create-refused",
        vec![
            ScriptedStep::new(
                "create",
                |request| assert_eq!(request["fullAccessApprovalId"], APPROVAL_ID),
                ScriptedAnswer::Failure(refusal.clone()),
            ),
            ScriptedStep::new(
                "create",
                |request| assert!(request.get("fullAccessApprovalId").is_none(), "{request}"),
                ScriptedAnswer::Failure(refusal),
            ),
        ],
    );

    // Act
    let refused = run_cli(fixture.root(), bypass_create_arguments(Some(APPROVAL_ID))).await;
    let missing = run_cli(fixture.root(), bypass_create_arguments(None)).await;

    // Assert
    for (case, output) in [("refused", refused), ("missing", missing)] {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(3), "{case}: {stdout}");
        assert!(
            stdout.contains("authenticationRequired"),
            "{case}: {stdout}"
        );
        assert!(!stdout.contains("\"kind\":\"created\""), "{case}: {stdout}");
    }
    fixture.finish().await;
}

/// Oracle: Workstream 1.3, settings set carries the approved id; the Host's
/// wrongActor refusal of an id it can't use is exit 4. The wrong build sends
/// no id, so a running session can never move into full access.
#[tokio::test]
async fn settings_set_carries_the_approved_id_and_reports_its_refusal() {
    // Arrange
    let fixture = ProviderFixture::start(
        "full-access-settings",
        vec![
            ScriptedStep::new(
                "settingsSet",
                |request| {
                    assert_eq!(request["fullAccessApprovalId"], APPROVAL_ID, "{request}");
                    assert_eq!(request["value"], "bypassPermissions");
                },
                ScriptedAnswer::Answer(bypass_settings_result()),
            ),
            ScriptedStep::new(
                "settingsSet",
                |request| assert_eq!(request["fullAccessApprovalId"], APPROVAL_ID),
                ScriptedAnswer::Failure(json!({
                    "kind":"wrongActor","target":target(),
                    "message":"Central refused the full-access approval: already used"
                })),
            ),
        ],
    );

    // Act
    let applied = run_cli(fixture.root(), bypass_settings_arguments(APPROVAL_ID)).await;
    let refused = run_cli(fixture.root(), bypass_settings_arguments(APPROVAL_ID)).await;

    // Assert
    assert_eq!(
        applied.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&applied.stdout)
    );
    let refused_stdout = String::from_utf8_lossy(&refused.stdout);
    assert_eq!(refused.status.code(), Some(4), "{refused_stdout}");
    assert!(refused_stdout.contains("already used"), "{refused_stdout}");
    fixture.finish().await;
}

/// Oracle: Workstream 1.2, a malformed id is exit 2 `invalidField` with the
/// UUIDv7 message, and nothing reaches the provider (the fixture has no
/// scripted step, so any call would fail `finish`).
#[tokio::test]
async fn a_malformed_full_access_id_never_leaves_the_cli() {
    // Arrange
    let fixture = ProviderFixture::start("full-access-malformed", Vec::new());
    let version_four = "6f1c2a3b-4d5e-4f60-8a7b-9c0d1e2f3a4b";

    for (create, settings) in [
        (
            bypass_create_arguments(Some(version_four)),
            bypass_settings_arguments(version_four),
        ),
        (
            bypass_create_arguments(Some("not-an-id")),
            bypass_settings_arguments("NOT-AN-ID"),
        ),
    ] {
        // Act
        let outputs = [
            run_cli(fixture.root(), create).await,
            run_cli(fixture.root(), settings).await,
        ];

        // Assert
        for output in outputs {
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.status.code(), Some(2), "{stdout}");
            assert!(
                stdout.contains("invalidField")
                    && stdout.contains(
                        "--full-access-approval-id must be a canonical lowercase RFC UUIDv7"
                    ),
                "{stdout}"
            );
        }
    }
    fixture.finish().await;
}
