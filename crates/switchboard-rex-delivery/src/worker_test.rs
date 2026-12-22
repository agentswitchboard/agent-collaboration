use super::{ClockInstant, Hint, RexSessionNudgeState, WaitingFallbackPayload as Payload};
#[hegel::test(test_cases = 80)]
fn bounded_approval_and_mail_sets_evict_oldest_independently(case: hegel::TestCase) {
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
        state.merge(Hint::Read(vec![id.parse().unwrap()]), ClockInstant::ZERO);
        assert!(state.pending_approvals.len() <= 64 && state.nudged_inbox_items.len() <= 256);
    }
    assert_eq!(state.pending_approvals.len(), 64);
    let first = format!("019f0000-0000-7000-8000-{:012}", count - 64);
    assert_eq!(state.pending_approvals.front().unwrap().0.as_str(), first);
    for n in 0..count {
        let id = format!("019f0000-0000-7000-8000-{n:012}");
        state.merge(
            Hint::Observed(vec![id.parse().unwrap()]),
            ClockInstant::ZERO,
        );
    }
    assert_eq!(state.nudged_inbox_items.len(), 256);
    assert_eq!(state.nudged_approval_ids.len(), 256);
    assert!(state.pending_approvals.is_empty() && state.deadline.is_none());
}
