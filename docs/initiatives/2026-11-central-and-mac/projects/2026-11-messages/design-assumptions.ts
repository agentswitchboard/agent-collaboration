import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: central-lead lead
  // settles: Read the provider connections behind the Mac provider interface for a completed-write signal tied to each specific message, which is already identified for native Claude and remains to be shown for Codex and ACP.
  defineAssumption({
    "id": "A1",
    "title": "Each provider can say a message was written to a session",
    "sources": [
      {
        "href": "index.html#A1",
        "excerpt": "The Mac's half"
      }
    ],
    "statement": "The Mac's Router can tell, per message, that the write into the receiving session completed. The Mac Lead reports on 21 November that this exists for the native Claude Code peer and does not exist yet for Codex or ACP.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the provider connections behind the Mac provider interface for a completed-write signal tied to each specific message, which is already identified for native Claude and remains to be shown for Codex and ACP."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run the sessions switch’s V5 sends and check that Central accepts the first send to a freshly bound session and refuses a session it did not create without writing a message row.
  defineAssumption({
    "id": "A2",
    "title": "Central knows the receiving session before a message is addressed to it",
    "sources": [
      {
        "href": "index.html#A2",
        "excerpt": "Still open, and whose it is"
      }
    ],
    "statement": "Central creates every session before a message can be addressed to it. This is the agreed end state and is not built. Until it is, the first proof uses the transient check in D6: central checks the machine, the Mac refuses an unknown session.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run the sessions switch’s V5 sends and check that Central accepts the first send to a freshly bound session and refuses a session it did not create without writing a message row."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run the named two-Mac journey reads against the real Router and verify that it exposes the outbox request ID, inbox row with stored expiry, completed notice write tied to the message ID, and receipts owed and sent.
  defineAssumption({
    "id": "A3",
    "title": "The Mac's half exists and offers its reads",
    "sources": [
      {
        "href": "../2026-11-first-message/index.html#messages/A3",
        "excerpt": "A1"
      }
    ],
    "statement": "None of the Router's link driver, token source, outbox, inbox, notice write, receipts or their reads is on main or designed; the Mac Lead owns it and designs it after the decision on what names a session.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run the named two-Mac journey reads against the real Router and verify that it exposes the outbox request ID, inbox row with stored expiry, completed notice write tied to the message ID, and receipts owed and sent."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the sender’s status on main and compare its states with the recorded branch result of Sent, Delivered, Seen, NotSeen, Refused and NotFound.
  defineAssumption({
    "id": "A4",
    "title": "The message unit lands with the status read on its branch",
    "sources": [
      {
        "href": "../2026-11-first-message/index.html#messages/A4",
        "excerpt": "A2"
      }
    ],
    "statement": "Sent, Delivered, Seen, NotSeen, Refused, NotFound as read at a0473442a and governed by initiative/D8 (no PastTheMark stored state and no waiting reasons; central settles delivered-but-unseen rows as NotSeen at its deadline).",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the sender’s status on main and compare its states with initiative/D8: Sent, Delivered, Seen, NotSeen (settled by central at deadline without waiting reasons), Refused and NotFound."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run the unseen leg with the full fifteen-minute window and Central’s mark up to seven minutes later, then load the saved session after its stored expiry and verify that no notice was written and the sender eventually reads NotSeen.
  defineAssumption({
    "id": "A5",
    "title": "The unseen leg takes real time",
    "sources": [
      {
        "href": "../2026-11-first-message/index.html#messages/A5",
        "excerpt": "A3"
      }
    ],
    "statement": "The window is fifteen minutes fixed at build, with central's mark up to seven minutes after; nothing is shortened.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run the unseen leg with the full fifteen-minute window and Central’s mark up to seven minutes later, then load the saved session after its stored expiry and verify that no notice was written and the sender eventually reads NotSeen."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run V1 on the actual proof build and confirm the native guard derives its crate list from the dependency graph, includes sign-in trust, and scans the launched Central executable tied to the recorded commit.
  defineAssumption({
    "id": "A6",
    "title": "The no-test-code check covers every central crate",
    "sources": [
      {
        "href": "../2026-11-first-message/index.html#messages/A6",
        "excerpt": "A4"
      }
    ],
    "statement": "Read on main: the native check's crate list lacks the sign-in trust crate and it scans libraries, not the final program; both closed before a proof build is trusted.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run V1 on the actual proof build and confirm the native guard derives its crate list from the dependency graph, includes sign-in trust, and scans the launched Central executable tied to the recorded commit."
  })
] as const;
