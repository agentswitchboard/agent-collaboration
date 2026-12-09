use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::Path,
};

use super::{
    InteractiveSessionTokenFiles, TOKEN_DIRECTORY_NAME, TokenFileError, is_router_session_token,
    token_file_name, verify_private_router_root,
};

const TOKEN_A: &str = "sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const TOKEN_B: &str = "sb_mcp_ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";

fn private_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_file_name_is_the_lowercase_sha256_of_the_exact_session_id() {
    // SHA-256("abc"), FIPS 180-2 test vector.
    assert_eq!(
        token_file_name("abc"),
        "session-ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.token"
    );
    assert_ne!(token_file_name("Abc"), token_file_name("abc"));
}

#[test]
fn session_ids_that_differ_only_by_case_get_separate_files_that_never_overwrite() {
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());

    files.create("Abc", TOKEN_A).unwrap();
    files.create("abc", TOKEN_B).unwrap();

    assert_ne!(files.path_for("Abc"), files.path_for("abc"));
    assert_eq!(files.read("Abc").unwrap().unwrap().as_str(), TOKEN_A);
    assert_eq!(files.read("abc").unwrap().unwrap().as_str(), TOKEN_B);
    assert_eq!(fs::read_dir(files.directory()).unwrap().count(), 2);
}

#[test]
fn created_files_are_0600_inside_a_0700_directory_and_are_never_replaced() {
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());

    files.create("chat-1", TOKEN_A).unwrap();
    let refused = files.create("chat-1", TOKEN_B).unwrap_err();

    assert!(
        matches!(refused, TokenFileError::AlreadyExists(_)),
        "{refused}"
    );
    assert_eq!(mode_of(&files.directory()), 0o700);
    assert_eq!(mode_of(&files.path_for("chat-1")), 0o600);
    assert_eq!(files.read("chat-1").unwrap().unwrap().as_str(), TOKEN_A);
    assert_eq!(
        fs::read_dir(files.directory()).unwrap().count(),
        1,
        "no temporary file is left behind"
    );
}

#[test]
fn a_missing_directory_or_file_reads_as_no_token() {
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());

    assert!(files.read("chat-1").unwrap().is_none());
    fs::create_dir(files.directory()).unwrap();
    fs::set_permissions(files.directory(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(files.read("chat-1").unwrap().is_none());
}

#[test]
fn a_leaf_that_is_not_exactly_a_private_regular_file_is_refused() {
    for mode in [0o400, 0o640, 0o644, 0o700, 0o604] {
        let root = private_root();
        let files = InteractiveSessionTokenFiles::new(root.path());
        files.create("chat-1", TOKEN_A).unwrap();
        fs::set_permissions(files.path_for("chat-1"), fs::Permissions::from_mode(mode)).unwrap();

        let refused = files.read("chat-1").unwrap_err();

        assert!(
            matches!(refused, TokenFileError::UnsafeFile(_)),
            "{mode:o}: {refused}"
        );
        assert!(!refused.to_string().contains(TOKEN_A));
    }
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    files.create("elsewhere", TOKEN_A).unwrap();
    symlink(files.path_for("elsewhere"), files.path_for("chat-1")).unwrap();
    assert!(matches!(
        files.read("chat-1").unwrap_err(),
        TokenFileError::UnsafeFile(_)
    ));
}

#[test]
fn a_token_directory_that_is_a_symlink_or_shared_is_refused_and_never_changed() {
    let root = private_root();
    let elsewhere = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    fs::set_permissions(elsewhere.path(), fs::Permissions::from_mode(0o755)).unwrap();
    symlink(elsewhere.path(), files.directory()).unwrap();

    assert!(matches!(
        files.read("chat-1").unwrap_err(),
        TokenFileError::UnsafeDirectory(_)
    ));
    assert!(matches!(
        files.create("chat-1", TOKEN_A).unwrap_err(),
        TokenFileError::UnsafeDirectory(_)
    ));
    assert_eq!(
        mode_of(elsewhere.path()),
        0o755,
        "never chmod through a symlink"
    );
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);

    let shared = private_root();
    let files = InteractiveSessionTokenFiles::new(shared.path());
    fs::create_dir(files.directory()).unwrap();
    fs::set_permissions(files.directory(), fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(
        files.create("chat-1", TOKEN_A).unwrap_err(),
        TokenFileError::UnsafeDirectory(_)
    ));
    assert_eq!(mode_of(&files.directory()), 0o750);
}

#[test]
fn a_router_root_that_is_a_symlink_or_shared_is_refused() {
    let real = private_root();
    let links = private_root();
    let linked_root = links.path().join("router");
    symlink(real.path(), &linked_root).unwrap();
    let files = InteractiveSessionTokenFiles::new(&linked_root);
    assert!(matches!(
        files.create("chat-1", TOKEN_A).unwrap_err(),
        TokenFileError::UnsafeRouterRoot(_)
    ));
    assert!(!real.path().join(TOKEN_DIRECTORY_NAME).exists());

    let shared = private_root();
    let files = InteractiveSessionTokenFiles::new(shared.path());
    fs::set_permissions(shared.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        files.read("chat-1").unwrap().is_none(),
        "a root that never held a token answers no token"
    );
    fs::set_permissions(shared.path(), fs::Permissions::from_mode(0o700)).unwrap();
    files.create("chat-1", TOKEN_A).unwrap();
    fs::set_permissions(shared.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        files.read("chat-1").unwrap_err(),
        TokenFileError::UnsafeRouterRoot(_)
    ));
    assert!(matches!(
        files.create("chat-2", TOKEN_B).unwrap_err(),
        TokenFileError::UnsafeRouterRoot(_)
    ));
}

#[test]
fn the_router_root_check_accepts_only_a_private_real_directory() {
    // Arrange
    let root = private_root();
    let shared = root.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
    let linked = root.path().join("linked");
    symlink(root.path(), &linked).unwrap();

    // Act and Assert: the private root passes; a shared one or a symlink to a private one
    // is refused before anything inside it is opened.
    verify_private_router_root(root.path()).unwrap();
    for refused in [&shared, &linked] {
        assert!(
            matches!(
                verify_private_router_root(refused),
                Err(TokenFileError::UnsafeRouterRoot(_))
            ),
            "{}",
            refused.display()
        );
    }
}

#[test]
fn each_refusal_names_the_repair_for_what_was_refused() {
    // Arrange
    let leaf = Path::new("/r/mcp-tokens/session-x.token").to_owned();
    let directory = Path::new("/r/mcp-tokens").to_owned();
    let root = Path::new("/r").to_owned();

    // Act
    let file_step = TokenFileError::UnsafeFile(leaf.clone()).next_step();
    let token_step = TokenFileError::InvalidToken(leaf).next_step();
    let directory_step = TokenFileError::UnsafeDirectory(directory).next_step();
    let root_step = TokenFileError::UnsafeRouterRoot(root).next_step();

    // Assert: only a bad leaf is removed; a directory or root is fixed in place.
    assert!(file_step.starts_with("Remove /r/mcp-tokens/session-x.token"));
    assert!(token_step.starts_with("Remove /r/mcp-tokens/session-x.token"));
    assert!(directory_step.starts_with("Make /r/mcp-tokens a real directory"));
    assert!(directory_step.contains("0700"));
    assert!(root_step.starts_with("Make /r a real directory"));
    assert!(!root_step.contains("Remove"));
}

#[test]
fn malformed_content_is_refused_locally() {
    for content in [
        "short-token",
        "sb_mcp_abc",
        "SB_MCP_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "sb_mcp_00112233445566778899AABBCCDDEEFF00112233445566778899aabbccddeeff",
        "sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff0",
        "sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff\n\n",
        " sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "",
    ] {
        let root = private_root();
        let files = InteractiveSessionTokenFiles::new(root.path());
        files.create("chat-1", TOKEN_A).unwrap();
        fs::write(files.path_for("chat-1"), content).unwrap();

        assert!(
            matches!(
                files.read("chat-1").unwrap_err(),
                TokenFileError::InvalidToken(_)
            ),
            "{content:?}"
        );
    }
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    files.create("chat-1", TOKEN_A).unwrap();
    fs::write(files.path_for("chat-1"), format!("{TOKEN_A}\n")).unwrap();
    assert_eq!(files.read("chat-1").unwrap().unwrap().as_str(), TOKEN_A);
    assert!(matches!(
        files.create("chat-2", "sb_mcp_short").unwrap_err(),
        TokenFileError::InvalidToken(_)
    ));
}

#[hegel::test(test_cases = 300)]
fn every_session_id_names_one_file_inside_the_token_directory(case: hegel::TestCase) {
    use hegel::generators as gs;
    let session_id: String = case.draw(gs::text().max_size(300));
    let other: String = case.draw(gs::text().max_size(300));

    let name = token_file_name(&session_id);
    let hex = name
        .strip_prefix("session-")
        .and_then(|rest| rest.strip_suffix(".token"))
        .unwrap();

    assert_eq!(hex.len(), 64);
    assert!(
        hex.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert_eq!(name, token_file_name(&session_id));
    assert_eq!(name == token_file_name(&other), session_id == other);
    let path = InteractiveSessionTokenFiles::new("/router").path_for(&session_id);
    assert_eq!(path.parent(), Some(Path::new("/router/mcp-tokens")));
}

/// How a drawn token candidate was built: free text, the exact shape, or one edit away from it.
#[derive(Clone, Copy, Debug)]
enum TokenCandidateKind {
    FreeText,
    ExactShape,
    OneHexShort,
    OneHexLong,
    UppercaseHex,
    WrongPrefix,
    TrailingNewline,
}

/// Draws one candidate of each kind, returning it with the answer its construction fixes
/// (`None` for free text, whose answer only the shape rule below decides).
fn draw_token_candidate(case: &hegel::TestCase) -> (TokenCandidateKind, String, Option<bool>) {
    use TokenCandidateKind::*;
    use hegel::generators::{self as gs, Generator};
    let kinds = [
        FreeText,
        ExactShape,
        OneHexShort,
        OneHexLong,
        UppercaseHex,
        WrongPrefix,
        TrailingNewline,
    ];
    let kind = kinds[case.draw(gs::integers::<usize>().max_value(kinds.len() - 1))];
    let hex = |size| {
        case.draw(
            gs::text()
                .alphabet("0123456789abcdef")
                .min_size(size)
                .max_size(size),
        )
    };
    let valid = || format!("sb_mcp_{}", hex(64));
    match kind {
        FreeText => (kind, case.draw(gs::text().max_size(80)), None),
        ExactShape => (kind, valid(), Some(true)),
        OneHexShort => (kind, format!("sb_mcp_{}", hex(63)), Some(false)),
        OneHexLong => (kind, format!("sb_mcp_{}", hex(65)), Some(false)),
        UppercaseHex => {
            let mut token = valid().into_bytes();
            let at = 7 + case.draw(gs::integers::<usize>().max_value(63));
            token[at] = b"ABCDEF"[case.draw(gs::integers::<usize>().max_value(5))];
            (kind, String::from_utf8(token).unwrap(), Some(false))
        }
        WrongPrefix => {
            let prefix: Vec<char> = "sb_mcp_".chars().collect();
            let at = case.draw(gs::integers::<usize>().max_value(prefix.len() - 1));
            let original = prefix[at];
            let replacement = case.draw(
                gs::text()
                    .min_size(1)
                    .max_size(1)
                    .filter(move |text: &String| !text.starts_with(original)),
            );
            let mut token: String = prefix[..at].iter().collect();
            token.push_str(&replacement);
            token.extend(&prefix[at + 1..]);
            token.push_str(&hex(64));
            (kind, token, Some(false))
        }
        TrailingNewline => (kind, format!("{}\n", valid()), Some(false)),
    }
}

#[test]
fn only_the_exact_token_shape_is_a_router_session_token() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let accepted = AtomicUsize::new(0);
    let refused_near_misses = AtomicUsize::new(0);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let (kind, candidate, fixed_answer) = draw_token_candidate(&case);

        let shape_rule = candidate.len() == 71
            && candidate.starts_with("sb_mcp_")
            && candidate
                .bytes()
                .skip(7)
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        let answer = is_router_session_token(&candidate);

        assert_eq!(answer, shape_rule, "{kind:?} {candidate:?}");
        if let Some(fixed_answer) = fixed_answer {
            assert_eq!(answer, fixed_answer, "{kind:?} {candidate:?}");
        }
        if answer {
            accepted.fetch_add(1, Ordering::SeqCst);
        } else if fixed_answer == Some(false) {
            refused_near_misses.fetch_add(1, Ordering::SeqCst);
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    assert!(accepted.load(Ordering::SeqCst) > 0, "no exact token drawn");
    assert!(
        refused_near_misses.load(Ordering::SeqCst) > 0,
        "no one-edit near-miss drawn"
    );
}
