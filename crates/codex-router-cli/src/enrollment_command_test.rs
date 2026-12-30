use std::ffi::OsString;
use std::path::PathBuf;

use switchboard_machine_enrollment::{
    CredentialStoreError, DeviceInstructions, EnrollmentEnd, EnrollmentFailure,
};

use super::{
    EnrollArguments, EnrollCommandError, EnrollmentStatusArguments, show_device_instructions,
};

#[test]
fn a_scope_refusal_tells_the_person_to_remove_the_machine() {
    let error = EnrollCommandError::Enrollment(EnrollmentFailure::Store(
        CredentialStoreError::EnrollmentScopeMismatch,
    ));

    assert_eq!(
        error.to_string(),
        "Remove this machine first, then enroll it in the new organization or sign-in deployment."
    );
}

#[test]
fn enrollment_arguments_take_the_organization_and_sign_in_origin() {
    let arguments = EnrollArguments::parse(
        [
            "--organization",
            "019a0000-0000-7000-8000-000000000001",
            "--sign-in",
            "https://signin.example/",
        ]
        .map(OsString::from),
    )
    .expect("explicit enrollment arguments");

    assert_eq!(
        arguments.organization_id.to_string(),
        "019a0000-0000-7000-8000-000000000001"
    );
    assert_eq!(
        arguments.sign_in.origin().as_str(),
        "https://signin.example/"
    );
    assert_eq!(arguments.router_root, None);
    let with_root = EnrollArguments::parse(
        [
            "--organization",
            "019a0000-0000-7000-8000-000000000001",
            "--sign-in",
            "https://signin.example/",
            "--router-root",
            "/tmp/custom-router-root",
        ]
        .map(OsString::from),
    )
    .expect("enrollment arguments with explicit router root");
    assert_eq!(
        with_root.router_root,
        Some(PathBuf::from("/tmp/custom-router-root"))
    );
    let refused = EnrollArguments::parse(
        [
            "--organization",
            "019a0000-0000-7000-8000-000000000001",
            "--sign-in",
            "https://person:private@signin.example/",
        ]
        .map(OsString::from),
    );
    assert!(matches!(refused, Err(EnrollCommandError::SignInOrigin)));
}

#[test]
fn enrollment_command_shows_only_the_approval_link_and_personal_code() {
    let instructions = DeviceInstructions {
        user_code: "TEST-USER".to_owned(),
        verification_link: "https://signin.example/device?user_code=TEST-USER"
            .parse()
            .expect("fixture link"),
    };
    let mut output = Vec::new();

    show_device_instructions(&mut output, &instructions).expect("write to the captured terminal");

    assert_eq!(
        output,
        b"Open https://signin.example/device?user_code=TEST-USER\nCode TEST-USER\n"
    );
}

#[test]
fn terminal_enrollment_messages_say_what_to_do_next() {
    for (failure, wording) in [
        (
            EnrollmentFailure::Ended(EnrollmentEnd::Denied),
            "Ask an approver",
        ),
        (
            EnrollmentFailure::Ended(EnrollmentEnd::Expired),
            "fresh code",
        ),
        (
            EnrollmentFailure::Ended(EnrollmentEnd::LocalCredentialLost),
            "Run enroll again",
        ),
        (
            EnrollmentFailure::NoDurableStore,
            "no durable credential store",
        ),
        (
            EnrollmentFailure::ReplacementConflict,
            "Check the current enrollment",
        ),
    ] {
        assert!(
            EnrollCommandError::Enrollment(failure)
                .to_string()
                .contains(wording)
        );
    }
}

#[test]
fn enrollment_status_arguments_parse_optional_router_root() {
    let default = EnrollmentStatusArguments::parse([]).expect("default status arguments");
    assert_eq!(default.router_root, None);

    let explicit = EnrollmentStatusArguments::parse(
        ["--router-root", "/tmp/custom-status"].map(OsString::from),
    )
    .expect("status arguments with explicit router root");
    assert_eq!(
        explicit.router_root,
        Some(PathBuf::from("/tmp/custom-status"))
    );

    assert!(matches!(
        EnrollmentStatusArguments::parse(["--unknown"].map(OsString::from)),
        Err(EnrollCommandError::StatusArguments)
    ));
}

#[tokio::test]
async fn enrollment_commands_thread_explicit_router_root_through_cli_dispatch() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    // Leave space for the operator socket under the per-process test directory.
    let temp = tempfile::Builder::new()
        .prefix("r")
        .tempdir()
        .expect("temp root");
    let custom_root = temp.path().to_owned();
    std::fs::set_permissions(&custom_root, std::fs::Permissions::from_mode(0o700))
        .expect("private custom root");
    let machine_id =
        switchboard_credentials_store::load_or_create_machine_id(&custom_root, 1_790_000_000_000)
            .await
            .expect("seed machine identity in custom root");

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    crate::run_with_io_async(
        vec![
            OsString::from("codex-router"),
            OsString::from("enrollment"),
            OsString::from("status"),
            OsString::from("--router-root"),
            custom_root.clone().into_os_string(),
        ],
        &crate::CliContext::new(Vec::new()),
        &mut stdout,
        &mut stderr,
    )
    .await
    .expect("enrollment status with explicit router root");
    let rendered = String::from_utf8(stdout).expect("utf-8 status output");
    assert!(
        rendered.contains(&format!("Machine: {machine_id}\n")),
        "expected status to read seeded custom root, got:\n{rendered}"
    );
    assert!(stderr.is_empty());

    // A non-private (0o755) explicit --router-root on `enroll` must reach
    // ValidatedEnrollmentRoot and fail with InvalidRoot in both debug and release
    // builds without touching default_router_root() or making any network call.
    let non_private_root = temp.path().join("non-private-enroll-root");
    std::fs::DirBuilder::new()
        .mode(0o755)
        .create(&non_private_root)
        .expect("non-private custom root");
    std::fs::set_permissions(&non_private_root, std::fs::Permissions::from_mode(0o755))
        .expect("force non-private permissions regardless of umask");
    let mut enroll_stdout = Vec::new();
    let mut enroll_stderr = Vec::new();
    let error = crate::run_with_io_async(
        vec![
            OsString::from("codex-router"),
            OsString::from("enroll"),
            OsString::from("--organization"),
            OsString::from("019a0000-0000-7000-8000-000000000001"),
            OsString::from("--sign-in"),
            OsString::from("https://signin.example/"),
            OsString::from("--router-root"),
            non_private_root.into_os_string(),
        ],
        &crate::CliContext::new(Vec::new()),
        &mut enroll_stdout,
        &mut enroll_stderr,
    )
    .await
    .expect_err("non-private explicit router root must be rejected");
    assert!(
        matches!(
            error,
            crate::CliError::Enrollment(EnrollCommandError::InvalidRoot)
        ),
        "expected InvalidRoot from threaded --router-root, got: {error:?}"
    );
}
