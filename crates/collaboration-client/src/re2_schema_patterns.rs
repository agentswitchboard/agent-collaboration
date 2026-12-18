//! Upstream workaround (docs/upstream-workarounds/uw-20-antigravity-re2-tool-schema-patterns.md):
//! Antigravity (`agy` 1.5.20) compiles every MCP tool schema `pattern` with
//! Go's RE2, although JSON Schema patterns are ECMA-262 regular expressions.
//! RE2 rejects two forms the Router's schemas use, and one rejected pattern
//! stops Antigravity from building any tool, so every turn fails:
//!
//! - `\uHHHH` escapes, written here as `\xHH` (or `\x{HHHH}` above `FF`);
//! - the trailing `$(?![\s\S])` end-of-input guard, written as `$`, which
//!   already means end of input in both dialects without the `m` flag.
//!
//! Both rewrites keep the pattern's meaning. A pattern that would still need
//! a form RE2 lacks (lookaround, a `\u` escape, a surrogate code unit), or
//! that does not then parse as a lookaround-free expression, is removed
//! instead, so the agent still builds its tools; the Router validates every
//! call itself. Values of the data keywords (`const`, `default`, `enum`,
//! `examples`) are data, not schemas, and are never touched.

use std::sync::Arc;

use rmcp::model::Tool;
use serde_json::{Map, Value};

/// The trailing guard the Router's patterns end with.
const END_OF_INPUT_GUARD: &str = "$(?![\\s\\S])";

/// JSON Schema keywords whose values are instance data, not schemas.
const DATA_KEYWORDS: [&str; 4] = ["const", "default", "enum", "examples"];

/// Rewrites each typed tool's input and output schemas without changing shared originals.
pub fn rewrite_tools_for_re2(tools: &mut [Tool]) {
    for tool in tools {
        rewrite_schema_object_patterns(Arc::make_mut(&mut tool.input_schema));
        if let Some(schema) = &mut tool.output_schema {
            rewrite_schema_object_patterns(Arc::make_mut(schema));
        }
    }
}

/// Rewrites, in place, every `pattern` in a `tools/list` reply's tool schemas.
pub(crate) fn rewrite_tool_list_patterns(reply: &mut Value) {
    let Some(tools) = reply
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for tool in tools {
        for schema in ["inputSchema", "outputSchema"] {
            if let Some(schema) = tool.get_mut(schema) {
                rewrite_schema_patterns(schema);
            }
        }
    }
}

/// Rewrites every `pattern` keyword in one JSON Schema, at any depth.
fn rewrite_schema_patterns(schema: &mut Value) {
    match schema {
        Value::Object(object) => rewrite_schema_object_patterns(object),
        Value::Array(items) => items.iter_mut().for_each(rewrite_schema_patterns),
        _ => {}
    }
}

fn rewrite_schema_object_patterns(object: &mut Map<String, Value>) {
    let rewritten = object
        .get("pattern")
        .and_then(Value::as_str)
        .map(ecma_pattern_as_re2);
    match rewritten {
        Some(Some(pattern)) => {
            object.insert("pattern".to_owned(), Value::String(pattern));
        }
        Some(None) => {
            object.remove("pattern");
        }
        None => {}
    }
    for (key, value) in object.iter_mut() {
        if DATA_KEYWORDS.contains(&key.as_str()) {
            continue;
        }
        // `properties` and `$defs` hold schemas whose keys are names, so a
        // property called "pattern" is a schema here, not a keyword.
        if key != "pattern" || value.is_object() {
            rewrite_schema_patterns(value);
        }
    }
}

/// The same pattern in the forms RE2 accepts, or `None` when it needs a form
/// RE2 lacks.
pub(crate) fn ecma_pattern_as_re2(pattern: &str) -> Option<String> {
    let rewritten = rewrite_escapes_and_guard(pattern)?;
    // The rewrite must parse as an expression without lookaround, RE2's
    // own subset; anything else is dropped rather than handed on.
    regex_syntax::Parser::new().parse(&rewritten).ok()?;
    Some(rewritten)
}

/// `pattern` with its `\uHHHH` escapes and end guard in RE2 forms.
fn rewrite_escapes_and_guard(pattern: &str) -> Option<String> {
    let pattern = match pattern.strip_suffix(END_OF_INPUT_GUARD) {
        // `\$(?!…)` is a literal dollar and a real lookahead, not the guard.
        Some(head) if head.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0 => {
            format!("{head}$")
        }
        _ => pattern.to_owned(),
    };
    let mut rewritten = String::with_capacity(pattern.len());
    let mut characters = pattern.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '(' && characters.peek() == Some(&'?') {
            let lookaround = {
                let mut ahead = characters.clone();
                ahead.next();
                match ahead.next() {
                    Some('=' | '!') => true,
                    Some('<') => matches!(ahead.next(), Some('=' | '!')),
                    _ => false,
                }
            };
            if lookaround {
                return None;
            }
        }
        if character != '\\' {
            rewritten.push(character);
            continue;
        }
        let Some(escaped) = characters.next() else {
            rewritten.push('\\');
            break;
        };
        if escaped != 'u' {
            rewritten.push('\\');
            rewritten.push(escaped);
            continue;
        }
        let digits: String = characters.by_ref().take(4).collect();
        let code = (digits.len() == 4)
            .then(|| u32::from_str_radix(&digits, 16).ok())
            .flatten()
            .filter(|code| !(0xD800..=0xDFFF).contains(code))?;
        if code <= 0xFF {
            rewritten.push_str(&format!("\\x{code:02X}"));
        } else {
            rewritten.push_str(&format!("\\x{{{code:04X}}}"));
        }
    }
    Some(rewritten)
}

#[cfg(test)]
#[path = "re2_schema_patterns_test.rs"]
mod tests;
