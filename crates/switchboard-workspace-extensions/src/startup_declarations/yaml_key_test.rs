use super::*;
use hegel::generators as gs;
use serde_json::json;

fn one(text: &str) -> Value {
    let mut values = values_of_key(text, "hooks").unwrap();
    assert_eq!(values.len(), 1, "{text}");
    values.remove(0)
}

#[test]
fn reads_the_forms_that_people_write() {
    let expected = json!({"Stop": [{"matcher": "a: #b", "hooks": [
        {"type": "command", "command": "\"$X\"/run it"}]}]});
    for text in [
        "name: x\nhooks:\n  Stop:\n    - matcher: \"a: #b\"\n      hooks:\n        - type: command\n          command: '\"$X\"/run it'\nlast: y\n",
        // Lists as deep as their key, comments, empty lines and Windows line ends.
        "# c\r\nhooks: # c\r\n\r\n  Stop:\r\n  - matcher: 'a: #b' # c\r\n    hooks:\r\n    -\r\n      type: command\r\n      # c\r\n      command: \"\\\"$X\\\"/run it\"\r\n",
        "description: |\n  text\n  hooks: no\n\"hooks\" :\n    Stop:\n        -   matcher: \"a: #b\"\n            hooks:\n            - command: \"\\\"$X\\\"/run\n                it\"\n              type: command # c\n",
        "hooks: {\"Stop\": [{\"matcher\": \"a: #b\", \"hooks\": [\n  {\"type\": \"command\", \"command\": \"\\\"$X\\\"/run it\"}]}]}\n",
    ] {
        assert_eq!(one(text), expected, "{text}");
    }
    assert_eq!(
        one("hooks:\n  a: |\n    one\n    # two\n\n    three\n  b: >-\n   x\n"),
        json!({"a": "one\n# two\n\nthree", "b": "x"})
    );
    assert_eq!(one("hooks:\nname: x"), Value::Null);
}

#[test]
fn a_text_without_the_key_is_never_a_problem() {
    for text in [
        "",
        "description: sets up hooks for you",
        "description: >\n  about hooks\n   hooks: x",
        "tags: [hooks, more]\nhooks_dir: x\nmy hooks: x",
        // Wrong YAML: Claude reads no field at all.
        "description: x\nUse hooks wisely",
        "&a {b: *a}",
    ] {
        assert!(values_of_key(text, "hooks").unwrap().is_empty(), "{text}");
    }
}

#[test]
fn a_form_that_could_hide_the_key_is_an_error() {
    for text in [
        "{hooks: {Stop: []}}",
        "? hooks\n: x",
        "  hooks:\n    a: b",
        "\"h\\x6foks\": x",
        "a: &a\n  hooks: x\n<<: *a",
        "hooks: *a",
        "hooks: !!map\n  a: b",
        "hooks: {Stop: []}",
        "hooks:\n  Stop: &a x",
        "hooks:\n  a: b\n    c: d",
        "hooks:\n  a: b\n  a: c",
        "hooks:\n\t a: b",
        "hooks:\n  - a\n b: c",
        "hooks: \"open",
        "!!str hooks: x",
    ] {
        assert!(values_of_key(text, "hooks").is_err(), "{text}");
    }
    let deep = format!("hooks:\n  {}x", "- ".repeat(100_000));
    assert!(values_of_key(&deep, "hooks").is_err());
}

/// Whatever stands around it, a line that sets the key is found or refused.
#[hegel::test(test_cases = 3000)]
fn a_line_with_the_key_is_never_passed_over(case: hegel::TestCase) {
    let pieces = [
        "name: x\n",
        "  ",
        "- ",
        "\"",
        "'",
        "|",
        ">",
        "{",
        "}",
        ": ",
        "#",
        "\\",
        "&a ",
        "*a",
        "\n",
        "\r",
        "---",
        "text",
        "hooks",
        "\u{85}",
        "? ",
        "<<: ",
        "\t",
    ];
    let draw = || -> String {
        (0..case.draw(gs::integers::<usize>().max_value(9)))
            .map(|_| pieces[case.draw(gs::integers::<usize>().max_value(pieces.len() - 1))])
            .collect()
    };
    let text = format!("{}\nhooks: {}", draw(), draw());
    if let Ok(values) = values_of_key(&text, "hooks") {
        assert!(!values.is_empty(), "{text:?}");
    }
}

fn node(case: &hegel::TestCase, depth: u8) -> Value {
    let words = [
        "run", "a: b", "x #y", "- z", "\"q\"", "it's", "", "a\\b", "null", "{", "é",
    ];
    let kinds = if depth == 0 { 0 } else { 2 };
    let count = |least| case.draw(gs::integers::<usize>().min_value(least).max_value(3));
    match case.draw(gs::integers::<u8>().max_value(kinds)) {
        0 => json!(words[case.draw(gs::integers::<usize>().max_value(words.len() - 1))]),
        1 => (0..count(1)).map(|_| node(case, depth - 1)).collect(),
        _ => Value::Object(
            (0..count(1))
                .map(|n| (format!("k{n}"), node(case, depth - 1)))
                .collect(),
        ),
    }
}

fn write(value: &Value, indent: usize, single: bool) -> String {
    let pad = " ".repeat(indent);
    if let Some(items) = value.as_array() {
        let item = |item: &Value| {
            let deeper = if item.is_string() { indent } else { indent + 2 };
            format!("\n{pad}- {}", write(item, deeper, single).trim_start())
        };
        return items.iter().map(item).collect();
    }
    if let Some(fields) = value.as_object() {
        let field = |(name, item): (&String, &Value)| {
            format!("\n{pad}{name}: {}", write(item, indent + 2, single))
        };
        return fields.iter().map(field).collect();
    }
    match value.as_str() {
        Some(text) if single => format!("'{}'", text.replace('\'', "''")),
        Some(_) | None => value.to_string(),
    }
}

#[hegel::test(test_cases = 1500)]
fn what_was_written_is_read_back(case: hegel::TestCase) {
    let value = node(&case, 4);
    let single = case.draw(gs::booleans());
    let text = format!("name: x\nhooks: {}\nlast: y", write(&value, 2, single));
    assert_eq!(one(&text), value, "{text}");
}
