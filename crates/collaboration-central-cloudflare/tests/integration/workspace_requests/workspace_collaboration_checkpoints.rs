//! Dual-host V1 parity (Workerd DO/SQLite): all 6 Workerd cells of the 12-cell
//! (checkpoint × revocation-cause × host) enforcement matrix (CP1, CP2, CP3 ×
//! {allowance withdrawn while collab Active, collab revoked while allowance Active})
//! plus shared-thread uninvite stopping CP2 & CP3, with zero LEAK.
use super::support::*;
use super::workspace_collaboration::{
    SessionSeed, resolve_session_actor_id, seed_allowance_and_session, set_allowance_state,
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::signin_fixtures as signed;
use std::sync::atomic::Ordering;
use workspace_ids::{
    MachineId, MessageId, PersonId, SessionRef, ThreadId, WorkspaceCollaborationId, WorkspaceId,
};
use workspace_model as m;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRefusal, CentralMailRequest,
    CentralMailResult, MessageDelivery,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
    WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
};

pub(super) struct CrossWorkspacePair {
    pub(super) fixture: Fixture,
    pub(super) ws_a: WorkspaceId,
    pub(super) ws_b: WorkspaceId,
    pub(super) collab_id: WorkspaceCollaborationId,
    pub(super) shared_thread: ThreadId,
    pub(super) machine_a: MachineId,
    pub(super) machine_b: MachineId,
    pub(super) enrollment_a: String,
    pub(super) caller_a: FixtureCaller,
    pub(super) caller_b: FixtureCaller,
    pub(super) sess_a: SessionRef,
    pub(super) sess_b: SessionRef,
    pub(super) actor_b: m::ActorIdentityId,
}

impl CrossWorkspacePair {
    pub(super) async fn setup(seed_base: u32) -> Self {
        let fixture = Fixture::new().await;
        let org = fixture.caller.organization_id.clone();
        let runtime = fixture.host.central(&org).await;
        let now_s = fixture.host.now_seconds();

        let ws_a = fixture.workspace.clone();
        let ws_b = match call(
            &fixture.host,
            &fixture.caller,
            None,
            seed_base,
            m::WorkspaceOperation::CreateWorkspace {
                name: name("Peer Workspace"),
            },
        )
        .await
        .result
        {
            m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) => {
                workspace.workspace_id
            }
            other => panic!("create peer workspace failed: {other:?}"),
        };

        let owner = CollaborationCaller::Person {
            person_id: signed::OWNER.parse::<PersonId>().unwrap(),
        };
        let collab_id = match runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Propose {
                    request_id: id(seed_base + 1),
                    proposing_workspace_id: ws_a.clone(),
                    peer_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap()
        {
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
            } => collaboration.collaboration_id().clone(),
            other => panic!("propose failed: {other:?}"),
        };
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner.clone(),
                    operation: WorkspaceCollaborationOperation::Accept {
                        request_id: id(seed_base + 2),
                        collaboration_id: collab_id.clone(),
                        accepting_workspace_id: ws_b.clone(),
                    },
                })
                .await
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::Accepted { .. }
            }
        ));

        let area_a = fixture.area(seed_base + 3).await;
        let shared_thread = fixture.thread(seed_base + 4, area_a).await;
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner,
                    operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                        request_id: id(seed_base + 5),
                        host_workspace_id: ws_a.clone(),
                        thread_id: shared_thread.clone(),
                        invited_workspace_id: ws_b.clone(),
                    },
                })
                .await
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
            }
        ));

        let machine_a: MachineId = id(seed_base + 10);
        let machine_b: MachineId = id(seed_base + 20);
        let enrollment_a = id::<WorkspaceId>(seed_base + 11).to_string();
        let enrollment_b = id::<WorkspaceId>(seed_base + 21).to_string();
        let sess_a_name = format!("sess-a-{seed_base}");
        let sess_b_name = format!("sess-b-{seed_base}");
        let sess_a = SessionRef {
            machine_id: machine_a.clone(),
            session_id: sess_a_name.clone().try_into().unwrap(),
        };
        let sess_b = SessionRef {
            machine_id: machine_b.clone(),
            session_id: sess_b_name.clone().try_into().unwrap(),
        };
        let caller_a = machine_caller(
            org.clone(),
            m::Caller::Session(sess_a.clone()),
            enrollment_a.clone(),
            now_s,
        );
        let caller_b = machine_caller(
            org.clone(),
            m::Caller::Session(sess_b.clone()),
            enrollment_b.clone(),
            now_s,
        );
        seed_enrollment(&fixture.host, &caller_a, "[]", now_s).await;
        seed_enrollment(&fixture.host, &caller_b, "[]", now_s).await;
        seed_allowance_and_session(
            &fixture.host,
            SessionSeed {
                organization: &org,
                machine_id: &machine_a,
                enrollment_id: &enrollment_a,
                session_id: &sess_a_name,
                workspace_id: &ws_a,
                allowance_id_num: seed_base + 30,
                central_session_num: seed_base + 40,
                now: now_s,
            },
        )
        .await;
        seed_allowance_and_session(
            &fixture.host,
            SessionSeed {
                organization: &org,
                machine_id: &machine_b,
                enrollment_id: &enrollment_b,
                session_id: &sess_b_name,
                workspace_id: &ws_b,
                allowance_id_num: seed_base + 50,
                central_session_num: seed_base + 60,
                now: now_s,
            },
        )
        .await;

        let joined_a = call(
            &fixture.host,
            &caller_a,
            Some(ws_a.clone()),
            seed_base + 69,
            m::WorkspaceOperation::JoinThread {
                thread_id: shared_thread.clone(),
                role: m::MemberRole::Participant,
            },
        )
        .await;
        assert!(matches!(
            joined_a.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
        ));
        let _ = call(
            &fixture.host,
            &caller_b,
            Some(ws_b.clone()),
            seed_base + 70,
            m::WorkspaceOperation::List {
                query: m::ListQuery::Areas {
                    include_archived: false,
                },
                cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                limit: 10.try_into().unwrap(),
            },
        )
        .await;
        let actor_b = resolve_session_actor_id(&fixture.host, &org, &sess_b_name).await;

        Self {
            fixture,
            ws_a,
            ws_b,
            collab_id,
            shared_thread,
            machine_a,
            machine_b,
            enrollment_a,
            caller_a,
            caller_b,
            sess_a,
            sess_b,
            actor_b,
        }
    }

    pub(super) fn refresh_callers(&mut self) {
        self.caller_a = fresh_auth(&self.fixture.host, &self.caller_a);
        self.caller_b = fresh_auth(&self.fixture.host, &self.caller_b);
    }

    pub(super) async fn send_direct(&self, req_num: u32, body: &str) -> CentralMailResult {
        let now =
            chrono::DateTime::from_timestamp_millis(self.fixture.clock.0.load(Ordering::SeqCst))
                .unwrap();
        self.fixture
            .host
            .request_central(
                &self.caller_a,
                CentralMailRequest {
                    request_id: id(req_num),
                    operation: CentralMailOperation::SendMessage {
                        to: self.sess_b.clone(),
                        body: body.to_owned().try_into().unwrap(),
                        delivery: MessageDelivery::Auto,
                        reply_to: None,
                        sent_at: now,
                    },
                },
            )
            .await
            .unwrap()
    }

    pub(super) async fn post_shared_thread_for_b(&self, req_num: u32, body: &str) {
        let reply = call(
            &self.fixture.host,
            &self.caller_a,
            Some(self.ws_a.clone()),
            req_num,
            m::WorkspaceOperation::ThreadPost {
                thread_id: self.shared_thread.clone(),
                body: body.to_owned().try_into().unwrap(),
                addressees: vec![m::Addressee::Actor {
                    actor_identity_id: self.actor_b.clone(),
                }],
            },
        )
        .await;
        assert!(matches!(
            reply.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { .. })
        ));
    }

    pub(super) async fn mail_count_for_b(&self, kind: &str) -> i64 {
        let runtime = self
            .fixture
            .host
            .central(&self.fixture.caller.organization_id)
            .await;
        let rows = runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT COUNT(*) FROM mail_messages WHERE target_machine_id = ? AND message_kind = ?",
                args: vec![text(&self.sess_b.machine_id), text(kind)],
            })
            .await
            .unwrap();
        match rows.rows[0][0] {
            SqlValue::Integer(n) => n.into(),
            _ => panic!("expected integer count"),
        }
    }

    async fn assert_zero_pending_notice_windows_for_b(&self, context: &str) {
        let runtime = self
            .fixture
            .host
            .central(&self.fixture.caller.organization_id)
            .await;
        let windows = runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor = ?",
                args: vec![text(&self.actor_b)],
            })
            .await
            .unwrap();
        assert_eq!(
            windows.rows,
            vec![vec![SqlValue::Integer(0.try_into().unwrap())]],
            "Workerd CP2 drain guard must prevent opening mail_notification_windows ({context})"
        );
        let items = runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT COUNT(*) FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id = i.window_id WHERE w.recipient_actor = ?",
                args: vec![text(&self.actor_b)],
            })
            .await
            .unwrap();
        assert_eq!(
            items.rows,
            vec![vec![SqlValue::Integer(0.try_into().unwrap())]],
            "Workerd CP2 drain guard must prevent writing mail_notification_window_items ({context})"
        );
    }

    pub(super) async fn latest_notice_id_for_b(&self) -> MessageId {
        let runtime = self
            .fixture
            .host
            .central(&self.fixture.caller.organization_id)
            .await;
        let rows = runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT message_id FROM mail_messages WHERE target_machine_id = ? AND message_kind = 'notice' ORDER BY created_at DESC, message_id DESC LIMIT 1",
                args: vec![text(&self.sess_b.machine_id)],
            })
            .await
            .unwrap();
        match &rows.rows[0][0] {
            SqlValue::Text(id) => id.parse().unwrap(),
            _ => panic!("expected message_id text"),
        }
    }

    pub(super) async fn revoke_collaboration(&self, req_num: u32) {
        let runtime = self
            .fixture
            .host
            .central(&self.fixture.caller.organization_id)
            .await;
        let owner = CollaborationCaller::Person {
            person_id: signed::OWNER.parse::<PersonId>().unwrap(),
        };
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner,
                    operation: WorkspaceCollaborationOperation::Revoke {
                        request_id: id(req_num),
                        collaboration_id: self.collab_id.clone(),
                        revoking_workspace_id: self.ws_a.clone(),
                    },
                })
                .await
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::Revoked { .. }
            }
        ));
    }

    async fn uninvite_shared_thread(&self, req_num: u32) {
        let runtime = self
            .fixture
            .host
            .central(&self.fixture.caller.organization_id)
            .await;
        let owner = CollaborationCaller::Person {
            person_id: signed::OWNER.parse::<PersonId>().unwrap(),
        };
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner,
                    operation: WorkspaceCollaborationOperation::RevokeSharedThreadInvitation {
                        request_id: id(req_num),
                        host_workspace_id: self.ws_a.clone(),
                        thread_id: self.shared_thread.clone(),
                        invited_workspace_id: self.ws_b.clone(),
                    },
                })
                .await
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::SharedThreadInvitationRevoked { .. }
            }
        ));
    }

    pub(super) async fn close(self) {
        self.fixture.host.close().await;
    }
}

/// Workerd CP1 × Allowance Withdrawn (collab Active) AND CP1 × Collaboration Revoked (allowance Active).
#[tokio::test]
async fn cp1_direct_send_enqueue_blocks_on_allowance_withdrawal_and_on_collaboration_revocation() {
    let pair = CrossWorkspacePair::setup(5100).await;
    let org = pair.fixture.caller.organization_id.clone();
    let now_s = pair.fixture.host.now_seconds();

    assert!(matches!(
        pair.send_direct(5190, "Baseline active send").await,
        CentralMailResult::Done(CentralMailAnswer::Queued { .. })
    ));
    assert_eq!(pair.mail_count_for_b("direct").await, 1);

    // Workerd Cell 1 (CP1 × Allowance Withdrawn, collab stays Active):
    set_allowance_state(
        &pair.fixture.host,
        &org,
        &pair.machine_b,
        &pair.ws_b,
        "withdrawn",
        now_s + 1,
    )
    .await;
    assert_eq!(
        pair.send_direct(5191, "Blocked by recipient allowance")
            .await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    assert_eq!(pair.mail_count_for_b("direct").await, 1);

    // Also sender allowance withdrawal while collab stays Active:
    set_allowance_state(
        &pair.fixture.host,
        &org,
        &pair.machine_b,
        &pair.ws_b,
        "active",
        now_s + 2,
    )
    .await;
    set_allowance_state(
        &pair.fixture.host,
        &org,
        &pair.machine_a,
        &pair.ws_a,
        "withdrawn",
        now_s + 2,
    )
    .await;
    assert_eq!(
        pair.send_direct(5192, "Blocked by sender allowance").await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    assert_eq!(pair.mail_count_for_b("direct").await, 1);

    // Workerd Cell 2 (CP1 × Collaboration Revoked, allowances stay Active):
    set_allowance_state(
        &pair.fixture.host,
        &org,
        &pair.machine_a,
        &pair.ws_a,
        "active",
        now_s + 3,
    )
    .await;
    pair.revoke_collaboration(5193).await;
    assert_eq!(
        pair.send_direct(5194, "Blocked by revoked collaboration")
            .await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    assert_eq!(pair.mail_count_for_b("direct").await, 1);

    pair.close().await;

    super::workspace_collaboration_regressions::verify_mixed_registration_cp1_and_cp3().await;
}

/// Workerd CP2 × Allowance Withdrawn, CP2 × Collaboration Revoked, and CP2 × Shared-Thread Uninvite.
#[tokio::test]
async fn cp2_notice_fanout_blocks_on_allowance_withdrawal_collab_revocation_and_uninvite() {
    // Workerd Cell 3 (CP2 × Allowance Withdrawn, collab stays Active):
    {
        let mut pair = CrossWorkspacePair::setup(5200).await;
        let org = pair.fixture.caller.organization_id.clone();
        let runtime = pair.fixture.host.central(&org).await;
        let now_s = pair.fixture.host.now_seconds();

        pair.post_shared_thread_for_b(5290, "Baseline active notice")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        assert_eq!(pair.mail_count_for_b("notice").await, 1);

        set_allowance_state(
            &pair.fixture.host,
            &org,
            &pair.machine_b,
            &pair.ws_b,
            "withdrawn",
            now_s + 901,
        )
        .await;
        pair.refresh_callers();
        pair.post_shared_thread_for_b(5291, "Blocked by withdrawn allowance")
            .await;
        pair.assert_zero_pending_notice_windows_for_b("allowance withdrawn")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        assert_eq!(pair.mail_count_for_b("notice").await, 1);
        pair.close().await;
    }

    // Workerd Cell 4 (CP2 × Collaboration Revoked, allowances stay Active):
    {
        let pair = CrossWorkspacePair::setup(5300).await;
        let org = pair.fixture.caller.organization_id.clone();
        let runtime = pair.fixture.host.central(&org).await;
        pair.revoke_collaboration(5390).await;
        pair.post_shared_thread_for_b(5391, "Blocked by revoked collab")
            .await;
        pair.assert_zero_pending_notice_windows_for_b("collaboration revoked")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        assert_eq!(pair.mail_count_for_b("notice").await, 0);
        pair.close().await;
    }

    // Workerd Bonus CP2 × Shared-Thread Uninvite (collab & allowances stay Active):
    {
        let pair = CrossWorkspacePair::setup(5400).await;
        let org = pair.fixture.caller.organization_id.clone();
        let runtime = pair.fixture.host.central(&org).await;
        pair.uninvite_shared_thread(5490).await;
        pair.post_shared_thread_for_b(5491, "Blocked by thread uninvite")
            .await;
        pair.assert_zero_pending_notice_windows_for_b("shared thread uninvited")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        assert_eq!(pair.mail_count_for_b("notice").await, 0);
        pair.close().await;
    }

    super::workspace_collaboration_regressions::verify_cp2_and_cp3_private_items_with_invited_thread_id().await;
}

/// Workerd CP3 × Allowance Withdrawn, CP3 × Collaboration Revoked, and CP3 × Shared-Thread Uninvite.
#[tokio::test]
async fn cp3_in_flight_delivery_stops_immediately_on_allowance_withdrawal_collab_revocation_and_uninvite()
 {
    // Workerd Cell 5 (CP3 × Allowance Withdrawn, collab stays Active):
    {
        let mut pair = CrossWorkspacePair::setup(5500).await;
        let org = pair.fixture.caller.organization_id.clone();
        let runtime = pair.fixture.host.central(&org).await;

        pair.post_shared_thread_for_b(5591, "In-flight notice before allowance withdrawal")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        let notice_id = pair.latest_notice_id_for_b().await;
        pair.refresh_callers();
        let CentralMailResult::Done(CentralMailAnswer::Queued {
            message_id: direct_id,
        }) = pair
            .send_direct(5590, "In-flight direct before allowance withdrawal")
            .await
        else {
            panic!("direct send must queue while active");
        };

        let before_ids = runtime
            .windowed_welcome_ids(&pair.caller_b.token)
            .await
            .unwrap()
            .expect("expected Ready welcome page before withdrawal");
        assert!(before_ids.contains(&direct_id));
        assert!(before_ids.contains(&notice_id));
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &direct_id)
                .await
                .unwrap(),
            "ready"
        );
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
                .await
                .unwrap(),
            "ready"
        );

        let now_s = pair.fixture.host.now_seconds();
        set_allowance_state(
            &pair.fixture.host,
            &org,
            &pair.machine_b,
            &pair.ws_b,
            "withdrawn",
            now_s + 1,
        )
        .await;

        let after_ids = runtime
            .windowed_welcome_ids(&pair.caller_b.token)
            .await
            .unwrap()
            .expect("expected Ready empty welcome page after withdrawal");
        assert!(after_ids.is_empty());
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &direct_id)
                .await
                .unwrap(),
            "ineligible"
        );
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
                .await
                .unwrap(),
            "ineligible"
        );

        pair.close().await;
    }

    // Workerd Cell 6 (CP3 × Collaboration Revoked, allowances stay Active):
    {
        let mut pair = CrossWorkspacePair::setup(5600).await;
        let org = pair.fixture.caller.organization_id.clone();
        let runtime = pair.fixture.host.central(&org).await;

        pair.post_shared_thread_for_b(5691, "In-flight notice before collab revoke")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        let notice_id = pair.latest_notice_id_for_b().await;
        pair.refresh_callers();
        let CentralMailResult::Done(CentralMailAnswer::Queued {
            message_id: direct_id,
        }) = pair
            .send_direct(5690, "In-flight direct before collab revoke")
            .await
        else {
            panic!("direct send must queue while active");
        };

        let before_ids = runtime
            .windowed_welcome_ids(&pair.caller_b.token)
            .await
            .unwrap()
            .expect("expected Ready welcome page before revoke");
        assert!(before_ids.contains(&direct_id));
        assert!(before_ids.contains(&notice_id));

        pair.revoke_collaboration(5692).await;

        let after_ids = runtime
            .windowed_welcome_ids(&pair.caller_b.token)
            .await
            .unwrap()
            .expect("expected Ready empty welcome page after revoke");
        assert!(after_ids.is_empty());
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &direct_id)
                .await
                .unwrap(),
            "ineligible"
        );
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
                .await
                .unwrap(),
            "ineligible"
        );

        pair.close().await;
    }

    // Workerd Bonus CP3 × Shared-Thread Uninvite (collab & allowances stay Active):
    {
        let mut pair = CrossWorkspacePair::setup(5700).await;
        let org = pair.fixture.caller.organization_id.clone();
        let runtime = pair.fixture.host.central(&org).await;

        pair.post_shared_thread_for_b(5790, "In-flight notice before thread uninvite")
            .await;
        pair.fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
        let _ = runtime.after_event().await.unwrap();
        let notice_id = pair.latest_notice_id_for_b().await;
        pair.refresh_callers();

        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
                .await
                .unwrap(),
            "ready"
        );

        pair.uninvite_shared_thread(5791).await;

        let after_ids = runtime
            .windowed_welcome_ids(&pair.caller_b.token)
            .await
            .unwrap()
            .expect("expected Ready welcome page after uninvite");
        assert!(!after_ids.contains(&notice_id));
        assert_eq!(
            runtime
                .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
                .await
                .unwrap(),
            "ineligible"
        );

        pair.close().await;
    }

    super::workspace_collaboration_regressions::verify_cp3_welcome_page_over_250_with_blocked_rows(
    )
    .await;
}
