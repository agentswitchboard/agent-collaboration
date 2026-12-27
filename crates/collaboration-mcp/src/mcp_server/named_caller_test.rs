use std::collections::BTreeSet;

use collaboration_protocol::McpEndpoint;
use serde_json::Value;

use super::{CallerArgument, caller_argument};
use crate::mcp_server::{
    ToolSurface, caller_auth::is_owner_socket_keep_warm_tool, is_intercepted_session_tool_call,
};

/// The argument names by which a tool's schema lets its caller say who it is.
const CALLER_ARGUMENT_NAMES: [&str; 4] = ["callerSessionId", "createdBy", "requestedBy", "actor"];

/// Every path of argument names in `schema` that ends in a caller argument, following local
/// references and every combinator, but not into the values of a caller argument.
fn caller_argument_paths(root: &Value, schema: &Value, path: &[String]) -> BTreeSet<Vec<String>> {
    // Deep enough for every request; a schema that refers to itself ends here.
    const DEEPEST_ARGUMENT: usize = 6;
    let mut found = BTreeSet::new();
    if path.len() > DEEPEST_ARGUMENT {
        return found;
    }
    if let Some(definition) = schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer))
    {
        found.extend(caller_argument_paths(root, definition, path));
    }
    for combinator in ["allOf", "anyOf", "oneOf"] {
        for option in schema
            .get(combinator)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            found.extend(caller_argument_paths(root, option, path));
        }
    }
    for (name, property) in schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let mut nested = path.to_vec();
        nested.push(name.clone());
        if CALLER_ARGUMENT_NAMES.contains(&name.as_str()) {
            found.insert(nested);
        } else {
            found.extend(caller_argument_paths(root, property, &nested));
        }
    }
    found
}

fn owned(path: &[&str]) -> Vec<String> {
    path.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn every_tool_that_lets_its_caller_name_itself_is_read_where_its_schema_says() {
    let mut read_as_a_session_argument = 0;
    for endpoint in McpEndpoint::ALL {
        let surface = ToolSurface::new(endpoint, None);
        for tool in surface.tools() {
            let name = tool.name.as_ref();
            // Answered in front of the MCP library, for readers and persons only.
            if is_intercepted_session_tool_call(endpoint.path(), name, true, true) {
                continue;
            }
            let schema = Value::Object((*tool.input_schema).clone());
            let declared = caller_argument_paths(&schema, &schema, &[]);
            let read = match caller_argument(endpoint, name) {
                Some(CallerArgument::SessionId) => BTreeSet::from([owned(&["callerSessionId"])]),
                Some(
                    CallerArgument::ConversationActor(path)
                    | CallerArgument::ProviderIdentity(path),
                ) => {
                    read_as_a_session_argument += 1;
                    BTreeSet::from([owned(path)])
                }
                None if endpoint == McpEndpoint::Coordination => {
                    assert!(is_owner_socket_keep_warm_tool(name), "{name}");
                    continue;
                }
                None => BTreeSet::new(),
            };
            assert_eq!(read, declared, "{endpoint:?} {name}");
        }
    }
    // The schemas were really walked: create, create and prompt, prompt, cancel, load,
    // resume, close, reopen and the two settings tools.
    assert_eq!(read_as_a_session_argument, 10);
}
