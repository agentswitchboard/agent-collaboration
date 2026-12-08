import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: central-lead lead
  // settles: Use V3 to deliver a message to an idle session and then start it, checking that the Router keeps the message until the session runs and it arrives then.
  defineAssumption({
    "id": "A1",
    "title": "A message for a session that is not running waits with no end",
    "sources": [
      {
        "href": "index.html#A1",
        "excerpt": "Today's Router holds such messages until the"
      }
    ],
    "statement": "Today's Router holds such messages until the session loads; the owner has not set an end (R19). It decides how long the core database keeps a held message.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Use V3 to deliver a message to an idle session and then start it, checking that the Router keeps the message until the session runs and it arrives then."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Complete the planned R1–R25 inventory against the link branches, recording which of the outbox, inbox, machine identity and link-driver rules are implemented and which are missing.
  defineAssumption({
    "id": "A2",
    "title": "The link branches already implement most of the Mac's half",
    "sources": [
      {
        "href": "index.html#A2",
        "excerpt": "Read by the Central Lead on 22 November in the"
      }
    ],
    "statement": "Read by the Central Lead on 22 November in the tree of the branch behind pull request 307: an outbox table whose comment says direct messages and thread posts wait for the next 1-minute flush, an inbox table, a machine identity table, and a link driver with a flush on the mark. Not yet checked rule by rule; an inventory against R1 to R25 is being written. The design's own front page says that branch's inbox saves a message and never hands it to the agent.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Complete the planned R1–R25 inventory against the link branches, recording which of the outbox, inbox, machine identity and link-driver rules are implemented and which are missing."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run the sessions admission checks at the switch and verify that Central refuses a session request whose claimed sender has no matching current secret and admits the matching request.
  defineAssumption({
    "id": "A3",
    "title": "Closed for M2 Goal #1 by initiative/D113: Hop 1 per-session MCP proof + Hop 2 Central secret_hash check ship before cutover",
    "sources": [
      {
        "href": "index.html#A3",
        "excerpt": "Parked by the owner (record 324). The sessions"
      }
    ],
    "statement": "Closed by owner ruling initiative/D113 (2026-12-04): sender identity is no longer a Router claim until later. M2 Goal #1 requires Hop 1 per-session MCP Bearer/stdio proof on the Mac and Hop 2 Central secret_hash verification against the Active session and current host attachment before prod Central cutover and Homebrew v0.1.180 (zero local-socket bypass).",
    "status": "refuted",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "owner",
    "resolution": {
      "href": "../../decisions.html#D113-source",
      "excerpt": "i need wakes frsit. then i need create sesions"
    }
  }),
  // weight: design
  // by: mac-lead lead
  // settles: The owner confirms or corrects this reading of "No, let's not be pedantic" (24 November 2026).
  defineAssumption({
    "id": "A4",
    "title": "Reading a message before any notice counts as seen",
    "statement": "A session that reads a message from the inbox before any notice was written has seen it, as built, and gets no notice; this is the Mac Lead's reading of the owner's \"No, let's not be pedantic\" (24 November 2026, by phone through the Mac Lead).",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "The owner confirms or corrects this reading of \"No, let's not be pedantic\" (24 November 2026)."
  })
] as const;
