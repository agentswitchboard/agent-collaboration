use super::*;
use hegel::{Hegel, Settings, generators as gs};
use reach_test_support::ReachTracker;
use std::cell::RefCell;

fn server(url: &str) -> Table {
    Table::from_iter([
        ("url".to_owned(), Value::from(url)),
        ("mode".to_owned(), Value::from("approve")),
    ])
}

#[test]
fn a_server_goes_behind_everything_and_its_address_alone_is_replaced() {
    let before = "# mine\nmodel = 'm' # keep\n\n[mcp_servers.notes]\ncommand = \"n\"";
    let entry = server("one");
    let text = block(before, "ours", &entry);
    let after = append(before, "ours", &entry, &text).unwrap();
    assert_eq!(
        after,
        format!("{before}\n\n[mcp_servers.ours]\nmode = \"approve\"\nurl = \"one\"\n")
    );
    let moved = replace_url(&after, "ours", "two").unwrap();
    assert_eq!(moved, after.replace("\"one\"", "\"two\""));
    assert_eq!(
        remove(&moved, "ours", &text).unwrap(),
        format!("{before}\n\n"),
        "its table alone"
    );
    assert_eq!(remove(&after, "ours", &text).unwrap(), before);
}

#[test]
fn what_the_person_put_into_our_table_goes_with_it_and_the_next_tables_comment_stays() {
    let entry = server("one");
    let text = block("", "ours", &entry);
    let after = format!(
        "{text}disabled_tools = [\"x\"]\n[mcp_servers.ours.tools.y]\nm = 1\n\n# about z\n[z]\na = [\n[1],\n]\n"
    );
    assert_eq!(
        remove(&after, "ours", &text).unwrap(),
        "\n# about z\n[z]\na = [\n[1],\n]\n"
    );
}

#[test]
fn an_unknown_form_is_refused() {
    let entry = server("one");
    for before in [
        "mcp_servers = 3\n",
        "mcp_servers = {a = {}}\n",
        "a = \n",
        "[mcp_servers.ours]\nx = 1\n",
    ] {
        let text = block(before, "ours", &entry);
        assert_eq!(
            append(before, "ours", &entry, &text),
            Err(UnknownForm),
            "{before}"
        );
    }
    assert_eq!(
        replace_url("[mcp_servers.ours]\nx = 1\n", "ours", "u"),
        Err(UnknownForm)
    );
    assert_eq!(
        replace_url("mcp_servers.ours.url = \"a\"\n", "ours", "u"),
        Err(UnknownForm)
    );
}

/// Three servers go in and out, in any order, with tables that a program added meanwhile.
#[test]
fn what_is_added_comes_out_again_without_a_trace() {
    let reach = RefCell::new(ReachTracker::new(&[
        "no last line end",
        "a table behind ours",
        "nothing before",
    ]));
    Hegel::new(|case| {
        let before = case.draw(gs::sampled_from(vec![
            "",
            "a = 1",
            "a = 1\n",
            "a = 1\n\n",
            "\n\n",
            "# c",
            "[mcp_servers.notes]\nurl = \"n\" # c\n[t]\nb = \"\"\"\n[mcp_servers.ours-1]\n\"\"\"\n",
            "mcp_servers.notes.command = \"n\"\n",
            "[mcp_servers]\n",
        ]));
        if before.is_empty() {
            reach.borrow_mut().mark("nothing before");
        } else if !before.ends_with('\n') {
            reach.borrow_mut().mark("no last line end");
        }
        let mut text = before.to_owned();
        let mut blocks = Vec::new();
        let mut later = String::new();
        for index in 1..=3 {
            let (name, entry) = (format!("ours-{index}"), server("u"));
            let block = block(&text, &name, &entry);
            text = append(&text, &name, &entry, &block).unwrap();
            blocks.push((name, block));
            if case.draw(gs::booleans()) {
                let table = format!("\n# later\n[later{index}]\nx = [\n  1,\n]\n");
                text.push_str(&table);
                later.push_str(&table);
                reach.borrow_mut().mark("a table behind ours");
            }
        }
        while !blocks.is_empty() {
            let pick = case.draw(gs::integers::<usize>().max_value(blocks.len() - 1));
            let (name, block) = blocks.remove(pick);
            text = remove(&text, &name, &block).unwrap();
        }
        assert_eq!(text, format!("{before}{later}"));
    })
    .settings(Settings::new().test_cases(500))
    .run();
    reach.into_inner().assert_all_reached();
}
