use super::{PromptContent, WorkOfferRefusal, block};
use serde_json::json;

#[test]
fn dispatch_rechecks_media_even_for_direct_offers() {
    for mime in ["image/png", "image/jpeg", "image/webp", "image/gif"] {
        let image = PromptContent::image(mime.into(), "AA==".into(), None).unwrap();
        assert_eq!(
            block(&image).unwrap(),
            json!({"type":"image","source":{"type":"base64","media_type":mime,"data":"AA=="}})
        );
    }
    for rejected in [
        PromptContent::image("image/svg+xml".into(), "AA==".into(), None).unwrap(),
        PromptContent::embedded_blob(
            "file:///bin".into(),
            Some("application/zip".into()),
            "AA==".into(),
        )
        .unwrap(),
        PromptContent::embedded_blob("file:///bin".into(), None, "AA==".into()).unwrap(),
        PromptContent::audio("audio/wav".into(), "AA==".into()).unwrap(),
    ] {
        assert_eq!(block(&rejected), Err(WorkOfferRefusal::PreparationFailed));
    }
}
