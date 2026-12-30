//! Compiled harness-account commands against isolated, file-backed test custody.
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const OWNER: &str = "019abcde-f001-7a23-8b45-6789abcdef21";
const CANARY: &str = "synthetic-stdin-credential";

struct AccountCli(tempfile::TempDir);

#[expect(
    clippy::expect_used,
    reason = "a missing fixture prerequisite must fail the test"
)]
impl AccountCli {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("allocate isolated CLI home");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .expect("secure CLI home");
        Self(dir)
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn invoke(&self, args: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_codex-router"))
            .env_clear()
            .current_dir(self.root())
            .env("HOME", self.root())
            .env("CODEX_HOME", self.root().join(".codex"))
            .env("OPENAI_API_KEY", "ambient-key")
            .env("OPENAI_BASE_URL", "https://ambient.invalid")
            .env("CODEX_ROUTER_TOKEN", "ambient-token")
            .args(["harness-account", "--router-root"])
            .arg(self.root())
            .arg("--json")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start fixture CLI");
        let write = child
            .stdin
            .take()
            .expect("piped CLI stdin")
            .write_all(input.as_bytes());
        let output = child.wait_with_output().expect("collect CLI result");
        if let Err(error) = write {
            // A wrong-harness refusal may close stdin before reading anything.
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            assert!(!output.status.success());
        }
        for stream in [&output.stdout, &output.stderr] {
            assert!(
                !String::from_utf8_lossy(stream).contains(CANARY),
                "credential leaked by {args:?}"
            );
        }
        output
    }

    fn success(&self, args: &[&str], input: &str) -> Value {
        let output = self.invoke(args, input);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("decode fixture JSON")
    }

    fn refused(&self, args: &[&str], input: &str) {
        let output = self.invoke(args, input);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(!output.stderr.is_empty());
    }

    fn add(&self, harness: &str, label: &str, method: Option<&str>) -> Value {
        let mut args = vec![harness, "add", "--label", label, "--owner-person-id", OWNER];
        if let Some(method) = method {
            args.extend(["--auth-method", method]);
        }
        let profile = self.success(&args, "");
        assert_eq!(
            profile.get("owner_person_id").and_then(Value::as_str),
            Some(OWNER)
        );
        assert_eq!(profile.get("label").and_then(Value::as_str), Some(label));
        assert_eq!(
            profile.get("admin_status").and_then(Value::as_str),
            Some("Enabled")
        );
        assert!(profile.get("local_principal_digest").is_none());
        profile
    }

    fn stored_status(&self, harness: &str, id: &str) -> Value {
        let mut response = self.success(&[harness, "status", "--profile", id], "");
        let row = response
            .as_object_mut()
            .expect("single stored status returns a profile object");
        assert_eq!(row.remove("source"), Some(json!("stored")));
        assert_eq!(row.remove("live_runtime"), Some(json!("not_running")));
        response
    }

    fn credential_record(&self, id: &str) -> PathBuf {
        // The file backend keys harness records by the first 24 bytes of SHA-512.
        let digest = Sha512::digest(format!("harness-token:{id}").as_bytes());
        let name = digest
            .iter()
            .take(24)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.root()
            .join("harness-token-custody")
            .join(format!("{name}.sealed.v1"))
    }
}

#[test]
fn add_list_status_and_admin_changes_stay_with_the_named_harness() {
    let cli = AccountCli::new();
    let profiles = [
        ("claude", "Claude", cli.add("claude", "primary", None)),
        (
            "antigravity",
            "Antigravity",
            cli.add("antigravity", "primary", None),
        ),
        ("codex", "Codex", cli.add("codex", "primary", None)),
    ];
    for (harness, tag, profile) in &profiles {
        let id = profile["profile_id"].as_str().unwrap();
        assert_eq!(profile["auth_method"], "oauth");
        assert_eq!(profile["harness"], *tag);
        assert_eq!(cli.success(&[harness, "list"], ""), json!([profile]));
        assert_eq!(
            cli.success(&[harness, "status"], ""),
            json!({"source":"stored","live_runtime":"not_running","profiles":[profile]})
        );
        for (other, _, _) in &profiles {
            if other != harness {
                for action in ["status", "disable", "enable", "drain", "retire"] {
                    cli.refused(&[other, action, "--profile", id], "");
                }
            }
        }
        let status = || cli.stored_status(harness, id);
        assert_eq!(&status(), profile);
        for (action, expected) in [
            ("disable", "Disabled"),
            ("enable", "Enabled"),
            ("drain", "Draining"),
            ("retire", "Retired"),
        ] {
            let changed = cli.success(&[harness, action, "--profile", id], "");
            assert_eq!(changed["admin_status"], expected);
            assert_eq!(changed["profile_id"], id);
            assert_eq!(status(), changed);
        }
    }
    for harness in ["antigravity", "codex"] {
        cli.refused(
            &[
                harness,
                "add",
                "--label",
                "invalid",
                "--owner-person-id",
                OWNER,
                "--auth-method",
                "setup-token",
            ],
            "",
        );
    }
}

#[test]
fn sealing_writes_only_the_selected_profile_and_refusals_preserve_existing_records() {
    let cli = AccountCli::new();
    let mut records = Vec::new();
    for (harness, method, expected, command, wrong, wrong_command) in [
        (
            "claude",
            "setup-token",
            "setupToken",
            "seal-credential",
            "antigravity",
            "seal-api-key",
        ),
        (
            "claude",
            "api-key",
            "apiKey",
            "seal-credential",
            "antigravity",
            "seal-api-key",
        ),
        (
            "antigravity",
            "api-key",
            "apiKey",
            "seal-api-key",
            "claude",
            "seal-credential",
        ),
    ] {
        let profile = cli.add(harness, method, Some(method));
        assert_eq!(profile["auth_method"], expected);
        let id = profile["profile_id"].as_str().unwrap();
        let record = cli.credential_record(id);
        let args = [harness, command, "--profile", id];
        let input = format!("{CANARY}-{harness}-{method}\n");
        cli.refused(&[wrong, wrong_command, "--profile", id], &input);
        cli.refused(&args, "\n");
        cli.refused(&args, &format!("{CANARY}\nextra\n"));
        assert!(!record.exists());
        let mut expected_row = profile.clone();
        expected_row["sealed"] = json!(true);
        assert_eq!(cli.success(&args, &input), expected_row);
        let meta = fs::symlink_metadata(&record).unwrap();
        assert!(meta.is_file());
        assert_eq!(meta.mode() & 0o7777, 0o600);
        assert_eq!(meta.nlink(), 1);
        let bytes = fs::read(&record).unwrap();
        assert!(bytes.len() > input.len());
        assert!(!bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()));
        assert_eq!(cli.success(&args, input.trim_end()), expected_row);
        let replacement = fs::read(&record).unwrap();
        assert_eq!(replacement.len(), bytes.len(), "newline must not be sealed");
        assert_ne!(replacement, bytes);
        assert!(
            !replacement
                .windows(CANARY.len())
                .any(|w| w == CANARY.as_bytes())
        );
        records.push((record, replacement));
        cli.refused(&args, "");
        cli.refused(&[wrong, wrong_command, "--profile", id], CANARY);
        assert_eq!(cli.stored_status(harness, id), profile);
    }
    for (harness, command) in [
        ("claude", "seal-credential"),
        ("antigravity", "seal-api-key"),
    ] {
        let oauth = cli.add(harness, "oauth", None);
        let id = oauth["profile_id"].as_str().unwrap();
        cli.refused(&[harness, command, "--profile", id], CANARY);
        assert!(!cli.credential_record(id).exists());
    }
    for (path, original) in records {
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[expect(
    clippy::expect_used,
    reason = "a missing fixture prerequisite must fail the test"
)]
fn fake_codex(root: &Path, profile_id: &str, outcome: &str) -> PathBuf {
    let executable = root.join("codex-fixture.ts");
    let script = r#"
import * as fs from "node:fs";
import {join} from "node:path";
const home = process.env.HOME;
const profile = join(home, "harness-profiles", PROFILE_ID);
const mode = OUTCOME;
fs.writeFileSync(join(home, "invoked"), "entered");
if (process.env.CODEX_HOME !== profile) process.exit(10);
if (JSON.stringify(process.argv.slice(2)) !== '["login","--with-api-key"]') process.exit(11);
if (["OPENAI_API_KEY", "OPENAI_BASE_URL", "CODEX_ROUTER_TOKEN"].some(k => k in process.env)) process.exit(12);
if (!/^cli_auth_credentials_store\s*=\s*["']file["']/m.test(fs.readFileSync(join(profile, "config.toml"), "utf8"))) process.exit(13);
const key = fs.readFileSync(0, "utf8");
if (!key || /\s/.test(key) || Object.values(process.env).some(v => v.includes(key))) process.exit(14);
const auth = join(profile, "auth.json");
const contents = JSON.stringify({OPENAI_API_KEY: mode === "mismatch" ? "different" : key});
if (mode === "symlink") {
    const target = join(home, "fixture-target");
    fs.writeFileSync(target, contents, {mode: 0o600});
    fs.symlinkSync(target, auth);
} else if (mode !== "stale") {
    fs.writeFileSync(auth, contents, {mode: 0o600});
    if (mode === "exposed") fs.chmodSync(auth, 0o644);
    if (mode === "hardlink") fs.linkSync(auth, join(home, "fixture-alias"));
}
fs.writeFileSync(join(home, "invoked"), mode);
if (mode === "failed") {
    fs.writeSync(1, key);
    fs.writeSync(2, key);
    process.exit(1);
}
"#;
    let source = script
        .replace("PROFILE_ID", &json!(profile_id).to_string())
        .replace("OUTCOME", &json!(outcome).to_string());
    let node = node_test_fixture::node_executable().expect("locate fixture Node");
    fs::write(&executable, format!("#!{}{source}", node.display())).expect("write fixture");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))
        .expect("mark fixture executable");
    executable
}

#[expect(
    clippy::expect_used,
    reason = "a missing fixture prerequisite must fail the test"
)]
fn key_login<'a>(id: &'a str, executable: &'a Path) -> [&'a str; 7] {
    [
        "codex",
        "login",
        "--profile",
        id,
        "--with-api-key",
        "--codex-executable",
        executable.to_str().expect("UTF-8 executable"),
    ]
}

#[test]
fn codex_api_key_login_requires_the_right_profile_and_passes_only_stdin() {
    let cli = AccountCli::new();
    let profile = cli.add("codex", "keyed", Some("api-key"));
    assert_eq!(profile["auth_method"], "apiKey");
    let id = profile["profile_id"].as_str().unwrap();
    let executable = fake_codex(cli.root(), id, "ok");
    for wrong in [
        cli.add("codex", "device", None),
        cli.add("claude", "keyed", Some("api-key")),
    ] {
        cli.refused(
            &key_login(wrong["profile_id"].as_str().unwrap(), &executable),
            CANARY,
        );
    }
    let args = key_login(id, &executable);
    cli.refused(&args, "\n");
    assert!(!cli.root().join("invoked").exists());
    let logged_in = cli.success(&args, &format!("{CANARY}\n"));
    let mut expected = profile.clone();
    expected["logged_in"] = json!(true);
    assert_eq!(logged_in, expected);
    assert_eq!(
        fs::read_to_string(cli.root().join("invoked")).unwrap(),
        "ok"
    );
    let auth = cli
        .root()
        .join("harness-profiles")
        .join(id)
        .join("auth.json");
    let metadata = fs::symlink_metadata(&auth).unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.mode() & 0o7777, 0o600);
    assert_eq!(metadata.nlink(), 1);
    let document: Value = serde_json::from_slice(&fs::read(auth).unwrap()).unwrap();
    assert!(document["OPENAI_API_KEY"] == CANARY);
    assert!(!cli.root().join(".codex/auth.json").exists());

    let stale = fake_codex(cli.root(), id, "stale");
    cli.refused(&key_login(id, &stale), CANARY);
    assert_eq!(
        fs::read_to_string(cli.root().join("invoked")).unwrap(),
        "stale"
    );
}

#[test]
fn codex_refuses_invalid_child_output_without_echoing_the_key() {
    for outcome in ["failed", "symlink", "hardlink", "exposed", "mismatch"] {
        let cli = AccountCli::new();
        let profile = cli.add("codex", "keyed", Some("api-key"));
        let id = profile["profile_id"].as_str().unwrap();
        let executable = fake_codex(cli.root(), id, outcome);
        cli.refused(&key_login(id, &executable), CANARY);
        assert_eq!(
            fs::read_to_string(cli.root().join("invoked")).unwrap(),
            outcome
        );
    }
}

#[test]
fn codex_rejects_unsafe_existing_auth_before_invoking_the_child() {
    for redirected in [true, false] {
        let cli = AccountCli::new();
        let profile = cli.add("codex", "keyed", Some("api-key"));
        let id = profile["profile_id"].as_str().unwrap();
        let executable = fake_codex(cli.root(), id, "ok");
        let auth = cli
            .root()
            .join("harness-profiles")
            .join(id)
            .join("auth.json");
        let original = if redirected {
            let original = cli.root().join("original");
            symlink(&original, &auth).unwrap();
            original
        } else {
            auth
        };
        fs::write(&original, "unchanged").unwrap();
        let mode = if redirected { 0o600 } else { 0o644 };
        fs::set_permissions(&original, fs::Permissions::from_mode(mode)).unwrap();
        cli.refused(&key_login(id, &executable), CANARY);
        assert!(!cli.root().join("invoked").exists());
        assert_eq!(fs::read_to_string(original).unwrap(), "unchanged");
    }
}
