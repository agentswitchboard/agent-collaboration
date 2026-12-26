use super::AntigravityCliSessionInventory;
use crate::recipient_session_inventory::ManagedProviderSessionInventory;
use collaboration_protocol::{
    EndpointId, EndpointRef, ProviderIdentity, ProviderKind, ProviderRequestedPolicy,
    ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use std::{path::Path, sync::Arc};
use switchboard_message_custody::recipient_sessions::{
    CombinedRecipientSessionDirectory, InventoryRead, RecipientSessionAnswer,
    RecipientSessionDirectory, RecipientSessionSources, SessionId, SessionInventory,
    SessionInventoryAnswer,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio::sync::Mutex;

const ROUTER_ID: &str = "019f0000-0000-7000-8000-000000000044";
const AGY_SESSION: &str = "019f0000-0000-7000-8000-0000000000a1";
const ABSENT_SESSION: &str = "019f0000-0000-7000-8000-0000000000a2";

struct EmptyInventory;

impl SessionInventory for EmptyInventory {
    fn lookup_session<'lookup>(&'lookup self, _: &'lookup SessionId) -> InventoryRead<'lookup> {
        Box::pin(std::future::ready(SessionInventoryAnswer::Complete(0)))
    }
}

fn session_id(value: &str) -> SessionId {
    value.parse().unwrap()
}

fn provider_record(
    provider: ProviderKind,
    folder: &Path,
    session_id: &SessionId,
) -> ProviderSessionRecord {
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: ROUTER_ID.to_owned().try_into().unwrap(),
            endpoint_id: EndpointId::try_from(provider.canonical_endpoint_id().to_owned()).unwrap(),
        },
        session_id: session_id.as_str().to_owned().try_into().unwrap(),
    };
    let actor = ProviderIdentity::Session(target.clone());
    ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: (provider == ProviderKind::Antigravity)
            .then(|| uuid::Uuid::from_u128(0x00000000000070008000000000000001)),
        target,
        working_directory: ProviderWorkingDirectory::try_from(folder.display().to_string())
            .unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: actor.clone(),
        approver: actor,
        updated_at_ms: 1_763_380_800_000,
        resume: Default::default(),
    }
}

#[tokio::test]
async fn interactive_agy_uuid_db_file_admits_known_once_and_missing_refuses_unknown() {
    let root = tempfile::tempdir().unwrap();
    let conversations = root.path().join("conversations");
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
            .await
            .unwrap(),
    ));
    let managed = Arc::new(
        ManagedProviderSessionInventory::new(
            ROUTER_ID.to_owned().try_into().unwrap(),
            Some(store),
            None,
        )
        .unwrap(),
    );
    let agy = Arc::new(AntigravityCliSessionInventory::new(conversations.clone()));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(EmptyInventory),
        managed_providers: managed,
        claude_terminal: Arc::new(EmptyInventory),
        antigravity_cli: agy.clone(),
    });

    // Missing conversations directory conclusively answers absent (Complete(0)).
    assert_eq!(
        agy.lookup_session(&session_id(AGY_SESSION)).await,
        SessionInventoryAnswer::Complete(0)
    );
    assert_eq!(
        directory
            .query_recipient_session(&session_id(AGY_SESSION))
            .await,
        RecipientSessionAnswer::UnknownSession
    );

    // Creating <uuid>.db admits the interactive session cleanly.
    std::fs::create_dir(&conversations).unwrap();
    std::fs::write(conversations.join(format!("{AGY_SESSION}.db")), b"").unwrap();
    assert_eq!(
        agy.lookup_session(&session_id(AGY_SESSION)).await,
        SessionInventoryAnswer::Complete(1)
    );
    assert_eq!(
        directory
            .query_recipient_session(&session_id(AGY_SESSION))
            .await,
        RecipientSessionAnswer::KnownOnce
    );
    assert_eq!(
        directory
            .query_recipient_session(&session_id(ABSENT_SESSION))
            .await,
        RecipientSessionAnswer::UnknownSession
    );
}

#[tokio::test]
async fn path_traversal_non_uuid_and_non_canonical_strings_are_rejected_safely() {
    let root = tempfile::tempdir().unwrap();
    let conversations = root.path().join("conversations");
    std::fs::create_dir(&conversations).unwrap();
    // Place decoy files outside and inside the conversations directory.
    std::fs::write(root.path().join("foo.db"), b"").unwrap();
    std::fs::write(conversations.join(format!("{AGY_SESSION}.db")), b"").unwrap();

    let agy = Arc::new(AntigravityCliSessionInventory::new(conversations));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(EmptyInventory),
        managed_providers: Arc::new(EmptyInventory),
        claude_terminal: Arc::new(EmptyInventory),
        antigravity_cli: agy.clone(),
    });

    let uppercase = AGY_SESSION.to_ascii_uppercase();
    let compact = AGY_SESSION.replace('-', "");
    let nested = format!("../{AGY_SESSION}");
    let trailing = format!("{AGY_SESSION}/../../foo");
    for candidate in [
        "../foo",
        "../../etc/passwd",
        "not-a-uuid",
        uppercase.as_str(),
        compact.as_str(),
        nested.as_str(),
        trailing.as_str(),
    ] {
        let target = session_id(candidate);
        assert_eq!(
            agy.lookup_session(&target).await,
            SessionInventoryAnswer::Complete(0),
            "candidate must be rejected: {candidate}"
        );
        assert_eq!(
            directory.query_recipient_session(&target).await,
            RecipientSessionAnswer::UnknownSession,
            "candidate must not be admitted: {candidate}"
        );
    }
}

#[tokio::test]
async fn managed_antigravity_and_cli_disk_file_deduplicate_without_hiding_other_providers() {
    let root = tempfile::tempdir().unwrap();
    let conversations = root.path().join("conversations");
    std::fs::create_dir(&conversations).unwrap();
    std::fs::write(conversations.join(format!("{AGY_SESSION}.db")), b"").unwrap();

    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
            .await
            .unwrap(),
    ));
    let managed = Arc::new(
        ManagedProviderSessionInventory::new(
            ROUTER_ID.to_owned().try_into().unwrap(),
            Some(store.clone()),
            None,
        )
        .unwrap(),
    );
    let target = session_id(AGY_SESSION);
    let agy_record = provider_record(ProviderKind::Antigravity, root.path(), &target);
    store
        .lock()
        .await
        .record_session(&agy_record)
        .await
        .unwrap();

    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(EmptyInventory),
        managed_providers: managed,
        claude_terminal: Arc::new(EmptyInventory),
        antigravity_cli: Arc::new(AntigravityCliSessionInventory::new(conversations)),
    });

    // Present in BOTH managed antigravity-local store AND ~/.gemini/antigravity-cli/conversations/<uuid>.db
    // -> deduplicated cleanly as KnownOnce (never AmbiguousSession).
    assert_eq!(
        directory.query_recipient_session(&target).await,
        RecipientSessionAnswer::KnownOnce
    );

    // If an independent provider (cursor-local) ALSO holds the same session ID, it is ambiguous.
    let cursor_record = provider_record(ProviderKind::Cursor, root.path(), &target);
    store
        .lock()
        .await
        .record_session(&cursor_record)
        .await
        .unwrap();
    assert_eq!(
        directory.query_recipient_session(&target).await,
        RecipientSessionAnswer::AmbiguousSession
    );
}

#[tokio::test]
async fn broken_conversations_path_cannot_assert_absence_for_valid_uuid() {
    let root = tempfile::tempdir().unwrap();
    let not_a_directory = root.path().join("not-a-directory");
    std::fs::write(&not_a_directory, b"").unwrap();
    let agy = AntigravityCliSessionInventory::new(not_a_directory);

    assert_eq!(
        agy.lookup_session(&session_id(AGY_SESSION)).await,
        SessionInventoryAnswer::AtLeast(0)
    );
    assert_eq!(
        agy.lookup_session(&session_id("../foo")).await,
        SessionInventoryAnswer::Complete(0)
    );
}

#[tokio::test]
async fn interactive_agy_uuid_v4_is_admitted_and_symlinked_db_is_rejected() {
    const AGY_UUID_V4: &str = "b106a39a-133a-4627-8219-29af98041dcc";
    const SYMLINK_UUID_V4: &str = "2c2b2f5a-5d6e-4a7b-9c8d-0e1f2a3b4c5d";

    let root = tempfile::tempdir().unwrap();
    let conversations = root.path().join("conversations");
    std::fs::create_dir(&conversations).unwrap();
    let real_file = conversations.join(format!("{AGY_UUID_V4}.db"));
    std::fs::write(&real_file, b"").unwrap();

    #[cfg(unix)]
    {
        let external = root.path().join("external.db");
        std::fs::write(&external, b"").unwrap();
        std::os::unix::fs::symlink(
            &external,
            conversations.join(format!("{SYMLINK_UUID_V4}.db")),
        )
        .unwrap();
    }

    let agy = Arc::new(AntigravityCliSessionInventory::new(conversations));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(EmptyInventory),
        managed_providers: Arc::new(EmptyInventory),
        claude_terminal: Arc::new(EmptyInventory),
        antigravity_cli: agy.clone(),
    });

    assert_eq!(
        agy.lookup_session(&session_id(AGY_UUID_V4)).await,
        SessionInventoryAnswer::Complete(1)
    );
    assert_eq!(
        directory
            .query_recipient_session(&session_id(AGY_UUID_V4))
            .await,
        RecipientSessionAnswer::KnownOnce
    );

    #[cfg(unix)]
    {
        assert_eq!(
            agy.lookup_session(&session_id(SYMLINK_UUID_V4)).await,
            SessionInventoryAnswer::Complete(0)
        );
        assert_eq!(
            directory
                .query_recipient_session(&session_id(SYMLINK_UUID_V4))
                .await,
            RecipientSessionAnswer::UnknownSession
        );
    }
}
