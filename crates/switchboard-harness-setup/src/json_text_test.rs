use super::*;
use hegel::{Hegel, Settings, TestCase, generators as gs};
use reach_test_support::ReachTracker;
use serde_json::json;
use std::cell::RefCell;

const ALLOW: [&str; 2] = ["permissions", "allow"];

fn texts(values: &[&str]) -> Vec<String> {
    values.iter().map(|&value| value.to_owned()).collect()
}

#[test]
fn a_rule_goes_behind_the_others_in_the_files_own_style() {
    let before = r#"{
    // mine
    "permissions": {
        "allow": [
            "Read", // the first
            "Bash(ls:*)" /* the last */
        ],
        "deny": ["x"]
    },
    "z": 1, "a":2
}
"#;
    let after = add_values(before, &ALLOW, &texts(&["one", "two"])).unwrap();
    assert_eq!(
        after,
        before.replace(
            "\"Bash(ls:*)\" ",
            "\"Bash(ls:*)\",\n            \"one\",\n            \"two\" "
        )
    );
    let back = remove_value(&after, &ALLOW, "two").unwrap();
    assert_eq!(remove_value(&back, &ALLOW, "one").unwrap(), before);
}

#[test]
fn a_new_member_is_written_with_the_files_indentation() {
    let before = "{\n\t\"mcpServers\": {\n\t\t\"a\": {}\n\t}\n}";
    let server = json!({"type": "http", "url": "u"});
    let after = add_member(before, &["mcpServers"], "b", &server).unwrap();
    assert_eq!(
        after,
        "{\n\t\"mcpServers\": {\n\t\t\"a\": {},\n\t\t\"b\": {\n\t\t\t\"type\": \"http\",\n\t\t\t\"url\": \"u\"\n\t\t}\n\t}\n}"
    );
    assert_eq!(remove_member(&after, &["mcpServers"], "b").unwrap(), before);
}

#[test]
fn an_emptied_container_is_closed_as_it_was() {
    for before in [
        "{\"permissions\": {\"allow\": []}}",
        "{\"permissions\": {\"allow\": [ /* none */ ]}}",
    ] {
        let after = add_values(before, &ALLOW, &texts(&["one"])).unwrap();
        let back = remove_value(&after, &ALLOW, "one").unwrap();
        assert_eq!(close_emptied(&back, &ALLOW).unwrap(), before);
    }
    assert!(is_blank("{\"a\": [ ]}", &["a"]));
    assert!(!is_blank("{\"a\": [ // x\n ]}", &["a"]));
    assert!(!is_blank("{\"a\": [1]}", &["a"]));
}

#[test]
fn only_the_address_is_replaced() {
    let before = "{\"mcpServers\": {\"b\": {\"headers\": {}, \"serverUrl\" : \"old\" /* x */}}}";
    let path = ["mcpServers", "b", "serverUrl"];
    let after = replace_text(before, &path, "new").unwrap();
    assert_eq!(after, before.replace("\"old\"", "\"new\""));
    assert_eq!(
        replace_text(before, &["mcpServers", "b"], "new"),
        Err(UnknownForm)
    );
}

#[test]
fn an_unknown_form_is_refused() {
    for text in [
        "",
        "{",
        "{\"a\": 1, \"a\": 2}",
        "{a: 1}",
        "{\"a\": 'x'}",
        "[1",
    ] {
        assert_eq!(read(text), Err(UnknownForm), "{text}");
    }
    assert_eq!(
        add_values("{\"permissions\": []}", &ALLOW, &texts(&["x"])),
        Err(UnknownForm)
    );
    assert_eq!(
        add_values("{\"permissions\": {\"allow\": {}}}", &ALLOW, &texts(&["x"])),
        Err(UnknownForm)
    );
    assert_eq!(add_member("[]", &[], "a", &json!(1)), Err(UnknownForm));
}

fn gap(case: &TestCase, reach: &mut ReachTracker) -> &'static str {
    let gaps = [
        "",
        " ",
        "\n  ",
        "\t",
        " /* c, ] */ ",
        " // c ] , \"\n",
        "\r\n\r\n",
    ];
    let pick = case.draw(gs::integers::<usize>().max_value(gaps.len() - 1));
    if gaps[pick].contains("//") {
        reach.mark("a line comment");
    }
    gaps[pick]
}

/// A list or an object of any style, with comments anywhere a program may put them.
fn container_text(
    case: &TestCase,
    reach: &mut ReachTracker,
    items: &[String],
    open: char,
    close: char,
) -> String {
    let mut text = format!("{open}{}", gap(case, reach));
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            text.push(',');
            text.push_str(gap(case, reach));
        }
        text.push_str(item);
        text.push_str(gap(case, reach));
    }
    if !items.is_empty() && case.draw(gs::booleans()) {
        reach.mark("a trailing comma");
        text.push(',');
        text.push_str(gap(case, reach));
    }
    text.push(close);
    text
}

/// Added entries come out again, and then every byte is as it was, whatever stands around
/// them and whichever of ours goes first.
#[test]
fn what_is_added_comes_out_again_without_a_trace() {
    let reach = RefCell::new(ReachTracker::new(&[
        "a line comment",
        "a trailing comma",
        "an empty container",
        "a rule that was there twice",
    ]));
    Hegel::new(|case| {
        let mut marks = reach.borrow_mut();
        let known = ["a", "b, \\\"c\\\"", "ours-1", "]"];
        let picks =
            case.draw(gs::vecs(gs::integers::<usize>().max_value(known.len() - 1)).max_size(4));
        if picks.is_empty() {
            marks.mark("an empty container");
        }
        if picks.iter().filter(|pick| **pick == 2).count() > 1 {
            marks.mark("a rule that was there twice");
        }
        let rules: Vec<_> = picks
            .iter()
            .map(|&pick| format!("\"{}\"", known[pick]))
            .collect();
        let list = container_text(&case, &mut marks, &rules, '[', ']');
        let members: Vec<_> = (0..picks.len())
            .map(|index| {
                format!(
                    "\"m{index}\"{}:{}{index}",
                    gap(&case, &mut marks),
                    gap(&case, &mut marks)
                )
            })
            .chain([format!("\"allow\": {list}")])
            .collect();
        let object = container_text(&case, &mut marks, &members, '{', '}');
        let before = format!(
            "{}{}{}",
            gap(&case, &mut marks),
            object,
            gap(&case, &mut marks)
        );
        drop(marks);

        let ours = texts(&["ours-1", "ours-2", "ours-3"]);
        let added = add_values(&before, &["allow"], &ours).unwrap();
        let added = add_member(&added, &[], "servers", &json!({"x": {"y": [1, {}]}})).unwrap();
        let mut text = added;
        let mut left = ours;
        let mut server = true;
        while server || !left.is_empty() {
            let pick = case.draw(gs::integers::<usize>().max_value(left.len()));
            if pick < left.len() {
                text = remove_value(&text, &["allow"], &left.remove(pick)).unwrap();
            } else if server {
                text = remove_member(&text, &[], "servers").unwrap();
                server = false;
            }
        }
        assert_eq!(close_emptied(&text, &["allow"]).unwrap(), before);
    })
    .settings(Settings::new().test_cases(1000))
    .run();
    reach.into_inner().assert_all_reached();
}
