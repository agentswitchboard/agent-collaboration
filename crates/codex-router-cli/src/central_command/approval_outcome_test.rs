use super::*;
use std::sync::atomic::{AtomicI64, Ordering};

#[tokio::test]
async fn owner_decision_cli_reads_records_and_replays_on_the_real_person_link() {
    use central_person_link_client::approvals::OwnerDecisionReply;
    use central_storage::{SqlValue, Statement};
    use collaboration_central_conformance::signin_fixtures::{
        approval_socket::PersonApprovalEndpoint,
        person_approval_races::propose_owner_decision_for_cli,
    };

    // The Owner witnesses only inside a workspace they belong to (DEL-04).
    let fixture = Fixture::with_person_claims(|person| {
        person.permissions.push("workspace:joinAny".to_owned());
    })
    .await;
    let mut machine = fixture.central.connect().await.unwrap();
    assert!(matches!(
        receive_frame(&mut machine).await.unwrap(),
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    let (workspace, entry_id) = propose_owner_decision_for_cli(
        &mut machine,
        &fixture.central.organization_id,
        &MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
    )
    .await
    .unwrap();
    let now = fixture.central.clock.utc_now().timestamp();
    let web_client = fixture.central.client().unwrap();
    let origin = fixture.central.origin();
    PersonApprovalEndpoint {
        client: &web_client,
        origin: &origin,
        now_seconds: now,
    }
    .connect(&Person::witnessing_owner(ORGANIZATION, now).unwrap())
    .await
    .unwrap()
    .join_as_owner(ORGANIZATION, workspace.as_str())
    .await
    .unwrap();
    let mut client = fixture.signin.client();
    let read = capture(
        &fixture,
        &mut client,
        &["read-owner-decision", entry_id.as_str(), "--json"],
    )
    .await;
    assert_eq!(read.status, ApprovalExit::Success);
    let OwnerDecisionReply::Pending { proposal } = read.json() else {
        panic!("the CLI must show the immutable pending draft");
    };
    assert_eq!(proposal.entry_id, entry_id);
    assert_eq!(
        proposal.draft.body.as_str(),
        "Record the decision from the approval CLI"
    );

    let args = ["record-owner-decision", entry_id.as_str(), "--json"];
    let applied = capture(&fixture, &mut client, &args).await;
    assert_eq!(applied.status, ApprovalExit::Success);
    let recorded = OwnerDecisionReply::Recorded {
        entry_id: entry_id.clone(),
    };
    assert_eq!(applied.json::<OwnerDecisionReply>(), recorded);
    let replay = capture(&fixture, &mut client, &args).await;
    assert_eq!(replay.json::<OwnerDecisionReply>(), recorded);
    let owner = fixture
        .central
        .host
        .central(&fixture.central.organization_id)
        .await
        .unwrap();
    let rows = owner
        .runtime()
        .inspect_workspace(
            &workspace,
            Statement {
                sql: "SELECT body,category FROM workspace_work_log_entries WHERE entry_id = ?1",
                args: vec![SqlValue::Text(entry_id.to_string())],
            },
        )
        .await
        .unwrap()
        .rows;
    assert_eq!(
        rows,
        vec![vec![
            SqlValue::Text("Record the decision from the approval CLI".into()),
            SqlValue::Text("decisionOwner".into()),
        ]]
    );
    let deletion = [
        "work-log",
        "delete-text",
        workspace.as_str(),
        entry_id.as_str(),
        "--confirm-permanent-delete",
        "--json",
    ];
    let CentralCommand::Management(command) =
        CentralCommand::parse(deletion.iter().map(OsString::from).collect()).unwrap()
    else {
        panic!("expected work-log deletion");
    };
    let mut output = Vec::new();
    let status = crate::central_command::person_management::run(command, &client, &mut output)
        .await
        .unwrap();
    assert_eq!(status.code(), 0);
    assert_eq!(
        serde_json::from_slice::<Value>(&output).unwrap(),
        json!({"result":"deleted","entryId":entry_id})
    );

    let replay = capture(&fixture, &mut client, &args).await;
    assert_eq!(replay.status, ApprovalExit::Success);
    assert_eq!(replay.json::<OwnerDecisionReply>(), recorded);

    let rows = owner.runtime().inspect_workspace(
        &workspace,
        Statement {
            sql: "SELECT body,category,text_deleted_by_person_id,text_deleted_at FROM workspace_work_log_entries WHERE entry_id = ?1",
            args: vec![SqlValue::Text(entry_id.to_string())],
        },
    ).await.unwrap().rows;
    let [row] = rows.as_slice() else {
        panic!("missing deletion tombstone")
    };
    assert!(matches!(row.as_slice(),
        [SqlValue::Text(body),SqlValue::Text(category),SqlValue::Text(person),SqlValue::Text(at)]
        if body.is_empty() && category == "decisionOwner" && person == OWNER && !at.is_empty()
    ));

    let rows = owner.runtime().statement_host().read(Statement {
        sql: "SELECT draft_json FROM approval_owner_decision_proposals WHERE entry_id = ?1 AND workspace_id = ?2",
        args: vec![SqlValue::Text(entry_id.to_string()), SqlValue::Text(workspace.to_string())],
    }).await.unwrap().rows;
    let [row] = rows.as_slice() else {
        panic!("missing proposal")
    };
    let [SqlValue::Text(draft)] = row.as_slice() else {
        panic!("missing draft")
    };
    assert!(!draft.contains("Record the decision from the approval CLI"));
    assert_eq!(serde_json::from_str::<Value>(draft).unwrap()["body"], "");
    drop(machine);
    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn refusal_on_replay_reports_unknown_and_recovers_with_the_same_operation() {
    let revision = Arc::new(AtomicI64::new(4));
    let claims_revision = revision.clone();
    let fixture = Fixture::with_person_claims(move |person| {
        person.revision = claims_revision.load(Ordering::Acquire);
    })
    .await;
    let request = fixture.seed().await.second;
    let operation = fixture.operation();
    let runtime = fixture
        .central
        .host
        .central(&fixture.central.organization_id)
        .await
        .unwrap();
    let mut pause = runtime
        .runtime()
        .pause_points()
        .hold_central(PausePoint::AfterPersonApprovalCommit);
    let mut client = fixture.signin.client();
    let args = [
        "decide",
        request.as_str(),
        "--option",
        "1",
        "--operation",
        operation.as_str(),
    ];

    let revise = async {
        pause.until_held().await;
        fixture
            .signin
            .relay
            .script_once(ApprovalRelayFault::RefuseSavedDecisionOnSocket { socket: 2 });
        runtime
            .deliver_authorization_revision(
                &serde_json::from_value(json!({
                    "kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                    "subjectId":OWNER_SUBJECT, "revision":5, "state":"active",
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        revision.store(5, Ordering::Release);
        pause.release();
    };
    let (result, ()) = tokio::join!(capture(&fixture, &mut client, &args), revise);

    assert_eq!(result.status.code(), 8);
    assert_eq!(
        result.text(),
        format!(
            "Outcome unknown for operation {operation}. Cause: refused on replay: CentralFault.\n\
         Retry with the same operation ID and answer:\n\
         codex-router central approvals decide --target='fixture'\\''s target.json' {request} --option 1 --operation {operation}\n"
        )
    );
    assert_eq!(
        result.stderr,
        format!("Operation ID {operation}\n").into_bytes()
    );
    {
        let evidence = fixture.signin.relay.evidence.lock().unwrap();
        let [first, replay] = evidence.approval_calls.as_slice() else {
            panic!("expected a first attempt and one replay");
        };
        assert_eq!(
            evidence.closes,
            [central_link_protocol::PersonLinkCloseCode::Reconnect.code()]
        );
        assert_eq!((first.socket, replay.socket), (1, 2));
        assert_ne!(first.correlation, replay.correlation);
        assert_eq!(first.request, replay.request);
    }

    drop(client);
    let mut reopened = fixture.signin.client();
    let result = capture(
        &fixture,
        &mut reopened,
        &[
            "decide",
            request.as_str(),
            "--option",
            "1",
            "--operation",
            operation.as_str(),
            "--json",
        ],
    )
    .await;
    assert_eq!(result.status.code(), 0);
    assert!(matches!(
        result.json::<ApprovalDecideReply>(),
        ApprovalDecideReply::SavedDecision { .. }
    ));
    drop(reopened);
    fixture.close().await;
}

#[tokio::test]
async fn real_central_refusal_reports_the_reason_without_retry_guidance() {
    let fixture = Fixture::with_person_claims(|person| {
        person
            .permissions
            .retain(|grant| grant != "approval:decide");
    })
    .await;
    let request = fixture.seed().await.second;
    let operation = fixture.operation();
    let mut client = fixture.signin.client();
    let mut args = vec![
        "decide",
        request.as_str(),
        "--option",
        "1",
        "--operation",
        operation.as_str(),
    ];

    let result = capture(&fixture, &mut client, &args).await;

    assert_eq!(result.status.code(), 9);
    assert_eq!(
        result.text(),
        "Central refused the request: not permitted. The decision was not applied.\n"
    );
    assert_eq!(
        result.stderr,
        format!("Operation ID {operation}\n").into_bytes()
    );

    args.push("--json");
    let result = capture(&fixture, &mut client, &args).await;
    assert_eq!(result.status.code(), 9);
    assert_eq!(
        result.json::<Value>(),
        json!({"kind":"refused", "reason":{"kind":"notPermitted"}})
    );

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn committed_decide_with_an_invalid_reply_reports_unknown_and_recovers() {
    let fixture = Fixture::start().await;
    let offers = fixture.seed().await;

    for (fault, request, choice) in [
        (
            ApprovalRelayFault::MalformedDecideReply,
            &offers.approval,
            &["--option", "1"][..],
        ),
        (
            ApprovalRelayFault::WrongDecideReply,
            &offers.second,
            &["--option", "1"][..],
        ),
    ] {
        let operation = fixture.operation();
        let mut args = vec![
            "decide",
            request.as_str(),
            "--operation",
            operation.as_str(),
            "--json",
        ];
        args.extend_from_slice(choice);
        fixture.signin.relay.script_once(fault);
        let mut client = fixture.signin.client();

        let result = capture(&fixture, &mut client, &args).await;

        assert_eq!(result.status.code(), 8);
        assert_eq!(
            result.stderr,
            format!("Operation ID {operation}\n").into_bytes()
        );
        let flags = choice.join(" ");
        assert_eq!(
            result.json::<Value>(),
            json!({
                "kind": "unknown", "operationId": operation, "cause": PersonLinkError::Protocol.to_string(),
                "retryCommand": format!("codex-router central approvals decide --target='fixture'\\''s target.json' {request} {flags} --operation {operation} --json"),
            })
        );
        drop(client);
        let mut reopened = fixture.signin.client();
        let replay = capture(&fixture, &mut reopened, &args).await;
        assert_eq!(replay.status.code(), 0);
        assert!(matches!(
            replay.json::<ApprovalDecideReply>(),
            ApprovalDecideReply::SavedDecision { .. }
        ));
    }

    fixture.close().await;
}

#[tokio::test]
async fn real_upgrade_refusal_reports_decision_was_not_sent() {
    let fixture = Fixture::start().await;
    let offers = fixture.seed().await;
    let runtime = fixture
        .central
        .host
        .central(&fixture.central.organization_id)
        .await
        .unwrap();
    runtime
        .deliver_authorization_revision(
            &serde_json::from_value(json!({
                "kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                "subjectId":OWNER_SUBJECT, "revision":5, "state":"inactive",
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let operation = fixture.operation();
    let mut client = fixture.signin.client();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    let result = run(
        command(&[
            "decide",
            offers.second.as_str(),
            "--option",
            "1",
            "--operation",
            operation.as_str(),
            "--json",
        ])
        .unwrap(),
        Path::new(TARGET),
        &mut client,
        fixture.central.clock.as_ref(),
        &mut stdout,
        &mut stderr,
    )
    .await;

    let error = result.unwrap_err();
    assert!(matches!(error, CentralCommandError::ApprovalNotSent(_)));
    assert_eq!(
        error.to_string(),
        "Decision was not sent: Central refused the person WebSocket with HTTP 401 Unauthorized"
    );
    assert!(stdout.is_empty());
    assert_eq!(stderr, format!("Operation ID {operation}\n").into_bytes());
    {
        let evidence = fixture.signin.relay.evidence.lock().unwrap();
        assert!(evidence.approval_calls.is_empty());
        assert_eq!(evidence.refused_upgrades, [401]);
    }
    drop(client);
    fixture.close().await;
}
