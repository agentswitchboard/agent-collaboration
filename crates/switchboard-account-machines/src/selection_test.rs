use super::*;
use crate::test_support::campaign;
use FailoverPolicyMode as Mode;
use hegel::generators as gs;
use switchboard_account_contracts::{BucketQuotaHealth, RateLimitReachedType};

fn policy(failover_mode: Mode) -> ProviderPolicyDescriptor {
    ProviderPolicyDescriptor {
        failover_mode,
        supports_quota_telemetry: true,
        supports_device_code_onboarding: false,
        supports_extension_projection: false,
    }
}

fn person(seed: u32) -> PersonId {
    let id = uuid::Builder::from_unix_timestamp_millis(u64::from(seed), &[0xab; 10]).into_uuid();
    id.to_string().parse().unwrap()
}

fn candidate(owner: &PersonId, index: u8, used: u8) -> SelectionCandidate {
    SelectionCandidate {
        profile_id: AccountProfileId::new_v7(u64::from(index), [index; 10]),
        credential: CredentialClass::Personal {
            owner_person_id: owner.clone(),
        },
        admin_status: ProfileAdminStatus::Enabled,
        principal: PrincipalHealth::Authenticated,
        runtime_alive: true,
        cooldown_until_ms: None,
        quota: Some(ProfileQuotaHealth {
            primary: Some(QuotaWindow::new(used, None, None).unwrap()),
            ..Default::default()
        }),
    }
}

fn request(case: &hegel::TestCase) -> (PersonId, String) {
    let requester = person(case.draw(gs::integers::<u32>()));
    let limit = format!("model-{}", case.draw(gs::integers::<u16>()));
    (requester, limit)
}

#[test]
fn only_enabled_and_draining_profiles_of_this_person_count_for_rotation() {
    campaign(
        &[
            "retired",
            "disabled",
            "draining",
            "other_person",
            "unknown_usage",
        ],
        |case, reach| {
            let seed = case.draw(gs::integers::<u32>());
            let requester = person(seed);
            let used = case.draw(gs::integers::<u8>().max_value(99));
            let enabled = candidate(&requester, 2, used);
            let id = enabled.profile_id;
            let mut other = candidate(&requester, 1, 0);
            let reverse = case.draw(gs::booleans());
            let select = |mode, alternative: &SelectionCandidate| {
                let mut pool = [enabled.clone(), alternative.clone()];
                if reverse {
                    pool.reverse();
                }
                select_for_new_session(&policy(mode), &pool, requester.clone(), 0, None)
            };
            other.quota = None;
            assert_eq!(select(Mode::MultiAccountFailover, &other), Ok(id));
            reach.mark("unknown_usage");
            for (status, label) in [
                (ProfileAdminStatus::Disabled, "disabled"),
                (ProfileAdminStatus::Retired, "retired"),
            ] {
                other.admin_status = status;
                assert_eq!(
                    select(Mode::SingleAccountOnly, &other),
                    Ok(id),
                    "{status:?}"
                );
                reach.mark(label);
            }
            other.admin_status = ProfileAdminStatus::Draining;
            assert_eq!(
                select(Mode::SingleAccountOnly, &other),
                Err(SelectionError::NoHealthyProfile {
                    per_profile_reasons: BTreeMap::from([
                        (id, Reason::SingleAccountRotationForbidden),
                        (other.profile_id, Reason::Draining)
                    ])
                })
            );
            reach.mark("draining");
            other.credential = CredentialClass::Personal {
                owner_person_id: person(!seed),
            };
            assert_eq!(select(Mode::SingleAccountOnly, &other), Ok(id));
            reach.mark("other_person");
        },
    );
}

#[test]
fn selection_is_stable_and_never_rotates_a_personal_pin() {
    campaign(
        &[
            "single",
            "multi",
            "tie",
            "lowest",
            "pin",
            "commercial",
            "rotation",
            "unhealthy_alternative",
            "failover",
            "pin_refused",
            "single_personal",
        ],
        |case, reach| {
            let (requester, limit) = request(case);
            let select = |mode, candidates: &[SelectionCandidate], at| {
                select_for_new_session(
                    &policy(mode),
                    candidates,
                    requester.clone(),
                    at,
                    Some(&limit),
                )
            };
            let first = case.draw(gs::integers::<u8>().max_value(99));
            let second = if case.draw(gs::booleans()) {
                first
            } else {
                case.draw(gs::integers::<u8>().max_value(99))
            };
            let mut pool = [
                candidate(&requester, 1, first),
                candidate(&requester, 2, second),
            ];
            let expected = if first <= second {
                pool[0].profile_id
            } else {
                pool[1].profile_id
            };
            let pinned = pool[1].profile_id;
            assert_eq!(
                select(Mode::SingleAccountOnly, &pool[..1], 0),
                Ok(pool[0].profile_id)
            );
            reach.mark("single_personal");
            for _ in 0..2 {
                pool.reverse();
                assert_eq!(select(Mode::MultiAccountFailover, &pool, 0), Ok(expected));
                reach.mark("multi");
                reach.mark(if first == second { "tie" } else { "lowest" });
                let expected_reasons = pool
                    .iter()
                    .map(|c| (c.profile_id, Reason::SingleAccountRotationForbidden))
                    .collect();
                assert_eq!(
                    select(Mode::SingleAccountOnly, &pool, 0),
                    Err(SelectionError::NoHealthyProfile {
                        per_profile_reasons: expected_reasons
                    })
                );
                reach.mark("single");
                reach.mark("rotation");
            }
            pool[0].runtime_alive = false;
            assert_eq!(select(Mode::MultiAccountFailover, &pool, 0), Ok(pinned));
            reach.mark("failover");
            assert_eq!(
                acquire_pinned_profile(&pool[0], requester.clone()),
                Err(PinnedProfileError {
                    profile_id: pool[0].profile_id,
                    reason: Reason::RuntimeUnhealthy,
                })
            );
            reach.mark("pin_refused");
            assert_eq!(
                select(Mode::SingleAccountOnly, &pool, 0),
                Err(SelectionError::NoHealthyProfile {
                    per_profile_reasons: BTreeMap::from([
                        (pool[0].profile_id, Reason::RuntimeUnhealthy),
                        (pinned, Reason::SingleAccountRotationForbidden)
                    ])
                })
            );
            reach.mark("unhealthy_alternative");
            assert_eq!(
                acquire_pinned_profile(&pool[1], requester.clone()),
                Ok(pinned)
            );
            reach.mark("pin");
            let mut commercial = candidate(&requester, 3, second);
            commercial.credential = CredentialClass::OrgCommercial {
                organization_id: "org".into(),
                workspace_id: String::from(commercial.profile_id).parse().unwrap(),
            };
            let id = commercial.profile_id;
            let [a, b] = pool;
            assert_eq!(
                select(Mode::SingleAccountOnly, &[a, b, commercial], 0),
                Ok(id)
            );
            reach.mark("commercial");
        },
    );
}

#[test]
fn all_candidates_receive_reasons_and_pins_enforce_their_own_fences() {
    campaign(
        &[
            "disabled",
            "retired",
            "draining",
            "signed_out",
            "reauth",
            "mismatch",
            "unavailable",
            "runtime",
            "cross_person",
            "ordinary",
            "spend",
            "rate",
            "window",
            "bucket",
            "cooldown",
            "boundary",
            "draining_pin",
            "wrong_bucket",
        ],
        |case, reach| {
            let (requester, limit) = request(case);
            let select = |mode, candidates: &[SelectionCandidate], at| {
                select_for_new_session(
                    &policy(mode),
                    candidates,
                    requester.clone(),
                    at,
                    Some(&limit),
                )
            };
            let now = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
            let mut pool = Vec::new();
            let mut expected = BTreeMap::new();
            let mut labels = Vec::new();
            for index in 0..15 {
                let mut c = candidate(
                    &requester,
                    index,
                    case.draw(gs::integers::<u8>().max_value(99)),
                );
                let quota = c.quota.as_mut().unwrap();
                let (reason, label, blocks_pin) = match index {
                    0 => {
                        c.admin_status = ProfileAdminStatus::Disabled;
                        (Reason::Disabled, "disabled", true)
                    }
                    1 => {
                        c.admin_status = ProfileAdminStatus::Retired;
                        (Reason::Retired, "retired", true)
                    }
                    2 => {
                        c.admin_status = ProfileAdminStatus::Draining;
                        (Reason::Draining, "draining", false)
                    }
                    3 => {
                        c.principal = PrincipalHealth::SignedOut;
                        (Reason::SignedOut, "signed_out", true)
                    }
                    4 => {
                        c.principal = PrincipalHealth::ReauthRequired;
                        (Reason::ReauthRequired, "reauth", true)
                    }
                    5 => {
                        c.principal = PrincipalHealth::PrincipalMismatch;
                        (Reason::PrincipalMismatch, "mismatch", true)
                    }
                    6 => {
                        c.runtime_alive = false;
                        (Reason::RuntimeUnhealthy, "runtime", true)
                    }
                    7 => {
                        c.credential = CredentialClass::Personal {
                            owner_person_id: if requester == person(0) {
                                person(1)
                            } else {
                                person(0)
                            },
                        };
                        (Reason::PersonalCrossPersonForbidden, "cross_person", true)
                    }
                    8 => {
                        quota.ordinary_usage_allowed = Some(false);
                        (Reason::OrdinaryUsageDisallowed, "ordinary", false)
                    }
                    9 => {
                        quota.spend_control_reached = Some(true);
                        (Reason::SpendControlReached, "spend", false)
                    }
                    10 => {
                        quota.rate_limit_reached_type = Some(RateLimitReachedType::ModelBucket);
                        (Reason::RateLimitReached, "rate", false)
                    }
                    11 => {
                        let window = Some(QuotaWindow::new(100, None, None).unwrap());
                        if case.draw(gs::booleans()) {
                            quota.primary = window;
                        } else {
                            quota.secondary = window;
                        }
                        (Reason::RateLimitReached, "window", false)
                    }
                    12 => {
                        quota.buckets.insert(
                            limit.clone(),
                            BucketQuotaHealth::new(limit.clone(), None, Some(0), None).unwrap(),
                        );
                        assert_eq!(
                            select_for_new_session(
                                &policy(Mode::MultiAccountFailover),
                                std::slice::from_ref(&c),
                                requester.clone(),
                                now,
                                Some(&format!("{limit}-other"))
                            ),
                            Ok(c.profile_id)
                        );
                        reach.mark("wrong_bucket");
                        (Reason::BucketExhausted, "bucket", false)
                    }
                    13 => {
                        c.principal = PrincipalHealth::Unavailable;
                        (Reason::AuthUnavailable, "unavailable", true)
                    }
                    _ => {
                        c.cooldown_until_ms = Some(now + 1);
                        assert_eq!(
                            select(
                                Mode::MultiAccountFailover,
                                std::slice::from_ref(&c),
                                now + 1
                            ),
                            Ok(c.profile_id)
                        );
                        reach.mark("boundary");
                        (Reason::CooldownActive, "cooldown", false)
                    }
                };
                let pin = acquire_pinned_profile(&c, requester.clone());
                if blocks_pin {
                    assert_eq!(
                        pin,
                        Err(PinnedProfileError {
                            profile_id: c.profile_id,
                            reason
                        })
                    );
                } else {
                    assert_eq!(pin, Ok(c.profile_id));
                    if reason == Reason::Draining {
                        reach.mark("draining_pin");
                    }
                }
                expected.insert(c.profile_id, reason);
                labels.push(label);
                pool.push(c);
            }
            pool.rotate_left(case.draw(gs::integers::<usize>().max_value(14)));
            assert_eq!(
                select(Mode::MultiAccountFailover, &pool, now),
                Err(SelectionError::NoHealthyProfile {
                    per_profile_reasons: expected
                })
            );
            for label in labels {
                reach.mark(label);
            }
        },
    );
}
