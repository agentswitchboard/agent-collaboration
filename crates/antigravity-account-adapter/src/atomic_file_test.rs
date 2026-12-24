use super::*;
use std::io::Write;

#[test]
fn an_interrupted_write_never_exposes_a_partial_file() {
    let root = tempfile::tempdir().unwrap();
    let directory = File::open(root.path()).unwrap();
    let destination = root.path().join("binding");
    let failure = write_atomically(&directory, "binding", |file| {
        file.write_all(b"partial")?;
        assert!(!destination.exists());
        Err(std::io::Error::other("interrupted").into())
    });
    assert!(matches!(failure, Err(Error::Io(_))));
    assert_eq!(root.path().read_dir().unwrap().count(), 0);
    write_atomically(&directory, "binding", |file| {
        file.write_all(b"complete")?;
        assert!(!destination.exists());
        Ok(())
    })
    .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), b"complete");
}
