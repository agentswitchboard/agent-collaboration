use super::{
    Package, QUALIFIED, SDK, package_version, successful_output, supports_initialize_delivery,
};
#[test]
fn sdk_floor_requires_initialize_delivery() {
    for (version, supported) in [
        ("0.3.280", false),
        ("0.3.341-alpha", false),
        ("0.3.340", false),
        (QUALIFIED, true),
        ("0.4.0", true),
        ("unknown", false),
    ] {
        let p = Package {
            name: SDK.into(),
            version: version.into(),
        };
        assert_eq!(
            package_version(&p).is_some_and(|v| supports_initialize_delivery(&v)),
            supported,
            "{version}"
        );
    }
    assert!(
        package_version(&Package {
            name: "unrelated".into(),
            version: QUALIFIED.into()
        })
        .is_none()
    );
}
#[test]
fn failing_npm_root_does_not_expose_stdout_as_an_installation() {
    let npm = successful_output(false, b"/unused/node_modules\n");
    let pnpm = successful_output(true, b"/global/v11\n");
    assert!(npm.is_none());
    assert_eq!(
        [pnpm, npm].into_iter().flatten().collect::<Vec<_>>(),
        ["/global/v11"]
    );
}

const DISCOVERY_CHILD_ENV: &str = "CLAUDE_SDK_DISCOVERY_REX_STRIP_CHILD";
const DISCOVERY_SENTINEL: &str = "REX_STRIP_CLAUDE_DISCOVERY_VERIFIED";

fn discovery_child_selector(test_name: &str) -> String {
    let module = module_path!();
    let relative = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{relative}::{test_name}")
}

#[test]
fn discovery_output_strips_inherited_rex_vars() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(discovery_child_selector(
            "rex_strip_discovery_child_entrypoint",
        ))
        .arg("--nocapture")
        .env(DISCOVERY_CHILD_ENV, "1")
        .env("REX_BLOCK", "block:019f0000-0000-7000-8000-000000000001")
        .env("REX_SERVER", "unix:///tmp/rex.sock")
        .env("REX_SESSION", "session:parent")
        .env("REX_APP", "rex")
        .env("KEEP_NON_REX_MARKER", "ok")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains("test result: ok. 1 passed;"),
        "child selector must execute exactly one test:\n{stdout}"
    );
    assert!(
        stdout.contains(DISCOVERY_SENTINEL),
        "child entrypoint did not emit verification sentinel:\n{stdout}"
    );
}

#[tokio::test]
async fn rex_strip_discovery_child_entrypoint() {
    if std::env::var_os(DISCOVERY_CHILD_ENV).is_none() {
        return;
    }
    assert!(std::env::var_os("REX_BLOCK").is_some());
    assert_eq!(std::env::var("KEEP_NON_REX_MARKER").as_deref(), Ok("ok"));

    for clear in [false, true] {
        let env = super::LaunchEnvironment {
            clear,
            values: std::collections::BTreeMap::from([(
                "REX_EXPLICIT".to_owned(),
                "leak".to_owned(),
            )]),
        };
        let raw = env
            .output(std::path::Path::new("/usr/bin/env"), &[])
            .await
            .unwrap();
        let vars: std::collections::BTreeMap<String, String> = raw
            .lines()
            .filter_map(|line| {
                line.split_once('=')
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
            })
            .collect();
        let leaked: Vec<_> = vars.keys().filter(|k| k.starts_with("REX_")).collect();
        assert!(leaked.is_empty(), "clear={clear} leaked REX_*: {leaked:?}");
        if clear {
            assert!(!vars.contains_key("KEEP_NON_REX_MARKER"));
        } else {
            assert_eq!(
                vars.get("KEEP_NON_REX_MARKER").map(String::as_str),
                Some("ok")
            );
        }
    }
    println!("{DISCOVERY_SENTINEL}");
}
