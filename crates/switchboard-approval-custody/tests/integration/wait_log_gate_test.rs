//! R49 force-before-forward: no Raise for a wait reaches the link until the session log has
//! forced its record, across the first publish, a retry on a new connection and a reattach.

use switchboard_approval_custody::{RunGateEvent, WaitForceOutcome};
use switchboard_approval_ports::{ApprovalCustodyPort, LocalApprovalRefusal, ReplyKind};

use crate::harness::TestRig;

#[test]
fn no_raise_reaches_the_link_until_the_wait_record_is_forced_even_across_a_reconnect() {
    let rig = TestRig::new(71);
    rig.wait_log.hold();
    let first = rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Forced before forwarding");

    rig.service.admit_ask(ask);
    let raises_while_pending = rig.link.raises().len();
    assert!(
        rig.service
            .on_run_gate_event(RunGateEvent::ConnectionLost { link: first })
    );
    rig.make_ready(2);
    rig.service.pump_due_calls();
    let raises_after_reattach = rig.link.raises().len();
    let gate_before = rig.service.wait_is_forced(&wait);
    rig.wait_log.answer(
        &wait,
        WaitForceOutcome::Forced {
            durable_ref: "event-1".to_owned(),
        },
    );
    let raises = rig.link.raises();
    let opened = rig.wait_log.opened.lock().expect("lock").clone();

    assert_eq!(raises_while_pending, 0, "a pending force offers nothing");
    assert_eq!(
        raises_after_reattach, 0,
        "a reattach offers nothing while pending"
    );
    assert_eq!(gate_before, Some(false));
    assert_eq!(raises.len(), 1, "exactly one Raise once forced");
    assert_eq!(opened.len(), 1, "one force for the exact wait");
    assert_eq!(
        opened.first().map(|(_, private_ref)| private_ref.clone()),
        raises
            .first()
            .map(|raise| raise.request.request_id().to_string()),
        "the forced record names the same request the Raise carries"
    );
}

#[test]
fn the_forced_record_names_the_asks_turn_and_the_tool_call_it_is_about() {
    let rig = TestRig::new(74);
    rig.make_ready(1);
    let (_tool_wait, tool_ask) =
        rig.make_tool_ask(rig.binding.clone(), "About a tool", "agent-tool-call-7");
    let tool_turn = tool_ask.scope().turn_id().as_str().to_owned();
    let (_form_wait, form_ask) = rig.make_ask(rig.binding.clone(), "A form names no tool");
    let form_turn = form_ask.scope().turn_id().as_str().to_owned();

    rig.service.admit_ask(tool_ask);
    rig.service.admit_ask(form_ask);
    let links = rig.wait_log.opened_links.lock().expect("lock").clone();

    assert_eq!(
        links,
        [
            switchboard_approval_custody::WaitLogLink {
                turn_id: tool_turn,
                item_id: Some("agent-tool-call-7".to_owned()),
            },
            switchboard_approval_custody::WaitLogLink {
                turn_id: form_turn,
                item_id: None,
            },
        ]
    );
}

#[test]
fn a_wait_whose_record_could_not_be_saved_is_never_forwarded_and_is_refused_locally() {
    let rig = TestRig::new(72);
    rig.wait_log.hold();
    rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Not saved");

    rig.service.admit_ask(ask);
    rig.wait_log.answer(&wait, WaitForceOutcome::NotSaved);
    rig.service.pump_due_calls();
    let submissions = rig.harness.take_submissions();

    assert!(rig.link.raises().is_empty());
    assert_eq!(rig.service.active_wait_count(), 0);
    assert_eq!(submissions.len(), 1);
    assert!(
        submissions
            .iter()
            .all(|submission| submission.waiting_request == wait
                && submission.reply == ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom))
    );
}

#[test]
fn a_late_answer_for_a_wait_custody_no_longer_holds_offers_nothing() {
    let rig = TestRig::new(73);
    rig.wait_log.hold();
    rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Withdrawn before forced");
    rig.service.admit_ask(ask);
    rig.service.wait_ended(rig.harness_values.wait_ended(
        wait.clone(),
        switchboard_approval_ports::MacWaitCause::AgentAskWithdrawn,
    ));

    rig.wait_log.answer(
        &wait,
        WaitForceOutcome::Forced {
            durable_ref: "late".to_owned(),
        },
    );

    assert!(rig.link.raises().is_empty());
    assert!(rig.link.stops().is_empty());
}
