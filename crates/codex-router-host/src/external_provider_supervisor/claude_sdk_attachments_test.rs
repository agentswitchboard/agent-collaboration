use super::Host;
use crate::{LiveSessionOwnership, LiveSessionOwnershipCheck, ProviderAcpDeliveryRoute};
use collaboration_protocol::SessionRef;
use serde_json::{Value, json};
use session_event_model::{InputId, PromptContent, ProviderSubmission};
use std::sync::Arc;

struct NoPeer;
impl LiveSessionOwnershipCheck for NoPeer {
    fn check<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> collaboration_contracts::DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}

#[tokio::test]
async fn claude_sdk_live_attachment_limits_match_the_real_content_route() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let limits = host.supervisor.live_attachment_limits(&target).unwrap();
    assert_eq!(
        limits.media_types,
        [
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/webp",
            "application/pdf"
        ]
    );
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        [target.endpoint.clone()].into(),
        host.directory.clone(),
        host.supervisor.clone(),
        host.store.clone(),
        Arc::new(NoPeer),
        host.supervisor.clock(),
    );
    for (mime, part) in [
        (
            "image/tiff",
            PromptContent::image("image/tiff".into(), "AA==".into(), None).unwrap(),
        ),
        (
            "application/zip",
            PromptContent::embedded_blob(
                "file:///archive.zip".into(),
                Some("application/zip".into()),
                "AA==".into(),
            )
            .unwrap(),
        ),
    ] {
        let rejected = route
            .prompt_contents(
                target.clone(),
                host.actor.clone(),
                InputId::generate(),
                ProviderSubmission::plain(vec![part]),
            )
            .await;
        let Err(crate::ProviderPromptContentsError::Operation(failure)) = rejected else {
            panic!("expected unsupported media refusal")
        };
        assert_eq!(
            failure.kind,
            collaboration_protocol::ConversationOperationFailureKind::UnsupportedCapability
        );
        assert_eq!(
            failure.effect,
            collaboration_protocol::ProviderOperationEffect::None
        );
        assert!(String::from(failure.message).contains(mime));
    }
    let parts = vec![
        PromptContent::text("echo attachments".into()).unwrap(),
        PromptContent::image("image/png".into(), "iVBORw0KGgo=".into(), None).unwrap(),
        PromptContent::embedded_text("file:///note.txt".into(), None, "text".into()).unwrap(),
        PromptContent::embedded_blob(
            "file:///test.pdf".into(),
            Some("application/pdf".into()),
            "JVBERi0=".into(),
        )
        .unwrap(),
    ];
    let request = route
        .prompt_contents(
            target.clone(),
            host.actor.clone(),
            InputId::generate(),
            ProviderSubmission::plain(parts),
        )
        .await
        .unwrap();
    let reply = host.completed(request.operation.operation_id).await;
    let received: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(
        received,
        json!([
         {"type":"text","text":"echo attachments"},
         {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}},
         {"type":"text","text":"Attached file (file:///note.txt):\ntext"},
         {"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0="}}
        ])
    );
    route.shutdown_queue().await;
    host.supervisor.shutdown().await.unwrap();
}
