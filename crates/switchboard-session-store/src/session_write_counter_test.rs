use super::*;

#[tokio::test]
async fn every_store_write_counts_only_session_rows() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let writes = store.session_row_writes();
    for (index, &kind) in WriteKind::ALL.iter().enumerate() {
        let target = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": "019abcde-f001-7a23-8b45-6789abcdef20", "endpointId": "claude-local"},
            "sessionId": format!("write-{index}")
        })).unwrap();
        let attachment = ProviderRegistrationAttachment {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
            enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
        };
        let binding = ProviderSessionBinding::new(
            format!("019abcde-f001-7a23-8b45-0002{index:08x}")
                .parse()
                .unwrap(),
        );
        let write = Box::pin(WriteCase::prepare(
            &mut store,
            kind,
            u32::try_from(index).unwrap(),
            target,
            attachment,
            binding,
        ))
        .await;
        let commits = store.subscribe_commits();
        let before = writes.load(std::sync::atomic::Ordering::Relaxed);

        Box::pin(write.apply(&mut store)).await;

        assert!(
            commits.has_changed().unwrap(),
            "{kind:?} did not commit a write"
        );
        assert_eq!(
            writes.load(std::sync::atomic::Ordering::Relaxed) - before,
            u64::from(kind.writes_session()),
            "{kind:?}"
        );
    }
}
