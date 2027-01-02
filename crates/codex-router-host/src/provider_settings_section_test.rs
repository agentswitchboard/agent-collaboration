//! V30: the cache-warm setting is optional, defaults on for Claude, and is checked by name.
use super::*;
use crate::{load_or_create_provider_settings, router_settings_path};

const CLAUDE_WITHOUT_CACHE_WARM: &str = r#"{"enabled":true,"executable":null,"arguments":[]}"#;
const CURSOR_WITHOUT_CACHE_WARM: &str = r#"{"enabled":true,"executable":null,"arguments":["acp"]}"#;

/// A router root whose `settings.jsonc` carries these two provider entries.
fn router_root_with(claude: &str, cursor: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("router root");
    let text = format!(
        r#"{{"providers": {{"version":1,"providers":{{"claude":{claude},"cursor":{cursor}}}}}}}"#
    );
    std::fs::write(router_settings_path(root.path()), text).expect("settings fixture");
    root
}

fn load_providers(
    claude: &str,
    cursor: &str,
) -> Result<ProviderConfigurationEntries, crate::RouterSettingsError> {
    let root = router_root_with(claude, cursor);
    load_or_create_provider_settings(root.path())
}

/// Oracle: D1 R18, "work roots are one list in the Router's settings.jsonc.
/// By default: ~/code/projects, ~/dev/memory-logs, ~/dev/session-logs; the
/// toolchain caches; system temp, all of /tmp/agents/": a file written before
/// the list existed gets those defaults, expanded under the owner's home and
/// the system temp folder.
#[test]
fn a_file_without_work_roots_gets_the_default_list_expanded() {
    // Arrange
    let providers = load_providers(CLAUDE_WITHOUT_CACHE_WARM, CURSOR_WITHOUT_CACHE_WARM)
        .expect("a file written before workRoots existed stays valid");

    // Act
    let roots = providers.work_roots(
        std::path::Path::new("/Users/owner"),
        std::path::Path::new("/var/folders/t"),
    );

    // Assert
    let expected: Vec<std::path::PathBuf> = [
        "/Users/owner/code/projects",
        "/Users/owner/dev/memory-logs",
        "/Users/owner/dev/session-logs",
        "/Users/owner/.cargo",
        "/Users/owner/.rustup",
        "/Users/owner/Library/Caches",
        "/Users/owner/.cache",
        "/Users/owner/Library/pnpm",
        "/var/folders/t",
        "/tmp/agents",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .collect();
    assert_eq!(roots, expected);
}

/// Oracle: D1 R18's list, checked when read: an entry that is neither
/// absolute nor under ~/ or $TMPDIR is refused, naming it.
#[test]
fn a_relative_work_root_is_refused_naming_it() {
    // Arrange
    let root = tempfile::tempdir().expect("router root");
    std::fs::write(
        router_settings_path(root.path()),
        format!(
            r#"{{"providers": {{"version":1,"providers":{{"claude":{CLAUDE_WITHOUT_CACHE_WARM},"cursor":{CURSOR_WITHOUT_CACHE_WARM}}},"workRoots":["code/projects"]}}}}"#
        ),
    )
    .expect("settings fixture");

    // Act
    let loaded = load_or_create_provider_settings(root.path());

    // Assert
    let error = loaded.expect_err("a relative root is refused").to_string();
    assert!(error.contains("code/projects"), "{error}");
}

#[test]
fn existing_file_without_cache_warm_loads_with_claude_on_at_55_and_3() {
    let providers = load_providers(CLAUDE_WITHOUT_CACHE_WARM, CURSOR_WITHOUT_CACHE_WARM)
        .expect("a file written before the setting existed stays valid");

    assert_eq!(
        providers.claude().effective_cache_warm(),
        CacheWarmSetting {
            enabled: true,
            every_minutes: 55,
            for_hours: 3,
        }
    );
    assert_eq!(providers.cursor().cache_warm, None);
}

#[test]
fn an_antigravity_entry_without_cache_warm_runs_at_25_and_3() {
    let providers = load_providers_with_antigravity(
        r#"{"enabled":true,"executable":null,"arguments":["acp"]}"#,
    )
    .expect("antigravity entry");

    assert_eq!(
        providers
            .antigravity()
            .expect("opted in")
            .effective_antigravity_cache_warm(),
        CacheWarmSetting {
            enabled: true,
            every_minutes: 25,
            for_hours: 3,
        }
    );
}

#[test]
fn explicit_cache_warm_on_the_claude_entry_is_read() {
    let claude = r#"{"enabled":true,"executable":null,"arguments":[],"cacheWarm":{"enabled":false,"everyMinutes":30,"forHours":2}}"#;

    let providers = load_providers(claude, CURSOR_WITHOUT_CACHE_WARM).expect("explicit setting");

    assert_eq!(
        providers.claude().effective_cache_warm(),
        CacheWarmSetting {
            enabled: false,
            every_minutes: 30,
            for_hours: 2,
        }
    );
}

#[test]
fn cache_warm_on_the_cursor_entry_is_accepted_as_written() {
    let cursor = r#"{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":true,"everyMinutes":20,"forHours":2}}"#;

    let providers =
        load_providers(CLAUDE_WITHOUT_CACHE_WARM, cursor).expect("Cursor may keep a cache warm");

    assert_eq!(
        providers.cursor().cache_warm,
        Some(CacheWarmSetting {
            enabled: true,
            every_minutes: 20,
            for_hours: 2,
        })
    );
}

#[test]
fn a_zero_cadence_on_the_cursor_entry_is_refused_naming_the_entry() {
    let cursor = r#"{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":true,"everyMinutes":0,"forHours":2}}"#;

    let error = load_providers(CLAUDE_WITHOUT_CACHE_WARM, cursor)
        .expect_err("zero minutes would send continuously")
        .to_string();

    assert!(error.contains("cursor"), "{error}");
    assert!(error.contains("everyMinutes"), "{error}");
}

#[test]
fn zero_every_minutes_is_refused_naming_the_field() {
    let claude = r#"{"enabled":true,"executable":null,"arguments":[],"cacheWarm":{"enabled":true,"everyMinutes":0,"forHours":8}}"#;

    let error = load_providers(claude, CURSOR_WITHOUT_CACHE_WARM)
        .expect_err("zero minutes would send continuously")
        .to_string();

    assert!(error.contains("everyMinutes"), "{error}");
}

#[test]
fn zero_for_hours_is_refused_naming_the_field() {
    let claude = r#"{"enabled":true,"executable":null,"arguments":[],"cacheWarm":{"enabled":true,"everyMinutes":55,"forHours":0}}"#;

    let error = load_providers(claude, CURSOR_WITHOUT_CACHE_WARM)
        .expect_err("zero hours would never warm")
        .to_string();

    assert!(error.contains("forHours"), "{error}");
}

/// A router root whose `settings.jsonc` also carries this Antigravity entry.
fn router_root_with_antigravity(antigravity: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("router root");
    let text = format!(
        r#"{{"providers": {{"version":1,"providers":{{"claude":{CLAUDE_WITHOUT_CACHE_WARM},"cursor":{CURSOR_WITHOUT_CACHE_WARM},"antigravity":{antigravity}}}}}}}"#
    );
    std::fs::write(router_settings_path(root.path()), text).expect("settings fixture");
    root
}

fn load_providers_with_antigravity(
    antigravity: &str,
) -> Result<ProviderConfigurationEntries, crate::RouterSettingsError> {
    let root = router_root_with_antigravity(antigravity);
    load_or_create_provider_settings(root.path())
}

/// Oracle: DEL-12 Slice 1, Antigravity is opt-in: a file naming only Claude
/// and Cursor starts no Antigravity endpoint, and the default file written
/// for a new router root carries none.
#[test]
fn antigravity_is_absent_unless_the_owner_adds_its_entry() {
    // Arrange
    let root = tempfile::tempdir().expect("router root");

    // Act
    let existing = load_providers(CLAUDE_WITHOUT_CACHE_WARM, CURSOR_WITHOUT_CACHE_WARM)
        .expect("two-entry file stays valid");
    let fresh = load_or_create_provider_settings(root.path()).expect("default file");

    // Assert
    assert_eq!(existing.antigravity(), None);
    assert_eq!(fresh.antigravity(), None);
    let written = std::fs::read_to_string(router_settings_path(root.path())).expect("file");
    assert!(!written.contains("antigravity"), "{written}");
}

#[test]
fn an_antigravity_entry_is_read_as_written() {
    let providers = load_providers_with_antigravity(
        r#"{"enabled":true,"executable":"/opt/agy","arguments":["acp","--add-dir","/w"]}"#,
    )
    .expect("antigravity entry");

    let entry = providers.antigravity().expect("opted in");
    assert!(entry.enabled);
    assert_eq!(entry.executable, Some(PathBuf::from("/opt/agy")));
    assert_eq!(entry.arguments, vec!["acp", "--add-dir", "/w"]);
}

#[test]
fn cache_warm_on_the_antigravity_entry_is_accepted_as_written() {
    let providers = load_providers_with_antigravity(
        r#"{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":true,"everyMinutes":25,"forHours":4}}"#,
    )
    .expect("Antigravity may keep a cache warm");

    assert_eq!(
        providers.antigravity().and_then(|entry| entry.cache_warm),
        Some(CacheWarmSetting {
            enabled: true,
            every_minutes: 25,
            for_hours: 4,
        })
    );
}

#[test]
fn a_zero_window_on_the_antigravity_entry_is_refused_naming_the_entry() {
    let error = load_providers_with_antigravity(
        r#"{"enabled":true,"executable":null,"arguments":["acp"],"cacheWarm":{"enabled":true,"everyMinutes":25,"forHours":0}}"#,
    )
    .expect_err("zero hours would never warm")
    .to_string();

    assert!(error.contains("antigravity"), "{error}");
    assert!(error.contains("forHours"), "{error}");
}

/// Loads a providers section whose top level also carries `extra`, a JSON
/// fragment such as `"extraWorkRoots":[...]`.
fn load_providers_with_section_fields(
    extra: &str,
) -> Result<ProviderConfigurationEntries, crate::RouterSettingsError> {
    let root = router_root_with_section_fields(extra);
    load_or_create_provider_settings(root.path())
}

fn router_root_with_section_fields(extra: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("router root");
    std::fs::write(
        router_settings_path(root.path()),
        format!(
            r#"{{"providers": {{"version":1,"providers":{{"claude":{CLAUDE_WITHOUT_CACHE_WARM},"cursor":{CURSOR_WITHOUT_CACHE_WARM}}},{extra}}}}}"#
        ),
    )
    .expect("settings fixture");
    root
}

fn expanded_roots(providers: &ProviderConfigurationEntries) -> Vec<String> {
    providers
        .work_roots(Path::new("/Users/owner"), Path::new("/var/folders/t"))
        .iter()
        .map(|root| root.to_string_lossy().into_owned())
        .collect()
}

/// Oracle: design 2.4, `extraWorkRoots` appends to the default list without
/// replacing it, expands `~/`, `$TMPDIR/` and absolute entries, and drops an
/// entry the list already holds.
#[test]
fn extra_work_roots_append_to_the_defaults_once_each() {
    // Arrange
    let providers = load_providers_with_section_fields(
        r#""extraWorkRoots":["~/work/extra","$TMPDIR/agent-cache","/opt/shared","~/code/projects","/opt/shared"]"#,
    )
    .expect("extra roots are valid");

    // Act
    let roots = expanded_roots(&providers);

    // Assert
    let defaults = expanded_roots(&ProviderConfigurationEntries::default());
    assert_eq!(roots[..defaults.len()], defaults[..]);
    assert_eq!(
        roots[defaults.len()..],
        [
            "/Users/owner/work/extra",
            "/var/folders/t/agent-cache",
            "/opt/shared"
        ]
    );
}

/// Oracle: design 2.4, `extraWorkRoots` follows an explicit `workRoots`
/// list too, and an entry in both appears once, where `workRoots` put it.
#[test]
fn extra_work_roots_follow_an_explicit_work_roots_list() {
    // Arrange
    let providers = load_providers_with_section_fields(
        r#""workRoots":["/srv/a","$TMPDIR"],"extraWorkRoots":["/srv/b","/srv/a"]"#,
    )
    .expect("both lists are valid");

    // Act
    let roots = expanded_roots(&providers);

    // Assert
    assert_eq!(roots, ["/srv/a", "/var/folders/t", "/srv/b"]);
}

/// Oracle: design 2.4, a relative `extraWorkRoots` entry is refused with an
/// error naming the field and the entry.
#[test]
fn a_relative_extra_work_root_is_refused_naming_the_field() {
    // Act
    let error = load_providers_with_section_fields(r#""extraWorkRoots":["/srv/ok","scratch/x"]"#)
        .expect_err("a relative extra root is refused")
        .to_string();

    // Assert
    assert!(error.contains("\"extraWorkRoots\""), "{error}");
    assert!(error.contains("scratch/x"), "{error}");
}

#[test]
fn retired_account_setting_is_read_only_and_does_not_relax_the_provider_schema() {
    for retired in [None, Some(false), Some(true)] {
        let mut section = serde_json::json!({
            "version":1, "workRoots":["/srv/source"],"extraWorkRoots":["/srv/extra"],
            "providers":{
                "claude":{"enabled":true,"arguments":[],"sdkPath":"/opt/fixture/sdk"},
                "cursor":{"enabled":true,"arguments":["acp"]},
                "antigravity":{"enabled":true,"arguments":["acp"]}
            }
        });
        if let Some(value) = retired {
            section["harnessAccountsV2"] = serde_json::json!(value);
        }
        let root = tempfile::tempdir().unwrap();
        let path = router_settings_path(root.path());
        std::fs::write(&path, serde_json::json!({"providers":section}).to_string()).unwrap();
        let settings = load_or_create_provider_settings(root.path()).unwrap();
        assert_eq!(
            settings.has_retired_harness_accounts_v2(),
            retired.unwrap_or(false)
        );
        let serialized = serde_json::to_value(settings).unwrap();
        for name in ["cursor", "claude", "antigravity"] {
            assert_eq!(serialized["providers"][name]["enabled"], true);
            assert_eq!(
                serialized["providers"][name]["arguments"],
                section["providers"][name]["arguments"]
            );
        }
        assert_eq!(serialized["workRoots"], section["workRoots"]);
        assert_eq!(serialized["extraWorkRoots"], section["extraWorkRoots"]);
        assert!(serialized.get("harnessAccountsV2").is_none());
        section["unexpectedUnknownKey"] = serde_json::json!(true);
        assert!(serde_json::from_value::<ProviderConfigurationEntries>(section).is_err());
    }
}
