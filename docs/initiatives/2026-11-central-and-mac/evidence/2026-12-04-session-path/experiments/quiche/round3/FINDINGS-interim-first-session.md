# Is quiche's hard-cut stall fixed, known, or fixable?

**SOURCE. Interim verdict.** The recovery failure class is known upstream. The latest published release I found is 0.30.1. The public default branch at `499e8a28828880b43b9c1b4d4a8f9a85c5a98e39` retains the old-path loss logic. It exposes CID retirement and path probing, but I found no public API to abandon an old path's sent-packet ledger. The caller-only workaround bet remains under test.

| Arm | Page continues | Page finishes | Bytes resent | Source change needed |
|---|---|---|---|---|
| 0.30.1 hard cut, Round 2 control | Some new-address progress | 0/24 original streams | In Round 2 receipts | No |
| Old-path re-probe, CID retirement and fresh range | Pending new runs | Pending | Pending | No |
| Local recovery patch and current master | Pending new runs | Pending | Pending | Patch arm only |

## Upstream

**SOURCE.** [Issue #2452, “Control frames not marked as lost on old path after migration”](https://github.com/cloudflare/quiche/issues/2452), describes the same inactive-path ACK frontier problem for control frames. [PR #2454](https://github.com/cloudflare/quiche/pull/2454) is open. [PR #2826, “path: release connection IDs after migration”](https://github.com/cloudflare/quiche/pull/2826), is also open and explicitly proposes abandoning in-flight packets on released paths and scheduling their frames for retransmission. It has not shipped in the release examined here.

**SOURCE.** The current tokio-quiche worker still filters paths through its configured local address. [Worker path selection](https://github.com/cloudflare/quiche/blob/499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/tokio-quiche/src/quic/io/worker.rs#L747-L772)

## Quinn stress

**UNRESOLVED.** Repeated cuts, forced loss and bidirectional traffic are in progress.
