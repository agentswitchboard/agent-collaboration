use super::{SavedPermissions, StoredThreadResumeRecord};
use serde_json::json;

#[test]
fn expanded_workspace_replays_custom_roots_network_and_temp_exclusions_or_refuses() {
    let mut entries = vec![
        json!({"path":{"type":"special","value":{"kind":"root"}},"access":"read"}),
        json!({"path":{"type":"path","path":"/work"},"access":"write"}),
        json!({"path":{"type":"path","path":"/extra"},"access":"write"}),
        json!({"path":{"type":"path","path":"/extra"},"access":"write"}),
    ];
    for root in ["/work", "/extra"] {
        for name in [".git", ".agents", ".codex", ".aws"] {
            entries.push(json!({"path":{"type":"path","path":format!("{root}/{name}")},"access":"read","missing_path_behavior":"skip"}));
        }
    }
    let parse = |entries: &[serde_json::Value]| {
        SavedPermissions::parse("target",StoredThreadResumeRecord{
        archived:false,approval_mode:"untrusted".into(),cwd:Some("/work".into()),
        sandbox_policy:json!({"type":"managed","network":"enabled","file_system":{"type":"restricted","entries":entries}}).to_string(),
    })
    };
    let policy = parse(&entries).unwrap();
    assert_eq!(
        policy.params,
        json!({"threadId":"target","approvalPolicy":"untrusted","sandbox":"workspace-write","cwd":"/work",
        "config":{"sandbox_workspace_write":{"writable_roots":["/extra"],"network_access":true,"exclude_slash_tmp":true,"exclude_tmpdir_env_var":true}}})
    );
    let mut reply = json!({"approvalPolicy":"untrusted","cwd":"/work","sandbox":{"type":"workspaceWrite","writableRoots":["/extra"],"networkAccess":true,"excludeTmpdirEnvVar":true,"excludeSlashTmp":true}});
    assert!(policy.matches(&reply));
    for field in ["networkAccess", "excludeTmpdirEnvVar", "excludeSlashTmp"] {
        reply["sandbox"][field] = json!(false);
        assert!(!policy.matches(&reply));
        reply["sandbox"][field] = json!(true);
    }
    entries.push(json!({"path":{"type":"path","path":"/work/private"},"access":"read"}));
    assert!(
        parse(&entries).is_none(),
        "cannot discard a narrower access rule"
    );
}

#[test]
fn unknown_config_cannot_become_unrestricted() {
    for (approval, policy) in [
        ("on-failure", r#"{"type":"disabled"}"#),
        ("never", r#"{"type":"disabled","restrictions":true}"#),
        ("future", r#"{"type":"danger-full-access"}"#),
        ("on-request", r#"{"type":"custom"}"#),
    ] {
        assert!(
            SavedPermissions::parse(
                "target",
                StoredThreadResumeRecord {
                    archived: false,
                    approval_mode: approval.into(),
                    sandbox_policy: policy.into(),
                    cwd: Some("/work".into())
                }
            )
            .is_none()
        );
    }
}

fn workspace_with_repeated_guards() -> Vec<serde_json::Value> {
    let mut entries =
        vec![json!({"path":{"type":"special","value":{"kind":"root"}},"access":"read"})];
    for directory in ["/work", "/extra"] {
        entries.push(json!({"path":{"type":"path","path":directory},"access":"write"}));
        for name in [".git", ".agents", ".codex", ".aws", ".git", ".agents"] {
            entries.push(json!({"path":{"type":"path","path":format!("{directory}/{name}")},"access":"read","missing_path_behavior":"skip"}));
        }
    }
    entries
}

fn project_workspace(entries: &[serde_json::Value]) -> Option<SavedPermissions> {
    SavedPermissions::parse("target",StoredThreadResumeRecord {
        archived:false, approval_mode:"untrusted".into(),cwd:Some("/work".into()),
        sandbox_policy: json!({"type":"managed","network":"enabled","file_system":{"type":"restricted","entries":entries}}).to_string(),
    })
}

#[test]
fn duplicate_read_guards_preserve_the_workspace_and_only_the_extra_root() {
    let mut entries = workspace_with_repeated_guards();
    for repeated_cwd in [false, true] {
        if repeated_cwd {
            entries.push(json!({"path":{"type":"path","path":"/work"},"access":"write"}));
        }
        let projected = project_workspace(&entries).expect("identical guards preserve the policy");
        assert_eq!(
            projected.params["config"]["sandbox_workspace_write"],
            json!({
                "writable_roots":["/extra"],"network_access":true,"exclude_tmpdir_env_var":true,"exclude_slash_tmp":true
            })
        );
    }
}

#[test]
fn repeated_guards_cannot_hide_a_missing_or_narrower_rule() {
    let entries = workspace_with_repeated_guards();
    assert!(project_workspace(&entries).is_some());
    for extra in [
        json!({"path":{"type":"path","path":"/extra/private"},"access":"read"}),
        json!({"path":{"type":"path","path":"/work/.git"},"access":"read","missing_path_behavior":"deny"}),
        json!({"path":{"type":"path","path":"/work/.agents"},"access":"future"}),
    ] {
        let mut restricted = entries.clone();
        restricted.push(extra);
        assert!(project_workspace(&restricted).is_none());
    }
    let mut missing = entries;
    missing.retain(|entry| entry["path"]["path"] != "/extra/.aws");
    assert!(project_workspace(&missing).is_none());
}
