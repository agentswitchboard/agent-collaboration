use super::{
    CollaborationMcpServer, ConversationCreateToolRequest, conversation_create_tool_result,
};
use collaboration_client::OperationEffect;
use collaboration_protocol::{ConversationCreateOutcome, OperationId};
use serde_json::Value;
use std::collections::BTreeSet;

const FIXTURE_SERVICE_ID: &str = "00000000-0000-4000-8000-000000000001";

fn fixture_session(endpoint_id: &str, session_id: &str) -> Value {
    serde_json::json!({
        "endpoint":{"serviceId":FIXTURE_SERVICE_ID,"endpointId":endpoint_id},
        "sessionId":session_id
    })
}

#[path = "tests/route_tests.rs"]
mod route_tests;

#[path = "tests/catalog_tests.rs"]
mod catalog_tests;

#[path = "tests/conversation_catalog_tests.rs"]
mod conversation_catalog_tests;

#[path = "tests/schema_tests.rs"]
mod schema_tests;

#[path = "tests/approval_tool_schema_samples.rs"]
mod approval_tool_schema_samples;
#[path = "tests/keep_warm_tool_schema_samples.rs"]
mod keep_warm_tool_schema_samples;
#[path = "tests/schedule_tool_schema_samples.rs"]
mod schedule_tool_schema_samples;
#[path = "tests/wake_tool_schema_samples.rs"]
mod wake_tool_schema_samples;

#[path = "tests/emitted_result_schema_tests.rs"]
mod emitted_result_schema_tests;

#[path = "tests/inspect_snapshot_tests.rs"]
mod inspect_snapshot_tests;
