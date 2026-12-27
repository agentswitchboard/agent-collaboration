use super::*;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut written = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        written.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A configuration that is there and says nothing is a fault somebody has to see. One that is
/// not there is none.
#[tokio::test]
async fn a_configuration_that_cannot_be_read_is_logged_and_the_thread_starts() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("config.toml");
    for (step, expected) in [
        ("missing", None),
        ("a folder", Some("cannot be read")),
        ("not TOML", Some("is not TOML")),
    ] {
        match step {
            "a folder" => std::fs::create_dir(&file).unwrap(),
            "not TOML" => {
                std::fs::remove_dir(&file).unwrap();
                std::fs::write(&file, "secret-canary = [").unwrap();
            }
            _ => {}
        }
        let written = Written::default();
        let writer = written.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .finish();
        let logging = tracing::subscriber::set_default(subscriber);
        let settings = thread_server_settings(home.path(), |_| true).await;
        drop(logging);
        assert!(settings.is_empty(), "{step}");
        let bytes = written.0.lock().unwrap().clone();
        let log = String::from_utf8(bytes).unwrap();
        match expected {
            None => assert_eq!(log, "", "{step}"),
            Some(words) => assert!(log.contains(words), "{step}: {log}"),
        }
        assert!(!log.contains("secret-canary"), "{log}");
    }
}
