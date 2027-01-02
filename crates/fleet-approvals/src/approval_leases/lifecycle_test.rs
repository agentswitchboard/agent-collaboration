use super::*;
use approval_request_protocol::{
    ApprovalLeaseDurationPreset, ApprovalLeaseTarget, ApprovalOffer, Description, Label,
    OfferedOption, OfferedOptions, OptionEffect, OptionLifetime, ProviderHolder, QuestionField,
    QuestionFieldId, QuestionFields, QuestionOffer, RetainedOptionStorage, Title, ToolInput,
    ToolKind, ToolRequestOffer, ToolRequestOfferFields,
};
use hegel::generators as gs;

fn time(ms: i64) -> CentralTime {
    CentralTime::from_timestamp_millis(ms).unwrap()
}

fn pending() -> StoredLease {
    let workspace_id: WorkspaceId = "019ac19f-aa00-7000-8000-000000000001".parse().unwrap();
    StoredLease {
        issuer: LeaseStanding {
            organization: FloorRevision::try_from(1).unwrap(),
            person: FloorRevision::try_from(2).unwrap(),
            membership: MembershipGeneration::FIRST,
            workspace_auth_epoch: std::num::NonZeroU64::MIN,
        },
        view: ApprovalLeaseView {
            approval_grant_lease_id: "019ac19f-aa00-7000-8000-000000000002".parse().unwrap(),
            issuer_person_id: "019ac19f-aa00-7000-8000-000000000003".parse().unwrap(),
            target: ApprovalLeaseTarget::WorkspaceRoot {
                workspace_id: workspace_id.clone(),
            },
            workspace_id,
            duration_preset: ApprovalLeaseDurationPreset::OneHour,
            granted_at: time(0),
            hard_expires_at: time(3_600_000),
            state: State::PendingActivation,
            ended_at: None,
            ended_reason: None,
            armed_run_count: 0,
        },
    }
}

#[hegel::test(test_cases = 400)]
fn standing_history_cannot_reactivate_an_ended_grant(case: hegel::TestCase) {
    let mut lease = pending();
    let mut now = 0;
    let mut standing = Some(lease.issuer);
    let mut expected = State::PendingActivation;
    let mut ended = None;
    for _ in 0..32 {
        let action = case.draw(gs::integers::<u8>().max_value(9));
        match action {
            0 => now += case.draw(gs::integers::<i64>().min_value(1).max_value(3_600_000)),
            1 => standing = None,
            2 => {
                standing = Some(LeaseStanding {
                    membership: MembershipGeneration::from_stored(2).unwrap(),
                    ..lease.issuer
                })
            }
            3 => {
                standing = Some(LeaseStanding {
                    organization: FloorRevision::try_from(2).unwrap(),
                    ..lease.issuer
                })
            }
            4 => {
                standing = Some(LeaseStanding {
                    person: FloorRevision::try_from(3).unwrap(),
                    ..lease.issuer
                })
            }
            _ => {}
        }
        if ended.is_none() {
            if now >= 3_600_000 {
                expected = State::Expired;
            } else if (1..=4).contains(&action) || action == 5 {
                expected = State::Revoked;
            } else if action == 6 {
                expected = State::TargetEnded;
            } else if action == 7 {
                expected = State::Expired;
            } else if action == 8 {
                expected = State::Active;
            }
            if matches!(
                expected,
                State::Expired | State::Revoked | State::TargetEnded
            ) {
                ended = Some(time(now));
            }
        }
        if let Some(reason) = lease.invalidation(time(now), standing) {
            assert!(lease.end(reason, time(now)));
        }
        match action {
            5 => {
                lease.end(Reason::RevokedByPerson, time(now));
            }
            6 => {
                lease.end(Reason::TargetSessionEnded, time(now));
            }
            7 => {
                lease.end(Reason::RouterExpired, time(now));
            }
            8 => assert_eq!(lease.arm(time(now)), ended.is_none()),
            _ => {}
        }
        assert_eq!(lease.view.state, expected);
        assert_eq!(lease.view.ended_at, ended);
        assert_eq!(lease.view.hard_expires_at, time(3_600_000));
    }
}

#[hegel::test(test_cases = 300)]
fn only_one_verified_single_use_allow_can_bind_a_lease_ending(case: hegel::TestCase) {
    let request_id = "019ac19f-aa00-7000-8000-000000000004".parse().unwrap();
    let holder = ProviderHolder {
        session_id: "019ac19f-aa00-7000-8000-000000000005".parse().unwrap(),
        router_run: "019ac19f-aa00-7000-8000-000000000006".parse().unwrap(),
    };
    let mut expected = Vec::new();
    let mut options = Vec::new();
    for ordinal in 1..=case.draw(gs::integers::<u8>().min_value(1).max_value(6)) {
        let code = case.draw(gs::integers::<u8>().max_value(3));
        let id = OfferedOptionId::new(ordinal).unwrap();
        if code == 0 {
            expected.push(id.clone());
        }
        let (effect, lasts) = match code {
            0 => (OptionEffect::Allow, OptionLifetime::ThisRequest {}),
            1 => (OptionEffect::Decline, OptionLifetime::ThisRequest {}),
            2 => (
                OptionEffect::Allow,
                OptionLifetime::KeptUntilChanged {
                    kept: RetainedOptionStorage::AgentRulesFile,
                },
            ),
            _ => (OptionEffect::Allow, OptionLifetime::NotVerified {}),
        };
        options.push(OfferedOption {
            id,
            label: Label::new(format!("Allow once {ordinal}")).unwrap(),
            effect,
            lasts,
        });
    }
    let options = OfferedOptions::new(options).unwrap();
    let raise = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => Raise::ProviderApproval {
            request_id,
            holder,
            offer: ApprovalOffer::new(Title::new("One").unwrap(), None, None, options).unwrap(),
        },
        1 => Raise::ToolRequest {
            request_id,
            holder,
            offer: ToolRequestOffer::new(ToolRequestOfferFields {
                title: "Tool".into(),
                tool: None,
                kind: ToolKind::Execute,
                input: ToolInput::NotReported {},
                changes: vec![],
                texts: vec![],
                locations: vec![],
                attachments: vec![],
                options,
            })
            .unwrap(),
        },
        _ => {
            expected.clear();
            Raise::ProviderQuestion {
                request_id,
                holder,
                offer: QuestionOffer::new(
                    Description::new("Question").unwrap(),
                    QuestionFields::new(vec![QuestionField::Text {
                        field_id: QuestionFieldId::new(1).unwrap(),
                        label: Label::new("Answer").unwrap(),
                        description: None,
                        required: true,
                    }])
                    .unwrap(),
                )
                .unwrap(),
            }
        }
    };
    let selected = match expected.as_slice() {
        [id] => Some(id.clone()),
        _ => None,
    };
    assert_eq!(select_unique_allow_once_option(&raise), selected);
}
