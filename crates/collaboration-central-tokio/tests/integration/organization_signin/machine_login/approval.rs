use super::support::*;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Exact private reply, immutable approval and owning-row assertions propagate real fixture errors."
)]
#[tokio::test]
async fn approval_refuses_changed_inputs_and_replays_the_retained_snapshot_after_activation_and_reopen()
-> Result<()> {
    let mut f = MachineFixture::new().await?;
    let request = approval(
        0xc101,
        INSTALLATION,
        "Original label",
        &[WORKSPACE, WORKSPACE_TWO],
        f.now(),
    );
    let first = f.post(DEVICE, &request).await?;
    assert_eq!(first.0, 200);
    let enrollment_id = enrollment(&first.1)?;
    assert_eq!(
        first.1,
        json!({"result":"approved","enrollmentId":enrollment_id,"label":"Original label","allowedWorkspaces":[WORKSPACE,WORKSPACE_TWO]})
    );
    assert_eq!(
        f.rows("SELECT state,enrollment_generation FROM login_machines")
            .await?,
        vec![vec![text("revoked"), number(0)?]],
        "approval admits nothing"
    );
    assert_eq!(
        f.rows(
            "SELECT state,base_generation,machine_client_id,last_grant_at FROM login_machine_approvals"
        )
        .await?,
        vec![vec![
            text("approved"),
            number(0)?,
            central_storage::SqlValue::Null,
            central_storage::SqlValue::Null
        ]]
    );
    assert!(
        f.rows("SELECT name FROM sqlite_schema WHERE type='table' AND name='machine_credentials'")
            .await?
            .is_empty()
    );
    let before = snapshot(&f).await?;
    let mut changed = request.clone();
    changed["label"] = json!("Submitted changed label");
    changed["allowedWorkspaces"] = json!([id(0xc199)]);
    changed["approverSecondFactorAt"] = Value::Null;
    let request_conflict = (
        200,
        json!({"result":"refused","reason":{"kind":"requestConflict"}}),
    );
    assert_eq!(
        f.post(DEVICE, &changed).await?,
        request_conflict,
        "a changed label and workspace set conflict on the retained request ID"
    );
    assert!(
        snapshot(&f).await? == before,
        "repeat approval wrote a second row or record"
    );
    assert_eq!(
        f.post(TOKEN, &token(&enrollment_id, &enrollment_id))
            .await?,
        (200, grant(&enrollment_id, INSTALLATION, f.now(), None))
    );
    let activated = snapshot(&f).await?;
    let mut equal_replay = request.clone();
    equal_replay["allowedWorkspaces"] = json!([WORKSPACE_TWO, WORKSPACE, WORKSPACE]);
    equal_replay["approverSecondFactorAt"] = Value::Null;
    assert_eq!(
        f.post(DEVICE, &equal_replay).await?,
        first,
        "activation cannot replace approval's immutable reply"
    );
    assert!(snapshot(&f).await? == activated);
    f.reopen().await?;
    f.advance(86_400_001).await?;
    assert_eq!(
        f.post(DEVICE, &equal_replay).await?,
        first,
        "owning reopen and a day beyond code expiry retain the exact three-field approval"
    );
    assert!(snapshot(&f).await? == activated);
    let rows=f.rows("SELECT request_id,kind,origin,actor_person_id,permission_checked,target_id,workspace_id,allowance_state FROM signin_change_records WHERE kind='machineAllowanceChanged' ORDER BY workspace_id").await?;
    assert_eq!(
        rows,
        vec![
            vec![
                text(format!(
                    "{}:machineAllowanceChanged:{WORKSPACE}",
                    id(0xc101)
                )),
                text("machineAllowanceChanged"),
                text("person"),
                text(signed::OWNER),
                text("machine:enroll"),
                text(INSTALLATION),
                text(WORKSPACE),
                text("active")
            ],
            vec![
                text(format!(
                    "{}:machineAllowanceChanged:{WORKSPACE_TWO}",
                    id(0xc101)
                )),
                text("machineAllowanceChanged"),
                text("person"),
                text(signed::OWNER),
                text("machine:enroll"),
                text(INSTALLATION),
                text(WORKSPACE_TWO),
                text("active")
            ]
        ]
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "A retained request belongs to its original machine_id, while same-machine_id N03 replay retains the first snapshot after expiry and reopen."
)]
#[tokio::test]
async fn retained_approval_refuses_another_installation_but_preserves_same_installation_replay_after_expiry()
-> Result<()> {
    let mut f = MachineFixture::new().await?;
    let original = approval(
        0xd501,
        INSTALLATION,
        "Original machine_id",
        &[WORKSPACE],
        f.now(),
    );
    let first = f.post(DEVICE, &original).await?;
    assert_eq!(first.0, 200);
    let enrollment_id = enrollment(&first.1)?;
    assert_eq!(
        first.1,
        json!({"result":"approved","enrollmentId":enrollment_id,"label":"Original machine_id","allowedWorkspaces":[WORKSPACE]})
    );
    assert_eq!(
        f.post(TOKEN, &token(&enrollment_id, &enrollment_id))
            .await?,
        (200, grant(&enrollment_id, INSTALLATION, f.now(), None)),
        "the original approval is a working positive control"
    );

    let mut another_installation = original.clone();
    another_installation["machineId"] = json!(INSTALLATION_TWO);

    // The new machine_id/peer pair is internally consistent. Only ownership
    // of the already-retained request differs.
    let before = snapshot(&f).await?;
    assert_eq!(
        f.post(DEVICE, &another_installation).await?,
        (
            200,
            json!({"result":"refused","reason":{"kind":"notPermitted"}})
        )
    );
    assert!(
        snapshot(&f).await? == before,
        "foreign-machine_id replay changed owning rows"
    );

    f.reopen().await?;
    f.advance(600_001).await?;
    let mut same_installation = original.clone();
    same_installation["label"] = json!("Changed submitted label");
    same_installation["allowedWorkspaces"] = json!([id(0xd599)]);
    same_installation["approverSecondFactorAt"] = Value::Null;
    same_installation["codeExpiresAt"] = json!(f.now() - 1);
    assert_eq!(
        f.post(DEVICE, &same_installation).await?,
        (
            200,
            json!({"result":"refused","reason":{"kind":"requestConflict"}})
        ),
        "a changed retained approval conflicts before fresh approval checks"
    );
    assert_eq!(
        f.post(DEVICE, &original).await?,
        first,
        "an exact replay still returns the snapshot after code expiry"
    );
    assert!(snapshot(&f).await? == before);
    another_installation["codeExpiresAt"] = json!(f.now() + 600);
    assert_eq!(
        f.post(DEVICE, &another_installation).await?,
        (
            200,
            json!({"result":"refused","reason":{"kind":"notPermitted"}})
        ),
        "retained machine_id ownership survives owning reopen and original code expiry"
    );
    assert!(snapshot(&f).await? == before);
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "New expired-code approvals must refuse at the applying sample without reserving facts; the same request with a future deadline must still approve and Grant."
)]
#[tokio::test]
async fn new_approval_refuses_codes_at_or_before_applying_now_without_effects_and_future_code_grants()
-> Result<()> {
    // The hold cases start with a future code at receipt, then cross its exact
    // deadline before the decision samples the one injected clock.
    for (deadline_offset_seconds, hold_millis) in [(-1, 0), (0, 0), (1, 1_000), (1, 1_001)] {
        let f = MachineFixture::new().await?;
        let mut request = approval(
            0xd601,
            INSTALLATION,
            "Deadline approval",
            &[WORKSPACE, WORKSPACE_TWO],
            f.now(),
        );
        request["codeExpiresAt"] = json!(f.now() + deadline_offset_seconds);
        let before = snapshot(&f).await?;
        let answer = if hold_millis == 0 {
            f.post(DEVICE, &request).await?
        } else {
            f.held_approval(&request, hold_millis).await?
        };
        assert_eq!(
            answer,
            (
                200,
                json!({"result":"refused","reason":{"kind":"notPermitted"}})
            ),
            "new approval deadline offset {deadline_offset_seconds}s and held {hold_millis}ms"
        );
        assert!(
            snapshot(&f).await? == before,
            "expired code reserved an approval, changed a machine or emitted allowance records"
        );

        // Reuse the same request identity: refusal must not reserve it. One
        // second in the future is enough; no guessed upper bound is introduced.
        request["codeExpiresAt"] = json!(f.now() + 1);
        let approved = f.post(DEVICE, &request).await?;
        assert_eq!(approved.0, 200);
        let enrollment_id = enrollment(&approved.1)?;
        assert_eq!(
            approved.1,
            json!({"result":"approved","enrollmentId":enrollment_id,"label":"Deadline approval","allowedWorkspaces":[WORKSPACE,WORKSPACE_TWO]})
        );
        assert_eq!(
            f.post(TOKEN, &token(&enrollment_id, &enrollment_id))
                .await?,
            (200, grant(&enrollment_id, INSTALLATION, f.now(), None)),
            "unexpired approval remains usable after the no-effect refusal"
        );
        f.close().await?;
    }
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Each deadline failure must leave the same request usable for a valid approval and Grant."
)]
#[tokio::test]
async fn approval_deadline_boundary_failures_leave_the_request_reusable() -> Result<()> {
    let f = MachineFixture::new().await?;
    let mut request = approval(
        0xd701,
        INSTALLATION,
        "Overflow deadline",
        &[WORKSPACE, WORKSPACE_TWO],
        f.now(),
    );
    let before = snapshot(&f).await?;
    for unsafe_deadline in [9_007_199_254_740_992_i64, i64::MAX] {
        request["codeExpiresAt"] = json!(unsafe_deadline);
        assert_eq!(
            f.post(DEVICE, &request).await?,
            (400, json!({"kind":"wrong-operation"})),
            "unsafe seconds must be rejected at decode"
        );
        assert_eq!(
            snapshot(&f).await?,
            before,
            "unsafe deadline changed stored facts"
        );
    }

    // The last exact JSON integer decodes, but its millisecond value cannot be stored.
    request["codeExpiresAt"] = json!(9_007_199_254_740_991_i64);
    assert_eq!(f.post(DEVICE, &request).await?, (503, Value::Null));
    assert_eq!(
        snapshot(&f).await?,
        before,
        "unstoreable deadline changed stored facts"
    );

    // Both failures leave request identity reusable with a storeable future code.
    request["codeExpiresAt"] = json!(f.now() + 1);
    let approved = f.post(DEVICE, &request).await?;
    assert_eq!(approved.0, 200);
    let enrollment_id = enrollment(&approved.1)?;
    assert_eq!(
        approved.1,
        json!({"result":"approved","enrollmentId":enrollment_id,"label":"Overflow deadline","allowedWorkspaces":[WORKSPACE,WORKSPACE_TWO]})
    );
    assert_eq!(
        f.post(TOKEN, &token(&enrollment_id, &enrollment_id))
            .await?,
        (200, grant(&enrollment_id, INSTALLATION, f.now(), None))
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "First-machine exemption and subsequent factor boundaries are observed through actual approval requests."
)]
#[tokio::test]
async fn first_machine_factor_exemption_and_later_900_second_factor_boundary_are_exact()
-> Result<()> {
    let f = MachineFixture::new().await?;
    let mut first = approval(0xc201, INSTALLATION, "First", &[WORKSPACE], f.now());
    first["approverSecondFactorAt"] = Value::Null;
    let first = f.post(DEVICE, &first).await?;
    assert_eq!(first.0, 200);
    let id = enrollment(&first.1)?;
    assert_eq!(f.post(TOKEN, &token(&id, &id)).await?.0, 200);
    for factor in [None, Some(f.now() - 3_601), Some(f.now() + 1)] {
        let mut request = approval(0xc202, INSTALLATION_TWO, "Second", &[WORKSPACE], f.now());
        if let Some(at) = factor {
            request["approverSecondFactorAt"] = json!(at);
        } else {
            request["approverSecondFactorAt"] = Value::Null;
        }
        let before = snapshot(&f).await?;
        assert_eq!(
            f.post(DEVICE, &request).await?,
            (
                200,
                json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":3600}})
            )
        );
        assert!(
            snapshot(&f).await? == before,
            "factor refusal changed machine/login state"
        );
    }
    let mut boundary = approval(0xc203, INSTALLATION_TWO, "Second", &[WORKSPACE], f.now());
    boundary["approverSecondFactorAt"] = json!(f.now() - 3_600);
    assert_eq!(
        f.post(DEVICE, &boundary).await?.1.get("result"),
        Some(&json!("approved"))
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Closed request/profile validation and unknown workspace refusals must leave all login effects unchanged."
)]
#[tokio::test]
async fn approval_rejects_peer_mismatch_unknown_workspace_and_wrong_closed_wire_fields()
-> Result<()> {
    let f = MachineFixture::new().await?;
    let original = approval(0xc301, INSTALLATION, "Checked", &[WORKSPACE], f.now());
    for (case, expected_status) in [
        ("workspace", 200),
        ("permission", 400),
        ("former", 400),
        ("legacy peer", 400),
        ("legacy installation", 400),
        ("non-v7 machine", 400),
        ("missing deadline", 400),
        ("missing factor", 400),
    ] {
        let mut request = original.clone();
        match case {
            "workspace" => request["allowedWorkspaces"] = json!([id(0xc399)]),
            "permission" => request["permissionChecked"] = json!("machine:revoke"),
            "former" => {
                request
                    .as_object_mut()
                    .unwrap()
                    .insert("formerServiceId".into(), json!(id(0xc398)));
            }
            "legacy peer" => request["peer"] = json!(INSTALLATION_TWO),
            "legacy installation" => request["installation"] = json!(INSTALLATION),
            "non-v7 machine" => {
                request["machineId"] = json!("019a61bb-0000-4000-8000-000000000001");
            }
            "missing factor" => {
                request
                    .as_object_mut()
                    .unwrap()
                    .remove("approverSecondFactorAt");
            }
            _ => {
                request.as_object_mut().unwrap().remove("codeExpiresAt");
            }
        }
        let before = snapshot(&f).await?;
        let response = f.post(DEVICE, &request).await?;
        assert_eq!(response.0, expected_status, "{case}");
        if case == "legacy peer" {
            assert_eq!(response.1, json!({"kind":"wrong-operation"}));
        }
        if case == "workspace" {
            assert_eq!(
                response.1,
                json!({"result":"refused","reason":{"kind":"unknownWorkspace"}})
            );
        }
        assert!(snapshot(&f).await? == before, "{case} changed owning rows");
    }
    let (status, reply) = f.post(DEVICE, &original).await?;
    assert_eq!(status, 200);
    assert_eq!(reply["result"], "approved");
    assert_eq!(
        f.rows("SELECT machine_id FROM login_machines").await?,
        vec![vec![text(INSTALLATION)]]
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Each refusal must name the workspace and leave every owning row unchanged."
)]
#[tokio::test]
async fn approval_refuses_a_workspace_that_is_not_active_and_changes_nothing() -> Result<()> {
    let f = MachineFixture::new().await?;
    // The machine already holds an allowance; a refusal must leave it intact.
    approve_into_the_active_workspace(&f).await?;
    // Central owns workspace state: a workspace being archived or archived can
    // no longer be allowed, whatever the approver's page offered.
    for (state, request_id) in [("archiving", 0xc311), ("archived", 0xc312)] {
        f.execute(
            "UPDATE directory_workspaces SET state=? WHERE workspace_id=?",
            vec![text(state), text(WORKSPACE_TWO)],
        )
        .await?;
        let before = snapshot(&f).await?;
        let request = approval(
            request_id,
            INSTALLATION,
            "Inactive workspace",
            &[WORKSPACE, WORKSPACE_TWO],
            f.now(),
        );
        assert_eq!(
            f.post(DEVICE, &request).await?,
            (
                200,
                json!({"result":"refused","reason":{"kind":"unknownWorkspace"}})
            ),
            "{state}"
        );
        assert!(snapshot(&f).await? == before, "{state} changed owning rows");
    }
    // A state this build does not know is corrupt, never allowed.
    f.execute(
        "UPDATE directory_workspaces SET state='unrecognized' WHERE workspace_id=?",
        vec![text(WORKSPACE_TWO)],
    )
    .await?;
    let before = snapshot(&f).await?;
    let corrupt = approval(
        0xc314,
        INSTALLATION,
        "Corrupt workspace",
        &[WORKSPACE, WORKSPACE_TWO],
        f.now(),
    );
    // Corrupt stored state fails closed: unavailable, empty body, no mutation.
    let reply = f.inner.post(DEVICE, &corrupt).await?;
    assert_eq!((reply.status, reply.body), (503, Vec::new()));
    assert!(
        snapshot(&f).await? == before,
        "a corrupt workspace changed owning rows"
    );
    let only_active = approval(0xc313, INSTALLATION, "Active only", &[WORKSPACE], f.now());
    let (status, reply) = f.post(DEVICE, &only_active).await?;
    assert_eq!(status, 200);
    assert_eq!(reply["allowedWorkspaces"], json!([WORKSPACE]));
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The refusal must name the workspace and leave every owning row unchanged."
)]
#[tokio::test]
async fn approval_refuses_an_active_workspace_of_another_organization() -> Result<()> {
    const FOREIGN_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000bc05";
    let f = MachineFixture::new().await?;
    approve_into_the_active_workspace(&f).await?;
    // Organizations are silos: a workspace active in another organization's
    // own store cannot be allowed here.
    f.other_org().await?;
    f.execute_in_other_org(
        "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Foreign workspace','active','2030-03-17T17:46:40Z','2030-03-17T17:46:40Z')",
        vec![text(FOREIGN_WORKSPACE)],
    )
    .await?;
    let before = snapshot(&f).await?;
    let request = approval(
        0xc315,
        INSTALLATION,
        "Foreign workspace",
        &[WORKSPACE, FOREIGN_WORKSPACE],
        f.now(),
    );
    assert_eq!(
        f.post(DEVICE, &request).await?,
        (
            200,
            json!({"result":"refused","reason":{"kind":"unknownWorkspace"}})
        )
    );
    assert!(
        snapshot(&f).await? == before,
        "a foreign workspace changed owning rows"
    );
    f.close().await
}

/// Enrolls the fixture machine into the active workspace alone, so later
/// refusals have an existing machine and allowance to leave untouched.
async fn approve_into_the_active_workspace(f: &MachineFixture) -> Result<()> {
    let existing = approval(0xc310, INSTALLATION, "Existing", &[WORKSPACE], f.now());
    let (status, reply) = f.post(DEVICE, &existing).await?;
    if status != 200 || reply.get("allowedWorkspaces") != Some(&json!([WORKSPACE])) {
        return Err(format!("the existing enrollment was not approved: {status} {reply}").into());
    }
    if f.rows("SELECT state FROM login_machine_allowances WHERE state='active'")
        .await?
        .len()
        != 1
    {
        return Err("the existing enrollment holds no active allowance".into());
    }
    Ok(())
}
