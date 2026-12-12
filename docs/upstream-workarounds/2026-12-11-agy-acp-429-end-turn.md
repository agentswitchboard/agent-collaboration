# Antigravity CLI 1.5.29 returns end_turn on quota exhaustion

AGY can report a successful ACP `session/prompt` stop reason of `end_turn` when
Google refused the request with HTTP 429. The same warning can also be an
ordinary model response. Relying on the text alone misclassifies a successful
turn. A later quota reading can already reflect a reset.

## Evidence and reproduction

On 2026-12-11, two isolated native profiles were probed with Neon Low. The
exhausted profile produced an error step (type 17, status 3, 2,870 bytes).
The healthy profile reproduced the warning as requested and produced a
planner response (type 15, status 3, 1,219 bytes). Both returned `end_turn`.
Both rows were visible at the immediate read while the child was alive.
These samples establish the encoding for this version. They give no timing
guarantee for another version.

To reproduce with authorized test profiles, launch a separate `agy acp` under
each profile home with file token storage enabled. Initialize ACP, create a
session and select Neon Low. Capture the highest step index before sending a
prompt. Compare an exhausted request with a healthy request to repeat the
same warning. Observe only the stop reason, step type and structured error
fields. Keep conversation text, native payloads and credentials private.

## Temporary reader

The ordered writer captures the cursor for the primary prompt. The last
reply of a concurrently steered turn returns through that same observation.
Before releasing the reply to the session owner, inspect only later rows in
that session's native conversation database. Use SQLite with creation
disabled and `PRAGMA query_only = ON` so WAL shared memory can be recreated
without permitting table writes. The error step stores an embedded Google
error in protobuf field 24, nested field 3. Require code 429 plus status
`RESOURCE_EXHAUSTED` or detail reason `QUOTA_EXHAUSTED`.

A confirmed refusal has no applied effect and leaves the queue available.
A planner response quoting the warning remains successful. A warning with
unavailable inspection yields an unknown effect. Never log the payload or
use account-wide logs for attribution.

## Removal check

Remove the SQLite reader when `agy acp` returns a typed JSON-RPC
429/RESOURCE_EXHAUSTED error on `session/prompt`. Repeat the exhausted and
quoted-response journeys with the reader disabled. Check that the first
turn reports a confirmed refusal, a queued next turn runs, and a quote
remains successful. Keep the typed refusal mapping.
