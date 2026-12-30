use super::*;
#[tokio::test]
async fn claude_sdk_delivers_a_ten_mib_image_and_pdf() {
    let (mut stack, ticket, session) = Box::pin(live()).await;
    Box::pin(verify_file_delivery(
        &stack, &ticket, &session, false, false,
    ))
    .await;
    stack.stop().await;
}

#[tokio::test]
async fn cursor_attachment_keeps_the_image_and_pdf_over_acp() {
    let mut stack = V10Stack::start_client_offers().await;
    let target = super::super::live_session::create_for_endpoint(
        &stack.supervisor(),
        &stack.session,
        stack.work_directory(),
        stack.owner(),
        "019f0000-0000-7000-8000-00000000df91",
        None,
        "cursor-local",
    )
    .await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.reader = super::super::read_client::DirectReader::unix_socket(
        &stack.work_directory().join("c/control.sock"),
    );
    stack.inspect_when_ready(&ticket).await;
    let session = String::from(target.session_id);
    Box::pin(verify_file_delivery(&stack, &ticket, &session, false, true)).await;
    stack.stop().await;
}

#[tokio::test]
async fn upload_to_a_saved_fork_restores_before_staging_and_delivers_over_sdk() {
    let (mut stack, ticket, parent) = Box::pin(live()).await;
    let fork = submit(
        &stack,
        &ticket,
        &parent,
        54,
        Action::ForkSession { cut_item_id: None },
    )
    .await;
    assert_eq!(fork["kind"], "forked");
    let session = fork["child"]["sessionId"].as_str().unwrap();
    Box::pin(verify_file_delivery(&stack, &ticket, session, true, false)).await;
    stack.stop().await;
}

async fn verify_file_delivery(
    stack: &V10Stack,
    ticket: &str,
    session: &str,
    cold: bool,
    cursor: bool,
) {
    use serde_json::json;
    std::fs::write(stack.work_directory().join("daily-file.txt"), "hello")
        .expect("create searchable file");
    let address = stack.address_of(session);
    let call = async |tool: &str, args: Value| {
        stack
            .reader
            .call(tool, &args, Some(ticket))
            .await
            .expect("ticketed session tool")
            .structured()
    };
    let found = call(
        "session_files_find",
        json!({"address":address,"readVersion":2,"kind":"file","limit":10,"query":"daily-file"}),
    )
    .await;
    assert_eq!(found["entries"][0]["path"], "daily-file.txt", "{found}");
    let inspect = json!({"address":address,"readVersion":2});
    if cold {
        let before = call("session_capabilities", inspect.clone()).await;
        assert_eq!(before["state"], "notLoaded");
        assert_eq!(before["can"]["attach"]["no"], "notLoaded");
    }
    let mut parts = Vec::new();
    let large = !cold && !cursor;
    let picture = if large {
        // PNG signature followed by zeros, exactly 10 MiB decoded.
        let encoded = (10_usize * 1024 * 1024).div_ceil(3) * 4;
        format!("iVBORw0KGgoA{}==", "A".repeat(encoded - 14))
    } else {
        "iVBORw0KGgo=".to_owned()
    };
    for (request_id, name, media, piece) in [
        (
            "019f0000-0000-7000-8000-00000000df51",
            "shot.png",
            "image/png",
            picture.as_str(),
        ),
        (
            "019f0000-0000-7000-8000-00000000df52",
            "book.pdf",
            "application/pdf",
            "JVBERi0=",
        ),
    ] {
        let stage=call("session_command_stage_begin",json!({
            "address":address,"readVersion":2,"requestId":request_id,"expiresAtMs":u64::MAX,"verb":{"kind":"attachment"},
            "settings":{},"encodedLen":piece.len(),"sha256Hex":switchboard_session_command_service::sha256_hex(piece.as_bytes()),"mediaType":media,"name":name,"isText":false
        })).await;
        assert_eq!(stage["kind"], "staging", "{stage}");
        if parts.is_empty() {
            let loaded = call("session_capabilities", inspect.clone()).await;
            assert_eq!(loaded["state"], "loaded");
            assert_eq!(loaded["can"]["attach"]["yes"], true);
            assert_eq!(loaded["attachments"]["measured"], !cursor);
            assert_eq!(loaded["attachments"]["maxBytes"], 10 * 1024 * 1024);
            let types = loaded["attachments"]["mediaTypes"]
                .as_array()
                .expect("types");
            assert!(types.contains(&json!("application/pdf")));
        }
        let mut offset = 0;
        for chunk in piece
            .as_bytes()
            .chunks(switchboard_session_calls::STAGE_PIECE_MAX_BYTES)
        {
            let append = call(
                "session_command_stage_append",
                json!({
                    "address":address,"readVersion":2,"stageId":stage["stageId"],"offset":offset,
                    "piece":std::str::from_utf8(chunk).expect("base64")
                }),
            )
            .await;
            offset += chunk.len();
            assert_eq!(append["receivedBytes"], offset, "{append}");
        }
        let stored = call(
            "session_command_stage_finalize",
            json!({"address":address,"readVersion":2,"stageId":stage["stageId"]}),
        )
        .await;
        parts.push(PromptPart::Attachment {
            attachment_id: serde_json::from_value(stored["attachmentId"].clone())
                .expect("stored attachment ID"),
        });
    }
    parts.push(PromptPart::Text {
        text: "verify the attached pair".into(),
    });
    let started = submit(
        stack,
        ticket,
        session,
        53,
        Action::AutoPrompt {
            parts,
            settings: PromptSettings::unchanged(),
        },
    )
    .await;
    assert_eq!(started["kind"], "started", "{started}");
    // The peer writes its receipt synchronously before it answers this turn.
    // A watch also covers a reply that beat the return from submit.
    let turn =
        uuid::Uuid::parse_str(started["turnId"].as_str().expect("started turn")).expect("turn ID");
    let (_, mut snapshots, _) = stack
        .supervisor()
        .session_snapshots_for_id(session.to_owned().try_into().expect("session ID"))
        .find(|(target, _, _)| {
            String::from(target.endpoint.endpoint_id.clone())
                == if cursor {
                    "cursor-local"
                } else {
                    "claude-local"
                }
        })
        .expect("the prompt has a session owner");
    snapshots
        .wait_for(|snapshot| {
            snapshot
                .last_live_turn
                .as_ref()
                .is_some_and(|ended| ended.turn.0 == turn)
        })
        .await
        .expect("owner stopped before the attachment turn ended");
    let frames = if cursor {
        read_agent_frames(&stack.work_directory().join("cursor-offers"))
    } else {
        agent_methods(stack)
    };
    let frame = frames
        .into_iter()
        .find(|row| {
            if cursor {
                row["method"] == "fixture/file-prompt"
            } else {
                row["method"] == "prompt" && row["prompt"][0]["text"] == "verify the attached pair"
            }
        })
        .expect("agent received the prompt");
    let blocks = &frame["prompt"];
    assert_eq!(blocks[0]["text"], "verify the attached pair");
    assert_eq!(blocks[1]["type"], "image");
    if large {
        assert_eq!(blocks[1]["verifiedBytes"], 10 * 1024 * 1024);
    } else if cursor {
        assert_eq!(blocks[1]["data"], "iVBORw0KGgo=");
    } else {
        assert_eq!(blocks[1]["source"]["data"], "iVBORw0KGgo=");
    }
    if cursor {
        assert_eq!(blocks[2]["resource"]["blob"], "JVBERi0=");
    } else {
        assert_eq!(blocks[2]["type"], "document");
        assert_eq!(blocks[2]["source"]["media_type"], "application/pdf");
        assert_eq!(blocks[2]["source"]["data"], "JVBERi0=");
    }
}

#[tokio::test]
async fn client_catalogue_changes_refusals_and_closed_state_cross_the_acp_wire() {
    use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
    use serde_json::json;
    let mut stack = V10Stack::start_client_offers().await;
    let target = super::super::live_session::create_for_endpoint(
        &stack.supervisor(),
        &stack.session,
        stack.work_directory(),
        stack.owner(),
        "019f0000-0000-7000-8000-00000000df61",
        None,
        "cursor-local",
    )
    .await;
    let session = String::from(target.session_id.clone());
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.reader = super::super::read_client::DirectReader::unix_socket(
        &stack.work_directory().join("c/control.sock"),
    );
    stack.inspect_when_ready(&ticket).await;
    let address = stack.address_of(&session);
    let call = async |tool: &str, args: Value| {
        stack
            .reader
            .call(tool, &args, Some(&ticket))
            .await
            .unwrap()
            .structured()
    };
    let inspect = json!({"address":address,"readVersion":2});
    let options = json!({"workspaceId":SESSION_WORKSPACE,"readVersion":2});
    let models = |v: &Value| {
        v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["agentProgram"] == "cursor")
            .unwrap()["models"]
            .clone()
    };
    let initial = call("session_start_options", options.clone()).await;
    assert_eq!(models(&initial).as_array().unwrap().len(), 2);
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000df62",
        "refresh client catalogue",
    )
    .await;
    let live = call("session_capabilities", inspect.clone()).await;
    let updated = call("session_start_options", options.clone()).await;
    assert_eq!(live["models"][2]["id"], "redirect", "{live}");
    assert_eq!(models(&updated), live["models"]);
    assert_eq!(live["current"]["effort"], "low", "{live}");
    assert_eq!(live["models"][0]["efforts"], json!(["low"]), "{live}");
    for (changes, field, actual) in [
        (
            json!({"model":"redirect","effort":"high","mode":"plan"}),
            "model",
            "new",
        ),
        (json!({"effort":"high","mode":"plan"}), "effort", "low"),
        (json!({"mode":"plan"}), "mode", "ask"),
    ] {
        let mut args = inspect.clone();
        args.as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        let refused = call("session_settings_change", args).await;
        assert_eq!(refused["refused"]["reason"], "agentRefused", "{refused}");
        assert_eq!(refused["refused"]["setting"], field);
        assert_eq!(refused["applied"], json!({}));
        assert_eq!(refused["current"][field], actual, "{refused}");
        if field == "model" {
            assert_eq!(refused["current"]["effort"], "medium", "{refused}");
            let readback = call("session_capabilities", inspect.clone()).await;
            assert_eq!(readback["current"]["effort"], "medium", "{readback}");
            assert_eq!(
                readback["models"][1]["efforts"],
                json!(["low", "medium", "high"]),
                "{readback}"
            );
        }
    }
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000df63",
        "agent changes all three settings",
    )
    .await;
    let changed = call("session_capabilities", inspect.clone()).await;
    assert_eq!(
        changed["current"],
        json!({"model":"old","effort":"high","mode":"agent"}),
        "{changed}"
    );
    let accepted = call(
        "session_settings_change",
        json!({"address":address,"readVersion":2,"model":"new"}),
    )
    .await;
    assert_eq!(accepted["applied"]["model"], "new", "{accepted}");
    for (action, expected) in [
        (Action::CloseSession, "closed"),
        (Action::ArchiveSession, "archived"),
    ] {
        let answer = submit(
            &stack,
            &ticket,
            &session,
            if expected == "closed" { 67 } else { 68 },
            action,
        )
        .await;
        assert_eq!(answer["kind"], expected, "{answer}");
        let view = call("session_capabilities", inspect.clone()).await;
        for op in ["changeSettings", "compact", "attach"] {
            assert_eq!(view["can"][op]["no"], "notOpen", "{view}");
        }
        assert_eq!(view["can"]["findFiles"]["yes"], true);
        let changed = call(
            "session_settings_change",
            json!({"address":address,"readVersion":2,"model":"old"}),
        )
        .await;
        assert_eq!(changed["refused"]["reason"], "notOpen", "{changed}");
        assert_eq!(
            call("session_capabilities", inspect.clone()).await["state"],
            "notLoaded"
        );
        let last = call("session_start_options", options.clone()).await;
        assert_eq!(models(&last)[2]["id"], "redirect");
    }
    stack.stop().await;
}

#[tokio::test]
async fn auto_reports_the_realized_mode_through_each_adapter() {
    use serde_json::json;
    for (endpoint, first_mode, expected) in [
        ("cursor-local", "ask", "agent"),
        ("claude-local", "plan", "acceptEdits"),
        ("antigravity-local", "plan", "default"),
    ] {
        let mut stack = Box::pin(V10Stack::start_mode_offers(endpoint)).await;
        let target = super::super::live_session::create_for_endpoint(
            &stack.supervisor(),
            &stack.session,
            stack.work_directory(),
            stack.owner(),
            "019f0000-0000-7000-8000-00000000df71",
            None,
            endpoint,
        )
        .await;
        // Unlike the ACP offers, an SDK query can open without an initial item.
        // Give the SDK session a history before the ticketed settings request.
        if endpoint == "claude-local" {
            prompt(
                &stack,
                &target,
                "019f0000-0000-7000-8000-00000000df72",
                "first exchange",
            )
            .await;
            stack.runtime().until_session_log_idle_for_test().await;
        }
        let ticket = ticket_credential(&stack.owner_ticket().await);
        stack.reader = super::super::read_client::DirectReader::unix_socket(
            &stack.work_directory().join("c/control.sock"),
        );
        stack.inspect_when_ready(&ticket).await;
        let address = stack.address_of(&String::from(target.session_id));
        for (mode, actual) in [(first_mode, first_mode), ("auto", expected)] {
            let reply = stack
                .reader
                .call(
                    "session_settings_change",
                    &json!({"address":address,"readVersion":2,"mode":mode}),
                    Some(&ticket),
                )
                .await
                .expect("settings reply")
                .structured();
            assert!(reply.get("refused").is_none(), "{endpoint} {reply}");
            assert_eq!(reply["applied"]["mode"], actual, "{endpoint} {reply}");
            assert_eq!(reply["current"]["mode"], actual, "{endpoint} {reply}");
        }
        stack.stop().await;
    }
}

#[tokio::test]
async fn legacy_mode_success_after_a_confirmed_mode_does_not_keep_the_old_value() {
    use serde_json::json;
    let (mut stack, ticket, session) = Box::pin(live()).await;
    let address = stack.address_of(&session);
    let change = async |mode: &str| {
        stack
            .reader
            .call(
                "session_settings_change",
                &json!({"address":address,"readVersion":2,"mode":mode}),
                Some(&ticket),
            )
            .await
            .unwrap()
            .structured()
    };
    let first = change("plan").await;
    assert_eq!(first["applied"]["mode"], "plan", "{first}");
    let second = change("acceptEdits").await;
    assert_eq!(second["applied"]["mode"], "acceptEdits", "{second}");
    assert_ne!(second["current"]["mode"], "plan");
    stack.stop().await;
}
