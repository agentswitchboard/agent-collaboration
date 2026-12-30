#![forbid(unsafe_code)]
//! Exercise native dispatch and its correlated receipt with coexisting machine sockets.

use super::*;
use crate::test_support::start_session_link_fixture;
use central_link_protocol::{
    DataFrame, HandledMacCalls, LinkFrame, MacCallKind, MacCapabilities,
    schedule_rpc::StartScheduleRunReceipt,
};
use collaboration_central_core::ValidatedMachineConnection;
use fleet_rpc::Envelope;
use futures_util::FutureExt;
use router_clock::ManualClock;
use workspace_model::s4b_schedule_wire::StartAttempt;

#[tokio::test]
async fn schedule_dispatch_skips_an_older_incapable_socket() {
    dispatch_with_sockets([false, true], Some(1)).await;
}

#[tokio::test]
async fn schedule_dispatch_skips_a_newer_incapable_socket() {
    dispatch_with_sockets([true, false], Some(0)).await;
}

#[tokio::test]
async fn schedule_dispatch_refuses_two_capable_sockets() {
    dispatch_with_sockets([true, true], None).await;
}

async fn dispatch_with_sockets(capabilities: [bool; 2], expected: Option<usize>) {
    let clock = Arc::new(ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap()));
    let fixture = start_session_link_fixture(clock.clone()).await.unwrap();
    let organization = fixture.organization_id.clone();
    let runtime = fixture.host.central(&organization).await.unwrap();
    let connection = runtime
        .admit_machine_connection(&fixture.token)
        .await
        .unwrap()
        .unwrap();
    let transactions = NativeScheduleTransactions {
        grants: central_link_call_composition::ScheduleGrants::new(
            organization.clone(),
            crate::object_storage::session_transaction_owner::fill_session_secret,
        ),
        storage: Arc::new(ObjectStorage::new(
            fixture.root_path().join("schedule-dispatch.sqlite"),
            Arc::new(fleet_storage_schema::workspace_migrations::central_migrator()),
        )),
        registry: fixture.host.push_registry.clone(),
        organization,
        clock,
    };
    check_delivery(&transactions, &connection, capabilities, expected);
    fixture.close().await.unwrap();
}

fn check_delivery(
    transactions: &NativeScheduleTransactions,
    connection: &ValidatedMachineConnection,
    capabilities: [bool; 2],
    expected: Option<usize>,
) {
    let clock = transactions.clock.as_ref();
    let mut sockets = [
        transactions.registry.register(connection),
        transactions
            .registry
            .register_coexisting_for_test(connection),
    ];
    for (socket, capable) in sockets.iter().zip(capabilities) {
        assert!(!socket.replaced.is_cancelled());
        if capable {
            socket
                .outbound_calls
                .announce_capabilities(MacCapabilities {
                    handled_calls: HandledMacCalls::try_from(vec![MacCallKind::StartScheduleRun])
                        .unwrap(),
                })
                .unwrap();
        }
    }
    let start = StartScheduleRun {
        fresh_launch: None,
        run_id: "019a0000-0000-7000-8000-000000000003"
            .to_owned()
            .try_into()
            .unwrap(),
        schedule_id: "019a0000-0000-7000-8000-000000000004".parse().unwrap(),
        attempt: StartAttempt::AT_MARK,
        due_at: clock.utc_now(),
        machine_id: connection.machine_id().clone(),
        session_id: "schedule-target".parse().unwrap(),
        frozen_instruction: "run".to_owned().try_into().unwrap(),
        run_timeout_seconds: 300.try_into().unwrap(),
        open_if_unloaded: Default::default(),
        reply_budget_ms: None,
    };
    let connected = transactions.is_machine_connected_for_schedules(connection.machine_id());
    let mut dispatch =
        transactions.dispatch_run_start(transactions.organization.clone(), start.clone());
    let first_poll = dispatch.as_mut().now_or_never();

    if let Some(index) = expected {
        assert!(
            first_poll.is_none(),
            "schedule dispatch refused the sole capable socket: {first_poll:?}"
        );
        let receiver = &mut sockets[index].outbound_calls;
        let queued = receiver
            .recv()
            .now_or_never()
            .flatten()
            .expect("start on capable socket");
        let LinkFrame::Data(DataFrame::CallMac {
            correlation_id,
            request,
        }) = queued.frame_at(clock.monotonic_now())
        else {
            panic!("expected a Mac call");
        };
        let MacCall::StartScheduleRun(envelope) = *request else {
            panic!("expected a schedule start");
        };
        assert_eq!(envelope.body.run_id, start.run_id);
        assert_eq!(envelope.body.attempt, start.attempt);
        assert_eq!(envelope.target.machine_id, *connection.machine_id());
        assert_eq!(
            receiver.start_write(queued, clock, connection, || ()),
            Some(())
        );
        receiver.reply_inbox().answer(
            &correlation_id,
            TypedCallResult::Answered {
                reply: MacCallReply::StartScheduleRun(Envelope {
                    target: envelope.target,
                    body: StartScheduleRunReceipt {
                        run_id: start.run_id,
                        attempt: start.attempt,
                        admission: StartScheduleRunAdmission::Accepted,
                    },
                }),
            },
            clock,
        );
        assert_eq!(
            dispatch.now_or_never(),
            Some(Ok(StartScheduleRunAdmission::Accepted))
        );
    } else {
        assert_eq!(
            first_poll,
            Some(Err(fleet_rpc::ScheduleCallFailure::Transport(
                CallFailure::NeverReached
            )))
        );
    }
    assert_eq!(connected, expected.is_some());
    for socket in &mut sockets {
        assert!(
            socket.outbound_calls.recv().now_or_never().is_none(),
            "unexpected extra start"
        );
    }
}
