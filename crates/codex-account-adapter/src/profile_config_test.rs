use super::{Table, isolate_settings, rebase_marketplaces};
use std::path::Path;

#[test]
fn preserve_local_providers_and_strip_only_the_codex_endpoint_overrides() {
    let mut settings = r#"
openai_base_url = "https://example.invalid/openai"
chatgpt_base_url = "http://localhost:19741/"
base_url = "https://example.invalid/router"
ollama_base_url = "http://127.0.0.1:11434/v1"
vllm_base_url = "http://localhost:8000/v1"
"#
    .parse::<Table>()
    .unwrap();
    isolate_settings(&mut settings);
    assert_eq!(settings.len(), 2);
    assert_eq!(
        settings["ollama_base_url"].as_str(),
        Some("http://127.0.0.1:11434/v1")
    );
    assert_eq!(
        settings["vllm_base_url"].as_str(),
        Some("http://localhost:8000/v1")
    );
}

#[test]
fn only_cloned_marketplaces_and_the_bundled_catalog_are_rebased() {
    let mut markets = r#"
[acme-local]
source_type = "git"
source = "https://example.invalid/one"
[remote-only]
source_type = "git"
source = "https://example.invalid/two"
[openai-bundled]
source_type = "local"
source = "/old"
"#
    .parse::<Table>()
    .unwrap();
    let remote = markets["remote-only"].clone();
    let clone = Path::new("/user/.codex/.tmp/marketplaces/acme-local");
    rebase_marketplaces(
        &mut markets,
        Path::new("/user/.codex"),
        Path::new("/profile"),
        |path| path == clone,
    )
    .unwrap();
    assert_eq!(markets["remote-only"], remote);
    assert_eq!(markets["acme-local"]["source_type"].as_str(), Some("local"));
    assert_eq!(markets["acme-local"]["source"].as_str(), clone.to_str());
    assert_eq!(
        markets["openai-bundled"]["source"].as_str(),
        Some("/profile/.tmp/bundled-marketplaces/openai-bundled")
    );
}
