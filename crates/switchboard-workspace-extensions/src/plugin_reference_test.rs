use super::*;
use hegel::generators as gs;

#[test]
fn only_a_full_commit_id_pins_a_plugin() {
    let full = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(CommitId::new(full).unwrap().as_str(), full);
    for refused in [
        "main",
        "v1.0.0",
        "",
        "0123456",
        &full.to_uppercase(),
        &format!("{full}0"),
    ] {
        assert!(CommitId::new(refused).is_err(), "{refused}");
    }
}

#[test]
fn names_that_mean_something_else_are_refused() {
    for refused in [
        "",
        "switchboard",
        "Upper",
        "a/b",
        "..",
        ".a",
        "a.",
        "a..b",
        "a b",
        "é",
        "-a",
    ] {
        assert!(PluginName::new(refused).is_err(), "{refused}");
    }
    for refused in ["", "..", ".", "a/b", "a b", "a?x"] {
        assert!(GitHubRepository::new(refused).is_err(), "{refused}");
    }
    for refused in ["", "-a", "a.b", "a/b", "a@b"] {
        assert!(GitHubOwner::new(refused).is_err(), "{refused}");
    }
}

/// Text that is close to a path, so that both sides of the rule are reached.
fn path_text(case: &hegel::TestCase) -> String {
    let pieces = [
        "a", "B", "plugins", ".", "..", "/", "//", "\\", ".git", ".GIT", "é", "\n", "\0", " ", "~",
    ];
    let count = case.draw(gs::integers::<usize>().max_value(8));
    (0..count)
        .map(|_| pieces[case.draw(gs::integers::<usize>().max_value(pieces.len() - 1))])
        .collect()
}

#[hegel::test(test_cases = 2000)]
fn an_accepted_folder_stays_inside_the_repository(case: hegel::TestCase) {
    let text = path_text(&case);
    let Ok(folder) = PluginFolder::new(text.clone()) else {
        return;
    };
    let root = std::path::Path::new("/repository");
    let joined = root.join(folder.as_str());
    assert!(joined.starts_with(root), "{text:?}");
    let plain = joined
        .strip_prefix(root)
        .unwrap()
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(name) if !name.eq_ignore_ascii_case(".git")));
    assert!(plain, "{text:?}");
    assert_eq!(folder.components().collect::<Vec<_>>().join("/"), text);
}

#[hegel::test(test_cases = 1000)]
fn an_accepted_name_is_one_folder_and_survives_the_record(case: hegel::TestCase) {
    let letters = ["a", "z", "0", "-", "_", ".", "A", "/", " ", "switchboard"];
    let count = case.draw(gs::integers::<usize>().max_value(70));
    let text: String = (0..count)
        .map(|_| letters[case.draw(gs::integers::<usize>().max_value(letters.len() - 1))])
        .collect();
    let json = serde_json::to_string(&text).unwrap();
    match PluginName::new(text.clone()) {
        Ok(name) => {
            assert!(
                is_plain_file_name(&text) && text == text.to_lowercase(),
                "{text}"
            );
            assert!(text != "switchboard" && !text.starts_with('.'), "{text}");
            assert_eq!(serde_json::from_str::<PluginName>(&json).unwrap(), name);
        }
        Err(_) => assert!(serde_json::from_str::<PluginName>(&json).is_err(), "{text}"),
    }
}

#[test]
fn ordinary_references_are_accepted() {
    for folder in ["", "plugins/one", "a b/c.d"] {
        assert_eq!(PluginFolder::new(folder).unwrap().as_str(), folder);
    }
    for accepted in ["a", "swift-lsp", "x_1.2"] {
        assert_eq!(PluginName::new(accepted).unwrap().as_str(), accepted);
    }
    assert!(GitHubOwner::new("Owner-1_company").is_ok());
    assert!(GitHubRepository::new(".github").is_ok());
}
