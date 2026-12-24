//! Claude and Cursor native mode selection, directories and explicit approval dispatch.

#![expect(
    clippy::expect_used,
    reason = "A fixture that fails to start or answer must fail the test at once."
)]

use crate::acp_owner_fixture::FixtureClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, ExternalProviderRuntimeError,
    HistoryReplayFuture, InteractionFuture, InteractionPort, PermissionModeReason,
    PermissionModeReport, ProviderBehavior, ProviderPersistenceTarget, RefusedApprovalOffer,
    RequestedProviderSettings, SessionEventSink,
};
use acp_provider_adapters::{ClaudeAcpBehavior, ClaudeSkillSource, CursorAcpBehavior};
use provider_session_machines::ProviderSettingKind;
use serde_json::{Value, json};
use session_event_model::{ApprovalRequest, SessionEvent};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

include!("permission_admission_fixture_cases.rs");

/// Oracle: D1 spec R2 row "Doesn't offer auto, offers acceptEdits" — actual
/// acceptEdits, reason autoNotOffered.
#[tokio::test]
async fn claude_offering_only_accept_edits_reports_auto_not_offered() {
    let fixture = Fixture::start(
        "claude-without-auto",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let own = fixture.scratch("session-a");
    let created = fixture
        .create(Some(&own), Some("auto"))
        .await
        .expect("created");
    fixture
        .ask("fixture-session-1", &in_folder_edit(&own))
        .await;
    let approvals_asked = fixture.approvals_asked();
    fixture.client.shutdown().await;
    assert_eq!(
        created.permission_mode,
        report(
            "acceptEdits",
            Some("auto"),
            Some(PermissionModeReason::AutoNotOffered)
        )
    );
    assert_eq!(
        approvals_asked, 1,
        "the harness request reaches approval dispatch"
    );
    assert_eq!(
        fixture.receipt()["modeRequests"],
        json!([{"sessionId":"fixture-session-1","value":"acceptEdits"}])
    );
}

/// Oracle: D1 spec R2 row "Offers neither" and R4 — the starting mode stays,
/// reason autoNotOffered. An explicit request still reaches the approval port.
#[tokio::test]
async fn claude_offering_neither_keeps_its_mode_with_no_allowance() {
    let fixture = Fixture::start(
        "claude-without-auto-or-accept-edits",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let own = fixture.scratch("session-a");
    let created = fixture
        .create(Some(&own), Some("auto"))
        .await
        .expect("created");
    fixture
        .ask("fixture-session-1", &in_folder_edit(&own))
        .await;
    let approvals_asked = fixture.approvals_asked();
    fixture.client.shutdown().await;
    assert_eq!(
        created.permission_mode,
        report(
            "default",
            Some("auto"),
            Some(PermissionModeReason::AutoNotOffered)
        )
    );
    assert_eq!(approvals_asked, 1, "the in-folder edit became an approval");
    assert_eq!(fixture.receipt()["modeRequests"], json!([]));
}

/// Oracle: D1 spec R2 row "Confirms acceptEdits instead" — the actual mode is
/// Claude's own answer, so a requested auto that lands on its fallback is
/// reported as agentFellBack.
#[tokio::test]
async fn an_agent_that_lands_auto_on_its_fallback_is_reported_from_its_own_answer() {
    let fixture = Fixture::start(
        "claude",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &["clamp-auto"],
    )
    .await;
    let own = fixture.scratch("session-a");
    let created = fixture
        .create(Some(&own), Some("auto"))
        .await
        .expect("created");
    fixture
        .ask("fixture-session-1", &in_folder_edit(&own))
        .await;
    let approvals_asked = fixture.approvals_asked();
    fixture.client.shutdown().await;
    assert_eq!(
        created.permission_mode,
        report(
            "acceptEdits",
            Some("auto"),
            Some(PermissionModeReason::AgentFellBack)
        )
    );
    assert_eq!(
        approvals_asked, 1,
        "the harness request reaches approval dispatch"
    );
    assert_eq!(
        fixture.receipt()["modeRequests"],
        json!([{"sessionId":"fixture-session-1","value":"auto"}])
    );
}

/// Oracle: spec R5 — `auto` or the agent's own names; anything else is
/// refused with the accepted list and no mode is sent to the agent.
#[tokio::test]
async fn bogus_and_foreign_mode_names_are_refused_with_the_accepted_list() {
    for (profile, behavior, value, accepted) in [
        (
            "claude",
            claude(),
            "yolo",
            vec!["auto", "default", "acceptEdits", "plan"],
        ),
        (
            "cursor",
            Arc::new(CursorAcpBehavior),
            "acceptEdits",
            vec!["auto", "agent", "plan", "ask"],
        ),
    ] {
        let fixture = Fixture::start(
            profile,
            "grants-directories",
            behavior,
            ApprovalPortOutcome::Cancelled,
            &[],
        )
        .await;
        let refused = fixture.create(None, Some(value)).await;
        fixture.client.shutdown().await;
        match refused {
            Err(ExternalProviderRuntimeError::InvalidSetting {
                setting: ProviderSettingKind::Mode,
                value: refused_value,
                advertised,
                ..
            }) => {
                assert_eq!(refused_value, value, "{profile}");
                assert_eq!(advertised, accepted, "{profile}");
            }
            other => panic!("{profile}: expected a mode refusal, got {other:?}"),
        }
        assert_eq!(fixture.receipt()["modeRequests"], json!([]), "{profile}");
    }
}

/// Oracle: spec R4 as corrected in r2 — each session is granted exactly its
/// own scratch folder, never the system temp folders, and only when the agent
/// accepts additional directories.
#[tokio::test]
async fn each_session_is_granted_only_its_own_scratch_folder() {
    let fixture = Fixture::start(
        "claude",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let first = fixture.scratch("session-a");
    let second = fixture.scratch("session-ab");
    fixture
        .create(Some(&first), Some("auto"))
        .await
        .expect("first");
    fixture
        .create(Some(&second), Some("auto"))
        .await
        .expect("second");
    fixture.client.shutdown().await;
    let sessions = fixture.receipt()["sessions"].clone();
    assert_eq!(
        sessions[0]["additionalDirectories"],
        json!([first.display().to_string()])
    );
    assert_eq!(
        sessions[1]["additionalDirectories"],
        json!([second.display().to_string()])
    );

    let cursor = Fixture::start(
        "cursor",
        "no-directories",
        Arc::new(CursorAcpBehavior),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let scratch = cursor.scratch("session-c");
    let created = cursor
        .create(Some(&scratch), Some("auto"))
        .await
        .expect("cursor");
    cursor.client.shutdown().await;
    assert_eq!(
        created.permission_mode,
        report(
            "agent",
            Some("auto"),
            Some(PermissionModeReason::AutoNotOffered)
        )
    );
    assert_eq!(
        cursor.receipt()["sessions"][0]["additionalDirectories"],
        Value::Null
    );
}

#[tokio::test]
async fn native_auto_dispatches_all_harness_requests_even_inside_work_roots() {
    for (profile, behavior) in [
        ("claude", claude()),
        (
            "cursor",
            Arc::new(CursorAcpBehavior) as Arc<dyn ProviderBehavior>,
        ),
    ] {
        let fixture = Fixture::start(
            profile,
            "grants-directories",
            behavior,
            ApprovalPortOutcome::Selected {
                option_id: "reject".to_owned(),
                note: None,
            },
            &[],
        )
        .await;
        let own = fixture.scratch("session-a");
        let other = fixture.scratch("session-ab");
        fixture
            .create(Some(&own), Some("auto"))
            .await
            .expect("first");
        fixture
            .create(Some(&other), Some("auto"))
            .await
            .expect("second");
        let edit = |path: &Path| json!({"kind":"edit","locations":[{"path":path}]});
        let shell = |command: String| json!({"kind":"execute","rawInput":{"command":command}});
        let cases = [
            json!({"kind":"read","locations":[{"path":own.join("note.txt")}]}),
            edit(&own.join("note.txt")),
            json!({"kind":"edit","title":"Write","rawInput":{"file_path":own.join("note.txt"),"content":"hello"}}),
            edit(&fixture.project.join("src/lib.rs")),
            shell(format!("rm {}/note.txt", own.display())),
            edit(&other.join("note.txt")),
            edit(Path::new("/tmp/d1-outside")),
            shell("touch /tmp/d1-outside".to_owned()),
        ];
        let mut expected_answers = Vec::new();
        for (index, tool_call) in cases.iter().enumerate() {
            fixture.ask("fixture-session-1", tool_call).await;
            assert_eq!(
                fixture.approvals_asked(),
                index + 1,
                "{profile}: {tool_call}"
            );
            let option = "reject";
            expected_answers.push(json!({
                "sessionId":"fixture-session-1",
                "answer":{"outcome":{"outcome":"selected","optionId":option}},
            }));
        }
        fixture.client.shutdown().await;
        assert_eq!(
            fixture.receipt()["permissionAnswers"],
            json!(expected_answers)
        );
    }
}

#[tokio::test]
async fn named_mode_dispatches_edits() {
    let fixture = Fixture::start(
        "cursor",
        "no-directories",
        Arc::new(CursorAcpBehavior),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let own = fixture.scratch("session-a");
    fixture
        .create(Some(&own), Some("ask"))
        .await
        .expect("created");
    fixture
        .ask(
            "fixture-session-1",
            &json!({"kind":"edit","locations":[{"path":own.join("note.txt")}]}),
        )
        .await;
    assert_eq!(fixture.approvals_asked(), 1);
    fixture.client.shutdown().await;
    assert_eq!(
        fixture.receipt()["permissionAnswers"][0]["answer"],
        json!({"outcome":{"outcome":"cancelled"}})
    );
}

#[tokio::test]
async fn mode_changes_preserve_approval_dispatch() {
    let fixture = Fixture::start(
        "cursor",
        "no-directories",
        Arc::new(CursorAcpBehavior),
        ApprovalPortOutcome::Selected {
            option_id: "reject".to_owned(),
            note: None,
        },
        &[],
    )
    .await;
    let own = fixture.scratch("session-a");
    fixture
        .create(Some(&own), Some("auto"))
        .await
        .expect("created in auto");
    let edit = json!({"kind":"edit","locations":[{"path":own.join("note.txt")}]});
    let change = |value: &str| acp_client_runtime::ProviderSettingRequest {
        kind: ProviderSettingKind::Mode,
        value: value.to_owned(),
        intent: session_event_model::SettingApplicationIntent::ExplicitChange,
        expected_model: None,
    };

    fixture.ask("fixture-session-1", &edit).await;
    assert_eq!(fixture.approvals_asked(), 1);
    fixture
        .client
        .set_setting("fixture-session-1".to_owned(), change("ask"))
        .await
        .expect("changed to ask");
    fixture.ask("fixture-session-1", &edit).await;
    assert_eq!(fixture.approvals_asked(), 2);

    fixture
        .client
        .set_setting("fixture-session-1".to_owned(), change("auto"))
        .await
        .expect("changed back to auto");
    fixture.ask("fixture-session-1", &edit).await;
    assert_eq!(fixture.approvals_asked(), 3);
    fixture.client.shutdown().await;
    let answers: Vec<Value> = fixture.receipt()["permissionAnswers"]
        .as_array()
        .expect("answers")
        .iter()
        .map(|answer| answer["answer"]["outcome"]["optionId"].clone())
        .collect();
    assert_eq!(answers, vec![json!("reject"); 3]);
}

/// Oracle: as above, from a named mode at start to Router auto.
#[tokio::test]
async fn a_session_started_in_a_named_mode_still_dispatches_after_changing_to_auto() {
    let fixture = Fixture::start(
        "cursor",
        "no-directories",
        Arc::new(CursorAcpBehavior),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let own = fixture.scratch("session-a");
    fixture
        .create(Some(&own), Some("ask"))
        .await
        .expect("created in ask");
    let edit = json!({"kind":"edit","locations":[{"path":own.join("note.txt")}]});
    fixture.ask("fixture-session-1", &edit).await;
    assert_eq!(fixture.approvals_asked(), 1);
    fixture
        .client
        .set_setting(
            "fixture-session-1".to_owned(),
            acp_client_runtime::ProviderSettingRequest {
                kind: ProviderSettingKind::Mode,
                value: "auto".to_owned(),
                intent: session_event_model::SettingApplicationIntent::ExplicitChange,
                expected_model: None,
            },
        )
        .await
        .expect("changed to auto");
    fixture.ask("fixture-session-1", &edit).await;
    assert_eq!(fixture.approvals_asked(), 2);
    fixture.client.shutdown().await;
    assert_eq!(
        fixture.receipt()["permissionAnswers"][1]["answer"],
        json!({"outcome":{"outcome":"cancelled"}})
    );
}

/// Oracle: D1 spec R3 — Cursor's auto realization differs from auto, so a
/// requested auto carries the reason; a requested native `agent` carries
/// none. "No mode" is proven only by the Host refusal (V0).
#[tokio::test]
async fn cursor_auto_reports_its_stand_in_reason_and_its_own_agent_mode_none() {
    let fixture = Fixture::start(
        "cursor",
        "no-directories",
        Arc::new(CursorAcpBehavior),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let explicit = fixture
        .create(None, Some("auto"))
        .await
        .expect("explicit auto");
    let native = fixture
        .create(None, Some("agent"))
        .await
        .expect("native agent");
    fixture.client.shutdown().await;
    assert_eq!(
        explicit.permission_mode,
        report(
            "agent",
            Some("auto"),
            Some(PermissionModeReason::AutoNotOffered)
        )
    );
    assert_eq!(native.permission_mode, report("agent", Some("agent"), None));
}

/// A Claude start with the Host's fast default (off when offered).
async fn create_with_fast_default(
    fixture: &Fixture,
    scratch: Option<&Path>,
) -> Result<acp_client_runtime::ExternalProviderCreatedSession, ExternalProviderRuntimeError> {
    fixture
        .client
        .create_session_with_settings(
            fixture.project.clone(),
            scratch.map(Path::to_path_buf),
            RequestedProviderSettings {
                mode: Some("auto".to_owned()),
                fast: acp_client_runtime::FastRequest::OffIfOffered,
                ..Default::default()
            },
        )
        .await
}

fn fast_change(value: &str) -> acp_client_runtime::ProviderSettingRequest {
    acp_client_runtime::ProviderSettingRequest {
        kind: ProviderSettingKind::Fast,
        value: value.to_owned(),
        intent: session_event_model::SettingApplicationIntent::ExplicitChange,
        expected_model: None,
    }
}

/// Oracle: D1 spec R10 — Claude offers no fast option, so the default does
/// nothing, sends no fast set, and reports fast: none.
#[tokio::test]
async fn claude_default_fast_is_a_no_op_and_reports_none() {
    let fixture = Fixture::start(
        "claude",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    let created = create_with_fast_default(&fixture, None)
        .await
        .expect("created");
    fixture.client.shutdown().await;
    assert_eq!(
        created.effective_settings.fast,
        Some(provider_session_machines::FastObserved::NoOption)
    );
    assert_eq!(fixture.receipt()["fastRequests"], json!([]));
}

/// Oracle: D1 spec R10 — an explicit fast off on Claude, which has no fast
/// option, is an invalid setting with no advertised choices, and nothing is
/// sent to the agent.
#[tokio::test]
async fn claude_explicit_fast_off_is_invalid() {
    let fixture = Fixture::start(
        "claude",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &[],
    )
    .await;
    create_with_fast_default(&fixture, None)
        .await
        .expect("created");
    let requests_before = fixture.receipt()["modeRequests"].clone();
    let refused = fixture
        .client
        .set_setting("fixture-session-1".to_owned(), fast_change("off"))
        .await;
    fixture.client.shutdown().await;
    match refused {
        Err(ExternalProviderRuntimeError::InvalidSetting {
            setting: ProviderSettingKind::Fast,
            advertised,
            ..
        }) => assert!(advertised.is_empty(), "{advertised:?}"),
        other => panic!("expected an invalid fast setting, got {other:?}"),
    }
    assert_eq!(fixture.receipt()["fastRequests"], json!([]));
    assert_eq!(fixture.receipt()["modeRequests"], requests_before);
}

/// Oracle: D1 spec R10 "leaves no hold behind (even when another setting
/// failed at start)" — after a lost mode, nothing lists fast as not applied,
/// and once the mode is confirmed no hold is left: a new prompt runs.
#[tokio::test]
async fn claude_lost_mode_leaves_no_phantom_fast_hold() {
    let fixture = Fixture::start(
        "claude",
        "grants-directories",
        claude(),
        ApprovalPortOutcome::Cancelled,
        &["malformed-mode-reply"],
    )
    .await;
    let own = fixture.scratch("session-a");
    let not_applied = match create_with_fast_default(&fixture, Some(&own)).await {
        Err(ExternalProviderRuntimeError::CreatedWithoutSettings { not_applied, .. }) => {
            not_applied
        }
        other => panic!("expected a start created without settings, got {other:?}"),
    };
    fixture
        .client
        .set_setting(
            "fixture-session-1".to_owned(),
            acp_client_runtime::ProviderSettingRequest {
                kind: ProviderSettingKind::Mode,
                value: "auto".to_owned(),
                intent: session_event_model::SettingApplicationIntent::ExplicitChange,
                expected_model: None,
            },
        )
        .await
        .expect("confirmed auto");
    fixture
        .ask("fixture-session-1", &in_folder_edit(&own))
        .await;
    fixture.client.shutdown().await;
    assert!(
        not_applied
            .iter()
            .all(|setting| setting.kind != ProviderSettingKind::Fast),
        "{not_applied:?}"
    );
    assert_eq!(fixture.receipt()["prompts"], json!(["fixture-session-1"]));
}
