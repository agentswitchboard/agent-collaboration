use super::super::test_support::ScriptedSessionBackend;
use super::*;
use collaboration_protocol::ConversationOperationFailureKind;
use session_event_model::{InputId, SessionState};

#[tokio::test]
async fn inactive_sessions_are_listed_in_their_own_partition_and_refuse_work_before_dispatch() {
    for (state, refused) in [
        (
            SessionState::Closed,
            ConversationOperationFailureKind::SessionClosed,
        ),
        (
            SessionState::Archived,
            ConversationOperationFailureKind::SessionArchived,
        ),
    ] {
        let backend = ScriptedSessionBackend::new().unwrap();
        let id = thread_alias(&backend.session);
        backend
            .durable_inventory
            .lock()
            .unwrap()
            .push(HubSessionSummary {
                session: backend.session.clone(),
                approver: backend.approver.clone(),
                working_directory: PathBuf::from("/work"),
                updated_at_seconds: 12,
                preview: "a saved session".into(),
                name: None,
                model: None,
                mode: None,
                state: state.clone(),
            });
        backend
            .live_states
            .lock()
            .unwrap()
            .insert(backend.session.clone(), state.clone());
        let request = |method, params| {
            handle_app_server_thread_request(
                method,
                params,
                backend.clone(),
                backend.clone(),
                backend.endpoint.clone(),
                backend.approver.clone(),
                &[],
            )
        };
        for archived in [true, false] {
            let list = request("thread/list", json!({"archived":archived}))
                .await
                .unwrap();
            let rows = list["data"].as_array().unwrap();
            if archived == (state == SessionState::Archived) {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["id"], id);
            } else {
                assert!(rows.is_empty());
            }
        }
        let read = request("thread/read", json!({"threadId":id}))
            .await
            .unwrap();
        assert_eq!(read["thread"]["preview"], "a saved session");
        let resume = request("thread/resume", json!({"threadId":id})).await;
        assert!(matches!(resume, Err(ThreadMethodError::StartRefused{kind,..}) if kind == refused));
        for method in ["thread/compact/start", "turn/start", "turn/steer"] {
            let result = handle_app_server_turn_request(
                method, InputId::new("input").unwrap(),
                json!({"threadId":id,"expectedTurnId":"turn","input":[{"type":"text","text":"hello"}]}),
                backend.clone(), backend.clone(), backend.endpoint.clone(), backend.approver.clone(), &[],
            ).await;
            assert!(
                matches!(result, Err(ThreadMethodError::StartRefused{kind,..}) if kind == refused)
            );
        }
        assert!(backend.load_commands.lock().unwrap().is_empty());
        assert!(backend.compact_commands.lock().unwrap().is_empty());
        assert!(backend.prompt_commands.lock().unwrap().is_empty());
        assert!(backend.steer_commands.lock().unwrap().is_empty());
        assert!(backend.setting_commands.lock().unwrap().is_empty());
    }
}
