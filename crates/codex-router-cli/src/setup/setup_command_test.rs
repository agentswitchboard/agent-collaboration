use crate::{CliContext, run_with_io};
#[test]
fn setup_uses_only_the_supplied_home_and_root() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let root = dir.path().join("router");
    let run = |verb: &str| {
        let mut output = vec![];
        let args = [
            "setup",
            verb,
            "--home",
            home.to_str().unwrap(),
            "--router-root",
            root.to_str().unwrap(),
            "--json",
        ];
        run_with_io(
            args.map(Into::into),
            &CliContext::new(vec![]),
            &mut output,
            &mut Vec::new(),
        )
        .unwrap();
        serde_json::from_slice::<Vec<serde_json::Value>>(&output).unwrap()
    };
    let preview = run("show");
    assert_eq!(preview.len(), 5);
    assert!(!home.exists() && !root.exists());
    assert_eq!(preview, run("apply"));
    assert!(run("apply").iter().all(|row| row["status"] == "unchanged"));
    assert!(
        std::fs::read_to_string(home.join(".claude.json"))
            .unwrap()
            .contains("http://127.0.0.1:19742/mcp/session")
    );
    assert!(run("undo").iter().all(|row| row["status"] == "remove"));
    assert!(!home.join(".claude.json").exists());
}
