use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use central_link_protocol::{
    CentralCall, CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame,
    TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        ListOrganizationMachinesRpc, OrganizationMachinePage, SetMachineWorkspaceAllowanceRefusal,
    },
};
use fleet_rpc::Envelope;
use router_clock::ManualClock;
use serde_json::json;

use super::*;
use crate::{
    FleetTarget,
    connection_machine::ConnectionState,
    person_socket::PersonSocket,
    test_support::fixture_authority::{
        ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS, PUBLIC_ORIGIN,
    },
};

const FIRST: &str = "019f0000-0000-7000-8000-00000000c901";
const SECOND: &str = "019f0000-0000-7000-8000-00000000c902";

fn machine(id: &str) -> serde_json::Value {
    json!({"machineId":id,"enrollmentId":"019f0000-0000-7000-8000-00000000c9e1",
        "enrollmentGeneration":1,"label":"Machine","state":"active","presence":{"kind":"unknown"},
        "allowedWorkspaces":[],"createdAtMillis":1,"updatedAtMillis":1})
}

/// A connected client whose socket answers each written frame with the
/// frames `on_write` returns.
fn connected_client(
    on_write: impl FnMut(&str) -> VecDeque<String> + Send + 'static,
) -> PersonLinkClient {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":"https://issuer.example.invalid",
            "organizationId":"019f0000-0000-7000-8000-00000000c801",
            "centralAdminAudience":ADMIN_AUDIENCE,
            "ownerFleetCliClientId":CLIENT_ID,
            "centralPublicOrigin":PUBLIC_ORIGIN,
        }))
        .unwrap(),
    )
    .unwrap();
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
    ));
    // The Person Link client needs the TLS provider every process entry installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let mut client = PersonLinkClient::new(target, FixtureCredential::new(), clock).unwrap();
    client.connection.get_mut().state = Some(ConnectionState::Connected(None));
    client.connection.get_mut().socket = Some(PersonSocket::FailedWrite {
        on_write: Box::new(on_write),
        replies: VecDeque::new(),
    });
    client
}

/// A connected client whose socket answers each list call with the page
/// `pages` gives for its `after` cursor, recording every request.
fn scripted_client(
    pages: impl Fn(Option<&str>) -> serde_json::Value + Send + 'static,
    requests: Arc<Mutex<Vec<ListOrganizationMachines>>>,
) -> PersonLinkClient {
    connected_client(move |text| {
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        let CentralCall::ListOrganizationMachines(request) = *request else {
            return VecDeque::new();
        };
        let after = request.body.after.as_ref().map(MachineId::as_str);
        let page: OrganizationMachinePage = serde_json::from_value(pages(after)).unwrap();
        requests.lock().unwrap().push(request.body.clone());
        let reply = ListOrganizationMachinesRpc::reply(Envelope {
            target: request.target,
            body: page,
        });
        VecDeque::from([encode_text(
            &LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Answered { reply }),
            }),
            FrameDirection::ToRouter,
        )
        .unwrap()])
    })
}

/// A connected client whose socket answers each allowance call with
/// `refusal`, or with nothing at all, counting the calls written.
fn allowance_client(
    refusal: Option<LinkCallRefusal>,
    written: Arc<Mutex<usize>>,
) -> PersonLinkClient {
    connected_client(move |text| {
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        let CentralCall::SetMachineWorkspaceAllowance(_) = *request else {
            return VecDeque::new();
        };
        *written.lock().unwrap() += 1;
        refusal
            .map(|reason| {
                encode_text(
                    &LinkFrame::Data(DataFrame::CentralCallReply {
                        correlation_id,
                        result: Box::new(TypedCallResult::Refused { reason }),
                    }),
                    FrameDirection::ToRouter,
                )
                .unwrap()
            })
            .into_iter()
            .collect()
    })
}

async fn set_allowance(client: &mut PersonLinkClient) -> Result<(), PersonLinkError> {
    client
        .set_machine_workspace_allowance(
            FIRST.parse().unwrap(),
            "019f0000-0000-7000-8000-00000000c9f1".parse().unwrap(),
            MachineAllowanceState::Withdrawn,
        )
        .await
        .map(|_| ())
}

#[tokio::test]
async fn an_allowance_change_sent_without_an_answer_is_reported_as_possibly_applied() {
    // Arrange: the call is written and the socket closes with no answer.
    let written = Arc::new(Mutex::new(0));
    let mut client = allowance_client(None, written.clone());

    // Act
    let lost = set_allowance(&mut client).await;

    // Assert: not a plain socket failure, which reads as "nothing happened".
    assert!(*written.lock().unwrap() >= 1);
    assert_eq!(lost, Err(PersonLinkError::AllowanceAnswerLost));
    assert!(
        lost.unwrap_err()
            .to_string()
            .contains("codex-router central machines"),
        "the guidance names how to check before changing it again"
    );
}

#[tokio::test]
async fn an_allowance_change_central_refused_is_reported_as_that_refusal() {
    // Arrange
    let written = Arc::new(Mutex::new(0));
    let mut client = allowance_client(Some(LinkCallRefusal::CentralFault), written.clone());

    // Act
    let refused = set_allowance(&mut client).await;

    // Assert
    assert_eq!(*written.lock().unwrap(), 1);
    assert_eq!(
        refused,
        Err(PersonLinkError::CallRefused(LinkCallRefusal::CentralFault))
    );
}

fn typed_refusals() -> [SetMachineWorkspaceAllowanceRefusal; 2] {
    [
        SetMachineWorkspaceAllowanceRefusal::NotPermitted {},
        SetMachineWorkspaceAllowanceRefusal::SecondFactorRequired {
            within_seconds: std::num::NonZeroU32::new(300).unwrap(),
        },
    ]
}

fn answered(
    result: SetMachineWorkspaceAllowanceResult,
    write_progress: WriteProgress,
) -> Result<Answered, CallFailure> {
    Ok(Answered {
        reply: PersonReply::MachineAllowance(result),
        write_progress,
    })
}

#[test]
fn a_typed_refusal_of_a_replay_reports_the_earlier_attempt_as_possibly_applied() {
    for reason in typed_refusals() {
        // Arrange: the first attempt was written and its answer lost; the
        // replay on the new connection is refused before Central looks for
        // the operation's receipt.
        let refused = SetMachineWorkspaceAllowanceResult::Refused { reason };

        // Act
        let after_replay = allowance_outcome(answered(refused.clone(), WriteProgress::Replay));
        let first_attempt =
            allowance_outcome(answered(refused.clone(), WriteProgress::FirstAttempt));

        // Assert: only a refusal of the only attempt is definitive.
        assert_eq!(after_replay, Err(PersonLinkError::AllowanceAnswerLost));
        assert_eq!(first_attempt, Ok(refused));
    }
}

#[test]
fn an_applied_answer_is_the_operations_answer_on_any_attempt() {
    // Arrange
    let applied: SetMachineWorkspaceAllowanceResult = serde_json::from_value(json!({
        "result":"applied","allowance":{"workspaceId":"019f0000-0000-7000-8000-00000000c9f1",
        "state":"withdrawn","updatedAtMillis":1}}))
    .unwrap();

    for progress in [WriteProgress::FirstAttempt, WriteProgress::Replay] {
        // Act
        let outcome = allowance_outcome(answered(applied.clone(), progress));

        // Assert
        assert_eq!(outcome, Ok(applied.clone()));
    }
}

#[tokio::test]
async fn list_machines_follows_each_cursor_under_one_operation_and_filter() {
    // Arrange
    let requests = Arc::new(Mutex::new(Vec::new()));
    let mut client = scripted_client(
        |after| match after {
            None => json!({"machines":[machine(FIRST)],"next":FIRST}),
            Some(_) => json!({"machines":[machine(SECOND)],"next":null}),
        },
        requests.clone(),
    );

    // Act
    let machines = client
        .list_machines(OrganizationMachineStateFilter::Revoked)
        .await
        .unwrap();

    // Assert
    assert_eq!(
        machines
            .iter()
            .map(|machine| machine.machine_id.as_str())
            .collect::<Vec<_>>(),
        [FIRST, SECOND]
    );
    let requests = requests.lock().unwrap();
    let [first, second] = requests.as_slice() else {
        panic!("expected two page requests, got {requests:?}");
    };
    assert_eq!(first.after, None);
    assert_eq!(second.after.as_ref().map(MachineId::as_str), Some(FIRST));
    assert_eq!(first.operation_id, second.operation_id);
    assert!(
        [first, second].iter().all(|request| {
            request.state_filter == OrganizationMachineStateFilter::Revoked
                && u16::from(request.limit) == PERSON_MACHINE_PAGE_LIMIT
        }),
        "{requests:?}"
    );
}

#[tokio::test]
async fn list_machines_refuses_a_cursor_that_does_not_advance() {
    // Arrange: the second page points back at the first cursor.
    let requests = Arc::new(Mutex::new(Vec::new()));
    let mut client = scripted_client(
        |_| json!({"machines":[machine(FIRST)],"next":FIRST}),
        requests.clone(),
    );

    // Act
    let refused = client
        .list_machines(OrganizationMachineStateFilter::All)
        .await;

    // Assert
    assert_eq!(refused, Err(PersonLinkError::MachineCursor));
    assert_eq!(requests.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn unanswered_repairs_and_removal_report_the_operation_that_was_sent() {
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut identities = Vec::new();
    for operation in ["retry", "discard", "remove"] {
        let written = observed.clone();
        let mut client = connected_client(move |text| {
            let LinkFrame::Data(DataFrame::CallCentral { request, .. }) =
                decode_text(text, FrameDirection::ToCentral).unwrap()
            else {
                panic!("expected a Central call")
            };
            use central_link_protocol::person_link_rpc::OrganizationEngineRepairRequest;
            let id = match *request {
                CentralCall::EngineRepair(Envelope {
                    body: OrganizationEngineRepairRequest::Retry { operation_id, .. },
                    ..
                }) if operation == "retry" => operation_id,
                CentralCall::EngineRepair(Envelope {
                    body: OrganizationEngineRepairRequest::Discard { operation_id, .. },
                    ..
                }) if operation == "discard" => operation_id,
                CentralCall::RevokeOrganizationMachineEnrollment(envelope)
                    if operation == "remove" =>
                {
                    envelope.body.operation_id
                }
                _ => panic!("wrong request for {operation}"),
            };
            written.lock().unwrap().push(id);
            VecDeque::new()
        });
        let error = match operation {
            "retry" => client
                .engine_retry(FIRST.parse().unwrap(), None)
                .await
                .unwrap_err(),
            "discard" => client
                .engine_discard(FIRST.parse().unwrap(), Some(SECOND.parse().unwrap()))
                .await
                .unwrap_err(),
            _ => client
                .revoke_machine_enrollment(FIRST.to_owned().try_into().unwrap(), None)
                .await
                .unwrap_err(),
        };
        let id = match error {
            PersonLinkError::EngineRepairAnswerLost { operation_id } if operation != "remove" => {
                operation_id
            }
            PersonLinkError::MachineRevocationAnswerLost { operation_id }
                if operation == "remove" =>
            {
                operation_id
            }
            other => panic!("unexpected {operation} error: {other:?}"),
        };
        if operation == "discard" {
            assert_eq!(id.as_str(), SECOND);
        }
        identities.push(id);
    }
    assert_eq!(*observed.lock().unwrap(), identities);
}
