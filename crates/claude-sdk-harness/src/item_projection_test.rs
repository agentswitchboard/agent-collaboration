use super::*;
use serde_json::json;
#[test]
fn quota_rejection_projects_a_distinct_usage_event() {
    let mut projection = Projection::default();
    let events = projection.observe(&Notification {
        method: Notice::RateLimit,
        params: json!({"rate_limit_info":{"status":"rejected"}}),
    });
    assert!(events.iter().any(|e|matches!(e,Observation::Event(SessionEvent::ItemStarted{item}) if item.kind==Kind::Usage && item.text.as_deref()==Some(r#"{"_meta":{"_claude/rateLimit":{"status":"rejected"}}}"#))));
}

#[test]
fn actions_retain_structured_parameters() {
    let data = json!({"file_path":"a.rs","command":"pwd","pattern":"a","query":"find","url":"https://example.org","old_string":"old","new_string":"new","content":"written","description":"check"});
    for (name, key) in [
        ("Bash", "command"),
        ("Read", "path"),
        ("Edit", "new"),
        ("Write", "written"),
        ("Glob", "fileNames"),
        ("Grep", "fileContents"),
        ("Agent", "check"),
        ("WebSearch", "web"),
        ("WebFetch", "url"),
        ("mcp__test__echo", "input"),
    ] {
        let (_, a) = action(name, &data);
        let body = serde_json::to_string(&a).unwrap();
        assert!(body.contains(key), "{name}: {body}");
    }
}
#[test]
fn bounded_unicode_never_loses_the_original_byte_count() {
    hegel::Hegel::new(|case| {
        let n = case.draw(hegel::generators::integers::<usize>().max_value(4096));
        let s = "é🍎".repeat(n);
        let kept = bounded(&s, 1024);
        assert!(s.starts_with(kept.text()) && kept.text().len() <= 1024);
        assert_eq!(
            kept.full_bytes().map(|c| c.get()),
            (s.len() > 1024).then_some(s.len() as u64)
        );
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
}
#[test]
fn usage_cost_and_structured_output_are_distinct_items() {
    let mut p = Projection::default();
    let out=p.observe(&Notification{method:Notice::Result,params:json!({"usage":{"input_tokens":7,"output_tokens":9},"total_cost_usd":0.125,"structured_output":{"answer":12}})});
    assert_eq!(
        out.iter()
            .filter(|e| matches!(
                e,
                Observation::Item(TypedItemFact::Drafted {
                    body: Body::Session(SessionBody::Usage { .. }),
                    ..
                })
            ))
            .count(),
        3
    );
    assert!(out.iter().any(|e|matches!(e,Observation::Item(TypedItemFact::Drafted{body:Body::Assistant(AssistantBody::Other{source_kind,..}),..}) if source_kind=="structured_output")));
}

#[test]
fn streamed_text_and_final_block_share_one_item() {
    let mut p = Projection::default();
    let mut output = vec![];
    for text in ["he", "llo"] {
        output.extend(p.observe(&Notification {
            method: Notice::Partial,
            params: json!({"event":{"index":0,"delta":{"type":"text_delta","text":text}}}),
        }));
    }
    output.extend(p.observe(&Notification {
        method: Notice::Assistant,
        params: json!({"message":{"content":[{"type":"text","text":"hello"}]}}),
    }));
    let facts: Vec<_> = output
        .iter()
        .filter_map(|o| {
            if let Observation::Item(f) = o {
                Some(f)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(facts.len(), 4);
    assert!(
        facts
            .iter()
            .all(|f| f.correlation() == facts[0].correlation())
    );
    assert!(
        matches!(facts[1],TypedItemFact::Drafted{body:Body::Assistant(AssistantBody::Message{text}),..} if text.text()=="hello")
    );
    assert!(matches!(facts[3], TypedItemFact::Completed { .. }));
}

#[test]
fn adjacent_chunks_never_fill_a_gap_after_a_codepoint_was_cut() {
    let mut p = Projection::default();
    let prefix = "a".repeat(65535);
    for chunk in [prefix.as_str(), "🦊", "x"] {
        p.observe(&Notification {
            method: Notice::Partial,
            params: json!({"event":{"index":0,"delta":{"type":"text_delta","text":chunk}}}),
        });
    }
    let events = p.observe(&Notification {
        method: Notice::Result,
        params: json!({}),
    });
    let Observation::Item(TypedItemFact::Drafted {
        body: Body::Assistant(AssistantBody::Message { text }),
        ..
    }) = &events[1]
    else {
        panic!("missing text draft")
    };
    assert_eq!(text.text(), prefix);
    assert_eq!(text.full_bytes().unwrap().get(), 65540);
}

fn draft_text<'a>(
    events: &'a [Observation],
    speaker: Option<&str>,
    thinking: bool,
) -> (&'a ItemCorrelation, &'a str) {
    let Observation::Item(TypedItemFact::Drafted {
        correlation,
        body: Body::Assistant(body),
    }) = &events[1]
    else {
        panic!("missing assistant draft");
    };
    let expected_family = if thinking {
        Family::AgentThought
    } else {
        Family::AgentMessage
    };
    assert_eq!(correlation.family, expected_family);
    let text = match (speaker, thinking, body) {
        (None, false, AssistantBody::Message { text })
        | (None, true, AssistantBody::Thinking { text }) => text.text(),
        (
            Some(name),
            _,
            AssistantBody::Other {
                source_kind,
                text: Some(text),
            },
        ) => {
            let suffix = if thinking { ":thinking" } else { "" };
            assert_eq!(source_kind, &format!("subagent:{name}{suffix}"));
            text.as_str()
        }
        _ => panic!("unexpected output for {speaker:?}, thinking={thinking}: {body:?}"),
    };
    let (Observation::Event(SessionEvent::ItemStarted { item })
    | Observation::Event(SessionEvent::ItemUpdated { item })) = &events[0]
    else {
        panic!("missing flat observation");
    };
    assert_eq!(
        item.kind,
        if thinking {
            Kind::AgentThought
        } else {
            Kind::AgentMessage
        }
    );
    assert_eq!(item.text.as_deref(), Some(text));
    assert_eq!(
        correlation.source_key,
        SourceItemKey::AgentNamed(item.item_id.clone())
    );
    (correlation, text)
}

fn delta(parent: Option<&str>, thinking: bool, chunk: &str) -> Notification {
    let field = if thinking { "thinking" } else { "text" };
    Notification {
        method: Notice::Partial,
        params: json!({
            "parent_tool_use_id":parent,
            "event":{"index":0,"delta":{"type":format!("{field}_delta"),(field):chunk}}
        }),
    }
}

fn final_block(parent: Option<&str>, thinking: bool, text: &str) -> Notification {
    let field = if thinking { "thinking" } else { "text" };
    Notification {
        method: Notice::Assistant,
        params: json!({"parent_tool_use_id":parent,"message":{"content":[{"type":field,(field):text}]}}),
    }
}

#[test]
fn interleaved_parent_and_child_drafts_have_one_identity_and_one_completion_each() {
    use hegel::generators as gs;
    hegel::Hegel::new(|case| {
        let mut projection = Projection::default();
        let mut identities = Vec::new();
        let count = case.draw(gs::integers::<usize>().min_value(1).max_value(10));
        let shift = case.draw(gs::integers::<usize>().max_value(3));
        let mut streams = [
            (None, false, "x"),
            (None, true, "y"),
            (Some("child"), false, "z"),
            (Some("child"), true, "q"),
        ];
        streams.rotate_left(shift);
        for step in 0..count {
            for (i, &(parent, thinking, chunk)) in streams.iter().enumerate() {
                let events = projection.observe(&delta(parent, thinking, chunk));
                let (correlation, text) = draft_text(&events, parent, thinking);
                assert_eq!(text, chunk.repeat(step + 1));
                if step == 0 {
                    assert!(matches!(
                        events[0],
                        Observation::Event(SessionEvent::ItemStarted { .. })
                    ));
                    assert!(!identities.contains(correlation));
                    identities.push(correlation.clone());
                } else {
                    assert!(matches!(
                        events[0],
                        Observation::Event(SessionEvent::ItemUpdated { .. })
                    ));
                    assert_eq!(*correlation, identities[i]);
                }
            }
        }
        let mut completions = Vec::new();
        let mut pending = Vec::new();
        for (i, &(parent, thinking, chunk)) in streams.iter().enumerate().rev() {
            if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
                pending.push(i);
                continue;
            }
            let events = projection.observe(&final_block(parent, thinking, &chunk.repeat(count)));
            let (id, text) = draft_text(&events, parent, thinking);
            assert_eq!(text, chunk.repeat(count));
            assert_eq!(*id, identities[i]);
            let Observation::Item(TypedItemFact::Completed { correlation }) = &events[3] else {
                panic!("missing completion")
            };
            assert_eq!(correlation, id);
            completions.push(correlation.clone());
        }
        let result = Notification {
            method: Notice::Result,
            params: json!({}),
        };
        let flush = projection.observe(&result);
        assert_eq!(flush.len(), pending.len() * 4);
        for (events, i) in flush
            .as_chunks::<4>()
            .0
            .iter()
            .zip(pending.into_iter().rev())
        {
            let (parent, thinking, chunk) = streams[i];
            let (id, text) = draft_text(events, parent, thinking);
            assert_eq!(*id, identities[i]);
            assert_eq!(text, chunk.repeat(count));
            let Observation::Item(TypedItemFact::Completed { correlation }) = &events[3] else {
                panic!("missing flush completion")
            };
            assert_eq!(correlation, id);
            completions.push(correlation.clone());
        }
        assert!(projection.observe(&result).is_empty());
        identities.sort();
        completions.sort();
        assert_eq!(identities, completions);
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
}

fn announce(projection: &mut Projection, id: &str, name: &str, input: Value) {
    projection.observe(&Notification{
        method: Notice::Assistant,
        params: json!({"message":{"content":[{"type":"tool_use","name":name,"id":id,"input":input}]}}),
    });
}

#[test]
fn explore_text_and_thinking_keep_speakers_and_arrival_order() {
    let mut projection = Projection::default();
    announce(
        &mut projection,
        "toolu_1",
        "Agent",
        json!({"subagent_type":"Explore","description":"Look up paths"}),
    );
    let parent = Some("toolu_1");
    let mut ids = Vec::new();
    for (thinking, chunk) in [(true, "check"), (false, "found")] {
        let events = projection.observe(&delta(parent, thinking, chunk));
        let (id, text) = draft_text(&events, Some("Explore"), thinking);
        assert_eq!(text, chunk);
        assert!(matches!(
            events[0],
            Observation::Event(SessionEvent::ItemStarted { .. })
        ));
        ids.push(id.clone());
    }
    let final_events = projection.observe(&Notification {
        method: Notice::Assistant,
        params: json!({"parent_tool_use_id":"toolu_1","message":{"content":[
            {"type":"thinking","thinking":"checked paths"},{"type":"text","text":"found two"}
        ]}}),
    });
    assert_eq!(final_events.len(), 8);
    for (i, events) in final_events.as_chunks::<4>().0.iter().enumerate() {
        let (id, text) = draft_text(events, Some("Explore"), i == 0);
        assert_eq!(text, ["checked paths", "found two"][i]);
        assert_eq!(*id, ids[i]);
        assert!(matches!(
            &events[0],
            Observation::Event(SessionEvent::ItemUpdated { .. })
        ));
        assert!(
            matches!(&events[3],Observation::Item(TypedItemFact::Completed{correlation}) if correlation==id)
        );
    }
}

#[test]
fn child_labels_survive_tool_completion_and_are_bounded_at_utf8_boundaries() {
    let mut projection = Projection::default();
    let long = "🦊".repeat(500);
    let kept = "🦊".repeat(251);
    for (id, kind, description, expected) in [
        ("a", "", "Review", "Review"),
        ("b", "", "", "b"),
        ("c", long.as_str(), "unused", kept.as_str()),
    ] {
        announce(
            &mut projection,
            id,
            "Task",
            json!({"subagent_type":kind,"description":description}),
        );
        projection.observe(&Notification{method:Notice::User,params:json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id}]}})});
        let events = projection.observe(&final_block(Some(id), true, "done"));
        assert_eq!(draft_text(&events, Some(expected), true).1, "done");
    }
    let root = projection.observe(&final_block(Some(""), false, "root"));
    assert_eq!(draft_text(&root, None, false).1, "root");
}

#[test]
fn tool_results_update_their_own_actions_even_when_out_of_order() {
    use hegel::generators as gs;
    hegel::Hegel::new(|case|{
        let mut p=Projection::default();
        let suffix=case.draw(gs::integers::<u32>());
        let target=format!("file-{suffix}");
        let call=p.observe(&Notification{method:Notice::Assistant,params:json!({"message":{"content":[
             {"type":"tool_use","id":"shell","name":"Bash","input":{"command":"pwd"}},
             {"type":"tool_use","id":"read","name":"Read","input":{"file_path":target}}
        ]}})});
        assert_eq!(call.len(),4);
        let mut blocks=vec![];
        let reversed=case.draw(gs::integers::<u8>().max_value(1))==1;
        for id in if reversed{["shell","read"]}else{["read","shell"]}{
            let failed=case.draw(gs::integers::<u8>().max_value(1))==1;
            blocks.push(json!({"type":"tool_result","tool_use_id":id,"content":format!("{id}-{suffix}"),"is_error":failed}));
        }
        let done=p.observe(&Notification{method:Notice::User,params:json!({"message":{"content":blocks},"tool_use_result":{"stdout":"unattributed"}})});
        assert_eq!(done.len(),8);
        for (chunk,block) in done.as_chunks::<4>().0.iter().zip(&blocks){
            let id=block["tool_use_id"].as_str().unwrap();
            let Observation::Item(TypedItemFact::Drafted{correlation,body:Body::Assistant(AssistantBody::ToolCall{call})})=&chunk[1]else {panic!("tool update missing")};
            assert_eq!(correlation.source_key,SourceItemKey::AgentNamed(id.into()));
            assert!(matches!(&chunk[3],Observation::Item(TypedItemFact::Completed{correlation:c}) if c==correlation));
            assert!(matches!(&chunk[2],Observation::Event(SessionEvent::ItemCompleted{item_id}) if item_id==id));
            if id=="shell"{
                let ToolAction::Shell{command,..}=&call.action else{panic!("wrong shell action")};
                assert_eq!(command.text(),"pwd");
            }else{
                let ToolAction::FileRead{path,..}=&call.action else{panic!("wrong read action")};
                assert_eq!(path,&target);
            }
            let failed=matches!(call.state,ToolState::Failed{..});
            let (ToolState::Failed{output:Some(output),..}|ToolState::Completed{output:Some(output),..})=&call.state else{panic!("missing terminal tool output")};
            assert_eq!(output.text(),format!("{id}-{suffix}"));
            assert_eq!(failed,block["is_error"].as_bool().unwrap());
        }
    }).settings(hegel::Settings::new().test_cases(300)).run();
}
#[test]
fn runtime_rate_limit_reaches_host_in_usage_metadata() {
    let report = json!({"status":"rejected","rateLimitType":"five_hour","resetsAt":120});
    let out = Projection::default().observe(&Notification {
        method: Notice::RateLimit,
        params: json!({"rate_limit_info":report}),
    });
    let Observation::Event(SessionEvent::ItemStarted { item }) = &out[0] else {
        panic!("usage missing")
    };
    assert_eq!(item.kind, Kind::Usage);
    let payload: Value = serde_json::from_str(item.text.as_ref().unwrap()).unwrap();
    assert_eq!(payload["_meta"]["_claude/rateLimit"], report);
}
