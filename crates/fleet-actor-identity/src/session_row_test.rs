use super::*;
use hegel::generators as gs;

#[test]
fn generated_custom_programs_retain_their_exact_wire_and_row_identity() {
    let mut checked = 0;
    hegel::Hegel::new(|case: hegel::TestCase| {
        let size = case.draw(gs::integers::<usize>().min_value(1).max_value(32));
        let id: String = (0..size)
            .map(|index| {
                let mut alphabet: Vec<_> = ('a'..='z').chain('0'..='9').collect();
                if index > 0 {
                    alphabet.push('-');
                }
                case.draw(gs::sampled_from(alphabet))
            })
            .collect();
        let size = case.draw(gs::integers::<usize>().min_value(1).max_value(64));
        let name: String = (0..size)
            .map(|index| {
                let mut symbols = vec!['A', 'z', '9', '🦁', '界', 'é', 'م', '-', '"'];
                if index > 0 && index + 1 < size {
                    symbols.push(' ');
                }
                case.draw(gs::sampled_from(symbols))
            })
            .collect();
        let literal = serde_json::json!({"custom":{"id":id,"name":name}});
        let program: AgentProgram = serde_json::from_value(literal.clone()).unwrap();
        let columns = program_columns(&program);
        assert_eq!(columns, ("custom", Some(id.as_str()), Some(name.as_str())));
        let restored = decode_agent_program(columns.0, columns.1, columns.2).unwrap();
        assert_eq!(restored, program);
        assert_eq!(serde_json::to_value(restored).unwrap(), literal);
        checked += 1;
    })
    .settings(hegel::Settings::new().test_cases(300).seed(Some(82)))
    .run();
    eprintln!("custom program round trips={checked}");
    assert!(checked >= 300);
}

#[test]
fn only_custom_rows_require_both_valid_columns() {
    for (tag, kind) in [
        ("codex", HarnessKind::Codex),
        ("claude", HarnessKind::Claude),
        ("cursor", HarnessKind::Cursor),
        ("antigravity", HarnessKind::Antigravity),
    ] {
        let program = AgentProgram::BuiltIn(kind);
        assert_eq!(program_columns(&program), (tag, None, None));
        assert_eq!(decode_agent_program(tag, None, None).unwrap(), program);
        assert_eq!(serde_json::to_value(program).unwrap(), tag);
    }
    for tag in [
        "codex",
        "claude",
        "cursor",
        "antigravity",
        "custom",
        "unknown",
    ] {
        for id in [None, Some("my-agent"), Some("-bad")] {
            for name in [None, Some("Claude"), Some(" ")] {
                if (tag == "custom" && id == Some("my-agent") && name == Some("Claude"))
                    || (tag != "unknown" && tag != "custom" && id.is_none() && name.is_none())
                {
                    continue;
                }
                assert!(
                    matches!(
                        decode_agent_program(tag, id, name),
                        Err(StoreFailure::Corrupt { .. })
                    ),
                    "{tag} {id:?} {name:?}"
                );
            }
        }
    }
}
