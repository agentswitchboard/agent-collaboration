//! The same socket history as Tokio, followed by logical SQLite inspection of both DOs.
use super::{fixture::OTHER_ORGANIZATION, portable_sessions::WorkerdPortableFixture};
use crate::workspace_requests::workerd_host::workerd_control_http_client;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    harness_accounts_scenarios::{
        HarnessAccountsFixture, RelayEvidence, ScanMaterial, run_harness_accounts,
    },
    portable_session_scenarios::{PortableSessionFixture, uuid_key},
};
use collaboration_central_core::storage_secret_scanner::{
    SecretEncodingKind, SecretFormKind, SecretScanHit, scan_bytes_for_secret_and_ciphertext,
};
use collaboration_central_tokio::test_support::harness_handoff::NativeHandoffPeer;
use serde::Deserialize;
use serde_json::json;

impl HarnessAccountsFixture for WorkerdPortableFixture {
    async fn write_projections(&self, batch: central_storage::StatementBatch) -> Result<()> {
        let result = self
            .inner
            .runtime()
            .workspace_batch(&self.workspace_id()?, batch)
            .await?;
        assert!(matches!(
            result,
            central_storage::BatchOutcome::Applied { .. }
        ));
        Ok(())
    }
    fn public_client(&self) -> Result<reqwest::Client> {
        Ok(self.inner.client.clone())
    }
    fn public_origin(&self) -> String {
        self.inner.host.public_origin().to_owned()
    }
    fn invalid_machine_frame_close(&self) -> u16 {
        1008
    }
    async fn scan_live_stores(&self, material: &ScanMaterial) -> Result<()> {
        scan_stores(self, material).await
    }
}

#[derive(Deserialize)]
struct LogicalDump {
    scope: String,
    tables: Vec<Table>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
    table: String,
    row_count: usize,
    cells: Vec<Cell>,
}

#[derive(Deserialize)]
struct Cell {
    column: String,
    kind: CellKind,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CellKind {
    Blob,
    Text,
}

fn scan(material: &ScanMaterial, location: &str, bytes: &[u8]) -> Vec<SecretScanHit> {
    scan_bytes_for_secret_and_ciphertext(
        location,
        bytes,
        &material.secret,
        &material.kem,
        &material.aead,
    )
}

async fn inspect_dump(
    endpoint: &str,
    material: &ScanMaterial,
    expected: &[(&str, usize)],
) -> Result<Vec<(CellKind, SecretScanHit)>> {
    let dump = workerd_control_http_client()
        .post(format!("{endpoint}/logical-dump"))
        .json(&())
        .send()
        .await?
        .error_for_status()?
        .json::<LogicalDump>()
        .await?;
    assert_eq!(dump.scope, "logical-do-sqlite-only");
    for &(name, rows) in expected {
        let table = dump
            .tables
            .iter()
            .find(|table| table.table == name)
            .ok_or_else(|| format!("missing table {name}"))?;
        assert_eq!(table.row_count, rows, "{name}");
        assert!(!table.cells.is_empty(), "{name} has no text or blob cells");
    }
    let mut hits = Vec::new();
    let mut cells = 0;
    for table in dump.tables {
        for cell in table.cells {
            cells += 1;
            let location = format!("{}.{}", table.table, cell.column);
            hits.extend(
                scan(material, &location, &cell.bytes)
                    .into_iter()
                    .map(|hit| (cell.kind, hit)),
            );
        }
    }
    eprintln!("P21 {endpoint} cells={cells} hits={}", hits.len());
    Ok(hits)
}

async fn positive_control(endpoint: &str, table: &str, material: &ScanMaterial) -> Result<()> {
    let client = workerd_control_http_client();
    for (id, sample) in [
        (0xac11, &material.secret),
        (0xac12, &material.kem),
        (0xac13, &material.aead),
    ] {
        let body = json!({"rowId":uuid_key(id),"blobPayload":sample,"textPayload":STANDARD.encode(sample)});
        let seeded = client
            .post(format!("{endpoint}/seed-positive-control"))
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json::<bool>()
            .await?;
        assert!(seeded);
    }
    let hits = inspect_dump(endpoint, material, &[(table, 3)]).await?;
    for form in [
        SecretFormKind::Plaintext,
        SecretFormKind::KemCiphertext,
        SecretFormKind::AeadCiphertext,
    ] {
        for (kind, encoding) in [
            (CellKind::Blob, SecretEncodingKind::RawBytes),
            (CellKind::Text, SecretEncodingKind::Base64Standard),
        ] {
            assert!(
                hits.iter().any(|(cell, hit)| *cell == kind
                    && hit.form == form
                    && hit.encoding == encoding
                    && hit.location.starts_with(&format!("{table}."))),
                "missing {form:?} in {table} {kind:?}"
            );
        }
    }
    eprintln!("P21 {table} positive controls 6/6");
    Ok(())
}

async fn scan_stores(fixture: &WorkerdPortableFixture, material: &ScanMaterial) -> Result<()> {
    let base = format!("{}/test-support", fixture.public_origin());
    let central = format!("{base}/ticket-custody/org");
    let workspace = format!("{base}/workspace-scan");
    let org = fixture.organization_id()?;
    let id = fixture.workspace_id()?;
    let central_hits = inspect_dump(
        &format!("{central}/{}", org.as_str()),
        material,
        &[
            ("machine_handoff_keys", 1),
            ("machine_harness_snapshots", 2),
            ("machine_onboarding_ceremonies", 4),
        ],
    )
    .await?;
    assert!(central_hits.is_empty(), "{central_hits:?}");
    let workspace_hits = inspect_dump(
        &format!("{workspace}/{id}"),
        material,
        &[
            ("workspace_extension_bundles", 1),
            ("workspace_extension_projections", 1),
        ],
    )
    .await?;
    assert!(workspace_hits.is_empty(), "{workspace_hits:?}");
    Ok(())
}

async fn scan_controls(fixture: &WorkerdPortableFixture, material: &ScanMaterial) -> Result<()> {
    let base = format!("{}/test-support", fixture.public_origin());
    let central = format!("{base}/ticket-custody/org");
    let workspace = format!("{base}/workspace-scan");
    let org = fixture.organization_id()?;
    let id = fixture.workspace_id()?;
    assert_ne!(org.as_str(), OTHER_ORGANIZATION);
    let control_workspace = uuid_key(0xac10);
    assert_ne!(id.as_str(), control_workspace);
    positive_control(
        &format!("{central}/{OTHER_ORGANIZATION}"),
        "ticket_signing_keys",
        material,
    )
    .await?;
    positive_control(
        &format!("{workspace}/{control_workspace}"),
        "harness_scan_controls",
        material,
    )
    .await
}

fn scan_text(evidence: &RelayEvidence, logs: &[String]) {
    assert!(!evidence.replies.is_empty());
    for line in evidence.replies.iter().chain(logs) {
        assert!(
            scan(
                &evidence.material,
                "reply or workerd diagnostic",
                line.as_bytes()
            )
            .is_empty()
        );
    }
    eprintln!(
        "P21 replies={} captured log lines={} hits=0",
        evidence.replies.len(),
        logs.len()
    );
}

#[tokio::test]
async fn harness_accounts_over_authenticated_links_eviction_and_logical_dumps() -> Result<()> {
    let mut fixture = WorkerdPortableFixture::start().await?;
    let result = async {
        let peer = NativeHandoffPeer::generate()?;
        let replacement = NativeHandoffPeer::generate()?;
        let evidence = Box::pin(run_harness_accounts(&mut fixture, &peer, &replacement)).await?;
        scan_stores(&fixture, &evidence.material).await?;
        scan_controls(&fixture, &evidence.material).await?;
        // Stop and join the bridge readers so the last diagnostic is included.
        fixture.inner.host.close().await;
        scan_text(&evidence, &fixture.inner.host.captured_logs());
        Ok(())
    }
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn workerd_unreadable_account_pages() -> Result<()> {
    use collaboration_central_conformance::harness_accounts_scenarios::unreadable;
    let fixture = WorkerdPortableFixture::start().await?;
    let result = Box::pin(unreadable::run(&fixture)).await;
    if result.is_ok() {
        fixture
            .inner
            .host
            .until_log("list=WorkspaceExtensionProjections count=21")
            .await;
    }
    let lines = fixture.inner.host.captured_logs();
    fixture.close().await?;
    result?;
    unreadable::check_reports(&lines)
}
