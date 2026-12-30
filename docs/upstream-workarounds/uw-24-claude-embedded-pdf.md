# UW-24 · Claude silently drops embedded PDF resources

**Status** Retired (DEL-11). The Router removed `claude-agent-acp`. The native `claude-sdk-harness` sends PDFs as Anthropic `document` blocks with a base64 `application/pdf` source. The harness integration test `claude_sdk_dispatch_preserves_attachments_and_skill_order_across_the_bridge` checks the bytes received by the SDK fixture.

## Evidence

On 28 December 2026 the T-0138 live measurement run (seat 2d4b6c24, 00:52 UTC) sent 1 MB and 5 MB PDFs to Haiku as ACP embedded blob resources with MIME type `application/pdf`. The adapter returned no error. Claude reported that no attachment arrived. In the installed adapter's `dist/acp-agent.js`, the `resource` case of `promptToClaude` explicitly ignores blob resources. In the same run Claude read the words in PNG images up to 10,013,771 bytes.

## Historical reproduction and removal check

To reproduce the original issue on the retired adapter, drive a test session directly through ACP. Send a prompt asking for a unique word printed only in the PDF. Include the document as a `resource` block whose resource holds a URI, `mimeType` of `application/pdf`, and a base64 `blob`. Keep the word out of the prompt and filename. Repeat at both sizes and use a PNG with a different word as a control.

The replacement check sends both file sizes through the native SDK and verifies that Claude can read each word. The unsupported-content hold remains for agents that lack the capability.
