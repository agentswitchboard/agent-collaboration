//! Public person and machine sockets over the disk-backed Central host.
use super::portable_sessions::TokioPortableFixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    harness_accounts_scenarios::{HarnessAccountsFixture, ScanMaterial, run_harness_accounts},
    portable_session_scenarios::PortableSessionFixture,
};
use collaboration_central_core::storage_secret_scanner::{
    SecretFormKind, scan_bytes_for_secret_and_ciphertext,
};
use collaboration_central_tokio::test_support::harness_handoff::NativeHandoffPeer;

impl HarnessAccountsFixture for TokioPortableFixture {
    async fn write_projections(&self, batch: central_storage::StatementBatch) -> Result<()> {
        let owner = self.link.host.central(&self.link.organization_id).await?;
        let result = owner
            .runtime()
            .batch_workspace(&self.workspace_id()?, batch)
            .await?;
        assert!(matches!(
            result,
            central_storage::BatchOutcome::Applied { .. }
        ));
        Ok(())
    }
    fn public_client(&self) -> Result<reqwest::Client> {
        self.link.client()
    }
    fn public_origin(&self) -> String {
        self.link.origin()
    }
    fn invalid_machine_frame_close(&self) -> u16 {
        1002
    }
    async fn scan_live_stores(&self, material: &ScanMaterial) -> Result<()> {
        let scan = |location: &str, bytes: &[u8]| {
            scan_bytes_for_secret_and_ciphertext(
                location,
                bytes,
                &material.secret,
                &material.kem,
                &material.aead,
            )
        };
        let root = self.link.root_path().join("modern");
        for (directory, id) in [
            ("central", self.organization_id()?.as_str().to_owned()),
            ("workspace-stores", self.workspace_id()?.to_string()),
        ] {
            for suffix in ["", "-wal", "-shm"] {
                let file = format!("{id}.sqlite{suffix}");
                let mut bytes = tokio::fs::read(root.join(directory).join(&file)).await?;
                assert!(!bytes.is_empty());
                let hits = scan(&file, &bytes);
                assert!(hits.is_empty(), "{hits:?}");
                let size = bytes.len();
                for (sample, form) in [
                    (&material.secret, SecretFormKind::Plaintext),
                    (&material.kem, SecretFormKind::KemCiphertext),
                    (&material.aead, SecretFormKind::AeadCiphertext),
                ] {
                    bytes.extend_from_slice(sample);
                    assert!(scan(&file, &bytes).iter().any(|hit| hit.form == form));
                    bytes.truncate(size);
                }
                eprintln!("P21 {directory}/{file} bytes={size} hits=0 controls=3");
            }
        }
        Ok(())
    }
}

async fn exercise_links(fixture: &mut TokioPortableFixture) -> Result<()> {
    let peer = NativeHandoffPeer::generate()?;
    let replacement = NativeHandoffPeer::generate()?;
    let evidence = Box::pin(run_harness_accounts(fixture, &peer, &replacement)).await?;
    let material = evidence.material;
    assert!(!evidence.replies.is_empty());
    for text in &evidence.replies {
        assert!(
            scan_bytes_for_secret_and_ciphertext(
                "link reply",
                text.as_bytes(),
                &material.secret,
                &material.kem,
                &material.aead
            )
            .is_empty()
        );
    }
    eprintln!("P21 replies={} hits=0", evidence.replies.len());
    Ok(())
}

#[tokio::test]
async fn harness_accounts_over_authenticated_links_and_sqlite_reopen() -> Result<()> {
    let mut fixture = TokioPortableFixture::start().await?;
    let result = Box::pin(exercise_links(&mut fixture)).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn tokio_unreadable_account_pages() -> Result<()> {
    use collaboration_central_conformance::harness_accounts_scenarios::unreadable;
    let root = tempfile::tempdir()?;
    let path = root.path().join("account-pages.log");
    let _capture = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(std::fs::File::create(&path)?)
            .finish(),
    );
    let fixture = TokioPortableFixture::start().await?;
    let result = Box::pin(unreadable::run(&fixture)).await;
    fixture.close().await?;
    result?;
    unreadable::check_reports(
        &std::fs::read_to_string(path)?
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    )
}
