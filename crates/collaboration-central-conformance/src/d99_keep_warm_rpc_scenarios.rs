#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Dual-host Central D99 keep-warm RPC conformance scenarios (initiative/D99).
//!
//! Both Tokio and Cloudflare Workerd run these exact journeys over the real
//! authenticated machine link to verify precedence, clear reversion, keyset
//! pagination, validation refusals, and cross-organization scope isolation.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, heartbeat},
    session_link_scenarios::{answer, call, register_session},
};
use central_link_protocol::{
    LinkCallRefusal, TypedCallResult,
    keep_warm_rpc::{
        EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmCommandRpc, KeepWarmOperation,
        KeepWarmOverrideKeyWire, KeepWarmPolicyWire, KeepWarmRefusalCode, KeepWarmResult,
        KeepWarmScopeWire, KeepWarmSourceWire, KeepWarmSubjectWire, OrganizationId, WorkspaceId,
    },
};
use reqwest_websocket::{CloseCode, WebSocket};

const SESSION_AGENT: &str = "d99-keep-warm-session";
const WORKSPACE_ID: &str = "019f0000-0000-7000-8000-00000000d991";
const FOREIGN_ORG: &str = "019f0000-0000-7000-8000-00000000d99f";

async fn send_keep_warm(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    operation: KeepWarmOperation,
) -> Result<KeepWarmResult> {
    let reply = call::<KeepWarmCommandRpc>(socket, organization, operation).await?;
    Ok(answer::<KeepWarmCommandRpc>(reply, organization)?.result)
}

async fn expect_answer(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    operation: KeepWarmOperation,
) -> Result<KeepWarmAnswer> {
    match send_keep_warm(socket, organization, operation).await? {
        KeepWarmResult::Answered { answer } => Ok(answer),
        KeepWarmResult::Refused { code, message } => {
            Err(format!("unexpected keep-warm refusal {code:?}: {message}").into())
        }
    }
}

async fn resolve_effective(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    subject: KeepWarmSubjectWire,
) -> Result<EffectiveKeepWarmView> {
    match expect_answer(
        socket,
        organization,
        KeepWarmOperation::ResolveEffective { subject },
    )
    .await?
    {
        KeepWarmAnswer::Effective { effective } => Ok(effective),
        other => Err(format!("expected Effective answer, got {other:?}").into()),
    }
}

/// Proves D99 precedence (`session > machine > workspace > org > compiled default`),
/// clear reversion across every scope, idempotent repeat clears, and per-harness isolation.
pub async fn keep_warm_precedence_and_clear_reversion(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    let (central_session_id, _secret) =
        register_session(&mut socket, &target.organization_id, SESSION_AGENT).await?;
    let workspace_id: WorkspaceId = WORKSPACE_ID.parse()?;

    let subject_for = |harness: HarnessKind| KeepWarmSubjectWire {
        organization: target.organization_id.clone(),
        workspace: workspace_id.clone(),
        machine: target.machine_id.clone(),
        session: central_session_id.clone(),
        harness,
    };

    // 1. Compiled provider defaults with zero overrides stored.
    let claude_default = resolve_effective(
        &mut socket,
        &target.organization_id,
        subject_for(HarnessKind::Claude),
    )
    .await?;
    assert_eq!(
        claude_default,
        EffectiveKeepWarmView {
            policy: KeepWarmPolicyWire::Enabled {
                every_minutes: 55,
                for_hours: 8,
            },
            source: KeepWarmSourceWire::CompiledDefault {},
        }
    );
    let cursor_default = resolve_effective(
        &mut socket,
        &target.organization_id,
        subject_for(HarnessKind::Cursor),
    )
    .await?;
    assert_eq!(
        cursor_default,
        EffectiveKeepWarmView {
            policy: KeepWarmPolicyWire::Disabled {},
            source: KeepWarmSourceWire::CompiledDefault {},
        }
    );
    let codex_default = resolve_effective(
        &mut socket,
        &target.organization_id,
        subject_for(HarnessKind::Codex),
    )
    .await?;
    assert_eq!(
        codex_default,
        EffectiveKeepWarmView {
            policy: KeepWarmPolicyWire::Disabled {},
            source: KeepWarmSourceWire::CompiledDefault {},
        }
    );

    // 2. Stack overrides from broadest to narrowest: org -> workspace -> machine -> session.
    let org_scope = KeepWarmScopeWire::Org {
        id: target.organization_id.clone(),
    };
    let workspace_scope = KeepWarmScopeWire::Workspace {
        id: workspace_id.clone(),
    };
    let machine_scope = KeepWarmScopeWire::Machine {
        id: target.machine_id.clone(),
    };
    let session_scope = KeepWarmScopeWire::Session {
        id: central_session_id.clone(),
    };

    let org_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 40,
        for_hours: 6,
    };
    let workspace_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 30,
        for_hours: 4,
    };
    let machine_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 20,
        for_hours: 3,
    };
    let session_policy = KeepWarmPolicyWire::Disabled {};
    let cursor_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 15,
        for_hours: 2,
    };

    for (scope, harness, policy) in [
        (org_scope.clone(), HarnessKind::Claude, org_policy),
        (
            workspace_scope.clone(),
            HarnessKind::Claude,
            workspace_policy,
        ),
        (machine_scope.clone(), HarnessKind::Claude, machine_policy),
        (session_scope.clone(), HarnessKind::Claude, session_policy),
        (session_scope.clone(), HarnessKind::Cursor, cursor_policy),
    ] {
        let KeepWarmAnswer::Set { override_row } = expect_answer(
            &mut socket,
            &target.organization_id,
            KeepWarmOperation::Set {
                scope: scope.clone(),
                harness: harness.clone(),
                policy,
            },
        )
        .await?
        else {
            return Err("expected Set answer".into());
        };
        assert_eq!(override_row.scope, scope);
        assert_eq!(override_row.harness, harness);
        assert_eq!(override_row.policy, policy);

        let effective =
            resolve_effective(&mut socket, &target.organization_id, subject_for(harness)).await?;
        assert_eq!(effective.policy, policy);
        assert_eq!(
            effective.source,
            KeepWarmSourceWire::Override {
                scope,
                override_id: override_row.override_id,
            }
        );
    }

    // 3. Clear from narrowest back to broadest, verifying exact reversion at every layer.
    let KeepWarmAnswer::Cleared { cleared } = expect_answer(
        &mut socket,
        &target.organization_id,
        KeepWarmOperation::Clear {
            scope: session_scope.clone(),
            harness: HarnessKind::Claude,
        },
    )
    .await?
    else {
        return Err("expected Cleared answer".into());
    };
    assert!(cleared);
    // Repeat clear is idempotent.
    let KeepWarmAnswer::Cleared { cleared: again } = expect_answer(
        &mut socket,
        &target.organization_id,
        KeepWarmOperation::Clear {
            scope: session_scope,
            harness: HarnessKind::Claude,
        },
    )
    .await?
    else {
        return Err("expected second Cleared answer".into());
    };
    assert!(!again);

    let after_session_clear = resolve_effective(
        &mut socket,
        &target.organization_id,
        subject_for(HarnessKind::Claude),
    )
    .await?;
    assert_eq!(after_session_clear.policy, machine_policy);
    assert!(matches!(
        after_session_clear.source,
        KeepWarmSourceWire::Override {
            scope: KeepWarmScopeWire::Machine { .. },
            ..
        }
    ));

    // Cursor override stays intact when Claude is cleared.
    let cursor_still_enabled = resolve_effective(
        &mut socket,
        &target.organization_id,
        subject_for(HarnessKind::Cursor),
    )
    .await?;
    assert_eq!(cursor_still_enabled.policy, cursor_policy);

    for (scope, expected_policy) in [
        (machine_scope, workspace_policy),
        (workspace_scope, org_policy),
        (
            org_scope,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 55,
                for_hours: 8,
            },
        ),
    ] {
        let KeepWarmAnswer::Cleared { cleared } = expect_answer(
            &mut socket,
            &target.organization_id,
            KeepWarmOperation::Clear {
                scope,
                harness: HarnessKind::Claude,
            },
        )
        .await?
        else {
            return Err("expected Cleared answer".into());
        };
        assert!(cleared);
        let effective = resolve_effective(
            &mut socket,
            &target.organization_id,
            subject_for(HarnessKind::Claude),
        )
        .await?;
        assert_eq!(effective.policy, expected_policy);
    }

    let final_claude = resolve_effective(
        &mut socket,
        &target.organization_id,
        subject_for(HarnessKind::Claude),
    )
    .await?;
    assert_eq!(final_claude.source, KeepWarmSourceWire::CompiledDefault {});

    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Proves deterministic keyset pagination on `List` and invalid-cadence refusal.
pub async fn keep_warm_list_pagination_and_validation(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    let (central_session_id, _secret) =
        register_session(&mut socket, &target.organization_id, SESSION_AGENT).await?;

    let rows = [
        (
            KeepWarmScopeWire::Org {
                id: target.organization_id.clone(),
            },
            HarnessKind::Claude,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 45,
                for_hours: 6,
            },
        ),
        (
            KeepWarmScopeWire::Machine {
                id: target.machine_id.clone(),
            },
            HarnessKind::Cursor,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 20,
                for_hours: 2,
            },
        ),
        (
            KeepWarmScopeWire::Session {
                id: central_session_id,
            },
            HarnessKind::Codex,
            KeepWarmPolicyWire::Disabled {},
        ),
    ];
    for (scope, harness, policy) in rows {
        let _ = expect_answer(
            &mut socket,
            &target.organization_id,
            KeepWarmOperation::Set {
                scope,
                harness,
                policy,
            },
        )
        .await?;
    }

    // Page 1 (limit = 2) -> 2 overrides + cursor.
    let KeepWarmAnswer::Listed {
        overrides: page1,
        next: Some(cursor),
    } = expect_answer(
        &mut socket,
        &target.organization_id,
        KeepWarmOperation::List {
            after: None,
            limit: Some(2),
        },
    )
    .await?
    else {
        return Err("expected 2-item first page with next cursor".into());
    };
    assert_eq!(page1.len(), 2);
    assert_eq!(
        cursor,
        KeepWarmOverrideKeyWire {
            scope: page1[1].scope.clone(),
            harness: page1[1].harness.clone(),
        }
    );

    // Page 2 (after = cursor, limit = 2) -> 1 override + next = None.
    let KeepWarmAnswer::Listed {
        overrides: page2,
        next: None,
    } = expect_answer(
        &mut socket,
        &target.organization_id,
        KeepWarmOperation::List {
            after: Some(cursor),
            limit: Some(2),
        },
    )
    .await?
    else {
        return Err("expected final 1-item page with no next cursor".into());
    };
    assert_eq!(page2.len(), 1);

    // Out-of-range cadence is refused cleanly without closing the link.
    for invalid_policy in [
        KeepWarmPolicyWire::Enabled {
            every_minutes: 0,
            for_hours: 4,
        },
        KeepWarmPolicyWire::Enabled {
            every_minutes: 1_441,
            for_hours: 4,
        },
        KeepWarmPolicyWire::Enabled {
            every_minutes: 30,
            for_hours: 0,
        },
        KeepWarmPolicyWire::Enabled {
            every_minutes: 30,
            for_hours: 169,
        },
    ] {
        let refused = send_keep_warm(
            &mut socket,
            &target.organization_id,
            KeepWarmOperation::Set {
                scope: KeepWarmScopeWire::Org {
                    id: target.organization_id.clone(),
                },
                harness: HarnessKind::Claude,
                policy: invalid_policy,
            },
        )
        .await?;
        assert!(
            matches!(
                refused,
                KeepWarmResult::Refused {
                    code: KeepWarmRefusalCode::InvalidCadence,
                    ..
                }
            ),
            "expected InvalidCadence refusal for {invalid_policy:?}, got {refused:?}"
        );
    }

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Proves both link-target isolation (`WrongTarget`) and payload org isolation (`WrongOrganization`).
pub async fn keep_warm_cross_organization_scope_is_refused(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let foreign_org = OrganizationId::try_from(FOREIGN_ORG.to_owned())?;
    let mut socket = fixture.connect_without_capabilities().await?;
    let (central_session_id, _secret) =
        register_session(&mut socket, &target.organization_id, SESSION_AGENT).await?;

    // 1. Targeting a foreign organization on the link envelope is refused as WrongTarget.
    let wrong_target = call::<KeepWarmCommandRpc>(
        &mut socket,
        &foreign_org,
        KeepWarmOperation::List {
            after: None,
            limit: Some(10),
        },
    )
    .await?;
    assert_eq!(
        wrong_target,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::WrongTarget,
        }
    );

    // 2. Setting an override for a foreign org scope is refused with WrongOrganization.
    let wrong_scope = send_keep_warm(
        &mut socket,
        &target.organization_id,
        KeepWarmOperation::Set {
            scope: KeepWarmScopeWire::Org {
                id: foreign_org.clone(),
            },
            harness: HarnessKind::Claude,
            policy: KeepWarmPolicyWire::Disabled {},
        },
    )
    .await?;
    assert!(
        matches!(
            wrong_scope,
            KeepWarmResult::Refused {
                code: KeepWarmRefusalCode::WrongOrganization,
                ..
            }
        ),
        "expected WrongOrganization refusal for foreign org scope, got {wrong_scope:?}"
    );

    // 3. Resolving effective policy for a foreign org subject is refused with WrongOrganization.
    let wrong_subject = send_keep_warm(
        &mut socket,
        &target.organization_id,
        KeepWarmOperation::ResolveEffective {
            subject: KeepWarmSubjectWire {
                organization: foreign_org,
                workspace: WORKSPACE_ID.parse()?,
                machine: target.machine_id,
                session: central_session_id,
                harness: HarnessKind::Claude,
            },
        },
    )
    .await?;
    assert!(
        matches!(
            wrong_subject,
            KeepWarmResult::Refused {
                code: KeepWarmRefusalCode::WrongOrganization,
                ..
            }
        ),
        "expected WrongOrganization refusal for foreign org subject, got {wrong_subject:?}"
    );

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
