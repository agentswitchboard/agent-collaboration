//! Oracle: the RE2 forms Go 1.27's `regexp` accepts and rejects (checked
//! directly: `\u0000` "invalid escape sequence", `(?!` "invalid or
//! unsupported Perl syntax"; `\x00`, `\x{0000}` and a bare `$` compile), and
//! JSON Schema's ECMA-262 meaning of each Router pattern, which the rewrite
//! must keep.
use super::*;
use hegel::generators as gs;
use serde_json::json;

#[test]
fn the_routers_patterns_take_their_re2_forms() {
    for (ecma, re2) in [
        (r"^[^\u0000]+$", r"^[^\x00]+$"),
        (
            r"^[^\u0000-\u0008\u000B\u000C\u000E-\u001F]+$",
            r"^[^\x00-\x08\x0B\x0C\x0E-\x1F]+$",
        ),
        (
            r"^[a-z][a-z0-9-]{0,63}$(?![\s\S])",
            r"^[a-z][a-z0-9-]{0,63}$",
        ),
        (
            r"^[^\u0000-\u001F\u007F-\u009F]+$(?![\s\S])",
            r"^[^\x00-\x1F\x7F-\x9F]+$",
        ),
        (r"^[\u0100-\uFFFF]$", r"^[\x{0100}-\x{FFFF}]$"),
        (r"^(?:0|[1-9][0-9]*)$", r"^(?:0|[1-9][0-9]*)$"),
    ] {
        assert_eq!(ecma_pattern_as_re2(ecma).as_deref(), Some(re2), "{ecma}");
    }
}

#[test]
fn an_escaped_backslash_before_u_is_not_an_escape() {
    assert_eq!(
        ecma_pattern_as_re2(r"^\\u0000$").as_deref(),
        Some(r"^\\u0000$")
    );
}

#[test]
fn a_pattern_that_still_needs_lookaround_or_a_bad_escape_is_dropped() {
    for pattern in [
        r"^(?=a)a$",
        r"^a(?!b)",
        r"(?<=a)b",
        r"(?<!a)b",
        r"^\u00G1$",
        r"^\u00",
    ] {
        assert_eq!(ecma_pattern_as_re2(pattern), None, "{pattern}");
    }
}

#[test]
fn every_pattern_in_listed_tool_schemas_is_rewritten_and_nothing_else_is() {
    // Arrange
    let mut reply = json!({"jsonrpc":"2.0","id":2,"result":{"tools":[{
        "name":"message_inbox",
        "description":"pattern ^[^\\u0000]+$ stays in prose",
        "inputSchema":{"type":"object","properties":{
            "caller":{"$ref":"#/$defs/SessionRef"},
            "pattern":{"type":"string","pattern":"^[a-z]+$(?![\\s\\S])"}},
            "$defs":{"SessionId":{"type":"string","pattern":"^[^\\u0000]+$"},
                     "Lookahead":{"type":"string","pattern":"^(?=x)x$","maxLength":3}}},
        "outputSchema":{"anyOf":[{"type":"string","pattern":"^[^\\u0000-\\u001F]+$"}]}
    }]}});

    // Act
    rewrite_tool_list_patterns(&mut reply);

    // Assert
    let tool = &reply["result"]["tools"][0];
    assert_eq!(tool["description"], "pattern ^[^\\u0000]+$ stays in prose");
    assert_eq!(
        tool["inputSchema"]["$defs"]["SessionId"]["pattern"],
        "^[^\\x00]+$"
    );
    assert_eq!(
        tool["inputSchema"]["properties"]["pattern"]["pattern"],
        "^[a-z]+$"
    );
    assert_eq!(
        tool["inputSchema"]["$defs"]["Lookahead"],
        json!({"type":"string","maxLength":3})
    );
    assert_eq!(
        tool["outputSchema"]["anyOf"][0]["pattern"],
        "^[^\\x00-\\x1F]+$"
    );
}

/// Property: on any text, each Router pattern and its rewrite agree. Rust's
/// `regex` reads `\uHHHH` and `\xHH` alike and, like ECMA-262 without the `m`
/// flag, takes `$` as the end of input; it has no lookaround, so the
/// original's trailing guard is compared as the bare `$` it means there.
#[hegel::test]
fn each_rewritten_pattern_matches_exactly_what_the_original_matches(case: hegel::TestCase) {
    let patterns = [
        r"^[^\u0000]+$",
        r"^[^\u0000-\u0008\u000B\u000C\u000E-\u001F]+$",
        r"^[^\u0000-\u001F\u007F-\u009F]+$(?![\s\S])",
        r"^[a-z][a-z0-9-]{0,63}$(?![\s\S])",
    ];
    let pattern = patterns[case.draw(gs::integers::<usize>().max_value(patterns.len() - 1))];
    let text: String = (0..case.draw(gs::integers::<usize>().max_value(8)))
        .map(|_| {
            let alphabet = [
                '\0', '\u{7}', '\n', '\u{1F}', '\u{7F}', '\u{9F}', 'a', 'z', '0', '-', 'é',
            ];
            alphabet[case.draw(gs::integers::<usize>().max_value(alphabet.len() - 1))]
        })
        .collect();
    let original = regex::Regex::new(pattern.trim_end_matches(r"(?![\s\S])")).expect("original");
    let rewritten =
        regex::Regex::new(&ecma_pattern_as_re2(pattern).expect("rewritable")).expect("rewrite");

    assert_eq!(
        original.is_match(&text),
        rewritten.is_match(&text),
        "{pattern} on {text:?}"
    );
}

#[test]
fn data_keyword_values_are_never_rewritten() {
    let mut reply = json!({"result":{"tools":[{"name":"t","inputSchema":{
        "type":"object",
        "const":{"pattern":"^[^\\u0000]+$"},
        "default":{"pattern":"^[^\\u0000]+$"},
        "enum":[{"pattern":"^[^\\u0000]+$"}],
        "examples":[{"pattern":"^[^\\u0000]+$"}],
        "properties":{"p":{"type":"string","pattern":"^[^\\u0000]+$"}}}}]}});

    rewrite_tool_list_patterns(&mut reply);

    let schema = &reply["result"]["tools"][0]["inputSchema"];
    for literal in [
        &schema["const"],
        &schema["default"],
        &schema["enum"][0],
        &schema["examples"][0],
    ] {
        assert_eq!(literal["pattern"], "^[^\\u0000]+$", "{literal}");
    }
    assert_eq!(schema["properties"]["p"]["pattern"], "^[^\\x00]+$");
}

#[test]
fn a_surrogate_escape_drops_the_pattern() {
    assert_eq!(ecma_pattern_as_re2(r"^[\uD800-\uDFFF]$"), None);
    assert_eq!(ecma_pattern_as_re2(r"^\uDC00$"), None);
}

#[test]
fn an_escaped_dollar_before_a_lookahead_is_not_the_end_guard() {
    // A literal `$` followed by a real lookahead: RE2 cannot keep it.
    assert_eq!(ecma_pattern_as_re2(r"^a\$(?![\s\S])"), None);
    // An escaped backslash and then the guard is the guard.
    assert_eq!(
        ecma_pattern_as_re2(r"^a\\$(?![\s\S])").as_deref(),
        Some(r"^a\\$")
    );
}

#[test]
fn a_rewrite_that_does_not_parse_is_dropped() {
    for pattern in [r"^[a-", r"(unclosed", r"^\p{NoSuchClass}$", r"a{2,1}"] {
        assert_eq!(ecma_pattern_as_re2(pattern), None, "{pattern}");
    }
}
