use super::*;
use serde_json::json;

fn answer(result: Value) -> PortalAnswer {
    PortalAnswer(response(result))
}

#[test]
fn the_checked_in_copy_has_the_portals_three_tools() {
    let list = ToolCatalog::default().list();
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["search_tools", "describe_tool", "call_tool"]);
    assert_eq!(
        differing_names(&checked_in(), &checked_in()),
        BTreeSet::new()
    );
}

#[test]
fn only_a_list_replaces_the_copy_and_only_once() {
    let catalog = ToolCatalog::default();
    catalog.learn(PortalAnswer(Map::from_iter([(
        "error".to_owned(),
        json!({}),
    )])));
    catalog.learn(answer(json!({ "tools": "none" })));
    assert_eq!(catalog.list()["result"], checked_in());

    catalog.learn(answer(json!({ "tools": [], "unknown": 1 })));
    catalog.learn(answer(json!({ "tools": [1] })));
    assert_eq!(
        catalog.list()["result"],
        json!({ "tools": [], "unknown": 1 })
    );
}

#[test]
fn a_difference_is_named_by_tool() {
    let mut changed = checked_in();
    changed["tools"][1]["description"] = json!("other");
    changed["tools"][2]["name"] = json!("renamed");
    let names: Vec<_> = differing_names(&checked_in(), &changed)
        .into_iter()
        .collect();
    assert_eq!(names, ["call_tool", "describe_tool", "renamed"]);
}
