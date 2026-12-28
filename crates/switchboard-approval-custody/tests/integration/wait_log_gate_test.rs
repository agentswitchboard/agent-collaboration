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
                && submission.reply == ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved))
    );
}

#[test]
fn a_wait_withdrawn_while_its_open_is_forced_is_closed_once_when_the_open_lands_and_offers_nothing()
{
    let rig = TestRig::new(73);
    rig.wait_log.hold();
    rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Withdrawn before forced");
    rig.service.admit_ask(ask);
    rig.service.wait_ended(rig.harness_values.wait_ended(
        wait.clone(),
        switchboard_approval_ports::MacWaitCause::AgentAskWithdrawn,
    ));
    let closed_before_answer = rig.wait_log.closed.lock().expect("lock").len();

    rig.wait_log.answer(
        &wait,
        WaitForceOutcome::Forced {
            durable_ref: "late".to_owned(),
        },
    );
    rig.wait_log.answer(
        &wait,
        WaitForceOutcome::Forced {
            durable_ref: "late-again".to_owned(),
        },
    );
    let opened = rig.wait_log.opened.lock().expect("lock").clone();
    let opened_links = rig.wait_log.opened_links.lock().expect("lock").clone();
    let closed = rig.wait_log.closed.lock().expect("lock").clone();

    assert_eq!(
        closed_before_answer, 0,
        "nothing is closed before the open lands"
    );
    assert_eq!(
        closed
            .iter()
            .map(|close| (close.private_ref.to_string(), close.link.clone()))
            .collect::<Vec<_>>(),
        opened
            .iter()
            .map(|(_, private_ref)| private_ref.clone())
            .zip(opened_links)
            .collect::<Vec<_>>(),
        "one close naming the same request, turn and item as the open that landed"
    );
    assert!(rig.link.raises().is_empty());
    assert!(rig.link.stops().is_empty());
}

#[test]
fn a_close_the_log_could_not_save_is_kept_and_saved_with_custodys_next_step() {
    let rig = TestRig::new(76);
    rig.wait_log.hold();
    rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Closed while the log was busy");
    rig.service.admit_ask(ask);
    rig.service.wait_ended(rig.harness_values.wait_ended(
        wait.clone(),
        switchboard_approval_ports::MacWaitCause::AgentAskWithdrawn,
    ));
    rig.wait_log.set_closes_unsaved(true);

    rig.wait_log.answer(
        &wait,
        WaitForceOutcome::Forced {
            durable_ref: "landed".to_owned(),
        },
    );
    rig.service.pump_due_calls();
    let closed_while_busy = rig.wait_log.closed.lock().expect("lock").len();
    rig.wait_log.set_closes_unsaved(false);
    rig.service.pump_due_calls();
    rig.service.pump_due_calls();
    let closed = rig.wait_log.closed.lock().expect("lock").clone();
    let opened = rig.wait_log.opened.lock().expect("lock").clone();

    assert_eq!(
        closed_while_busy, 0,
        "no close was saved while the log was busy"
    );
    assert_eq!(
        closed
            .iter()
            .map(|close| close.private_ref.to_string())
            .collect::<Vec<_>>(),
        opened
            .iter()
            .map(|(_, private_ref)| private_ref.clone())
            .collect::<Vec<_>>(),
        "custody kept the close and saved it once with its next step"
    );
}

#[test]
fn a_kept_close_is_saved_by_one_retry_when_no_later_custody_step_comes() {
    let rig = TestRig::new(77);
    rig.wait_log.hold();
    rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Closed, then nothing more happens");
    rig.service.admit_ask(ask);
    rig.service.wait_ended(rig.harness_values.wait_ended(
        wait.clone(),
        switchboard_approval_ports::MacWaitCause::AgentAskWithdrawn,
    ));
    rig.wait_log.set_closes_unsaved(true);
    rig.wait_log.answer(
        &wait,
        WaitForceOutcome::Forced {
            durable_ref: "landed".to_owned(),
        },
    );
    rig.wait_log.set_closes_unsaved(false);
    let closed_before_retry = rig.wait_log.closed.lock().expect("lock").len();
    let raises_before_retry = rig.link.raises().len();

    switchboard_approval_custody::ApprovalWaitForceCallbacks::retry_unsaved_log_work(
        rig.service.as_ref(),
    );
    switchboard_approval_custody::ApprovalWaitForceCallbacks::retry_unsaved_log_work(
        rig.service.as_ref(),
    );
    let closed = rig.wait_log.closed.lock().expect("lock").clone();
    let opened = rig.wait_log.opened.lock().expect("lock").clone();

    assert_eq!(
        closed_before_retry, 0,
        "the close is kept, not saved, with no later step"
    );
    assert_eq!(
        closed
            .iter()
            .map(|close| close.private_ref.to_string())
            .collect::<Vec<_>>(),
        opened
            .iter()
            .map(|(_, private_ref)| private_ref.clone())
            .collect::<Vec<_>>(),
        "one retry saves the kept close once; a second finds nothing owed"
    );
    assert_eq!(raises_before_retry, 0);
    assert!(
        rig.link.raises().is_empty(),
        "the retry offers the link nothing"
    );
    assert!(rig.link.stops().is_empty());
}

#[test]
fn a_wait_withdrawn_while_its_open_is_forced_owes_no_close_when_the_open_was_not_saved() {
    let rig = TestRig::new(75);
    rig.wait_log.hold();
    rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "Withdrawn, then not saved");
    rig.service.admit_ask(ask);
    rig.service.wait_ended(rig.harness_values.wait_ended(
        wait.clone(),
        switchboard_approval_ports::MacWaitCause::AgentAskWithdrawn,
    ));

    rig.wait_log.answer(&wait, WaitForceOutcome::NotSaved);

    assert!(rig.wait_log.closed.lock().expect("lock").is_empty());
    assert!(rig.link.raises().is_empty());
    assert!(rig.link.stops().is_empty());
}
