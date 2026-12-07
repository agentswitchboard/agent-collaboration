use super::{PermissionDenialDetail, PermissionDenialReason};

/// Oracle: design 2.2, the detail is bounded: a title of at most 200
/// characters on one line, at most 8 paths and 16 roots, each cut to 256
/// characters, so a refused request never floods a log line or a message.
#[test]
fn a_detail_bounds_and_flattens_what_the_agent_sent() {
    // Arrange
    let title = format!("Read\n{}\r\tend", "x".repeat(400));
    let paths: Vec<String> = (0..20).map(|index| format!("/p/{index}")).collect();
    let roots: Vec<String> = (0..40).map(|index| format!("/r/{index}")).collect();
    let long_path = format!("/{}", "y".repeat(1000));

    // Act
    let detail = PermissionDenialDetail::new(
        PermissionDenialReason::PathOutsideWorkRoots,
        Some("read".to_owned()),
        Some(&title),
        std::iter::once(long_path).chain(paths).collect(),
        roots,
    );

    // Assert
    let shown_title = detail.title().expect("title kept");
    assert!(!shown_title.contains(['\n', '\r', '\t']), "{shown_title:?}");
    assert_eq!(shown_title.chars().count(), 200);
    assert!(shown_title.starts_with("Read x"), "{shown_title:?}");
    assert_eq!(detail.paths().len(), PermissionDenialDetail::MAX_PATHS);
    assert_eq!(detail.paths()[0].chars().count(), 256);
    assert_eq!(detail.paths()[1], "/p/0");
    assert_eq!(
        detail.effective_work_roots().len(),
        PermissionDenialDetail::MAX_WORK_ROOTS
    );
}

/// Oracle: design 2.2 with Verifier finding 3, a title or path on "one
/// line" has no Unicode line or paragraph separator either, as well as no
/// control character such as NEL.
#[test]
fn a_detail_flattens_unicode_line_and_paragraph_separators() {
    // Act
    let detail = PermissionDenialDetail::new(
        PermissionDenialReason::UnreadableCommandOrTarget,
        Some("read".to_owned()),
        Some("Read\u{2028}a\u{2029}b\u{85}c"),
        vec!["/p\u{2028}q".to_owned()],
        vec!["/r\u{2029}s".to_owned()],
    );

    // Assert
    assert_eq!(detail.title(), Some("Read a b c"));
    assert_eq!(detail.paths(), ["/p q"]);
    assert_eq!(detail.effective_work_roots(), ["/r s"]);
}

/// Oracle: design 2.2's message form, naming the reason, the tool, its
/// title, the paths and the roots.
#[test]
fn a_detail_reads_as_reason_tool_title_paths_and_roots() {
    // Arrange
    let detail = PermissionDenialDetail::new(
        PermissionDenialReason::PathOutsideWorkRoots,
        Some("read".to_owned()),
        Some("Read /etc/hosts"),
        vec!["/etc/hosts".to_owned()],
        vec!["/project".to_owned(), "/scratch".to_owned()],
    );

    // Act
    let shown = detail.to_string();

    // Assert
    assert_eq!(
        shown,
        "permission rejected (pathOutsideWorkRoots) for read (Read /etc/hosts): \
         paths=[/etc/hosts]; effectiveWorkRoots=[/project, /scratch]"
    );
}

/// Oracle: design 2.2's wire names: camelCase reason codes and fields,
/// empty lists and absent options left out.
#[test]
fn a_detail_serializes_with_camel_case_names_and_omits_empty_fields() {
    // Arrange
    let detail = PermissionDenialDetail::new(
        PermissionDenialReason::NoInFolderGrant,
        Some("switch_mode".to_owned()),
        None,
        Vec::new(),
        Vec::new(),
    );

    // Act
    let wire = serde_json::to_value(&detail).expect("detail serializes");

    // Assert
    assert_eq!(
        wire,
        serde_json::json!({"reason": "noInFolderGrant", "toolKind": "switch_mode"})
    );
    let round_trip: PermissionDenialDetail =
        serde_json::from_value(wire).expect("detail deserializes");
    assert_eq!(round_trip, detail);
    for reason in [
        PermissionDenialReason::PathOutsideWorkRoots,
        PermissionDenialReason::UnsupportedToolKind,
        PermissionDenialReason::UnreadableCommandOrTarget,
        PermissionDenialReason::AmbiguousOrMissingAllowOnceOption,
        PermissionDenialReason::NoInFolderGrant,
    ] {
        assert_eq!(
            serde_json::to_value(reason).expect("reason serializes"),
            serde_json::Value::from(reason.code())
        );
    }
}

/// Oracle: AGENTS.md "reject invalid stored values explicitly; never
/// silently coerce" and Verifier finding 3: JSON that holds a detail the
/// Router could not have built (over-long, multi-line, padded or empty text,
/// too many paths or roots) is refused when read, naming the field; JSON at
/// every bound round-trips unchanged.
#[test]
fn reading_a_detail_refuses_what_the_constructor_would_have_changed() {
    // Arrange
    let at_bound = serde_json::json!({
        "reason": "pathOutsideWorkRoots",
        "toolKind": "search",
        "title": "T".repeat(200),
        "paths": (0..8).map(|index| format!("/p/{index}")).collect::<Vec<_>>(),
        "effectiveWorkRoots": (0..16).map(|index| format!("/{}{index}", "r".repeat(250))).collect::<Vec<_>>(),
    });
    let with = |field: &str, value: serde_json::Value| {
        let mut detail = at_bound.clone();
        detail[field] = value;
        detail
    };
    let refused = [
        ("title", with("title", "T".repeat(201).into())),
        ("title", with("title", "Read\na".into())),
        ("title", with("title", "Read\u{2028}a".into())),
        ("title", with("title", "Read\u{2029}a".into())),
        ("title", with("title", " padded".into())),
        ("title", with("title", "".into())),
        ("toolKind", with("toolKind", "read\t".into())),
        (
            "paths",
            with(
                "paths",
                serde_json::json!((0..9).map(|i| format!("/p/{i}")).collect::<Vec<_>>()),
            ),
        ),
        (
            "paths",
            with("paths", serde_json::json!(["/ok", "/bad\u{0}"])),
        ),
        (
            "paths",
            with(
                "paths",
                serde_json::json!([format!("/{}", "p".repeat(256))]),
            ),
        ),
        (
            "effectiveWorkRoots",
            with(
                "effectiveWorkRoots",
                serde_json::json!((0..17).map(|i| format!("/r/{i}")).collect::<Vec<_>>()),
            ),
        ),
    ];

    // Act
    let read = serde_json::from_value::<PermissionDenialDetail>(at_bound.clone());

    // Assert
    let detail = read.expect("a detail at every bound reads");
    assert_eq!(serde_json::to_value(&detail).expect("serializes"), at_bound);
    for (field, json) in refused {
        let error = serde_json::from_value::<PermissionDenialDetail>(json.clone())
            .expect_err("an out-of-bound detail is refused")
            .to_string();
        assert!(error.contains(field), "{field}: {error} for {json}");
    }
}
