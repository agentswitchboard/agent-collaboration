use super::super::{create_tree, new_file};
use super::*;
#[test]
fn detects_file_and_child_cwd_but_not_sibling() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("profile");
    let file = home.join(".gemini/antigravity-cli/conversations/chat.db");
    create_tree(file.parent().unwrap()).unwrap();
    let check_now = || check(&home, &root.join("history.jsonl"));
    let _sibling = new_file(&root.join("other")).unwrap();
    let held = new_file(&file).unwrap();
    assert!(
        matches!(check_now(),Err(MergeError::ActiveHolders{holders}) if holders.iter().any(|h|h.pid==std::process::id()&&h.path==file))
    );
    drop(held);
    let mut child = std::process::Command::new("/bin/cat")
        .current_dir(&home)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let found = check_now();
    assert!(child.wait().unwrap().success());
    assert!(
        matches!(found,Err(MergeError::ActiveHolders{holders}) if holders.iter().any(|h|h.pid==child.id()))
    );
    check_now().unwrap();
}
