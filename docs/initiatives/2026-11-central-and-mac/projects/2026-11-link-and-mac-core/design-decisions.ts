import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "\"Delivered\" means kept by the recipient Router",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "it goes to b's inbox"
      }
    ],
    "statement": "Delivered means kept durably by the recipient Router, not yet seen by the agent (R15).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D1",
        "excerpt": "it goes to b's inbox"
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "Three seconds either side of the minute mark",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "jitter i was thinking +-3s"
      }
    ],
    "statement": "Outbox writes leave within 3 seconds either side of a minute mark (R6).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D2",
        "excerpt": "jitter i was thinking +-3s"
      }
    }
  }),
  defineRuling({
    "id": "D3",
    "title": "The Mac's one id lives in dedicated credentials.sqlite (refined by initiative/D110)",
    "sources": [
      {
        "href": "index.html#D3",
        "excerpt": "its database is what i prefer",
        "verbatim": true
      }
    ],
    "statement": "Refined by owner ruling initiative/D110 (2026-12-04): both machine_identity (machine_id + enrollment_sealed) and universal session_credentials live exclusively in dedicated chmod 0600 credentials.sqlite wrapped by the Keychain/VM AES-256-GCM envelope key, not in queues-only machine_local.sqlite (R1).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D3",
        "excerpt": "its database is what i prefer",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D4",
    "title": "The Mac's message half is ported now",
    "sources": [
      {
        "href": "index.html#D4",
        "excerpt": "go fucking tell him to do it",
        "verbatim": true
      }
    ],
    "statement": "The Mac Lead ports the Mac's half of the message system onto main from this design and from the code already built on the link branches.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D4",
        "excerpt": "go fucking tell him to do it",
        "verbatim": true
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D5",
    "title": "An unknown or ambiguous session is refused, never guessed",
    "sources": [
      {
        "href": "index.html#D5",
        "excerpt": "A recipient Router refuses a message for a"
      }
    ],
    "statement": "A recipient Router refuses a message for a session it cannot find, or finds under more than one provider (R4).",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The refusal is in the owner's 18 November entry (record 384) in the previous Lead's wording; this is the Lead's reading of \"the receiving Router resolves the endpoint\".",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D6",
    "title": "The per-minute hand-over applies to direct messages; approvals are not held",
    "sources": [
      {
        "href": "index.html#D6",
        "excerpt": "R18 governs direct messages. An approval request,"
      }
    ],
    "statement": "R18 governs direct messages. An approval request, its ending, and anything a session must act on at once are not held for the minute (R7).",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Owner records 169 and 142, as recorded on 19 November: per-minute batches for messages, \"approvals immediate\".",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  })
] as const;
