use super::*;
use crate::test_support::{campaign, check_table};
use VaultLeaseAction as A;
use VaultLeaseLifecycleMachine as Machine;
use VaultLeaseState as S;
use hegel::generators as gs;
use state_machine_core::RefusalTag;

fn approval(n: u8) -> ApprovalRequestId {
    String::from(LeaseId::new_v7(1, [n; 10])).parse().unwrap()
}

fn actions(id: LeaseId, next: LeaseId, renew: i64, end: i64) -> Vec<A> {
    let request = approval(1);
    let mut actions = vec![
        A::RequestApproval {
            approval_request_id: request.clone(),
            expires_at_ms: end,
        },
        A::ApprovalDenied {
            approval_request_id: request.clone(),
        },
        A::CheckDeadline,
        A::Revoke,
    ];
    for lease_id in [id, next] {
        actions.extend([
            A::BeginRenewal { lease_id },
            A::RenewalFailed { lease_id },
            A::RenewalSucceeded {
                old_lease_id: lease_id,
                new_lease_id: next,
                renew_at_ms: renew,
                expires_at_ms: end,
            },
        ]);
    }
    for approval_request_id in [None, Some(request), Some(approval(2))] {
        actions.push(A::Activate {
            approval_request_id,
            lease_id: id,
            renew_at_ms: renew,
            expires_at_ms: end,
        });
    }
    actions
}

#[test]
fn declared_edges_cover_every_state_action_and_deadline_class() {
    let lease_id = LeaseId::new_v7(1, [1; 10]);
    let next = LeaseId::new_v7(2, [2; 10]);
    let states = [
        S::Unconfigured,
        S::AwaitingApproval {
            approval_request_id: approval(1),
            expires_at_ms: 30,
        },
        S::Active {
            lease_id,
            renew_at_ms: 20,
            expires_at_ms: 30,
        },
        S::Renewing {
            lease_id,
            expires_at_ms: 30,
        },
        S::Expired,
        S::Revoked,
    ];
    let mut events = Vec::new();
    for (renew, end) in [(15, 25), (30, 30), (35, 32)] {
        for action in actions(lease_id, next, renew, end) {
            for now_ms in [i64::MIN, 15, 20, 25, 30, i64::MAX] {
                events.push(VaultLeaseEvent {
                    action: action.clone(),
                    now_ms,
                });
            }
        }
    }
    check_table::<Machine>(&states, &events);
    assert_eq!(
        AccountRefusal::InvalidLeaseWindow.refusal_tag(),
        "invalid_lease_window"
    );
}

#[test]
fn generated_lease_histories_fence_approvals_deadlines_and_superseded_leases() {
    campaign(
        &[
            "unconfigured",
            "awaiting_approval",
            "active",
            "renewing",
            "expired",
            "revoked",
            "stale_approval",
            "stale_lease",
            "invalid_window",
            "renewed",
            "early",
            "at_deadline",
            "late",
            "terminal",
            "equal_window",
            "prior_expiry",
            "new_expiry",
            "denied",
            "reentered",
        ],
        |case, reach| {
            let start = case.draw(
                gs::integers::<i64>()
                    .min_value(-1_000_000)
                    .max_value(1_000_000),
            );
            let span = case.draw(gs::integers::<i64>().min_value(3).max_value(10_000));
            let due = start + span;
            let end = due + span;
            let delta = case.draw(gs::integers::<i64>().min_value(-1).max_value(1));
            let entropy = case.draw(gs::integers::<u8>());
            let id = LeaseId::new_v7(1, [entropy; 10]);
            let next = LeaseId::new_v7(2, [entropy; 10]);
            let req = approval(entropy);
            let other = approval(!entropy);
            let step = |state: &S, now_ms, action| {
                Machine::transition(state, VaultLeaseEvent { now_ms, action })
            };
            let refused = |state: &S, now_ms, action| {
                let event = VaultLeaseEvent { now_ms, action };
                assert_eq!(
                    Machine::transition(state, event.clone()),
                    Err(not_allowed(state, &event))
                );
            };
            let grant = |approval_request_id, renew_at_ms| A::Activate {
                approval_request_id,
                lease_id: id,
                renew_at_ms,
                expires_at_ms: end,
            };
            let request = |expires_at_ms| A::RequestApproval {
                approval_request_id: req.clone(),
                expires_at_ms,
            };
            let invalid = TransitionError::Domain(AccountRefusal::InvalidLeaseWindow);
            let stale = TransitionError::Stale;
            let active = S::Active {
                lease_id: id,
                renew_at_ms: due,
                expires_at_ms: end,
            };
            let renewing = S::Renewing {
                lease_id: id,
                expires_at_ms: end,
            };
            let waiting = S::AwaitingApproval {
                approval_request_id: req.clone(),
                expires_at_ms: due,
            };
            for source in [S::Unconfigured, S::Expired] {
                reach.mark(source.state_tag());
                assert_eq!(
                    step(&source, start, request(due)),
                    Ok((waiting.clone(), vec![]))
                );
                assert_eq!(step(&source, due, request(due)), Ok((S::Expired, vec![])));
                refused(&source, start, grant(Some(req.clone()), due));
                assert_eq!(
                    step(&source, start, grant(None, end + 1)),
                    Err(invalid.clone())
                );
                for (now, want) in [
                    (start, active.clone()),
                    (due, renewing.clone()),
                    (end, S::Expired),
                ] {
                    assert_eq!(step(&source, now, grant(None, due)), Ok((want, vec![])));
                }
            }
            reach.mark("reentered");
            let pending = step(&S::Unconfigured, start, request(due)).unwrap().0;
            refused(&pending, start, grant(None, due));
            for now in [start, due, end] {
                assert_eq!(
                    step(&pending, now, grant(Some(other.clone()), end + 1)),
                    Err(stale.clone())
                );
                assert_eq!(
                    step(
                        &pending,
                        now,
                        A::ApprovalDenied {
                            approval_request_id: other.clone()
                        }
                    ),
                    Err(stale.clone())
                );
                assert_eq!(
                    step(&pending, now, grant(Some(req.clone()), end + 1)),
                    Err(invalid.clone())
                );
            }
            reach.mark("stale_approval");
            assert_eq!(
                step(
                    &pending,
                    start,
                    A::ApprovalDenied {
                        approval_request_id: req.clone()
                    }
                ),
                Ok((S::Unconfigured, vec![]))
            );
            assert_eq!(
                step(
                    &pending,
                    due,
                    A::ApprovalDenied {
                        approval_request_id: req.clone()
                    }
                ),
                Ok((S::Expired, vec![]))
            );
            reach.mark("denied");
            assert_eq!(
                step(&pending, due, grant(Some(req.clone()), end)),
                Ok((S::Expired, vec![]))
            );
            assert_eq!(
                step(&pending, start, grant(Some(req.clone()), start)),
                Ok((renewing.clone(), vec![]))
            );
            let live = step(&pending, start, grant(Some(req.clone()), due))
                .unwrap()
                .0;
            assert_eq!(live, active);
            assert_eq!(
                step(&live, start, A::BeginRenewal { lease_id: id }),
                Ok((renewing.clone(), vec![]))
            );
            assert_eq!(
                step(&live, end, A::BeginRenewal { lease_id: id }),
                Ok((S::Expired, vec![]))
            );
            assert_eq!(
                step(&live, end, A::BeginRenewal { lease_id: next }),
                Err(stale.clone())
            );
            refused(&live, due - 1, A::CheckDeadline);
            let rotating = step(&live, due, A::CheckDeadline).unwrap().0;
            assert_eq!(rotating, renewing);
            for (state, deadline) in [(&pending, due), (&live, end), (&rotating, end)] {
                reach.mark(state.state_tag());
                let now = deadline + delta;
                if delta < 0 && state != &live {
                    refused(state, now, A::CheckDeadline);
                } else {
                    let expected = if delta < 0 {
                        renewing.clone()
                    } else {
                        S::Expired
                    };
                    assert_eq!(step(state, now, A::CheckDeadline), Ok((expected, vec![])));
                }
                assert_eq!(step(state, start, A::Revoke), Ok((S::Revoked, vec![])));
            }
            reach.mark(match delta.cmp(&0) {
                std::cmp::Ordering::Less => "early",
                std::cmp::Ordering::Equal => "at_deadline",
                std::cmp::Ordering::Greater => "late",
            });
            let success = |old_lease_id, renew_at_ms, expires_at_ms| A::RenewalSucceeded {
                old_lease_id,
                new_lease_id: next,
                renew_at_ms,
                expires_at_ms,
            };
            for now in [due, end, end + 1] {
                assert_eq!(
                    step(&rotating, now, success(next, end + 1, end)),
                    Err(stale.clone())
                );
                assert_eq!(
                    step(&rotating, now, success(id, end + 1, end)),
                    Err(invalid.clone())
                );
                assert_eq!(
                    step(&rotating, now, A::RenewalFailed { lease_id: next }),
                    Err(stale.clone())
                );
                assert_eq!(
                    step(&rotating, now, A::RenewalFailed { lease_id: id }),
                    Ok((S::Expired, vec![]))
                );
            }
            for source in [&S::Unconfigured, &pending, &live, &rotating, &S::Expired] {
                assert_eq!(step(source, end, A::Revoke), Ok((S::Revoked, vec![])));
                if !matches!(source, S::Renewing { .. }) {
                    refused(source, end, success(next, end + 1, end));
                }
                if matches!(
                    source,
                    S::AwaitingApproval { .. } | S::Active { .. } | S::Renewing { .. }
                ) {
                    refused(source, start, request(end));
                }
            }
            let failed = step(&rotating, due, A::RenewalFailed { lease_id: id })
                .unwrap()
                .0;
            assert_eq!(
                step(&failed, due, grant(None, end)),
                Ok((
                    S::Active {
                        lease_id: id,
                        renew_at_ms: end,
                        expires_at_ms: end
                    },
                    vec![]
                ))
            );
            assert_eq!(
                step(&failed, end, grant(None, end)),
                Ok((S::Expired, vec![]))
            );
            reach.mark("invalid_window");
            assert_eq!(
                step(&rotating, end, success(id, end + 1, end + span)),
                Ok((S::Expired, vec![]))
            );
            reach.mark("prior_expiry");
            assert_eq!(
                step(&rotating, due, success(id, due, due)),
                Ok((S::Expired, vec![]))
            );
            reach.mark("new_expiry");
            assert_eq!(
                step(&rotating, due, success(id, due, end + span)),
                Ok((
                    S::Renewing {
                        lease_id: next,
                        expires_at_ms: end + span
                    },
                    vec![]
                ))
            );
            let renewed = step(&rotating, due, success(id, end + span, end + span))
                .unwrap()
                .0;
            assert_eq!(
                renewed,
                S::Active {
                    lease_id: next,
                    renew_at_ms: end + span,
                    expires_at_ms: end + span
                }
            );
            reach.mark("renewed");
            assert_eq!(
                step(&renewed, end + span, A::CheckDeadline),
                Ok((S::Expired, vec![]))
            );
            reach.mark("equal_window");
            assert_eq!(
                step(&renewed, end, A::BeginRenewal { lease_id: id }),
                Err(stale.clone())
            );
            reach.mark("stale_lease");
            let locked = step(&renewed, end, A::Revoke).unwrap().0;
            assert!(locked.is_terminal());
            reach.mark(locked.state_tag());
            for action in actions(id, next, end, due) {
                assert_eq!(step(&locked, end, action), Err(stale.clone()));
            }
            reach.mark("terminal");
        },
    );
}
