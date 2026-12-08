# What crossed staging on 24 November 2026

Written by the Lead, 24 November 2026, 09:35 Eastern. Two sends were made on staging today. Both were made outside the typed journey: there was no run plan, the builds were not tied to their commits the way check V1 asks, and no stream was covered the way check V2 asks. **Neither send is a pass of any case of V2.** This file keeps what each read returned, so nothing has to be remembered.

## What was running

| Piece | What | How it is known |
| --- | --- | --- |
| Central | staging, on Cloudflare, commit `da53ebf68` | the Operator's read-back at 10:56:24 UTC, kept in `fleet-ops/attempts/2026-11-23-central-staging-cloudflare/redeploy-da53ebf68/readback.md` |
| Sign-in | staging, as deployed before today; not changed | not read back today |
| Router on the Sunbook | signed debug build at `da53ebf68`, debug root, port 18787 | built and started by the Lead; enrolled and connected 11:19:24 UTC, machine `01a20d47-74ef-73b0-b231-b9163d1e4323` |
| Router on Sunclaw | signed debug build at `da53ebf68`, debug root | the Sunclaw helper; enrolled and connected, machine `01a20d4a-c91e-7673-8c5d-e1bfc9885776` |
| Organization and workspace | `staging-agents` (`01a20d32-28b5-704e-9eaa-46c9af85c9a9`), workspace `staging-sun` | created by the owner in the browser |

The production Router on each Mac was not touched. Its process identity was not recorded before and after, which V1 asks for.

## Send 1 · to a Claude Code terminal session · it arrived

Sender: the Sunclaw helper's own session, through Sunclaw's debug Router. Recipient: the Lead's own Claude Code terminal session on the Sunbook.

| UTC | Who read it | What it returned, word for word |
| --- | --- | --- |
| 11:34:22 | sender, the send | In outbox. Leaves at 2026-11-24T11:35:00+00:00. Request id 01a20d55-e416-7361-a0ab-d3133c794c96. |
| 11:35:06 | sender, status | Accepted by central. Message id 01a20d56-79ea-7023-8a13-18dba4c6a410. Central has no delivery confirmation from the recipient's Mac. |
| 11:35:11 | recipient, inbox tool | the message was listed (the Lead read it; the text was not kept) |
| 11:35:20 | recipient | the Lead acknowledged it in the inbox |
| 11:36:06 | sender, status | Accepted by central. Message id 01a20d56-79ea-7023-8a13-18dba4c6a410. Seen: the recipient session was told. |

What this does not show: a notice written into a session's stream. The recipient read its inbox before any notice was written, and the Router counts that as seen. Whether it should is an open question for the owner (Link and Mac core, DEL-03).

## Send 2 · to a Claude session the Router runs · refused

Sender: the same. Recipient: session `21d0daea-a68f-4140-a001-8d22db648de4`, a Claude session on Haiku 5.5 that the Sunbook's debug Router runs. A watcher was attached to that session's stream from 14:28:15 UTC and reported it idle and the Router "enrolled, connected".

| UTC | Who read it | What it returned, word for word |
| --- | --- | --- |
| 14:29:00 | sender, link status | enrolled, connected. This Mac is enrolled. |
| 14:29:09 | sender, the send | In outbox. Leaves at 2026-11-24T14:30:00+00:00. Request id 01a20df5-e7a7-7191-ac1d-d1cdd684201f. |
| 14:30:05 | sender, status | Accepted by central. Message id 01a20df6-b093-7642-9e8d-a76cd7d1c885. Refused by the recipient's Mac. |
| 14:37:28 | sender, status in its structured form | `{"kind":"returned","value":{"kind":"answered","messageId":"01a20df6-b093-7642-9e8d-a76cd7d1c885","delivery":{"kind":"checked","value":{"kind":"refused","reason":"ambiguousSession"}}}}` |
| about 14:36 | watcher on the Sunbook, the debug Router's own reads | the receiver is listed twice under the Claude endpoint, once as `claudeCodeInteractive` and once as `hostedProvider`; the admission read answers `ambiguousSession`: "Two sessions on this Mac match the reported id." |

No notice arrived. The sender's plain status gave no reason; the structured form holds it.

Two faults follow from this send:

1. **A message to a session the Router runs is refused by its own Mac, because the Mac counts that one session twice.** The Router asks three sources whether a session exists: Codex, the sessions it runs itself for Claude and Cursor, and Claude Code sessions in terminals. A Claude session the Router runs is found by the second and by the third, so the answer is "two sessions match" and the inbox refuses (`switchboard-message-custody/src/recipient_inbox.rs:518`; the three sources are combined in `codex-router-host/src/collaboration_runtime/startup_composition.rs:510`). Confirmed three ways: the sender's structured status, the Router's own reads on the Sunbook, and the code. A failing test and the fix are not written yet.
2. **The sender is not told why.** The reason reaches the sender's Router and is dropped when it is printed: the status text for a refusal is one fixed sentence (`collaboration-protocol/src/message_tools/message_tool_text.rs:107`). Rule R7 of this design says the sender reads "refused, unknown session".

## Against the cases of check V2

| Case | Today |
| --- | --- |
| A send to a loaded session, followed end to end for one id, with one notice over a covered stretch | not shown: send 1 had no notice and no covered stream; send 2 was refused |
| A reply, with its in-reply-to | not tried |
| A send whose outbox row has drained, still readable on the Router | not tried |
| A send to a session that does not exist: refused, unknown session | not tried on purpose; send 2 was refused for a session that does exist |
| The unseen leg (stored expiry, then not seen with its reason) | not tried |
| A renewal on one connection, then a fresh status | not tried |
| The restart with one seen receipt owed | not tried |
