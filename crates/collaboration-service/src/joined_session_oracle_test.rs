//! The reference outcomes are the DEL-10 read table, not projections from the hub.
use super::*;
use collaboration_protocol::{
    EndpointRef, ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef as Target,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use serde_json::json;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind, SessionSettings};
use std::sync::atomic::{AtomicUsize, Ordering};
use switchboard_session_payloads::{BoundedText, FirstSeenAtMs};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState, ProviderSessionRecord,
    SessionStoreError, StoreFuture,
};

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef24";
const EPOCH: &str = "019abcde-f001-7a23-8b45-6789abcdef25";
const WORKSPACE: &str = "019abcde-f001-7a23-8b45-6789abcdef26";
const CENTRAL: &str = "019abcde-f001-7a23-8b45-6789abcdef27";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Visible,
    Denied,
    Revoked,
    Failed,
}

struct ReadSchedule {
    calls: [AtomicUsize; 5],
    access: Access,
    rows: Vec<ProviderSessionRecord>,
    load: std::sync::OnceLock<std::sync::Weak<ProviderSessionEventHub>>,
}
impl ReadSchedule {
    fn answer<T>(&self, index: usize, value: T) -> Result<T, SessionStoreError> {
        self.calls[index].fetch_add(1, Ordering::SeqCst);
        if self.access == Access::Failed {
            Err(SessionStoreError::CommitOutcomeUnknown)
        } else {
            Ok(value)
        }
    }
    fn counts(&self) -> [usize; 5] {
        std::array::from_fn(|i| self.calls[i].load(Ordering::SeqCst))
    }
}
type Scope = (Target, ProviderRegistrationAttachment, CentralSessionId);
impl SessionStoreReadPort for ReadSchedule {
    fn archived_session<'a>(
        &'a self,
        _: &'a SessionId,
    ) -> StoreFuture<'a, Option<switchboard_session_store_contracts::ArchivedSession>> {
        Box::pin(async { Ok(None) })
    }
    fn session_desired_state_by_id<'a>(
        &'a self,
        id: &'a SessionId,
    ) -> StoreFuture<'a, Option<SessionDesiredState>> {
        Box::pin(async move {
            self.answer(
                0,
                self.rows
                    .iter()
                    .find(|row| String::from(row.target.session_id.clone()) == id.as_str())
                    .map(|row| row.desired_state),
            )
        })
    }

    fn session_record<'a>(
        &'a self,
        target: &'a Target,
    ) -> StoreFuture<'a, Option<ProviderSessionRecord>> {
        Box::pin(async move {
            if let Some(live) = self.load.get().and_then(std::sync::Weak::upgrade) {
                live.publish(
                    board(target),
                    SessionEvent::StateChanged {
                        state: SessionState::Running,
                    },
                )
                .await
                .unwrap();
            }
            self.answer(0, self.rows.iter().find(|r| r.target == *target).cloned())
        })
    }
    fn list_sessions<'a>(
        &'a self,
        endpoint: &'a EndpointRef,
    ) -> StoreFuture<'a, Vec<ProviderSessionRecord>> {
        Box::pin(async move {
            self.answer(
                1,
                self.rows
                    .iter()
                    .filter(|r| self.access != Access::Denied && r.target.endpoint == *endpoint)
                    .cloned()
                    .collect(),
            )
        })
    }
    fn managed_session_read_denied<'a>(&'a self, _: &'a Target) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            self.answer(
                2,
                self.access == Access::Denied
                    || (self.access == Access::Revoked && self.counts()[2] > 0),
            )
        })
    }
    fn provider_registration_state<'a>(
        &'a self,
        _: &'a Target,
    ) -> StoreFuture<'a, Option<ProviderRegistrationState>> {
        Box::pin(async move { self.answer(3, None) })
    }
    fn lookup_registered_scope<'a>(&'a self, id: &'a SessionId) -> StoreFuture<'a, Option<Scope>> {
        Box::pin(async move {
            let row = self
                .rows
                .iter()
                .find(|r| String::from(r.target.session_id.clone()) == id.as_str());
            self.answer(
                4,
                row.map(|r| {
                    (
                        r.target.clone(),
                        ProviderRegistrationAttachment {
                            machine_id: SERVICE.parse().unwrap(),
                            organization_id: EPOCH.parse().unwrap(),
                            enrollment_id: CENTRAL.parse().unwrap(),
                            workspace_id: WORKSPACE.parse().unwrap(),
                        },
                        CENTRAL.parse().unwrap(),
                    )
                }),
            )
        })
    }
}
fn record(id: u32, endpoint: &str, ms: i64) -> ProviderSessionRecord {
    let owner = ProviderIdentity::try_human(format!("owner-{id}")).unwrap();
    let target = serde_json::from_value(json!({
        "endpoint": { "serviceId": SERVICE, "endpointId": endpoint },
        "sessionId": format!("s-{id}")
    }))
    .unwrap();
    ProviderSessionRecord {
        account_profile_id: None,
        target,
        working_directory: format!("/work/{id}").try_into().unwrap(),
        desired_state: Default::default(),
        antigravity_account_id: None,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        approver: owner.clone(),
        created_by: owner,
        updated_at_ms: ms,
        resume: Default::default(),
    }
}
fn board(target: &Target) -> SessionRef {
    serde_json::from_value(serde_json::to_value(target).unwrap()).unwrap()
}

struct Scene {
    port: Arc<ReadSchedule>,
    joined: JoinedSessionEventHub,
    session: SessionRef,
    row: ProviderSessionRecord,
}
impl Scene {
    fn new(id: u32, access: Access, rows: Vec<ProviderSessionRecord>, concurrent: bool) -> Self {
        let row = record(id, "cursor-local", i64::from(id));
        let port = Arc::new(ReadSchedule {
            calls: Default::default(),
            access,
            rows,
            load: Default::default(),
        });
        let live = Arc::new(ProviderSessionEventHub::with_capacity(
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            Arc::new(StoreRegistrationScopeLookup::new(port.clone())),
            1 + id as usize % 32,
        ));
        if concurrent {
            port.load.set(Arc::downgrade(&live)).unwrap();
        }
        Self {
            session: board(&row.target),
            row,
            joined: JoinedSessionEventHub::new(live, port.clone()),
            port,
        }
    }
    async fn load(&self) {
        self.joined
            .hub
            .publish(
                self.session.clone(),
                SessionEvent::StateChanged {
                    state: SessionState::Running,
                },
            )
            .await
            .unwrap();
    }
}
fn campaign(
    labels: &[&'static str],
    mut check: impl FnMut(&tokio::runtime::Runtime, u32, usize, &mut ReachTracker),
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = ReachTracker::new(labels);
    let mut cases = 0;
    hegel::Hegel::new(|case| {
        let id = case.draw(gs::integers::<u32>());
        let scenario = case.draw(gs::integers::<usize>().max_value(31));
        check(&runtime, id, scenario, &mut reach);
        cases += 1;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("cases={cases} {reach:?}");
    assert!(cases >= 300);
    reach.assert_all_reached();
}

#[test]
fn s1_inventory_in_store_order_overlays_only_live_rows() {
    campaign(
        &["hidden", "loaded", "cold", "retitled"],
        |runtime, id, flags, reach| {
            runtime.block_on(async {
                let visible = flags & 1 == 0;
                let active = flags & 2 != 0;
                let other = id.wrapping_add(1);
                let first = record(id, "cursor-local", i64::from(id) + 5000);
                let second = record(other, "cursor-local", i64::from(id) + 1000);
                let scene = Scene::new(
                    id,
                    if visible {
                        Access::Visible
                    } else {
                        Access::Denied
                    },
                    vec![first.clone(), second.clone(), record(id, "claude-local", 0)],
                    false,
                );
                let session = scene.session.clone();
                let title = format!("name-{id}");
                if active {
                    scene.load().await;
                    for (item_id, kind, text) in [
                        (
                            "first",
                            SessionItemKind::UserMessage,
                            format!("preview-{id}"),
                        ),
                        (
                            "title",
                            SessionItemKind::SessionInfo,
                            json!({"title":"initial"}).to_string(),
                        ),
                        (
                            "rename",
                            SessionItemKind::SessionInfo,
                            json!({"title":title}).to_string(),
                        ),
                    ] {
                        scene
                            .joined
                            .hub
                            .publish(
                                session.clone(),
                                SessionEvent::ItemStarted {
                                    item: SessionItem {
                                        item_id: item_id.to_owned(),
                                        kind,
                                        text: Some(text),
                                    },
                                },
                            )
                            .await
                            .unwrap();
                    }
                    scene
                        .joined
                        .hub
                        .publish(
                            session.clone(),
                            SessionEvent::SettingsChanged {
                                settings: SessionSettings {
                                    model: Some(format!("model-{id}")),
                                    mode: Some(format!("mode-{flags}")),
                                    effort: None,
                                    config: vec![],
                                },
                            },
                        )
                        .await
                        .unwrap();
                }
                let mut expected = vec![];
                if visible {
                    for (r, loaded) in [(first, active), (second, false)] {
                        expected.push(HubSessionSummary {
                            session: board(&r.target),
                            approver: r.approver.to_board_identity().unwrap(),
                            working_directory: String::from(r.working_directory).into(),
                            updated_at_seconds: if loaded { 0 } else { r.updated_at_ms / 1000 },
                            preview: if loaded {
                                format!("preview-{id}")
                            } else {
                                String::new()
                            },
                            name: loaded.then(|| title.clone()),
                            model: loaded.then(|| format!("model-{id}")),
                            mode: loaded.then(|| format!("mode-{flags}")),
                            state: if loaded {
                                SessionState::Running
                            } else {
                                SessionState::Unloaded
                            },
                        });
                    }
                }
                assert_eq!(
                    scene.joined.sessions(session.endpoint).await.unwrap(),
                    expected
                );
                assert_eq!(scene.port.counts(), [0, 1, 0, 0, 0]);
                reach.mark(if !visible {
                    "hidden"
                } else if active {
                    "loaded"
                } else {
                    "cold"
                });
                if visible && active {
                    reach.mark("retitled");
                }
            })
        },
    );
}

#[test]
fn a_busy_overlay_does_not_hold_the_history_map() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let scene = Scene::new(
            1,
            Access::Visible,
            vec![record(1, "cursor-local", 1)],
            false,
        );
        let held = scene
            .joined
            .hub
            .hold_history_for_test(scene.session.clone())
            .await;
        let mut rows = scene.joined.sessions(scene.session.endpoint.clone());
        assert!(futures_util::poll!(&mut rows).is_pending());
        let mut other = Box::pin(
            scene
                .joined
                .hub
                .attach_or_prepare_live(board(&record(2, "cursor-local", 2).target)),
        );
        assert!(matches!(
            futures_util::poll!(&mut other),
            std::task::Poll::Ready(Ok(_))
        ));
        drop(held);
        assert_eq!(rows.await.unwrap()[0].session, scene.session);
    });
}

#[test]
fn s2_attachment_fences_all_three_success_paths() {
    campaign(
        &[
            "loaded",
            "prepared",
            "concurrent",
            "revoked loaded",
            "revoked prepared",
            "revoked concurrent",
            "absent",
            "denied",
        ],
        |runtime, id, flags, reach| {
            runtime.block_on(async {
                let route = flags % 4;
                let access = if flags & 8 != 0 {
                    Access::Denied
                } else if flags & 4 != 0 {
                    Access::Revoked
                } else {
                    Access::Visible
                };
                let rows = if route == 1 {
                    vec![record(id, "cursor-local", 0)]
                } else {
                    vec![]
                };
                let scene = Scene::new(id, access, rows, route == 2);
                if route == 0 {
                    scene.load().await;
                }
                let result = scene.joined.attach(scene.session.clone()).await;
                let label = if access == Access::Denied || route == 3 {
                    assert!(matches!(result, Err(SessionEventHubError::SessionNotFound)));
                    if route == 3 {
                        assert!(scene.joined.hub.live_state(&scene.session).await.is_none());
                    }
                    if access == Access::Denied {
                        "denied"
                    } else {
                        "absent"
                    }
                } else {
                    assert_eq!(scene.port.counts(), [usize::from(route != 0), 0, 2, 0, 0]);
                    if access == Access::Revoked {
                        assert!(matches!(result, Err(SessionEventHubError::SessionNotFound)));
                        ["revoked loaded", "revoked prepared", "revoked concurrent"][route]
                    } else {
                        let attachment = result.unwrap();
                        assert_eq!(attachment.latest_issued_sequence, u64::from(route != 1));
                        assert_eq!(attachment.snapshot.len(), usize::from(route != 1));
                        ["loaded", "prepared", "concurrent"][route]
                    }
                };
                reach.mark(label);
            })
        },
    );
}

#[tokio::test]
async fn a_store_miss_cannot_expose_a_session_first_published_during_the_read() {
    let scene = Scene::new(0, Access::Visible, vec![], true);
    let state = scene.joined.state(scene.session.clone()).await;
    assert!(matches!(state, Err(SessionEventHubError::SessionNotFound)));
    assert_eq!(
        scene.joined.hub.live_state(&scene.session).await,
        Some(SessionState::Running)
    );
    assert_eq!(
        scene.joined.state(scene.session).await.unwrap(),
        SessionState::Running
    );
}

#[test]
fn s3_state_rechecks_after_a_store_hit() {
    campaign(
        &[
            "cold",
            "absent",
            "live",
            "loaded during read",
            "loaded during miss",
            "denied",
        ],
        |runtime, id, f, reach| {
            runtime.block_on(async {
                let stored = f & 1 != 0;
                let denied = f & 2 != 0;
                let loaded = f & 4 != 0;
                let race = f & 8 != 0;
                let scene = Scene::new(
                    id,
                    if denied {
                        Access::Denied
                    } else {
                        Access::Visible
                    },
                    if stored {
                        vec![record(id, "cursor-local", 1)]
                    } else {
                        vec![]
                    },
                    race,
                );
                if loaded {
                    scene.load().await;
                }
                let state = scene.joined.state(scene.session).await;
                let label = if denied || (!stored && !loaded) {
                    assert!(matches!(state, Err(SessionEventHubError::SessionNotFound)));
                    if denied {
                        "denied"
                    } else if race {
                        "loaded during miss"
                    } else {
                        "absent"
                    }
                } else if loaded || race {
                    assert_eq!(state.unwrap(), SessionState::Running);
                    if loaded { "live" } else { "loaded during read" }
                } else {
                    assert_eq!(state.unwrap(), SessionState::Unloaded);
                    "cold"
                };
                reach.mark(label);
            })
        },
    );
}

#[test]
fn s3_inventory_uses_one_snapshot_and_no_per_row_reads() {
    use collaboration_protocol::{
        NativeSessionScope, NativeSessionSource, NativeSessionView, ProviderSessionListParams,
        ProviderSessionState, ProviderSessionSummary,
    };
    campaign(&["running", "unloaded"], |runtime, id, f, reach| {
        runtime.block_on(async {
            let count = 2 + f % 8;
            let rows = (0..count).map(|index| {
                let session = id.wrapping_add(u32::try_from(index).unwrap());
                record(session, "cursor-local", 10_000 - i64::try_from(index).unwrap())
            }).collect();
            let scene = Scene::new(id, Access::Visible, rows, false);
            scene.load().await;
            let endpoint = scene.row.target.endpoint;
            let description = serde_json::from_value(json!({
                "endpoint": endpoint,
                "label": "Cursor",
                "availability": {"state":"available", "observedAt":"2026-09-26T00:00:00Z"},
                "channels": [{
                    "kind":"externalProvider", "transport":"stdioAcp",
                    "bindingId":"cursor-fixture-binding", "bindingGeneration":7,
                    "runtime":{"provider":"cursor","runtimeName":"fixture"},
                    "capabilities":[{"name":"create","status":"supported","evidence":"advertised"}]
                }]
            })).unwrap();
            let fixture = crate::ApplicationFixture::new(SERVICE, EPOCH)
                .unwrap().with_endpoints(vec![description]).unwrap();
            let inventory = crate::ProviderSessionInventory::new(
                fixture.router_identity(),
                fixture.endpoint_directory(),
                Some(scene.port.clone()),
                Some(scene.joined.hub),
                None, None,
            );
            let request = ProviderSessionListParams {
                endpoint, view: NativeSessionView::Stored, scope: NativeSessionScope::Any,
                source: NativeSessionSource::All, query: None, page_size: 100, cursor: None,
            };
            let result = inventory.list(request, crate::ResultByteBudget::new(1_000_000, 0)).await.unwrap();
            assert_eq!(result.sessions.len(), count);
            for (index, row) in result.sessions.iter().enumerate() {
                let expected = if index == 0 { ProviderSessionState::Running } else { ProviderSessionState::Unloaded };
                assert_eq!(row.target(), &scene.port.rows[index].target);
                assert!(matches!(row, ProviderSessionSummary::HostedProvider { state, .. } if *state == expected));
            }
            assert_eq!(scene.port.counts(), [0,1,0,0,0]);
            reach.mark("running");
            reach.mark("unloaded");
        });
    });
}

#[path = "joined_session_saved_state_test.rs"]
mod saved_state;

#[path = "joined_session_access_test.rs"]
mod access;
