import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  "pages": [
    { "id": "overview", "title": "Messages across the link", "href": "overview.html", "icon": "envelope" },
    { "id": "home", "title": "Messages across the link: the records", "href": "index.html", "icon": "envelope" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "decision-mailbox-seen-and-expiry", "title": "For you: mailbox seen state, expiry, and Codex notices", "href": "decision-mailbox-seen-and-expiry.html", "icon": "envelope" },
  ],
  "mapGroups": [],
  "acceptances": [
    {
      deliverableId: 'DEL-10',
      build: 'ff693f525d2092f947f87f75b1de88024610227e',
      evidence: '../../evidence/2026-12-07-del10/del10-lead-acceptance.md',
    },
  ],
  records: [
  defineNeed({
    "id": "N1",
    "title": "A sender learns what happened to its message",
    "statement": "A session that sends a direct message to a session on another Mac can learn whether it was delivered to that Mac and whether the session saw it, within a stated time."
  }),
  defineRule({
    "id": "R1",
    "title": "The inbox row expires at arrival plus the time left",
    "statement": "Central sends every offer with the time left, more than zero and at most 15 minutes, sampled at hand-off. The Router stores expires_at as its arrival time plus that duration, and a waiting row is not handed to a session at or after it.",
    "governedBy": [
      "D1",
      "D2"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R3",
    "title": "The Router saves first, then reports in receipts",
    "statement": "The Router saves each offered message before answering, moves waiting rows to writing in one expiry-guarded step, and repeats Delivered, Seen, and Refused receipt frames until central answers.",
    "governedBy": [
      "D5",
      "initiative/D8"
    ],
    "reliesOn": [
      "A1"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R4",
    "title": "No message is accepted for a session that does not exist",
    "statement": "For the first proof, central accepts a message when the receiving machine is enrolled, and the Mac's Router refuses at once with a typed no-such-session answer; it holds a message only for a session that exists and is not running. This central check is transient: when central creates sessions, central refuses a session it did not create.",
    "governedBy": [
      "initiative/D1",
      "D6"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineCheck({
    "id": "V2",
    "title": "One message between two Macs on real final code, on each host",
    "statement": "Observed once per host by a Verifier: a message that is seen, one to a session that does not exist, and one left past its expiry.",
    "journey": "One message between two Macs on real final code, on each host",
    "unverified": "As of 2026-12-07 (see DEL-02): case 1 (Seen) has been observed on both hosts at v0.1.180. Case 2 (an unknown session on an enrolled Mac, refused as UnknownSession) and case 3 (past expiry, reading delivered and not seen) have not been observed on either staging host.",
    "cases": [
      {
        "given": "a message to a running session on the second Mac",
        "expect": "the sender's status reads Seen for that message; Delivered may or may not be seen on the way, as the first-message milestone's rule R3 says"
      },
      {
        "given": "a message to a session id that does not exist",
        "expect": "central accepts it, the receiving Mac refuses it, and the sender reads refused with reason UnknownSession; nothing is left pending"
      },
      {
        "given": "a message to a session that exists and is not running, left past its expiry",
        "expect": "at the deadline the sender's status reads delivered, not seen; there is no waiting reason and no 'session not open' (your decision D8 of 23 November removed both)"
      }
    ],
    "checks": [
      "R1",
      "R3",
      "R4"
    ]
  }),
  defineNeed({
    "id": "N2",
    "title": "One proof, on real code, once",
    "statement": "The first message between two Macs is proven once, on the final code of its path. The owner chose the direct-message path first, in its final shape, then one proof on staging; that a later change voids affected observations is the Lead's rule R6."
  }),
  defineNeed({
    "id": "N3",
    "title": "Both hosts, the second inside the private network",
    "statement": "The same journey is run against central on Cloudflare and against central on Tokio inside the owner's private network."
  }),
  defineNeed({
    "id": "N4",
    "title": "Before central creates sessions",
    "statement": "The first proof runs on the transient rule and does not wait for the sessions design."
  }),
  defineRule({
    "id": "R21",
    "title": "Every piece is the real one, and production is untouched",
    "statement": "Central, sign-in and both Routers run from recorded commits with no test code, shown by the build checks; each started process is tied to its own build, state folder, port and credentials and only those are stopped; the production Router is never read, stopped or replaced.",
    "reliesOn": [
      "A6"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineRule({
    "id": "R22",
    "title": "Each claim is read through the product",
    "statement": "Every pass condition names a product read: a request a sender or recipient can make, a reply sign-in receives, or a read the Router offers a person. A fact with no such reader is not a pass condition.",
    "governedBy": [
      "D8"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineRule({
    "id": "R23",
    "title": "One send is followed end to end",
    "statement": "For a shown message these are read and tied to the one message: the session's send, the sender's outbox row and request id, central's answer and the sender's request status, the recipient's inbox row with stored expiry, the completed write of the notice with its time, the notice in the session's stream over a covered stretch with no gap, and the session reading the unique body. The reply follows the same chain and its in-reply-to equals the first id as the addressed session reads it. No state order beyond the contract's.",
    "governedBy": [
      "D7",
      "D9"
    ],
    "reliesOn": [
      "A3",
      "A4"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineRule({
    "id": "R24",
    "title": "The unseen message is not shown, and the expiry is what stopped it",
    "statement": "An expired message to an unloaded reloadable session writes no notice when the session loads, stays hidden from its inbox, and settles at central's deadline as delivered, not seen.",
    "governedBy": [
      "initiative/D8"
    ],
    "reliesOn": [
      "A3",
      "A5"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineRule({
    "id": "R25",
    "title": "A renewed link is shown to be in force",
    "statement": "On one unbroken connection the starting end time, a strictly later renewed end time and central's clock are read without secrets; a fresh authorised request sent after the old end time with a margin and before the new one is answered by central with its result. A refusal, heartbeat, remembered answer or reconnect does not count.",
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineRule({
    "id": "R26",
    "title": "The same commits throughout, and a change voids the run",
    "statement": "The commits of central, the Routers and sign-in are recorded before the run; both hosts run the same commit of central; a later change on the path voids the affected observations.",
    "governedBy": [
      "D10"
    ],
    "serves": [
      "N2",
      "N3"
    ]
  }),
  defineRule({
    "id": "R27",
    "title": "A session that does not exist is refused by its Mac",
    "statement": "A send to a well-formed session id absent on an enrolled, connected Mac is accepted by central, saved and refused by that Router leaving nothing pending and no notice, and read by the sender as refused, unknown session. The first send to the real recipient precedes anything that would make central record that recipient.",
    "governedBy": [
      "D7"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N4"
    ]
  }),
  defineRule({
    "id": "R28",
    "title": "A restart is tied to one receipt that was owed",
    "statement": "Where the point can be witnessed: Router B is stopped with one message's seen durably saved and that receipt still owed; after reopening the same state the Router replays that exact Seen receipt on the new connection and retires it after a ReceiptResults frame on that connection with the replay's correlation ID, exactly one result per receipt sent, and Recorded at the replayed receipt's position; the sender reads seen; one notice across the restart. Where it cannot, the restart is recorded as not claimed.",
    "governedBy": [
      "D10"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N2"
    ]
  }),
  defineCheck({
    "id": "V5",
    "title": "Before the run: what is running is what was recorded",
    "statement": "The commits are written down. The no-test-code checks are tied to the very things that run: the two Worker bundles as deployed, the native program of central as launched (not only the libraries it was built from), both Routers and both sign-in builds; the plan of the run names how each is tied. Each started process is matched to its build, its own state folder with empty mail and credential stores for that pair, its port, its sessions and the agent programs they use; the production Router on each Mac is recorded, with its process identity, before and after, untouched. Staging's own readiness check is a different thing from this run.",
    "journey": "Before the run: what is running is what was recorded",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the two deployed Worker bundles, the launched native program of central, both Routers and both sign-in builds",
        "expect": "each is tied to its recorded commit and passes the no-test-code checks, the sign-in trust crate included"
      },
      {
        "given": "each process the run starts",
        "expect": "matched to its build, its own state folder with empty mail and credential stores for that pair, its port, its sessions and agent programs"
      },
      {
        "given": "the production Router on each Mac, before and after the run",
        "expect": "the same process identity, running, untouched"
      },
      {
        "given": "a change to anything on the path after the run",
        "expect": "the affected observations are marked void"
      }
    ],
    "checks": [
      "R21",
      "R26"
    ]
  }),
  defineCheck({
    "id": "V6",
    "title": "The journey on the Cloudflare pair",
    "statement": "Steps 1 to 6 on the Cloudflare pair, reading every row through product interfaces and claiming the Router restart only where witnessed.",
    "journey": "The journey on the Cloudflare pair",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a send to a loaded session on the other Mac, before that recipient has done anything central would record",
        "expect": "one accepted id; the outbox row, the sender's own status of its request id, the inbox row with stored expiry, the completed write, one notice over a covered stretch, the session reading the unique body, and the sender's status seen are all for that id"
      },
      {
        "given": "the same with the notice only queued, or with a gap in the stream's coverage",
        "expect": "not a pass"
      },
      {
        "given": "a reply",
        "expect": "the same whole chain in reverse, its sender reading seen for the reply, and in addition the addressed session reads an in-reply-to equal to the first message's id"
      },
      {
        "given": "a send whose outbox row has drained before it is looked at",
        "expect": "a read on the Router still shows it was saved there before it was sent, with its request id and accepted id; central's request status alone is not a pass"
      },
      {
        "given": "a send to a session id that does not exist on an enrolled, connected Mac",
        "expect": "central gives an id; the Router saves and refuses it, leaving nothing pending and no notice; the sender reads refused, unknown session"
      },
      {
        "given": "a send to a saved, unloaded session, loaded after its stored expiry and then delivered an ordinary message",
        "expect": "no notice for the expired message over the covered stretch; the Router closes the row as NotSeen and hides it from the session's inbox; at central's deadline the sender reads delivered, not seen without waiting reasons (initiative/D8), and its Router receives one matching outcome"
      },
      {
        "given": "the same expired message where the Router writes a notice after stored expiry or returns the expired row in message_inbox",
        "expect": "not a pass"
      },
      {
        "given": "the same send to a closed session, or to one that after loading still cannot take a notice",
        "expect": "not a pass: the leg is run again with a session that can"
      },
      {
        "given": "a renewal on one connection, then the sender's status asked anew after the old end time and before the new one",
        "expect": "answered by central with the status; a refusal, a remembered answer or a reconnect is not a pass"
      },
      {
        "given": "Router B stopped with one seen receipt saved and owed, then reopened on the same state",
        "expect": "the Router replays that exact Seen receipt on the new connection and retires it after a ReceiptResults frame on that connection with the replay's correlation ID, exactly one result per receipt sent, and Recorded at the replayed receipt's position; the sender reads seen; one notice across the restart"
      },
      {
        "given": "a run in which that point cannot be reached or the stream cannot be covered across the restart",
        "expect": "recorded as not claimed; the restart stays with the permanent recovery tests"
      }
    ],
    "checks": [
      "R22",
      "R23",
      "R24",
      "R25",
      "R27",
      "R28"
    ]
  }),
  defineCheck({
    "id": "V7",
    "title": "The journey on the second Mac's pair",
    "statement": "The same journey on the second Mac's private-network pair, claiming restarts only where their checkpoints can be witnessed.",
    "journey": "The journey on the second Mac's pair",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a send to a loaded session on the other Mac, before that recipient has done anything central would record",
        "expect": "one accepted id; the outbox row, the sender's own status of its request id, the inbox row with stored expiry, the completed write, one notice over a covered stretch, the session reading the unique body, and the sender's status seen are all for that id"
      },
      {
        "given": "the same with the notice only queued, or with a gap in the stream's coverage",
        "expect": "not a pass"
      },
      {
        "given": "a reply",
        "expect": "the same whole chain in reverse, its sender reading seen for the reply, and in addition the addressed session reads an in-reply-to equal to the first message's id"
      },
      {
        "given": "a send whose outbox row has drained before it is looked at",
        "expect": "a read on the Router still shows it was saved there before it was sent, with its request id and accepted id; central's request status alone is not a pass"
      },
      {
        "given": "a send to a session id that does not exist on an enrolled, connected Mac",
        "expect": "central gives an id; the Router saves and refuses it, leaving nothing pending and no notice; the sender reads refused, unknown session"
      },
      {
        "given": "a send to a saved, unloaded session, loaded after its stored expiry and then delivered an ordinary message",
        "expect": "no notice for the expired message over the covered stretch; the Router closes the row as NotSeen and hides it from the session's inbox; at central's deadline the sender reads delivered, not seen without waiting reasons (initiative/D8), and its Router receives one matching outcome"
      },
      {
        "given": "the same expired message where the Router writes a notice after stored expiry or returns the expired row in message_inbox",
        "expect": "not a pass"
      },
      {
        "given": "the same send to a closed session, or to one that after loading still cannot take a notice",
        "expect": "not a pass: the leg is run again with a session that can"
      },
      {
        "given": "a renewal on one connection, then the sender's status asked anew after the old end time and before the new one",
        "expect": "answered by central with the status; a refusal, a remembered answer or a reconnect is not a pass"
      },
      {
        "given": "Router B stopped with one seen receipt saved and owed, then reopened on the same state",
        "expect": "the Router replays that exact Seen receipt on the new connection and retires it after a ReceiptResults frame on that connection with the replay's correlation ID, exactly one result per receipt sent, and Recorded at the replayed receipt's position; the sender reads seen; one notice across the restart"
      },
      {
        "given": "a run in which that point cannot be reached or the stream cannot be covered across the restart",
        "expect": "recorded as not claimed; the restart stays with the permanent recovery tests"
      },
      {
        "given": "central on Tokio restarted with a due row seen pending",
        "expect": "the row is seen settled after; where that cannot be seen the restart of central is left out of the pass list"
      }
    ],
    "checks": [
      "R22",
      "R23",
      "R24",
      "R25",
      "R27",
      "R28"
    ]
  }),
  defineNeed({
    "id": "U4",
    "title": "Commands, reads and approvals are not held",
    "statement": "Commands, reads and approvals are not held; they go at once."
  }),
  defineNeed({
    "id": "U5",
    "title": "Fifteen minutes, then the send is cancelled and the sender is told",
    "statement": "If a message or post cannot be sent or delivered within 15 minutes of the agent sending it, the send is cancelled and the sender is told."
  }),
  defineNeed({
    "id": "U6",
    "title": "An agent can ask what happened to anything it sent",
    "statement": "An agent can ask what happened to anything it sent, and sees its own unsent writes marked \"in outbox\"."
  }),
  defineNeed({
    "id": "U7",
    "title": "Outcomes come back batched and short",
    "statement": "Outcomes come back to a session batched and short: problems and results, not chatter."
  }),
  defineNeed({
    "id": "U8",
    "title": "Every delivered message goes into the recipient Router's inbox",
    "statement": "Every valid message central delivers goes into the recipient Router's inbox. The Router never asks central to send it again later. What happens with the agent after that is the Router's job, and it hands messages to an agent in per-minute batches."
  }),
  defineNeed({
    "id": "U9",
    "title": "A message to a session on the same Mac still goes through central",
    "statement": "A message to a session on the same Mac still goes through central."
  }),
  defineRule({
    "id": "R5",
    "title": "A message or post is accepted into the outbox at once",
    "statement": "A direct message or thread post is accepted into the outbox at once and answered \"in outbox\" with a receipt naming the next minute mark.",
    "serves": [
      "link-calls/U3"
    ]
  }),
  defineRule({
    "id": "R6",
    "title": "Outbox writes leave only on minute marks",
    "statement": "Outbox writes leave the Mac only on minute marks of the shared clock, within 3 seconds either side, all pending writes together.",
    "serves": [
      "link-calls/U3"
    ]
  }),
  defineRule({
    "id": "R7",
    "title": "Everything else goes at once",
    "statement": "Every other write, every read and every approval goes at once and is answered by central, or refused as \"central unavailable\" when nothing left the Mac.",
    "serves": [
      "U4"
    ]
  }),
  defineRule({
    "id": "R8",
    "title": "A write is applied at most once",
    "statement": "A write is applied at most once however often it is resubmitted or resent. The same request id with different content is refused as a conflict.",
    "serves": [
      "link-calls/U3"
    ]
  }),
  defineRule({
    "id": "R9",
    "title": "Fifteen minutes in the outbox ends a write",
    "statement": "A write still in the outbox 15 minutes after the agent sent it ends as \"not sent\". A write that left the Mac but has no answer at 15 minutes ends as \"not confirmed: may have been delivered\".",
    "serves": [
      "U5"
    ]
  }),
  defineRule({
    "id": "R10",
    "title": "Central cancels an undelivered message at fifteen minutes",
    "statement": "A direct message central holds undelivered 15 minutes after the agent sent it is cancelled, and the sending session is told. Central never delivers it after that.",
    "serves": [
      "U5"
    ]
  }),
  defineRule({
    "id": "R11",
    "title": "A sender can ask the status of its own writes",
    "statement": "A sender can ask the status of any write it made and gets one of: not found, in outbox, sent, accepted with the answer, refused with the reason, ended. Another session asking about that write is told not found.",
    "serves": [
      "U6"
    ]
  }),
  defineRule({
    "id": "R12",
    "title": "A session's reads show its own unsent writes",
    "statement": "A session's reads show its own unsent posts and messages, marked \"in outbox\".",
    "serves": [
      "U6"
    ]
  }),
  defineRule({
    "id": "R13",
    "title": "Outcomes arrive at most once a minute, as one short entry",
    "statement": "Outcomes reach a session at most once per minute mark as one short entry: how many were accepted, and each refusal or ending with its reason.",
    "serves": [
      "U7"
    ]
  }),
  defineRule({
    "id": "R14",
    "title": "A same-Mac message takes the same path through central",
    "statement": "A message to a session on the sender's own Mac takes the same path through central as any other.",
    "serves": [
      "U9"
    ]
  }),
  defineRule({
    "id": "R15",
    "title": "The Router keeps a message durably before saying it has it",
    "statement": "A Router that receives a valid message from central keeps it durably and only then tells central it has it. Central then shows the message delivered.",
    "serves": [
      "U8"
    ]
  }),
  defineRule({
    "id": "R16",
    "title": "A Router never answers \"send it again later\"",
    "statement": "A Router never answers \"send it again later\". Its only answers are \"I have it\" and a refusal for good (R4).",
    "serves": [
      "U8"
    ]
  }),
  defineRule({
    "id": "R17",
    "title": "An agent receives each message exactly once",
    "statement": "An agent receives each delivered message exactly once, even if central offers it again or the Router restarts.",
    "serves": [
      "U8"
    ]
  }),
  defineRule({
    "id": "R18",
    "title": "Messages are handed to a session at most once a minute",
    "statement": "A Router hands a session its waiting messages together at most once per minute mark.",
    "serves": [
      "U8"
    ]
  }),
  defineRule({
    "id": "R19",
    "title": "A message for a session that is not running waits",
    "statement": "A message for a session that exists but is not running stays with the Router until that session next runs.",
    "serves": [
      "U8"
    ]
  }),
  defineRule({
    "id": "R20",
    "title": "Central re-offers only on reconnect",
    "statement": "Central offers an unacknowledged message again only when that machine's Router reconnects, and then offers every one it still holds for that machine.",
    "serves": [
      "link-calls/U10"
    ]
  }),
  defineCheck({
    "id": "V3",
    "title": "Sending: the outbox",
    "statement": "On the injected clock, with a real central in the test.",
    "journey": "Sending: the outbox",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "rule R5: A message or post is accepted into the outbox at once",
        "expect": "The caller's answer arrives without waiting for central and carries the receipt"
      },
      {
        "given": "rule R6: Outbox writes leave only on minute marks",
        "expect": "Over an hour of sends, every frame carrying outbox writes starts within 3 seconds of a minute mark"
      },
      {
        "given": "rule R7: Everything else goes at once",
        "expect": "With central down, a command is refused at once and is not sent later"
      },
      {
        "given": "rule R8: A write is applied at most once",
        "expect": "Resubmit and resend the same write through a dropped connection: central shows one effect"
      },
      {
        "given": "rule R9: Fifteen minutes in the outbox ends a write",
        "expect": "With central unreachable for 16 minutes the write ends \"not sent\"; with the answer dropped it ends \"not confirmed\""
      },
      {
        "given": "rule R10: Central cancels an undelivered message at fifteen minutes",
        "expect": "With the recipient offline for 16 minutes the sender receives a cancelled outcome and the recipient never receives the message"
      },
      {
        "given": "rule R11: A sender can ask the status of its own writes",
        "expect": "Each state is reachable and reported; a second session's query answers not found"
      },
      {
        "given": "rule R12: A session's reads show its own unsent writes",
        "expect": "A post in the outbox appears in the poster's read of that thread, marked, and not in anyone else's"
      },
      {
        "given": "rule R13: Outcomes arrive at most once a minute, as one short entry",
        "expect": "Ten sends in one minute produce one outcome entry"
      },
      {
        "given": "rule R14: A same-Mac message takes the same path through central",
        "expect": "With central unreachable, a same-Mac send does not arrive"
      }
    ],
    "checks": [
      "R5",
      "R6",
      "R7",
      "R8",
      "R9",
      "R10",
      "R11",
      "R12",
      "R13",
      "R14"
    ]
  }),
  defineCheck({
    "id": "V4",
    "title": "Receiving: the inbox",
    "statement": "With the Router killed and restarted between steps.",
    "journey": "Receiving: the inbox",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "rule R15: The Router keeps a message durably before saying it has it",
        "expect": "Kill the Router between receipt and its answer: after restart the message is either kept and acknowledged, or absent and offered again"
      },
      {
        "given": "rule R16: A Router never answers \"send it again later\"",
        "expect": "No such answer exists on the wire"
      },
      {
        "given": "rule R17: An agent receives each message exactly once",
        "expect": "Offer the same message three times across a restart: the session sees it once"
      },
      {
        "given": "rule R18: Messages are handed to a session at most once a minute",
        "expect": "Five messages arriving in one minute reach the session as one hand-over"
      },
      {
        "given": "rule R19: A message for a session that is not running waits",
        "expect": "Deliver to an idle session, then start it: the message arrives then"
      },
      {
        "given": "rule R20: Central re-offers only on reconnect",
        "expect": "Drop an acknowledgement on a live connection: nothing is resent until the Router reconnects, then it is"
      }
    ],
    "checks": [
      "R15",
      "R16",
      "R17",
      "R18",
      "R19",
      "R20"
    ]
  }),
  defineNeed({
    id: 'N5',
    title: 'A session knows its own message address',
    statement: 'A session on an enrolled Mac, or the owner admitting it, can read and paste the exact address others use to message it, and a wrong address is corrected before it leaves the Mac.',
    governedBy: ['initiative/D124', 'initiative/D125'],
  }),
  defineRule({
    id: 'R29',
    title: 'whoami reports the caller’s message address',
    statement: 'whoami --json reports machineId as Central’s enrolled machine id, serviceId as the local Router install id, and dmAddress as the address the message system stamps for this caller, with null and a typed reason when unavailable.',
    serves: ['N5'],
    governedBy: ['initiative/D124'],
    cases: [
      { given: 'an enrolled Mac and a caller session known on it', expect: 'machineId is the enrolled id, serviceId the install id, dmAddress {machineId, sessionId} with the caller’s session id' },
      { given: 'a Mac that is not enrolled, or whose enrollment ended', expect: 'machineId and dmAddress are null; the reason names the enrollment state' },
      { given: 'a caller session this Mac does not know', expect: 'dmAddress is null; the reason names the session admit command' },
      { given: 'a running Router that predates the address lookup', expect: 'serviceId is still shown; machineId and dmAddress are null with a reason saying the Router is outdated' },
    ],
  }),
  defineRule({
    id: 'R30',
    title: 'A non-address --to is refused with the fix',
    statement: 'message send refuses before the outbox a --to that is not {machineId, sessionId} or whose machineId is this Router’s own serviceId, and the refusal names the correct shape and where to read it.',
    serves: ['N5'],
    governedBy: ['initiative/D124'],
    cases: [
      { given: '--to as an endpoint/session string or a local SessionRef with an endpoint', expect: 'invalidAddress, with text giving the exact JSON shape and pointing to whoami dmAddress' },
      { given: '--to whose machineId is this Router’s serviceId', expect: 'a typed refusal saying a serviceId is not a machine id; nothing enters the outbox' },
      { given: '--to copied from the recipient’s whoami dmAddress', expect: 'accepted into the outbox as before' },
    ],
  }),
  defineRule({
    id: 'R31',
    title: 'session admit reports the admitted session’s address',
    statement: 'A successful codex-router session admit reports the enrolled machineId and the session’s dmAddress, in text and --json, and still reports success against a Host that predates those fields.',
    serves: ['N5'],
    governedBy: ['initiative/D124'],
    cases: [
      { given: 'a new admission on an enrolled Mac', expect: 'text and JSON carry machineId and dmAddress {machineId, sessionId}' },
      { given: 're-admitting an admitted session', expect: 'the same machineId and dmAddress' },
      { given: 'a new CLI against a running Host that predates the fields', expect: 'admission is reported as succeeded, with the address shown as unavailable' },
    ],
  }),
  defineRealization({
    id: 'M1',
    statement: 'The message application serves a caller-scoped message_address tool, answering the address from MessageOperations::admit_caller or its typed refusal; whoami calls it beside installation_show.',
    realizes: ['R29'],
    governedBy: ['initiative/D124'],
  }),
  defineRealization({
    id: 'M2',
    statement: 'The collaboration application’s send path checks the address against its own serviceId for CLI and MCP alike, and the shared address text gives the exact shape.',
    realizes: ['R30'],
  }),
  defineRealization({
    id: 'M3',
    statement: 'Interactive admission carries the enrollment’s machine id into the admitted-session summary as optional machineId and dmAddress fields.',
    realizes: ['R31'],
  }),
  defineCheck({
    id: 'V8',
    title: 'A session reads its address and is messaged at it',
    statement: 'On a debug Host enrolled with staging, a Verifier reads whoami and session admit output and sends to the printed address.',
    journey: 'Caller DM address on an enrolled debug Host',
    unverified: 'Production Hosts and Homebrew installs are not exercised; the old-Host case uses a debug Host built before the change.',
    checks: ['R29', 'R30', 'R31'],
    cases: [
      { given: 'session A runs whoami --json and B sends to A’s dmAddress', expect: 'A’s inbox shows the message and B’s status reaches Accepted by central' },
      { given: 'B sends with --to set to B’s own serviceId as machineId', expect: 'refused before the outbox with the serviceId refusal' },
      { given: 'B sends with an endpoint/session string', expect: 'invalidAddress with the shape hint' },
      { given: 'codex-router session admit --json for an interactive chat', expect: 'machineId equals codex-router central machines --json’s id for this Mac and dmAddress equals that chat’s whoami dmAddress' },
      { given: 'whoami on a debug Host that is not enrolled', expect: 'machineId and dmAddress null with the enrollment reason; serviceId present' },
    ],
  })
  ],
});
