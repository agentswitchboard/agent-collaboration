//! Actual renderer/event proof for machine choices and modal input ownership.
use crate::session_picker::test_support::*;
use agent_session_inventory::sessions::RouterRegistryRead;
use futures_util::StreamExt;
use iocraft::KeyCode;
use iocraft::KeyEventKind;
use iocraft::KeyModifiers;
use std::time::Duration;

fn control_key(character: char) -> TerminalEvent {
    let mut event = KeyEvent::new(KeyEventKind::Press, KeyCode::Char(character));
    event.modifiers = KeyModifiers::CONTROL;
    TerminalEvent::Key(event)
}

fn key(code: KeyCode) -> TerminalEvent {
    TerminalEvent::Key(KeyEvent::new(KeyEventKind::Press, code))
}

pub(crate) fn configured_request()
-> Result<SessionsPickerRequest, agent_session_inventory::sessions::RouterRegistryError> {
    let mut request = picker_request();
    request.router_registry = RouterRegistryRead::Ready(
        agent_session_inventory::sessions::router_connection_registry::RouterConnectionRegistry::parse(
            r#"{
            "version":1,"routers":[{"name":"Sunbook",
            "connection":{"kind":"remote","serviceId":"00000000-0000-4000-8000-000000000001",
                "mcpUrl":"https://machine.example.invalid:443/mcp/session",
                "nativeCodex":{"address":"wss://machine.example.invalid:443/"}},
            "defaultRemoteCwd":"/remote/only/project"}]
        }"#,
        )?,
    );
    Ok(request)
}

#[tokio::test]
async fn individual_machine_switch_reads_and_publishes_only_its_bound_source() {
    use agent_session_inventory::source_inventory_request::PickerSourceContext;
    use agent_session_inventory::source_inventory_request::SourceInventoryResult;
    let mut request = configured_request().unwrap();
    request.root = SessionsPickerRoot::Any;
    let endpoint: collaboration_client::protocol::EndpointRef = serde_json::from_value(
        serde_json::json!({"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"source-native"}),
    ).unwrap();
    let expected_endpoint = endpoint.clone();
    let loader: SessionsPickerRecordLoader = Arc::new(move |request| {
        let endpoint = endpoint.clone();
        Box::pin(async move {
            if !matches!(
                request.source_context,
                PickerSourceContext::ConfiguredHosted(_)
            ) {
                futures_util::future::pending::<()>().await;
            }
            let mut row = picker_record(
                "source-only-id",
                "Source-only result",
                "/source/only",
                "codex-router",
                "cli",
            )
            .with_hosted_codex(&endpoint);
            row.provenance =
                agent_session_inventory::sessions::SessionRowProvenance::ObservedHosted;
            row.normalized_cwd = None;
            SourceInventoryResult::Ready {
                progress: agent_session_inventory::source_inventory_request::InventoryPageProgress::Complete,
                request,
                binding: Some(
                    agent_session_inventory::source_inventory_binding::SourceInventoryBinding::native_fixture(
                        endpoint,
                    ),
                ),
                snapshot: observed_records(vec![row]),
            }
        })
    });
    let mut outcome = None;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender.send(key(KeyCode::F(2))).unwrap();
    let input = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        let mut picker = element! { SessionsPickerComponent(request, record_loader: Some(loader), width: 130usize, height: 40usize, selected_outcome_out: &mut outcome) };
        let canvases = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));
        tokio::pin!(canvases);
        let mut selected = false;
        let mut activated = false;
        let mut frames = Vec::new();
        while let Some(canvas) = canvases.next().await {
            let text = canvas.to_string();
            if !selected && text.contains("Choose machine") {
                sender.send(key(KeyCode::Enter)).unwrap();
                selected = true;
                sender.send(key(KeyCode::Down)).unwrap();
                sender.send(key(KeyCode::Down)).unwrap();
                sender.send(key(KeyCode::Enter)).unwrap();
            }
            if !activated && text.contains("sessions · Sunbook") && text.contains("Source-only result") {
                activated = true;
                sender.send(key(KeyCode::Home)).unwrap();
                sender.send(resume_key()).unwrap();
            }
            frames.push(text);
        }
        frames
    }).await.expect("individual source must publish through the existing loader before activation");
    assert!(
        frames
            .iter()
            .any(|frame| frame.contains("sessions · Sunbook")
                && frame.contains("Source-only result"))
    );
    let Some(SessionsPickerOutcome::ResumeSession(selection)) = outcome else {
        panic!("source row must resume");
    };
    assert_eq!(selection.session_id(), "source-only-id");
    assert_eq!(
        selection.identity,
        agent_session_inventory::sessions::SessionPickerIdentity::HostedCodex(
            collaboration_client::protocol::SessionRef {
                endpoint: expected_endpoint,
                session_id: "source-only-id".to_owned().try_into().unwrap()
            }
        )
    );
}

#[tokio::test]
async fn all_view_reports_each_loading_and_rejected_source_without_empty_success() {
    let loader: SessionsPickerRecordLoader = Arc::new(|request| {
        Box::pin(async move {
            if matches!(
                request.source_context,
                agent_session_inventory::source_inventory_request::PickerSourceContext::DefaultHosted
            ) {
                futures_util::future::pending::<()>().await;
            }
            agent_session_inventory::source_inventory_request::SourceInventoryResult::Rejected {
            request, reason: agent_session_inventory::source_inventory_request::SourceInventoryRejection::EndpointUnqualified,
        }
        })
    });
    let mut outcome = Option::<SessionsPickerOutcome>::None;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender.send(key(KeyCode::F(2))).unwrap();
    let input = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        let mut picker = element! { SessionsPickerComponent(request: configured_request().unwrap(), record_loader: Some(loader), width: 130usize, height: 40usize, selected_outcome_out: &mut outcome) };
        let canvases = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));
        tokio::pin!(canvases);
        let mut opened = false;
        let mut frames = Vec::new();
        while let Some(canvas) = canvases.next().await {
            let text = canvas.to_string();
            if !opened && text.contains("Choose machine") {
                sender.send(key(KeyCode::Enter)).unwrap();
                opened = true;
                sender.send(key(KeyCode::Down)).unwrap();
                sender.send(key(KeyCode::Enter)).unwrap();
            }
            if text.contains("This machine: Loading") && text.contains("Sunbook: Unavailable") {
                sender.send(control_key('c')).unwrap();
            }
            frames.push(text);
        }
        frames
    }).await.expect("each source must expose loading or unavailable status within bounded render wait");
    assert!(
        frames
            .iter()
            .any(|frame| frame.contains("This machine: Loading")
                && frame.contains("Sunbook: Unavailable"))
    );
    assert_eq!(outcome, None);
}

#[tokio::test]
async fn all_view_renders_qualified_alias_labels_from_simulated_bound_source_replies() {
    use agent_session_inventory::source_inventory_request::PickerSourceContext;
    use agent_session_inventory::source_inventory_request::SourceInventoryResult;
    let mut request = configured_request().unwrap();
    request.root = SessionsPickerRoot::Any;
    let RouterRegistryRead::Ready(registry) = &mut request.router_registry else {
        panic!("registry");
    };
    registry.routers[0].name = "Primary machine".to_owned().try_into().unwrap();
    let mut alias = registry.routers[0].clone();
    alias.name = "Second alias".to_owned().try_into().unwrap();
    registry.routers.push(alias);
    let loader: SessionsPickerRecordLoader = Arc::new(|request| {
        Box::pin(async move {
            let PickerSourceContext::ConfiguredHosted(profile) = &request.source_context else {
                return SourceInventoryResult::Ready {
                    progress: agent_session_inventory::source_inventory_request::InventoryPageProgress::Complete,
                    binding: None,
                    request,
                    snapshot: observed_records(vec![]),
                };
            };
            let endpoint: collaboration_client::protocol::EndpointRef = serde_json::from_value(serde_json::json!({
            "serviceId":String::from(profile.service_id.clone()),"endpointId":"source-native"
        })).unwrap();
            let records = if profile.name.as_str() == "Primary machine" {
                vec![]
            } else {
                let mut row = picker_record(
                    "shared-source-id",
                    "Bound source row",
                    "/source/project",
                    "codex-router",
                    "cli",
                )
                .with_hosted_codex(&endpoint);
                row.provenance =
                    agent_session_inventory::sessions::SessionRowProvenance::ObservedHosted;
                row.normalized_cwd = None;
                vec![row]
            };
            SourceInventoryResult::Ready {
                progress: agent_session_inventory::source_inventory_request::InventoryPageProgress::Complete,
                binding: Some(
                    agent_session_inventory::source_inventory_binding::SourceInventoryBinding::native_fixture(
                        endpoint,
                    ),
                ),
                request,
                snapshot: observed_records(records),
            }
        })
    });
    let mut outcome = Option::<SessionsPickerOutcome>::None;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender.send(key(KeyCode::F(2))).unwrap();
    let input = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        let mut picker = element! { SessionsPickerComponent(request, record_loader: Some(loader), width: 160usize, height: 40usize, selected_outcome_out: &mut outcome) };
        let canvases = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));
        tokio::pin!(canvases);
        let mut opened = false;
        let mut frames = Vec::new();
        while let Some(canvas) = canvases.next().await {
            let text = canvas.to_string();
            if !opened && text.contains("Choose machine") {
                sender.send(key(KeyCode::Enter)).unwrap();
                opened = true;
                sender.send(key(KeyCode::Down)).unwrap();
                sender.send(key(KeyCode::Enter)).unwrap();
            }
            if text.contains("Primary machine (also: Second alias)") && text.contains("Bound source row") {
                sender.send(control_key('c')).unwrap();
            }
            frames.push(text);
        }
        frames
    }).await.expect("bound alias row must be visible within bounded render wait");
    assert!(
        frames
            .iter()
            .any(|frame| frame.contains("Primary machine (also: Second alias)"))
    );
    assert_eq!(outcome, None);
}

async fn render_events(
    request: SessionsPickerRequest,
    events: Vec<TerminalEvent>,
) -> Result<(Vec<String>, Option<SessionsPickerOutcome>), tokio::time::error::Elapsed> {
    let mut outcome = Option::<SessionsPickerOutcome>::None;
    let (send_event, receive_event) = tokio::sync::mpsc::unbounded_channel();
    let mut remaining = events.into_iter();
    if let Some(event) = remaining.next() {
        let _ = send_event.send(event);
    }
    let input = futures_util::stream::unfold(receive_event, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        let mut picker = element! {
            SessionsPickerComponent(request, width: 100usize, height: 40usize, selected_outcome_out: &mut outcome)
        };
        let canvases = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));
        tokio::pin!(canvases);
        let mut frames = Vec::new();
        while let Some(canvas) = canvases.next().await {
            frames.push(canvas.to_string());
            if let Some(event) = remaining.next() {
                let _ = send_event.send(event);
            }
        }
        frames
    }).await?;
    Ok((frames, outcome))
}

#[tokio::test]
async fn machine_selector_does_not_let_new_fork_search_or_reload_act_through_it() {
    let mut alt_enter = KeyEvent::new(KeyEventKind::Press, KeyCode::Enter);
    alt_enter.modifiers = KeyModifiers::ALT;
    let mut outcome = Option::<SessionsPickerOutcome>::None;
    let (send_event, receive_event) = tokio::sync::mpsc::unbounded_channel();
    send_event.send(control_key('g')).unwrap();
    let input = futures_util::stream::unfold(receive_event, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        let mut picker = element! {
            SessionsPickerComponent(request: picker_request(), width: 100usize, height: 40usize,
                selected_outcome_out: &mut outcome)
        };
        let canvases = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));
        tokio::pin!(canvases);
        let mut opened = false;
        let mut frames = Vec::new();
        while let Some(canvas) = canvases.next().await {
            let text = canvas.to_string();
            if !opened && text.contains("Choose machine") {
                opened = true;
                // Inert input produces no render acknowledgement; send it before the observed back/exit.
                for event in [
                    control_key('n'),
                    TerminalEvent::Key(alt_enter.clone()),
                    key(KeyCode::Char('x')),
                    control_key('r'),
                    key(KeyCode::Esc),
                    control_key('c'),
                ] {
                    send_event.send(event).unwrap();
                }
            }
            frames.push(text);
        }
        frames
    })
    .await
    .unwrap();
    assert_eq!(
        outcome, None,
        "without a registry, any leaked Ctrl+N would create a default action"
    );
    assert!(frames.iter().any(|frame| frame.contains("Choose machine")));
    assert!(frames.iter().all(|frame| !frame.contains("Client: [x]")));
}

#[tokio::test]
async fn selecting_all_reports_unqualified_sources_instead_of_empty_success() {
    let (frames, outcome) = render_events(
        configured_request().unwrap(),
        vec![
            key(KeyCode::F(2)),
            key(KeyCode::Enter),
            key(KeyCode::Down),
            key(KeyCode::Enter),
            control_key('c'),
        ],
    )
    .await
    .unwrap();
    assert_eq!(outcome, None);
    assert!(frames.iter().any(|frame| {
        frame
            .lines()
            .any(|row| row.contains("Menu") && row.contains("· All machines"))
    }));
    assert!(
        frames
            .iter()
            .any(|frame| frame.contains("Partial view") && frame.contains("Sunbook"))
    );
}

#[tokio::test]
async fn unavailable_machine_keeps_the_previous_view_and_cannot_fall_back_to_new() {
    let (frames, outcome) = render_events(
        configured_request().unwrap(),
        vec![
            control_key('g'),
            key(KeyCode::Enter),
            key(KeyCode::Down),
            key(KeyCode::Down),
            key(KeyCode::Enter),
            key(KeyCode::Esc),
            control_key('c'),
        ],
    )
    .await
    .unwrap();
    assert_eq!(outcome, None);
    assert!(
        frames
            .iter()
            .any(|frame| frame.contains("previous view retained"))
    );
    assert!(frames.iter().rev().any(|frame| {
        frame
            .lines()
            .any(|row| row.contains("Menu") && row.contains("· This machine"))
    }));
}

#[tokio::test]
async fn named_new_uses_configured_remote_cwd_and_cannot_create_before_route_qualification() {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let events = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let mut outcome: Option<SessionsPickerOutcome> = None;
    let mut phase = 0;
    let mut last = String::new();
    {
        let mut picker = element!(SessionsPickerComponent(request:configured_request().unwrap(),width:100usize,height:40usize,selected_outcome_out:&mut outcome));
        let frames = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(events));
        tokio::pin!(frames);
        let journey = async {
            while let Some(canvas) = frames.next().await {
                let text = canvas.to_string();
                if phase == 0 {
                    sender.send(control_key('n')).unwrap();
                    phase = 1;
                } else if phase == 1 && text.contains("New session") {
                    for code in [KeyCode::Tab, KeyCode::Enter] {
                        sender.send(key(code)).unwrap();
                    }
                    phase = 2;
                } else if phase == 2
                    && text.contains("Filter:")
                    && text.contains("/remote/only/project")
                    && {
                        // T4: the wrapped reason belongs to the dropdown, which
                        // may extend below its parent New dialog.
                        let body = dialog_text(&text, dialog_bounds(&text, "Filter:"));
                        let lines = body
                            .lines()
                            .map(|line| line.trim().trim_end_matches(['│', '┃']).trim())
                            .collect::<Vec<_>>()
                            .join(" ");
                        lines
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .contains("no session created")
                    }
                {
                    for event in [
                        key(KeyCode::Down),
                        key(KeyCode::Enter),
                        key(KeyCode::Esc),
                        control_key('c'),
                    ] {
                        sender.send(event).unwrap();
                    }
                    phase = 3;
                }
                last = text;
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(2), journey).await;
        assert!(result.is_ok(), "phase={phase}: {last}");
    }
    assert_eq!(phase, 3, "{last}");
    assert_eq!(
        outcome, None,
        "unavailable remote cannot fall back to local New"
    );
}

#[tokio::test]
async fn tab_and_enter_open_machine_control_while_control_enter_resumes() {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender.send(key(KeyCode::Tab)).unwrap();
    sender.send(key(KeyCode::Enter)).unwrap();
    // R13/T2: resolve Machine's current order after the real menu opens.
    let observed_stack = Arc::new(Mutex::new(
        None::<agent_collaboration_tui::surfaces::surface_handle::SurfaceStackHandle>,
    ));
    let stack_observer = observed_stack.clone();
    let mut menu_navigated = false;
    let input = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let mut outcome: Option<SessionsPickerOutcome> = None;
    let observed=tokio::time::timeout(Duration::from_secs(2),async {
        let mut picker=element! {SessionsPickerComponent(request:picker_request(),width:120usize,height:36usize,selected_outcome_out:&mut outcome,surface_observer:move |(stack,_)|*stack_observer.lock().unwrap()=Some(stack))};
        let frames=picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));tokio::pin!(frames);
        let mut observed=false;
        while let Some(canvas)=frames.next().await {
            let stack=observed_stack.lock().unwrap().unwrap();
            if !menu_navigated&&stack.snapshot().overlays().last().is_some_and(|overlay|overlay.kind==agent_collaboration_tui::surfaces::surface_stack::OverlayKind::Menu) {
                let distance=agent_collaboration_tui::controls::ActionProjections::from_registry(&stack.snapshot().top().actions).menu.iter().position(|item|item.id.as_str()=="machine").expect("actual Machine menu position");
                for _ in 0..distance {sender.send(key(KeyCode::Down)).unwrap();}
                sender.send(key(KeyCode::Enter)).unwrap();
                menu_navigated=true;
            }
            if !observed&&canvas.to_string().contains("Choose machine") {
                sender.send(key(KeyCode::Enter)).unwrap();
                observed=true;sender.send(key(KeyCode::Esc)).unwrap();sender.send(control_key('c')).unwrap();
            }
        }
        observed
    }).await.unwrap();
    assert!(
        observed,
        "Tab then Enter must display the control before cancellation"
    );
    assert_eq!(outcome, None);
    let (_, outcome) = render_events(picker_request(), vec![resume_key()])
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        Some(SessionsPickerOutcome::ResumeSession(_))
    ));
}

#[tokio::test]
async fn configured_machine_renderer_reads_real_mcp_sqlite_rows_without_launching() {
    use agent_session_inventory::source_inventory_request::PickerSourceContext;
    use agent_session_inventory::test_support::source_api_fixture::SourceApiFixture;
    let source = SourceApiFixture::start("00000000-0000-4000-8000-000000000006", "api-model").await;
    let source_request = source.request("API machine");
    let PickerSourceContext::ConfiguredHosted(profile) = source_request.source_context else {
        panic!("configured source fixture");
    };
    let mut request = picker_request();
    request.root = source_request.query.root;
    request.provider = source_request.query.provider;
    request.source = source_request.query.source;
    request.sort = source_request.query.sort;
    request.router_registry = RouterRegistryRead::Ready(
        agent_session_inventory::sessions::router_connection_registry::RouterConnectionRegistry {
            routers: vec![profile],
        },
    );
    let loader = source.loader();
    let mut outcome: Option<SessionsPickerOutcome> = None;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender.send(key(KeyCode::F(2))).unwrap();
    let input = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|event| (event, receiver))
    });
    let mut last_frame = String::new();
    let observed = tokio::time::timeout(Duration::from_secs(2), async {
        let mut picker = element! { SessionsPickerComponent(request, record_loader: Some(loader), width: 160usize, height: 40usize, selected_outcome_out: &mut outcome) };
        let canvases = picker.mock_terminal_render_loop(MockTerminalConfig::with_events(input));
        tokio::pin!(canvases);
        let mut chosen = false;
        let mut observed = false;
        while let Some(canvas) = canvases.next().await {
            let text = canvas.to_string();
            last_frame = text.clone();
            if !chosen && text.contains("Choose machine") {
                sender.send(key(KeyCode::Enter)).unwrap();
                chosen = true;
                sender.send(key(KeyCode::Down)).unwrap();
                sender.send(key(KeyCode::Down)).unwrap();
                sender.send(key(KeyCode::Enter)).unwrap();
            }
            if !observed && text.contains("sessions · API machine") && text.contains("Source session") {
                if text.contains("Session ID: shared-source-id") {
                    observed = true;
                    sender.send(control_key('c')).unwrap();
                } else {
                    sender.send(key(KeyCode::Home)).unwrap();
                }
            }
        }
        observed
    }).await.unwrap_or_else(|_| panic!("production loader renderer deadline; last frame: {last_frame}"));
    assert!(observed);
    assert!(
        outcome.is_none(),
        "read proof must not select a launch outcome"
    );
    source.finish().await;
}

#[cfg(test)]
pub(crate) mod picker_all_status_test;

#[cfg(test)]
pub(crate) mod picker_progressive_read_test;

#[cfg(test)]
pub(crate) mod picker_restoration_test;
