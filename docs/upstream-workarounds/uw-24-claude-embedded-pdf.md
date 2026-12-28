# UW-24 · Claude silently drops embedded PDF resources

**Status** In place for claude-agent-acp 0.81.0. The Router offers images to Claude when the agent advertises them. It omits PDFs even when the agent advertises embedded context. The same policy runs at placement, so a previously queued PDF stays visible with `contentUnsupported` and the agent receives no partial prompt.

## Evidence

On 28 December 2026 the T-0138 live measurement run (seat 2d4b6c24, 00:52 UTC) sent 1 MB and 5 MB PDFs to Haiku as ACP embedded blob resources with MIME type `application/pdf`. The adapter returned no error. Claude reported that no attachment arrived. In the installed adapter's `dist/acp-agent.js`, the `resource` case of `promptToClaude` explicitly ignores blob resources. In the same run Claude read the words in PNG images up to 10,013,771 bytes.

## Reproduction and removal check

On an adapter upgrade, drive a test session directly through ACP. Send a prompt asking for a unique word printed only in the PDF. Include the document as a `resource` block whose resource holds a URI, `mimeType` of `application/pdf`, and a base64 `blob`. Keep the word out of the prompt and filename. Repeat at both sizes and use a PNG with a different word as a control.

Remove the Claude exception in `switchboard-harness-controller/src/external_provider_supervisor/session_client.rs` only after both PDF words come back correctly from the real adapter. Confirm that the ticketed upload and queued delivery paths then carry each entire file. Retain the unsupported-content hold for agents that lack the capability.
