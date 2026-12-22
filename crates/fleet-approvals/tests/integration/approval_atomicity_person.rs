use approval_request_protocol::{
    ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, ApprovalReadReply, RaiseReply,
};
use central_engine_model::CENTRAL_RECORD_RETENTION_MILLIS;
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalCommitProof, ApprovalHolderScope, PersonApprovalStoreOutput,
    PersonApprovalStoreReply, apply_person_command,
};
use fleet_runtime_ports::Clock;
use fleet_signin::{
    admit_person_link_approval,
    approval_person_commands::{
        ApprovalDecideRequest, ApprovalListRequest, ApprovalPersonOperation, ApprovalReadRequest,
    },
    person_proof::PersonSocketAttachment,
};

use super::{
    approval_atomicity_raise_stop::waiting_approval,
    approval_store_atomicity::assert_loan_rollback_each_write,
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{HOUR, answer, key, operation_id, person_id, provider},
    native_approval_store::{ApprovalTransactionEvidence, NativeApprovalStoreFixture},
};

pub(super) async fn person_attachment(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
) -> PersonSocketAttachment {
    client_attachment(fixture, holder, "web").await
}

async fn client_attachment(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    client_type: &str,
) -> PersonSocketAttachment {
    fixture.provision_organization().await;
    fixture.alter_fixture(
        "INSERT INTO signin_authorization_floors VALUES ('019ac19f-aa00-7000-8000-00000000a100', 1, 'active', 'fixture-policy', 0, 1, 1);
         INSERT INTO signin_person_authorization_floors VALUES
           ('019ac19f-aa00-7000-8000-00000000a182', '019ac19f-aa00-7000-8000-00000000a100', '019ac19f-aa00-7000-8000-00000000000b', 1, 'active', 1, 1);").await;
    socket_attachment(fixture, holder, client_type, &["approval:decide"])
}

/// The same person's attachment without permission to decide: it can only recover a
/// retained decision. `person_attachment` must have provisioned the person first.
pub(super) fn retained_only_attachment(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
) -> PersonSocketAttachment {
    socket_attachment(fixture, holder, "web", &[])
}

fn socket_attachment(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    client_type: &str,
    permissions: &[&str],
) -> PersonSocketAttachment {
    let organization = &holder.organization_id;
    let person = person_id(11);
    let now = fixture.clock.now().unix_millis();
    serde_json::from_value(serde_json::json!({
        "connectionId": "019ac19f-aa00-7000-8000-00000000a190",
        "clientType": client_type,
        "personId": person,
        "sessionId": "019ac19f-aa00-7000-8000-00000000a191",
        "organizationId": organization,
        "permissions": permissions,
        "authorizationSnapshotAtMs": now,
        "authorizationSnapshotValidUntilMs": now + 300_000,
        "personRevision": 1,
        "organizationRevision": 1,
        "sessionExpiresAtMs": now + 300_000,
        "secondFactor": null,
    }))
    .unwrap()
}

pub(super) async fn apply_person(
    fixture: &NativeApprovalStoreFixture,
    failure: Option<usize>,
    attachment: &PersonSocketAttachment,
    command: &ApprovalPersonOperation,
) -> (
    Result<(ApprovalCommitProof, PersonApprovalStoreOutput), ApprovalApplyFailure>,
    ApprovalTransactionEvidence,
) {
    fixture
        .apply_on_loan(failure, async |loan, commit, ids| {
            let admitted = admit_person_link_approval(attachment, command.clone(), loan)
                .await?
                .expect("the person must be admitted on the applying loan");
            Ok(apply_person_command(admitted, &commit, ids)
                .await?
                .expect("the admitted person command must have a reply"))
        })
        .await
}

pub(super) fn decision_reply(
    (proof, output): (ApprovalCommitProof, PersonApprovalStoreOutput),
) -> (ApprovalDecideReply, usize) {
    let PersonApprovalStoreReply::Decide(reply) = output.reply else {
        panic!("expected a person decision");
    };
    (
        reply.take_fixture_reply(&proof).unwrap(),
        output.effects.release(&proof).unwrap().endings.len(),
    )
}

async fn decide_with_existing_actor(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    request_id: &approval_request_protocol::ApprovalRequestId,
    choice: u8,
    writes: usize,
) -> (ApprovalDecideReply, usize) {
    let attachment = person_attachment(fixture, holder).await;
    // The existing person mapping is a prerequisite. The actor owner's raw
    // executor writes the first mapping outside this fixture's ordinal cuts.
    fixture.alter_fixture(
        "INSERT INTO actor_identities (actor_id, actor_kind, created_at, updated_at)
         VALUES ('019ac19f-aa00-7000-8000-00000000a183', 'person', '1970-01-01T00:00:00+00:00', '1970-01-01T00:00:00+00:00');
         INSERT INTO actor_persons VALUES
         ('019ac19f-aa00-7000-8000-00000000a183', '019ac19f-aa00-7000-8000-00000000000b', '1970-01-01T00:00:00+00:00', '1970-01-01T00:00:00+00:00');").await;
    let command = ApprovalPersonOperation::Decide(ApprovalDecideRequest {
        organization: holder.organization_id.clone(),
        request_id: request_id.clone(),
        operation_id: operation_id(101),
        answer: answer(choice),
    });
    let decided = assert_loan_rollback_each_write(fixture, writes, async |ordinal| {
        apply_person(fixture, ordinal, &attachment, &command).await
    })
    .await;
    let expected = decision_reply(decided);
    let (replay, evidence) = apply_person(fixture, None, &attachment, &command).await;
    assert_eq!(decision_reply(replay.unwrap()), (expected.0.clone(), 0));
    assert!(evidence.sql_writes.is_empty());
    expected
}

#[tokio::test]
async fn a_person_decision_rolls_back_its_ending_result_and_time() {
    let (fixture, holder, _, raise, _) = waiting_approval("People decides").await;
    let (reply, offers) =
        decide_with_existing_actor(&fixture, &holder, raise.request_id(), 1, 7).await;
    assert!(matches!(reply, ApprovalDecideReply::SavedDecision { .. }));
    assert_eq!(offers, 1);
}

#[tokio::test]
async fn a_person_decision_restores_the_pruned_log_row_when_the_transaction_rolls_back() {
    let (fixture, holder, requester) = fixture_with_owner().await;
    fixture
        .clock
        .set_millis(CENTRAL_RECORD_RETENTION_MILLIS + HOUR);
    let request = provider(
        &key(&holder.run, 1),
        &requester,
        "Decision with an old log row",
    );
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    fixture.alter_fixture(
        "INSERT INTO runtime_request_log
            (request_id, caller, content_digest, answer, created_at, updated_at)
         VALUES ('019ac19f-aa00-7000-8000-00000000a186',
                 '019ac19f-aa00-7000-8000-00000000a183',
                 'aged-fixture-result', '{}', '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z')",
    ).await;
    let log_ids = "SELECT request_id FROM runtime_request_log ORDER BY request_id";
    assert_eq!(
        fixture.inspect_rows(log_ids).await,
        ["019ac19f-aa00-7000-8000-00000000a186"]
    );

    let (reply, offers) =
        decide_with_existing_actor(&fixture, &holder, request.request_id(), 1, 7).await;

    assert!(matches!(reply, ApprovalDecideReply::SavedDecision { .. }));
    assert_eq!(offers, 1);
    assert_eq!(
        fixture.inspect_rows(log_ids).await,
        [operation_id(101).as_str()]
    );
}

#[tokio::test]
async fn a_late_person_decision_rolls_back_its_timeout_and_retained_reply() {
    let (fixture, holder, _, raise, _) = waiting_approval("People decide late").await;
    fixture.clock.set_millis(HOUR);
    let (reply, offers) =
        decide_with_existing_actor(&fixture, &holder, raise.request_id(), 1, 7).await;
    assert_eq!(reply, ApprovalDecideReply::TooLate {});
    assert_eq!(offers, 1);
}

#[tokio::test]
async fn an_invalid_person_answer_rolls_back_its_result_without_ending_the_request() {
    let (fixture, holder, _, raise, _) = waiting_approval("People invalid answer").await;
    let (reply, offers) =
        decide_with_existing_actor(&fixture, &holder, raise.request_id(), 6, 3).await;
    assert!(matches!(reply, ApprovalDecideReply::Invalid { .. }));
    assert_eq!(offers, 0);
    assert_eq!(
        fixture
            .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
            .await,
        ["waiting"]
    );
}

#[tokio::test]
async fn a_person_read_at_the_deadline_rolls_back_its_timeout() {
    let (fixture, holder, _, raise, _) = waiting_approval("People read late").await;
    fixture.clock.set_millis(HOUR);
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::Read(ApprovalReadRequest {
        organization: holder.organization_id,
        request_id: raise.request_id().clone(),
    });
    let (proof, output) = assert_loan_rollback_each_write(&fixture, 4, async |ordinal| {
        apply_person(&fixture, ordinal, &attachment, &command).await
    })
    .await;
    let PersonApprovalStoreReply::Read(reply) = output.reply else {
        panic!("expected a People read");
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        ApprovalReadReply::Request { .. }
    ));
    assert_eq!(output.effects.release(&proof).unwrap().endings.len(), 1);
}

#[tokio::test]
async fn a_people_page_rolls_back_every_timeout_together() {
    let (fixture, holder, requester, first, _) = waiting_approval("First expired page row").await;
    let second = provider(&key(&holder.run, 2), &requester, "Second expired page row");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &second).await.0,
        RaiseReply::Receipt { .. }
    ));
    fixture.clock.set_millis(HOUR);
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::List(ApprovalListRequest {
        limit: Default::default(),
        organization: holder.organization_id,
        filter: ApprovalListFilter::All,
        cursor: None,
        session_id: None,
    });
    let (proof, output) = assert_loan_rollback_each_write(&fixture, 7, async |ordinal| {
        apply_person(&fixture, ordinal, &attachment, &command).await
    })
    .await;
    let PersonApprovalStoreReply::List(reply) = output.reply else {
        panic!("expected a People page");
    };
    let ApprovalListReply::Page { items, next } = reply.take_fixture_reply(&proof).unwrap();
    assert!(
        next.is_none(),
        "a People page with room to spare reported a next cursor: {next:?}"
    );
    let ids: Vec<_> = items.iter().map(|item| item.request_id()).collect();
    assert_eq!(ids, [second.request_id(), first.request_id()]);
    assert_eq!(output.effects.release(&proof).unwrap().endings.len(), 2);
}

/// Approvals/D1, D5: a socket admitted on the CLI route reaches an approval
/// through the client-type policy, exactly as a web socket does.
#[tokio::test]
async fn a_cli_socket_reads_an_approval_through_the_client_type_policy() {
    let (fixture, holder, _, raise, _) = waiting_approval("People on the CLI").await;
    let attachment = client_attachment(&fixture, &holder, "cli").await;
    let command = ApprovalPersonOperation::Read(ApprovalReadRequest {
        organization: holder.organization_id,
        request_id: raise.request_id().clone(),
    });
    let (outcome, _) = apply_person(&fixture, None, &attachment, &command).await;
    let (proof, output) = outcome.expect("the CLI read must apply");
    let PersonApprovalStoreReply::Read(reply) = output.reply else {
        panic!("expected a People read");
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        ApprovalReadReply::Request { .. }
    ));
}

#[tokio::test]
async fn an_individually_oversized_view_fails_the_people_page_closed() {
    use approval_request_protocol::{ProviderHolder, Raise};
    use fleet_signin::approval_person_commands::APPROVAL_PAGE_BODY_BUDGET_BYTES;
    use serde_json::json;
    let (fixture, holder, requester) = fixture_with_owner().await;
    // Exercise the store directly. These legal character counts expand under JSON escaping.
    let label = "\u{1}".repeat(200);
    let description = "\u{1}".repeat(2000);
    let options: Vec<_> = (1..=16)
        .map(|id| json!({"optionId":id,"label":label}))
        .collect();
    let fields: Vec<_> = (1..=32)
        .map(|id| {
            json!({
                "kind":"singleChoice","fieldId":id,"label":label,"description":description,
                "required":true,"options":options
            })
        })
        .collect();
    let request = Raise::ProviderQuestion {
        request_id: key(&holder.run, 1).request_id,
        holder: ProviderHolder {
            session_id: requester.session_id.clone(),
            router_run: holder.run.router_run.clone(),
        },
        offer: serde_json::from_value(json!({"prompt":description,"fields":fields})).unwrap(),
    };
    assert!(
        serde_json::to_vec(&request.offer_view()).unwrap().len() > APPROVAL_PAGE_BODY_BUDGET_BYTES
    );
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::List(ApprovalListRequest {
        organization: holder.organization_id,
        filter: ApprovalListFilter::All,
        cursor: None,
        session_id: None,
        limit: 1.try_into().unwrap(),
    });
    let (result, _) = apply_person(&fixture, None, &attachment, &command).await;
    assert!(matches!(
        result,
        Err(ApprovalApplyFailure::Store(
            central_storage::StoreFailure::Unavailable
        ))
    ));
}

pub(super) fn gateway(
    attachment: &PersonSocketAttachment,
    holder: &ApprovalHolderScope,
) -> PersonSocketAttachment {
    let mut fields = serde_json::to_value(attachment).unwrap();
    fields["clientType"] = serde_json::json!("tuiGateway");
    fields["targetMachineId"] = serde_json::json!(holder.run.enrollment.machine_id);
    let pinned: PersonSocketAttachment = serde_json::from_value(fields).unwrap();
    assert!(pinned.is_well_formed());
    pinned
}

pub(super) fn second_machine(holder: &ApprovalHolderScope) -> ApprovalHolderScope {
    ApprovalHolderScope {
        organization_id: holder.organization_id.clone(),
        run: fleet_approvals::ApprovalRun {
            enrollment: super::fixtures::enrollment(0xa111, 0xa112),
            router_run: super::fixtures::router_run(0xa113),
        },
    }
}

pub(super) fn first_page(holder: &ApprovalHolderScope) -> ApprovalPersonOperation {
    ApprovalPersonOperation::List(ApprovalListRequest {
        organization: holder.organization_id.clone(),
        filter: ApprovalListFilter::All,
        cursor: None,
        session_id: None,
        limit: 1.try_into().unwrap(),
    })
}

#[tokio::test]
async fn gateway_approval_pin_filters_before_limit_and_cursor() {
    let (fixture, holder, _, first, _) = waiting_approval("Pinned").await;
    let other = second_machine(&holder);
    super::approval_store_cases::register(&fixture, &other).await;
    let session = super::fixtures::session(&other.run.enrollment, 0xa114);
    fixture
        .store_session(&other.organization_id, &session, None, true)
        .await;
    let second = provider(&key(&other.run, 2), &session, "Newer on another machine");
    assert!(matches!(
        raise_and_commit(&fixture, &other, &second).await.0,
        RaiseReply::Receipt { .. }
    ));
    let web = person_attachment(&fixture, &holder).await;
    let cli = socket_attachment(&fixture, &holder, "cli", &["approval:decide"]);
    let command = first_page(&holder);

    for (connection, expected, next) in [
        (gateway(&web, &holder), first.request_id(), None),
        (gateway(&web, &other), second.request_id(), None),
        (cli, second.request_id(), Some(second.request_id())),
        (web, second.request_id(), Some(second.request_id())),
    ] {
        let (result, evidence) = apply_person(&fixture, None, &connection, &command).await;
        let (proof, output) = result.unwrap();
        let PersonApprovalStoreReply::List(reply) = output.reply else {
            panic!("expected list")
        };
        let ApprovalListReply::Page {
            items,
            next: cursor,
        } = reply.take_fixture_reply(&proof).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| item.request_id())
                .collect::<Vec<_>>(),
            [expected]
        );
        assert_eq!(cursor.as_ref(), next);
        assert!(evidence.sql_writes.is_empty());
    }
}

#[tokio::test]
async fn gateway_approval_pin_prevents_foreign_reads_decisions_and_retained_retries() {
    let (fixture, holder, _, raise, _) = waiting_approval("Machine-specific decision").await;
    let web = person_attachment(&fixture, &holder).await;
    let retry = retained_only_attachment(&fixture, &holder);
    let other = second_machine(&holder);
    let read = ApprovalPersonOperation::Read(ApprovalReadRequest {
        organization: holder.organization_id.clone(),
        request_id: raise.request_id().clone(),
    });
    let decide = ApprovalPersonOperation::Decide(ApprovalDecideRequest {
        organization: holder.organization_id.clone(),
        request_id: raise.request_id().clone(),
        operation_id: operation_id(101),
        answer: answer(1),
    });

    let (result, evidence) = apply_person(&fixture, None, &gateway(&web, &other), &read).await;
    let (proof, output) = result.unwrap();
    let PersonApprovalStoreReply::Read(reply) = output.reply else {
        panic!("expected read")
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        ApprovalReadReply::NotVisible {}
    ));
    assert!(evidence.sql_writes.is_empty());
    let (result, _) = apply_person(&fixture, None, &gateway(&web, &holder), &read).await;
    let (proof, output) = result.unwrap();
    let PersonApprovalStoreReply::Read(reply) = output.reply else {
        panic!("expected read")
    };
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        ApprovalReadReply::Request { .. }
    ));

    let assert_hidden = async |connection: &PersonSocketAttachment| {
        let (result, evidence) = apply_person(&fixture, None, connection, &decide).await;
        assert_eq!(
            decision_reply(result.unwrap()),
            (ApprovalDecideReply::NotVisible {}, 0)
        );
        assert!(evidence.sql_writes.is_empty());
        assert!(
            !evidence
                .sql_reads
                .iter()
                .any(|sql| sql.contains("runtime_request_log"))
        );
    };
    assert_hidden(&gateway(&web, &other)).await;
    let (result, _) = apply_person(&fixture, None, &gateway(&web, &holder), &decide).await;
    let (saved, offers) = decision_reply(result.unwrap());
    assert!(matches!(saved, ApprovalDecideReply::SavedDecision { .. }));
    assert_eq!(offers, 1);
    for connection in [&web, &retry] {
        assert_hidden(&gateway(connection, &other)).await;
        let (result, evidence) =
            apply_person(&fixture, None, &gateway(connection, &holder), &decide).await;
        assert_eq!(decision_reply(result.unwrap()), (saved.clone(), 0));
        assert!(
            evidence
                .sql_reads
                .iter()
                .any(|sql| sql.contains("runtime_request_log"))
        );
        assert!(evidence.sql_writes.is_empty());
    }
}

#[tokio::test]
async fn gateway_approval_pin_prevents_foreign_deadline_effects_and_missing_pins_fail_admission() {
    let (fixture, holder, _, raise, _) = waiting_approval("Past deadline").await;
    fixture.clock.set_millis(HOUR);
    let web = person_attachment(&fixture, &holder).await;
    let other = gateway(&web, &second_machine(&holder));
    let read = ApprovalPersonOperation::Read(ApprovalReadRequest {
        organization: holder.organization_id.clone(),
        request_id: raise.request_id().clone(),
    });
    for command in [read, first_page(&holder)] {
        let (result, evidence) = apply_person(&fixture, None, &other, &command).await;
        let (proof, output) = result.unwrap();
        assert!(output.effects.release(&proof).unwrap().endings.is_empty());
        assert!(evidence.sql_writes.is_empty());
        assert_eq!(
            fixture
                .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
                .await,
            ["waiting"]
        );
    }

    let missing = socket_attachment(&fixture, &holder, "tuiGateway", &["approval:decide"]);
    let (result, evidence) = fixture
        .apply_on_loan(None, async |loan, _, _| {
            assert!(matches!(
                admit_person_link_approval(&missing, first_page(&holder), loan).await?,
                Err(fleet_signin::person_proof::AdmissionRefusal::NotPermitted)
            ));
            Ok(())
        })
        .await;
    result.unwrap();
    assert!(evidence.sql_writes.is_empty());
}

#[tokio::test]
async fn gateway_rejects_a_mismatched_machine_in_header_page_or_provenance() {
    use super::native_approval_store::ReadCellFault;
    let (fixture, holder, _, raise, _) = waiting_approval("Corrupt machine").await;
    let pinned = gateway(&person_attachment(&fixture, &holder).await, &holder);
    let read = ApprovalPersonOperation::Read(ApprovalReadRequest {
        organization: holder.organization_id.clone(),
        request_id: raise.request_id().clone(),
    });
    for (statement, skip, column, command) in [
        (
            include_str!("../../src/queries/read_people_approval_request.sql"),
            0,
            "machine_id",
            read.clone(),
        ),
        (
            include_str!("../../src/queries/read_approval_due_subject.sql"),
            0,
            "provenance_machine_id",
            read,
        ),
        (
            include_str!("../../src/queries/read_person_approval_request_page.sql"),
            1,
            "machine_id",
            first_page(&holder),
        ),
    ] {
        let fault = ReadCellFault::text(
            statement,
            skip,
            column,
            second_machine(&holder).run.enrollment.machine_id.as_str(),
        );
        let result = fixture
            .apply_on_loan_with_read_fault(fault, async |loan, commit, ids| {
                let admitted = admit_person_link_approval(&pinned, command.clone(), loan)
                    .await?
                    .unwrap();
                apply_person_command(admitted, &commit, ids).await?;
                Ok(())
            })
            .await;
        assert!(
            matches!(result, Err(ApprovalApplyFailure::Store(central_storage::StoreFailure::Corrupt {
            reason: central_storage::CorruptReason::BadValue { column: found },
        })) if found == "approval_requests.machine_id"),
            "expected corrupt machine for {column}"
        );
    }
}
