use super::super::{create_tree, new_file};
use super::*;
#[test]
#[cfg(target_os = "macos")]
fn non_ascii_holder_without_inherited_locale() {
    let name = format!(
        "{}::detects_file_and_child_cwd_but_not_sibling",
        module_path!().split_once("::").unwrap().1
    );
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name])
        .env_remove("LANG")
        .env_remove("LC_ALL")
        .env_remove("LC_CTYPE")
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && output.contains("1 passed"),
        "{output}"
    );
}
#[test]
fn detects_file_and_child_cwd_but_not_sibling() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("pröfile");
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
