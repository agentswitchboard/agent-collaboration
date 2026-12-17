use super::CanonicalFolder;

#[test]
fn persisted_folder_must_already_be_normalized() {
    for invalid in [
        "", "/", "relative", "/a/../b", "/a/./b", "/a/", "//root", "/a//b", "/a\0b",
    ] {
        assert!(
            CanonicalFolder::try_from(invalid.to_owned()).is_err(),
            "{invalid:?}"
        );
    }
    assert_eq!(
        CanonicalFolder::try_from("/a/b".to_owned())
            .unwrap()
            .as_str(),
        "/a/b"
    );
}
