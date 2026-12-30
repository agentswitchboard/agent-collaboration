use super::*;

#[tokio::test]
async fn registration_repeats_only_exact_key_and_pins_new_enrollment() {
    use RegisterMachineHandoffKeyReply as Reply;
    let f = Fixture::ready().await;
    assert_eq!(f.register(key(7)).await, Reply::Accepted {});
    assert_eq!(
        f.register(key(8)).await,
        Reply::Refused {
            reason: RegisterMachineHandoffKeyRefusal::HandoffKeyAlreadyRegistered {}
        }
    );
    let mut wrong = key(7);
    wrong.kid = key(8).kid;
    assert_eq!(
        f.register(wrong).await,
        Reply::Refused {
            reason: RegisterMachineHandoffKeyRefusal::InvalidHandoffKey {}
        }
    );
    for n in [1951, 1953] {
        let mut malformed = serde_json::to_value(key(7)).unwrap();
        malformed["mlDsa65PublicKeyB64"] = json!(STANDARD.encode(vec![7; n]));
        assert!(serde_json::from_value::<MachineHandoffPublicKeyWire>(malformed).is_err());
    }
    let mut db = f.db("central").await;
    sqlx::query("UPDATE login_machine_approvals SET approval_id=?,base_generation=1")
        .bind(id(99))
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("UPDATE login_machines SET enrollment_generation=2")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(matches!(
        f.rt.fixture_harness_machine(
            &target(),
            RegisterMachineHandoffKeyRpc::request(Envelope {
                target: target(),
                body: RegisterMachineHandoffKey {
                    operation_id: parse(json!(id(88))),
                    key: key(7)
                }
            })
        )
        .await
        .unwrap(),
        TypedCallResult::Refused { .. }
    ));
    let mut new = target();
    new.enrollment_id = parse(json!(id(99)));
    *f.mac.live.lock().unwrap() = Some(new.clone());
    let mut replacement = key(8);
    replacement.enrollment_id = new.enrollment_id;
    assert_eq!(f.register(replacement).await, Reply::Accepted {});
    assert_eq!(
        f.scalar("SELECT count(*) FROM machine_handoff_keys").await,
        2
    );
    f.close().await;
}
#[tokio::test]
async fn policy_floor_boundaries_and_capability_preflight() {
    let f = Fixture::ready().await;
    for floor in [0, 10_000] {
        assert!(matches!(
            f.person::<SetMachineProfilePolicyRpc>(
                &account(
                    5,
                    "passkey",
                    fleet_contracts::PERSON_SECOND_FACTOR_WINDOW_SECONDS
                ),
                policy(floor)
            )
            .await,
            SetMachineProfilePolicyReply::Applied { .. }
        ));
    }
    let mut cursor = policy(1);
    cursor.harness = HarnessAccountKindWire::Cursor;
    for (request, reason) in [
        (
            policy(10001),
            SetMachineProfilePolicyRefusal::InvalidWeeklyQuotaFloor {},
        ),
        (
            cursor,
            SetMachineProfilePolicyRefusal::CursorFloorUnsupported {},
        ),
    ] {
        assert_eq!(
            f.person::<SetMachineProfilePolicyRpc>(&owner(), request)
                .await,
            SetMachineProfilePolicyReply::Refused { reason }
        );
    }
    for mode in [Mode::Offline, Mode::Unsupported] {
        *f.mac.mode.lock().unwrap() = mode;
        let reason = if matches!(mode, Mode::Offline) {
            SetMachineProfilePolicyRefusal::MachineOffline {}
        } else {
            SetMachineProfilePolicyRefusal::MachineCapabilityUnsupported {}
        };
        assert_eq!(
            f.person::<SetMachineProfilePolicyRpc>(&owner(), policy(100))
                .await,
            SetMachineProfilePolicyReply::Refused { reason }
        );
        assert!(matches!(
            f.onboard(begin()).await,
            MachineOnboardingReply::Refused {
                reason: MachineOnboardingRefusal::MachineOffline {}
                    | MachineOnboardingRefusal::MachineCapabilityUnsupported {}
            }
        ));
    }
    assert_eq!(f.mac.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        f.scalar("SELECT count(*) FROM machine_onboarding_ceremonies")
            .await,
        0
    );
    f.close().await;
}
#[tokio::test]
async fn invalid_skills_never_replace_the_bundle() {
    use WorkspaceExtensionsReply::{Bundle, Refused};
    let f = Fixture::new().await;
    let mut request = upsert(None);
    let WorkspaceExtensionsOp::UpsertBundle { skills, .. } = &mut request else {
        panic!()
    };
    let files = &mut skills[0].relative_files;
    for path in ["Docs/a.md", "docs/b.md"] {
        files.push(WorkspaceSkillFileWire {
            path: path.into(),
            content: "help".into(),
        });
    }
    let invalid = Refused {
        reason: WorkspaceExtensionsRefusal::InvalidSkillBundle {},
    };
    assert_eq!(f.extensions(request).await, invalid);

    // Canonical counts and lengths, plus "demo" and "SKILL.md", take 32 bytes.
    let mut exact = upsert(None);
    let WorkspaceExtensionsOp::UpsertBundle { skills, .. } = &mut exact else {
        panic!()
    };
    skills[0].relative_files[0].content = "x".repeat(512 * 1024 - 32);
    let mut oversized = exact.clone();
    let WorkspaceExtensionsOp::UpsertBundle { skills, .. } = &mut oversized else {
        panic!()
    };
    skills[0].relative_files[0].content.push('x');
    assert_eq!(f.extensions(oversized).await, invalid);
    let Bundle { bundle } = f.extensions(exact).await else {
        panic!("exact limit refused")
    };
    assert_eq!(bundle.bundle_revision, 1);
    assert_eq!(
        f.extensions(WorkspaceExtensionsOp::ReadBundle {
            workspace_id: bundle.workspace_id.clone()
        })
        .await,
        Bundle { bundle }
    );
    f.close().await;
}

#[tokio::test]
async fn bundle_revision_projection_and_corrupt_state() {
    use WorkspaceExtensionsReply::*;
    let f = Fixture::new().await;
    let Bundle { bundle } = f.extensions(upsert(None)).await else {
        panic!("manager denied")
    };
    assert_eq!(bundle.bundle_revision, 1);
    assert_eq!(
        f.extensions(upsert(None)).await,
        Refused {
            reason: WorkspaceExtensionsRefusal::RevisionConflict {}
        }
    );
    *f.mac.mode.lock().unwrap() = Mode::Unsupported;
    assert_eq!(
        f.extensions(sync_request()).await,
        Refused {
            reason: WorkspaceExtensionsRefusal::MachineCapabilityUnsupported {}
        }
    );
    *f.mac.mode.lock().unwrap() = Mode::Online;
    let list = || {
        parse(
            json!({"operation":"listProjections","workspaceId":id(6),"after":null,"machineId":null,"limit":1}),
        )
    };
    assert_eq!(
        f.extensions(list()).await,
        Projections {
            projections: vec![],
            next: None
        }
    );
    assert_eq!(f.extensions(sync_request()).await, SyncRequested {});
    let Projections {
        mut projections, ..
    } = f.extensions(list()).await
    else {
        panic!()
    };
    let mut p = projections.pop().unwrap();
    assert_eq!(p.state, ExtensionProjectionStateWire::Syncing);
    p.state = ExtensionProjectionStateWire::Projected;
    p.observed_digest = Some(bundle.digest);
    p.observed_revision = Some(1);
    let report = ReportWorkspaceExtensionProjection { projection: p };
    assert_eq!(
        f.machine::<ReportWorkspaceExtensionProjectionRpc>(report.clone())
            .await,
        ReportWorkspaceExtensionProjectionReply::Accepted {}
    );
    assert!(matches!(f.extensions(upsert(Some(1))).await, Bundle { .. }));
    let Projections { projections, .. } = f.extensions(list()).await else {
        panic!()
    };
    assert_eq!(projections[0].state, ExtensionProjectionStateWire::Drifted);
    assert!(matches!(
        f.machine::<ReportWorkspaceExtensionProjectionRpc>(report)
            .await,
        ReportWorkspaceExtensionProjectionReply::Refused {
            reason: ReportWorkspaceExtensionProjectionRefusal::RevisionConflict {}
        }
    ));
    let mut db = f.db("workspace").await;
    sqlx::query("UPDATE workspace_extension_projections SET state='bad'")
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(
        f.extensions(list()).await,
        Projections {
            projections: vec![],
            next: None
        }
    );
    sqlx::query("UPDATE workspace_extension_bundles SET bundle_json='{}'")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(matches!(
        f.invoke::<WorkspaceExtensionsRpc>(
            &owner(),
            parse(json!({"operation":"readBundle","workspaceId":id(6)}))
        )
        .await
        .unwrap(),
        TypedCallResult::Refused {
            reason: central_link_protocol::LinkCallRefusal::CentralFault
        }
    ));
    f.close().await;
}

#[tokio::test]
async fn projection_pages_skip_damage_without_stopping_or_repeating() {
    use HarnessAccountKindWire::{Antigravity, Claude, Codex, Cursor, Grok};
    for damaged in [Antigravity, Codex, Grok] {
        let f = Fixture::new().await;
        assert!(matches!(
            f.extensions(upsert(None)).await,
            WorkspaceExtensionsReply::Bundle { .. }
        ));
        let mut sync = sync_request();
        let WorkspaceExtensionsOp::TriggerSync { harness, .. } = &mut sync else {
            panic!()
        };
        *harness = None;
        assert_eq!(
            f.extensions(sync).await,
            WorkspaceExtensionsReply::SyncRequested {}
        );
        let tag = serde_json::to_value(damaged).unwrap();
        let result =
            sqlx::query("UPDATE workspace_extension_projections SET state='bad' WHERE harness=?")
                .bind(tag.as_str().unwrap())
                .execute(&mut f.db("workspace").await)
                .await
                .unwrap();
        assert_eq!(result.rows_affected(), 1);
        let expected = [Antigravity, Claude, Codex, Cursor, Grok]
            .into_iter()
            .filter(|kind| *kind != damaged)
            .collect::<Vec<_>>();
        for machine_id in [None, Some(target().machine_id)] {
            let mut after = None;
            for (index, kind) in expected.iter().enumerate() {
                let page = f
                    .extensions(WorkspaceExtensionsOp::ListProjections {
                        workspace_id: id(6).parse().unwrap(),
                        machine_id: machine_id.clone(),
                        after,
                        limit: 1u16.try_into().unwrap(),
                    })
                    .await;
                let WorkspaceExtensionsReply::Projections { projections, next } = page else {
                    panic!("expected projections")
                };
                let [row] = projections.as_slice() else {
                    panic!("expected one readable projection")
                };
                assert_eq!(row.harness, *kind);
                assert_eq!(next.is_some(), index + 1 < expected.len());
                if let Some(cursor) = &next {
                    assert_eq!(cursor.machine_id, row.machine_id);
                    assert_eq!(cursor.harness, row.harness);
                }
                after = next;
            }
        }
        f.close().await;
    }
}
