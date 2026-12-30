use super::{ClockInstant, Hint, RexSessionNudgeState, WaitingFallbackPayload as Payload};
#[hegel::test(test_cases = 80)]
fn only_nudged_history_evicts_oldest(case: hegel::TestCase) {
    let count = case.draw(
        hegel::generators::integers::<u16>()
            .min_value(257)
            .max_value(480),
    );
    let mut state = RexSessionNudgeState::default();
    for n in 0..count {
        let id = format!("019f0000-0000-7000-8000-{n:012}");
        state.merge(
            Hint::Waiting(Payload::ApprovalNotice {
                approval_ids: vec![id.parse().unwrap()],
            }),
            ClockInstant::ZERO,
        );
        state.merge(
            Hint::Waiting(Payload::Direct {
                message_ids: vec![id.parse().unwrap()],
            }),
            ClockInstant::ZERO,
        );
    }
    assert_eq!(state.inbox.len(), usize::from(count));
    assert_eq!(state.pending_approvals.len(), usize::from(count));
    let first = "019f0000-0000-7000-8000-000000000000";
    assert_eq!(state.pending_approvals.front().unwrap().0.as_str(), first);
    for n in 0..count {
        let id = format!("019f0000-0000-7000-8000-{n:012}");
        state.merge(Hint::Read(vec![id.parse().unwrap()]), ClockInstant::ZERO);
        state.merge(
            Hint::Observed(vec![id.parse().unwrap()]),
            ClockInstant::ZERO,
        );
    }
    assert_eq!(state.nudged_inbox_items.len(), 256);
    assert_eq!(state.nudged_approval_ids.len(), 256);
    assert!(state.pending_approvals.is_empty() && state.deadline.is_none());
}
