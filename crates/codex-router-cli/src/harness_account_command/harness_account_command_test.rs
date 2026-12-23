#![deny(clippy::wildcard_enum_match_arm)]
use crate::cli_argument_parsing::CliCommand;
use std::ffi::OsString;
#[test]
fn legacy_and_harness_accounts_parse_separately() {
    let parse = |args: &str| CliCommand::parse(args.split_whitespace().map(OsString::from));
    assert!(matches!(
        parse("codex-router account list"),
        Ok(CliCommand::Account(_))
    ));
    assert!(matches!(
        parse("codex-router harness-account codex list"),
        Ok(CliCommand::HarnessAccount(_))
    ));
    assert!(parse("codex-router harness-account codex add --label test").is_err());
    assert!(
        parse("codex-router harness-account codex add --label test --organization-id org").is_err()
    );
    assert!(parse("codex-router harness-account floor invalid clear").is_err());
}
#[test]
fn weekly_floor_requires_a_bounded_integer_or_clear() {
    for raw in ["clear", "0", "1200", "1500"] {
        assert!(super::floor::parse_floor(raw).is_ok())
    }
    for raw in ["1501", "-1", "15%", "65536", ""] {
        assert!(
            super::floor::parse_floor(raw)
                .unwrap_err()
                .contains("0..=1500")
        )
    }
}
