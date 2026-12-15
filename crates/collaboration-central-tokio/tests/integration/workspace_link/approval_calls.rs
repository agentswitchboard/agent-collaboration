#[path = "approval_erasure_cases.rs"]
mod approval_erasure_cases;

#[path = "approval_publication_failure.rs"]
mod approval_publication_failure;

#[path = "approval_login_settlement.rs"]
mod approval_login_settlement;

use super::fixture::{INSTALLATION, send, signed_clock};
use super::typed_calls::{connect, expect_central_reply};
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkFrame, TypedCallResult,
    approval_rpc::{ApprovalServiceTarget, RegisterRunReply, RegisterRunRpc},
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::ConformanceResult as Result;
use collaboration_central_conformance::{
    approval_authority_scenarios::approval_authority_refusals_leave_store_unchanged,
    signin_fixtures::approval_routes::check_socket_holder_delivery,
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use fleet_rpc::Envelope;
use serde_json::json;

const RUN: &str = "019f0000-0000-7000-8000-000000005401";

#[tokio::test]
async fn production_link_registers_run_in_tokios_owning_approval_store() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let store = owner.runtime().statement_host();
        let stored_run = Statement {
            sql: "SELECT organization_id,machine_id,enrollment_id,router_run_id FROM approval_router_runs ORDER BY registration_order",
            args: vec![],
        };
        if !store.read(stored_run.clone()).await?.rows.is_empty() {
            return Err("the fixture must start without a registered run".into());
        }

        let correlation: central_link_protocol::CorrelationId =
            "019f0000-0000-7000-8000-000000005402".parse()?;
        let target = ApprovalServiceTarget { organization_id: fixture.organization_id.clone() };
        let request = RegisterRunRpc::request(Envelope {
            target: target.clone(),
            body: serde_json::from_value(json!({ "routerRun": RUN }))?,
        });
        send(&mut socket, &LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(request),
        })).await?;

        expect_central_reply(&mut socket, correlation, TypedCallResult::Answered {
            reply: RegisterRunRpc::reply(Envelope { target, body: RegisterRunReply::Registered {} }),
        }).await?;
        let expected = [fixture.organization_id.as_str(), INSTALLATION, fixture.enrollment_id.as_str(), RUN]
            .map(|field| SqlValue::Text(field.to_owned()));
        if store.read(stored_run).await?.rows != [expected] {
            return Err("RegisterRun did not commit the exact admitted run row".into());
        }
        Ok(())
    }.await;
    fixture.close().await?;
    observed
}

use collaboration_central_conformance::approval_link_scenarios::{
    ApprovalLinkFixture, DeadlineDelivery, approval_deadline_delivery, receive_frame,
    received_frees_capacity_and_replacement_retires_run, registered_stop_and_replay,
};
use std::cell::{Cell, RefCell};

#[path = "native_approval_fixture.rs"]
mod native_approval_fixture;
use native_approval_fixture::NativeApprovalFixture;

#[tokio::test]
async fn tokio_approval_raise_replay_and_stop_use_the_store() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = registered_stop_and_replay(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_approval_authority_refusals_write_nothing() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = approval_authority_refusals_leave_store_unchanged(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_engine_delivers_or_recovers_approval_timeout_and_applies_stop_owed() -> Result<()> {
    for scenario in [
        DeadlineDelivery::Connected,
        DeadlineDelivery::RecoverAfterReconnect,
        DeadlineDelivery::StopOwedAtCapacity,
    ] {
        let fixture = NativeApprovalFixture {
            link: start_session_link_fixture(signed_clock()?).await?,
            before_alarm: Cell::new(0),
            delivery_answer: RefCell::default(),
            before_write: RefCell::default(),
            notice_recovery: RefCell::default(),
        };
        let result = approval_deadline_delivery(&fixture, scenario).await;
        fixture.link.close().await?;
        result?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_received_frees_approval_capacity_and_replacement_retires_run() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = received_frees_capacity_and_replacement_retires_run(&fixture).await;
    fixture.link.close().await?;
    result
}

use collaboration_central_conformance::approval_link_scenarios::{
    FIXTURE_DECIDER, FIXTURE_DECISION_OPERATION, heartbeat, read_request, receive_fixture_decision,
    register_run, registered_waiting_request, require_owed,
};
use collaboration_central_core::FixtureApprovalDecision;
use fleet_runtime::PausePoint;

fn fixture_decision(
    request_id: &workspace_ids::ApprovalRequestId,
) -> Result<FixtureApprovalDecision> {
    Ok(FixtureApprovalDecision {
        request_id: request_id.clone(),
        operation_id: FIXTURE_DECISION_OPERATION.parse()?,
        person_id: FIXTURE_DECIDER.parse()?,
    })
}

#[tokio::test]
async fn tokio_socket_person_decision_delivers_one_ending_to_the_registered_holder() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let observed = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(fixture.link.signin_socket.clone())
            .build()?;
        let public = fixture.link.client()?;
        let origin = fixture.link.origin();
        let endpoint = collaboration_central_conformance::signin_fixtures::approval_socket::PersonApprovalEndpoint {
            client: &public,
            origin: &origin,
            now_seconds: fixture.now_seconds(),
        };
        check_socket_holder_delivery(&fixture, endpoint, async |path, body, headers| {
            let mut request = client
                .post(format!("http://central.local{path}"))
                .json(body);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = request.send().await?;
            Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
        })
        .await
    }
    .await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_fixture_decide_offers_only_after_commit_and_records_received() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let observed = async {
        let (target, mut socket, request) = registered_waiting_request(&fixture).await?;
        let host = &fixture.link.host;
        let runtime = host.central(&target.organization_id).await?;
        let mut before_commit = runtime
            .runtime()
            .statement_host()
            .hold_before_approval_commit();
        fixture.fail_next_applying_write().await?;
        let decide = host.fixture_decide_approval(
            &target.organization_id,
            fixture_decision(request.request_id())?,
        );
        let observe = async {
            before_commit.until_held().await;
            let observation =
                collaboration_central_conformance::machine_link_boundary::expect_transport_pong(
                    &mut socket,
                )
                .await;
            before_commit.release();
            observation
        };
        let (failed, no_offer) = tokio::join!(decide, observe);
        no_offer?;
        if !matches!(failed, Err(central_storage::StoreFailure::Unavailable)) {
            return Err(format!("expected a known rollback, got {failed:?}").into());
        }
        heartbeat(&mut socket).await?;
        let row = read_request(&fixture, &request).await?;
        if row != [SqlValue::Text("waiting".to_owned()), SqlValue::Null] {
            return Err(format!("rollback changed the waiting row: {row:?}").into());
        }
        host.fixture_decide_approval(
            &target.organization_id,
            fixture_decision(request.request_id())?,
        )
        .await?;
        receive_fixture_decision(&fixture, &mut socket, target, &request).await
    }
    .await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_queued_approval_ending_never_writes_on_a_replacement() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let observed = async {
        let (target, _original, request) = registered_waiting_request(&fixture).await?;
        let host = &fixture.link.host;
        let runtime = host.central(&target.organization_id).await?;
        let pauses = runtime.runtime().pause_points();
        let mut before_write = pauses.hold_central(PausePoint::BeforeApprovalEndingWrite);
        let mut never_reached = pauses.hold_central(PausePoint::ApprovalEndingNeverReached);
        host.fixture_decide_approval(
            &target.organization_id,
            fixture_decision(request.request_id())?,
        )
        .await?;
        before_write.until_held().await;

        let mut replacement = fixture.connect().await?;
        before_write.release();
        never_reached.until_held().await;
        heartbeat(&mut replacement).await?;
        require_owed(&fixture, &request).await?;
        never_reached.release();

        let registered = register_run(
            &mut replacement,
            &target.organization_id,
            &target.router_run,
        )
        .await?;
        if registered != (RegisterRunReply::Registered {}) {
            return Err(format!("replacement's registration was {registered:?}").into());
        }
        receive_fixture_decision(&fixture, &mut replacement, target, &request).await
    }
    .await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_provider_session_end_and_routing() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = collaboration_central_conformance::approval_provider_scenarios::provider_session_end_and_refusals(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_machine_raise_needs_its_workspace_allowance_and_reads_back_exact_provenance()
-> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = collaboration_central_conformance::approval_machine_provenance_scenarios::machine_raise_needs_its_workspace_allowance_and_reads_back_exact_provenance(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_provider_deadline_precedes_actions_and_ends_on_cadence() -> Result<()> {
    use collaboration_central_conformance::approval_provider_scenarios::{
        ProviderAsk, ProviderExpiryTrigger, provider_deadline,
    };
    for (ask, trigger) in [
        (ProviderAsk::Approval, ProviderExpiryTrigger::Stop),
        (ProviderAsk::Question, ProviderExpiryTrigger::Engine),
        (ProviderAsk::Approval, ProviderExpiryTrigger::Registration),
    ] {
        let fixture = NativeApprovalFixture {
            link: start_session_link_fixture(signed_clock()?).await?,
            before_alarm: Cell::new(0),
            delivery_answer: RefCell::default(),
            before_write: RefCell::default(),
            notice_recovery: RefCell::default(),
        };
        let result = provider_deadline(&fixture, ask, trigger).await;
        fixture.link.close().await?;
        result?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_approval_calls_are_bound_to_the_registered_carrier() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result =
        collaboration_central_conformance::approval_authority_scenarios::approval_carrier_binding(
            &fixture,
        )
        .await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_enrollment_end_settles_the_approval_run() -> Result<()> {
    use collaboration_central_conformance::approval_link_scenarios::EnrollmentLoginEnd;
    for (event, overdue) in [
        (EnrollmentLoginEnd::Revoke, false),
        (EnrollmentLoginEnd::Revoke, true),
        (EnrollmentLoginEnd::Supersede, false),
        (EnrollmentLoginEnd::Idle, false),
    ] {
        let fixture = NativeApprovalFixture {
            link: start_session_link_fixture(signed_clock()?).await?,
            before_alarm: Cell::new(0),
            delivery_answer: RefCell::default(),
            before_write: RefCell::default(),
            notice_recovery: RefCell::default(),
        };
        let result = collaboration_central_conformance::approval_authority_scenarios::enrollment_end_settles_approval_run(&fixture, event, overdue).await;
        fixture.link.close().await?;
        result?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_durable_floor_wins_after_clock_rollback() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = collaboration_central_conformance::approval_authority_scenarios::durable_floor_wins_after_clock_rollback(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_unreadable_approval_due_entry_charges_only_its_own_attempt() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = collaboration_central_conformance::approval_authority_scenarios::unreadable_approval_due_entry_charges_only_its_own_attempt(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_corrupt_approval_charges_only_its_own_attempt() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = collaboration_central_conformance::approval_authority_scenarios::corrupt_approval_charges_only_its_own_attempt(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_renewing_the_same_holder_socket_keeps_the_pending_ending() -> Result<()> {
    use collaboration_central_conformance::approval_provider_scenarios::{
        RenewalDuringDelivery, same_socket_renewal_keeps_delivery,
    };
    for timing in [
        RenewalDuringDelivery::BeforeWrite,
        RenewalDuringDelivery::BeforeAnswer,
    ] {
        let fixture = NativeApprovalFixture {
            link: start_session_link_fixture(signed_clock()?).await?,
            before_alarm: Cell::new(0),
            delivery_answer: RefCell::default(),
            before_write: RefCell::default(),
            notice_recovery: RefCell::default(),
        };
        let result = same_socket_renewal_keeps_delivery(&fixture, timing).await;
        fixture.link.close().await?;
        result?;
    }
    Ok(())
}

#[path = "approval_carrier_replacement.rs"]
mod approval_carrier_replacement;
#[path = "approval_held_turn_calls.rs"]
mod approval_held_turn_calls;

#[path = "parent_approval_calls.rs"]
mod parent_approval_calls;
#[path = "person_approval_races.rs"]
mod person_approval_races;

#[path = "approval_governance_model.rs"]
mod approval_governance_model;
#[path = "approval_governance_oracle.rs"]
mod approval_governance_oracle;

#[path = "approval_capability_calls.rs"]
mod approval_capability_calls;

#[path = "wake_delivery.rs"]
mod wake_delivery;

#[tokio::test]
async fn native_silent_approval_and_application_readers_name_the_missing_frame() -> Result<()> {
    use collaboration_central_conformance::{
        approval_link_scenarios::{next_ending, receive_decision},
        fixture_link_reader::require_withheld_frame,
        machine_link_boundary::{
            assert_welcome, expect_close, offered_message, read_pong_checkpoint,
        },
    };
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let observed = async {
        let (target, mut socket, request) = registered_waiting_request(&fixture).await?;
        require_withheld_frame("application frame", receive_frame(&mut socket)).await?;
        require_withheld_frame("Welcome", assert_welcome(&mut socket)).await?;
        require_withheld_frame("direct delivery", offered_message(&mut socket)).await?;
        require_withheld_frame("application Pong", read_pong_checkpoint(&mut socket)).await?;
        require_withheld_frame("link close", expect_close(&mut socket, 4102)).await?;
        require_withheld_frame("holder ending offer", next_ending(&mut socket, &target)).await?;
        require_withheld_frame(
            "holder ending offer",
            receive_decision(
                &fixture,
                &mut socket,
                target,
                &request,
                serde_json::from_value(json!({"kind":"timedOut"}))?,
            ),
        )
        .await?;
        heartbeat(&mut socket).await
    }
    .await;
    fixture.link.close().await?;
    observed
}
