# UW-23 · Antigravity tells its model "user denied" for every ask without an answer

**In place.** Measured on 2026-12-26 with `agy` (Antigravity CLI) 1.6.4 over ACP, on an empty data folder with no tool servers. A permission request can end without anybody refusing it: nobody answers within the hour, or the Router can't put it to anybody. ACP's reply for that is `cancelled`. `agy` gives its model the same text for three different replies:

| Reply to `session/request_permission` | What the model reads as the tool's result |
| --- | --- |
| `selected`, the offered Deny option | "user denied permission to run command: … Do not attempt to circumvent this denial by rephrasing the command, using alternative tools/scripts …" |
| `cancelled` | the same text |
| a JSON-RPC error with our own words | the same text; our words are dropped |

So an agent whose request timed out believes that a person refused it, and gives up. No reply can say otherwise.

Our fix adds a message. Antigravity's behavior declares `CancelledThenMessage`: the Router answers `cancelled` as before, then sends one short message into the same session that says nobody refused the request, why it has no answer, and that the agent may ask again. In a running turn it goes as a second `session/prompt`, which `agy` folds into the turn. An idle session gets a new turn. `agy` refuses any prompt while one of its requests is open, so the message waits until none is.

That refusal is an internal error, whose code alone doesn't say whether the prompt was taken:

```text
{"code":-32603,"message":"Can't add this prompt to session …: the running prompt is waiting for a permission or question answer; answer it or send session/cancel, then send this prompt again"}
```

Antigravity's behavior reads code `-32603` with both parts of that sentence ("Can't add this prompt" and "is waiting for a permission or question answer") as "not taken", so a message that meets a request opened in the same moment is kept and sent again. This holds for every message steered into `agy`, wakes and notices too. Any other wording stays "unknown": it can cost a message, never send one twice.

[Reasons and words](../../crates/acp-client-runtime/src/approval_bridge/unanswered_ask.rs) · [When to send](../../crates/provider-session-machines/src/unanswered_ask_queue.rs) · [Delivery](../../crates/codex-router-host/src/external_provider_supervisor/provider_unanswered_ask_delivery.rs) · [Antigravity behavior](../../crates/acp-provider-adapters/src/antigravity_behavior.rs).

To reproduce, start `agy acp` with an empty `--gemini-dir`, create a session in mode `default`, and prompt it to run one harmless command such as `touch probe-marker.txt`. Answer the permission request, in a new session each time, with the Deny option, with `{"outcome":{"outcome":"cancelled"}}`, and with an error of code `-32000` and a message of your own. Compare the failed tool call's text. Then answer `cancelled` once more and send a second `session/prompt` right behind it: the model can say that nobody refused. Sent before the answer, that prompt is refused with the error above.

On Antigravity upgrades, repeat the three replies and the refused prompt, and correct the sentence if it changed. Remove Antigravity's part when `cancelled` or an error reaches the model as something other than a person's refusal: if an error carries our words, declare `ErrorCarriesReason` for it, as for Claude. The message itself can go when no program declares `CancelledThenMessage` any more; Claude's and Cursor's questions also use it.
