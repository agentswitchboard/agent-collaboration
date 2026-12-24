use super::*;

#[test]
fn s4_skill_view_requires_the_saved_session_and_its_exact_folder() {
    campaign(
        &["match", "folder", "endpoint", "absent", "denied"],
        |runtime, id, f, reach| {
            runtime.block_on(async {
                let route = f % 5;
                let row = record(
                    id,
                    if route == 2 {
                        "claude-local"
                    } else {
                        "cursor-local"
                    },
                    0,
                );
                let scene = Scene::new(
                    id,
                    if route == 4 {
                        Access::Denied
                    } else {
                        Access::Visible
                    },
                    if route == 3 { vec![] } else { vec![row] },
                    false,
                );
                if route == 3 || f & 8 != 0 {
                    scene.load().await;
                }
                if route == 3 {
                    assert_eq!(
                        scene
                            .joined
                            .attach(scene.session.clone())
                            .await
                            .unwrap()
                            .snapshot
                            .len(),
                        1
                    );
                }
                let cwd = if route == 1 {
                    format!("/other/{id}")
                } else {
                    format!("/work/{id}")
                };
                let result = scene.joined.skill_view(scene.session, cwd.into()).await;
                if route == 0 {
                    assert_eq!(
                        result.unwrap().snapshot,
                        session_event_model::SkillView::Unknown
                    );
                } else {
                    assert!(matches!(result, Err(SessionEventHubError::SessionNotFound)));
                }
                reach.mark(["match", "folder", "endpoint", "absent", "denied"][route]);
            })
        },
    );
}

fn message(id: u32) -> RouterUserMessage {
    let text = format!("test {id}");
    RouterUserMessage {
        item_id: format!("item-{id}").parse().unwrap(),
        turn: format!("turn-{id}").parse().unwrap(),
        text: BoundedText::whole(&text),
        sender: "owner".into(),
        display_alias: None,
        body_ref: None,
        first_seen_at_ms: FirstSeenAtMs::try_from(u64::from(id)).unwrap(),
        echo_match_text: text,
    }
}

async fn scenario(id: u32, f: usize) -> (Scene, bool, bool, Access) {
    let loaded = f & 1 != 0;
    let stored = f & 2 != 0;
    let access = [
        Access::Visible,
        Access::Denied,
        Access::Revoked,
        Access::Failed,
    ][(f / 4) % 4];
    let scene = Scene::new(
        id,
        access,
        if stored {
            vec![record(id, "cursor-local", 1)]
        } else {
            vec![]
        },
        false,
    );
    if loaded {
        scene.load().await;
    }
    (scene, loaded, stored, access)
}

#[test]
fn s5_follow_checks_visibility_once_and_prepares_only_saved_histories() {
    campaign(
        &[
            "loaded",
            "stored",
            "missing",
            "denied",
            "late denial",
            "failed",
        ],
        |runtime, id, f, reach| {
            runtime.block_on(async {
                let (scene, loaded, stored, access) = scenario(id, f).await;
                let result = scene.joined.follow_typed_items(scene.session.clone()).await;
                let label = match access {
                    Access::Failed => {
                        assert!(matches!(result, Err(SessionEventHubError::Unavailable)));
                        "failed"
                    }
                    Access::Denied => {
                        assert!(matches!(result, Err(SessionEventHubError::SessionNotFound)));
                        "denied"
                    }
                    _ if !loaded && !stored => {
                        assert!(matches!(result, Err(SessionEventHubError::SessionNotFound)));
                        assert!(scene.joined.hub.live_state(&scene.session).await.is_none());
                        "missing"
                    }
                    Access::Visible | Access::Revoked => {
                        assert!(result.unwrap().snapshot.items.is_empty());
                        assert_eq!(scene.port.counts(), [usize::from(!loaded), 0, 1, 0, 0]);
                        assert_eq!(
                            scene.joined.hub.live_state(&scene.session).await,
                            Some(if loaded {
                                SessionState::Running
                            } else {
                                SessionState::Unloaded
                            })
                        );
                        if access == Access::Revoked {
                            "late denial"
                        } else if loaded {
                            "loaded"
                        } else {
                            "stored"
                        }
                    }
                };
                reach.mark(label);
            })
        },
    );
}

#[test]
fn s5_placement_requires_visible_loaded_history() {
    campaign(
        &["placed", "denied loaded", "cold", "absent", "failed"],
        |runtime, id, f, reach| {
            runtime.block_on(async {
                let (scene, loaded, stored, access) = scenario(id, f).await;
                let msg = message(id);
                let result = scene
                    .joined
                    .place_router_user_message(&scene.session, msg.clone())
                    .await;
                let label = if access == Access::Failed {
                    assert!(matches!(result, Err(SessionEventHubError::Unavailable)));
                    "failed"
                } else if !loaded || access == Access::Denied {
                    assert!(matches!(result, Err(SessionEventHubError::SessionNotFound)));
                    if loaded {
                        assert!(
                            scene
                                .joined
                                .hub
                                .typed_items_snapshot_live(&scene.session)
                                .await
                                .unwrap()
                                .items
                                .is_empty()
                        );
                        "denied loaded"
                    } else if stored {
                        "cold"
                    } else {
                        "absent"
                    }
                } else {
                    assert_eq!(result.unwrap().id, msg.item_id);
                    assert_eq!(
                        scene
                            .joined
                            .hub
                            .typed_items_snapshot_live(&scene.session)
                            .await
                            .unwrap()
                            .items[0]
                            .id,
                        msg.item_id
                    );
                    "placed"
                };
                reach.mark(label);
            })
        },
    );
}

#[test]
fn s6_scope_projects_both_ids_or_neither() {
    campaign(&["found", "missing", "error"], |runtime, id, f, reach| {
        runtime.block_on(async {
            let route = f % 3;
            let scene = Scene::new(
                id,
                if route == 2 {
                    Access::Failed
                } else {
                    Access::Visible
                },
                vec![record(id, "cursor-local", 1)],
                false,
            );
            let requested = if route == 1 {
                format!("missing-{id}")
            } else {
                format!("s-{id}")
            };
            let scope = StoreRegistrationScopeLookup::new(scene.port.clone())
                .lookup_registered_scope(&requested.parse().unwrap())
                .await;
            assert_eq!(
                scope,
                (route == 0).then(|| (CENTRAL.parse().unwrap(), WORKSPACE.parse().unwrap()))
            );
            assert_eq!(scene.port.counts(), [0, 0, 0, 0, 1]);
            reach.mark(["found", "missing", "error"][route]);
        })
    });
}

#[tokio::test]
async fn typed_reads_reject_denied_history_and_never_prepare_a_cold_session() {
    for (loaded, access) in [
        (true, Access::Denied),
        (false, Access::Visible),
        (true, Access::Visible),
    ] {
        let scene = Scene::new(8, access, vec![record(8, "cursor-local", 1)], false);
        if loaded {
            scene.load().await;
        }
        let hub = &scene.joined;
        let s = &scene.session;
        let snapshot = hub.typed_items_snapshot(s.clone()).await;
        let subscription = hub.subscribe_typed_items(s.clone()).await;
        let correlation = hub
            .typed_item_correlation(s.clone(), &message(8).item_id)
            .await;
        if loaded && access == Access::Visible {
            assert!(snapshot.unwrap().items.is_empty());
            assert!(subscription.unwrap().snapshot.items.is_empty());
            assert_eq!(correlation.unwrap(), None);
        } else {
            assert!(matches!(
                snapshot,
                Err(SessionEventHubError::SessionNotFound)
            ));
            assert!(matches!(
                subscription,
                Err(SessionEventHubError::SessionNotFound)
            ));
            assert!(matches!(
                correlation,
                Err(SessionEventHubError::SessionNotFound)
            ));
        }
        assert_eq!(hub.hub.live_state(s).await.is_some(), loaded);
    }
}

#[tokio::test]
async fn every_joined_operation_reports_storage_failure() {
    let scene = Scene::new(9, Access::Failed, vec![], false);
    scene.load().await;
    let hub = &scene.joined;
    let s = &scene.session;
    let errors = [
        hub.sessions(s.endpoint.clone()).await.err(),
        hub.state(s.clone()).await.err(),
        hub.attach(s.clone()).await.err(),
        hub.skill_view(s.clone(), "/work/9".into()).await.err(),
        hub.typed_items_snapshot(s.clone()).await.err(),
        hub.subscribe_typed_items(s.clone()).await.err(),
        hub.typed_item_correlation(s.clone(), &message(9).item_id)
            .await
            .err(),
        hub.follow_typed_items(s.clone()).await.err(),
        hub.place_router_user_message(s, message(9)).await.err(),
    ];
    for error in errors {
        assert!(matches!(error, Some(SessionEventHubError::Unavailable)));
    }
}
