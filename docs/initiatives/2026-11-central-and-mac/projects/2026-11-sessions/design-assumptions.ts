import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: central-lead lead
  // settles: In V5, observe an agent on one Mac list sessions on the other Mac and use a listed address to write to one.
  defineAssumption({
    "id": "A1",
    "title": "Finding sessions on another Mac is a need of the owner",
    "sources": [
      {
        "href": "requirements.html#A1",
        "excerpt": "A1"
      }
    ],
    "statement": "The owner has not said it in words; it is taken from the two-Mac proof, where an agent must learn a session's address before it can write to it.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "In V5, observe an agent on one Mac list sessions on the other Mac and use a listed address to write to one."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the Central table layout and verify that the session’s address occupies its machine and session columns and the old JSON identity column is gone.
  defineAssumption({
    "id": "A2",
    "title": "\"Real columns\" means no JSON copy is kept",
    "sources": [
      {
        "href": "requirements.html#A2",
        "excerpt": "A2"
      }
    ],
    "statement": "The address lives only in columns on the session's record; the JSON identity text of main is not kept as a second copy.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the Central table layout and verify that the session’s address occupies its machine and session columns and the old JSON identity column is gone."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Use R9’s real-door check and the Approvals V7 unproven-call cases to establish that a call with neither proof has no effect before approval and only the exact parked operation runs once if approved.
  defineAssumption({
    "id": "A3",
    "title": "What \"tied to an approval\" means for each kind of caller",
    "sources": [
      {
        "href": "requirements.html#A3",
        "excerpt": "A3"
      }
    ],
    "statement": "A call with no session's secret and no proof of the owner's sign-in is not the owner's and not a session's, and nothing it asks for happens before an approval central records is answered. Which calls, who answers and for how long belong to the Approvals design.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Use R9’s real-door check and the Approvals V7 unproven-call cases to establish that a call with neither proof has no effect before approval and only the exact parked operation runs once if approved."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the owner’s “no need for fk” reply in the recorded workspace-store context to determine whether it is limited to the link from a workspace’s rows to Central and leaves ordinary foreign keys inside Central.
  defineAssumption({
    "id": "A4",
    "title": "\"No need for fk\" is about workspace rows only",
    "sources": [
      {
        "href": "requirements.html#A4",
        "excerpt": "A4"
      }
    ],
    "statement": "Inside central's own store ordinary foreign keys stay.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the owner’s “no need for fk” reply in the recorded workspace-store context to determine whether it is limited to the link from a workspace’s rows to Central and leaves ordinary foreign keys inside Central."
  }),
  // weight: design
  // by: central-lead lead
  // settles: In the V1 delegate case, read the stored delegate and session records after creation and later events to verify that the delegate’s separate row is keyed by its session and still points at the same parent.
  defineAssumption({
    "id": "A5",
    "title": "A delegate's own record holds the 19 November decision",
    "sources": [
      {
        "href": "requirements.html#A5",
        "excerpt": "A5"
      }
    ],
    "statement": "A separate small record tied to the delegate's session is one way to hold 'the delegate record is part of the session record', not a change to it.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "In the V1 delegate case, read the stored delegate and session records after creation and later events to verify that the delegate’s separate row is keyed by its session and still points at the same parent."
  }),
  // weight: design
  // by: central-lead lead
  // settles: The owner says whether a subagent that a provider runs inside its parent’s conversation is recorded as a delegate; it is a question of his meaning, so only his answer settles it.
  defineAssumption({
    "id": "A6",
    "title": "A provider's own subagent has no record",
    "sources": [
      {
        "href": "specification.html#A6",
        "excerpt": "A6"
      }
    ],
    "statement": "A subagent that lives inside its parent's conversation is not a delegate and central does not record it.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "The owner says whether a subagent that a provider runs inside its parent’s conversation is recorded as a delegate; it is a question of his meaning, so only his answer settles it."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run Approvals V6 with a delegate’s request and read its first destination, which should be its recorded parent, while the Approvals routing rule sends an ordinary session’s request to Central’s people.
  defineAssumption({
    "id": "A7",
    "title": "Who a session's approver is",
    "sources": [
      {
        "href": "specification.html#A7",
        "excerpt": "A7"
      }
    ],
    "statement": "Where a session's permission prompts go first is not defined in this set; the Approvals design owns it. It is part of the session tree and is built in a later deliverable.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run Approvals V6 with a delegate’s request and read its first destination, which should be its recorded parent, while the Approvals routing rule sends an ordinary session’s request to Central’s people."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Measure how long each agent program takes to start a conversation and use those results to determine whether the ten-minute reservation constant needs to change.
  defineAssumption({
    "id": "A9",
    "title": "A reservation waits ten minutes until measured",
    "sources": [
      {
        "href": "specification.html#A9",
        "excerpt": "A9"
      }
    ],
    "statement": "The time a Reserved session may wait is one named constant, ten minutes, until how long each agent program takes to start a conversation is measured.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Measure how long each agent program takes to start a conversation and use those results to determine whether the ten-minute reservation constant needs to change."
  }),
  // weight: process
  // by: central-lead lead
  // settles: Before the switch empties staging, list what the staging stores contain and retain that list.
  defineAssumption({
    "id": "A12",
    "title": "What the staging stores hold today",
    "sources": [
      {
        "href": "program-design.html#A12",
        "excerpt": "A12"
      }
    ],
    "statement": "Not verified. Before the switch empties staging, its contents are listed and the list is kept.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "process",
    "settles": "Before the switch empties staging, list what the staging stores contain and retain that list."
  }),
  // weight: design
  // by: central-lead lead
  // settles: In V5, give a role to a bound session, end that session, and verify that the role still resolves and shows its holder as ended.
  defineAssumption({
    "id": "A15",
    "title": "Roles keep today's behaviour; reach is added",
    "sources": [
      {
        "href": "requirements.html#A15",
        "excerpt": "A15"
      }
    ],
    "statement": "The owner's words on roles are a question. Main's behaviour is kept, and one thing is added as the Lead's: someone who reads a role can tell whether its holder is a live session.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "In V5, give a role to a bound session, end that session, and verify that the role still resolves and shows its holder as ended."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run each query in V2 against the real list columns and the planned growing histories on both hosts and confirm that every query stays within its own rows-read ceiling.
  defineAssumption({
    "id": "A16",
    "title": "\"Good indexes\" is held to a number of rows read per query",
    "sources": [
      {
        "href": "requirements.html#A16",
        "excerpt": "A16"
      }
    ],
    "statement": "Each query over sessions reads a number of stored rows close to the number it returns, with its own measured ceiling. The numbers are the Lead's and a helper's measurement.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run each query in V2 against the real list columns and the planned growing histories on both hosts and confirm that every query stays within its own rows-read ceiling."
  }),
  // weight: design
  // by: central-lead lead
  // settles: In V1, look up an ended session and confirm its address still resolves and the enumerated repository statements and migrated schema cannot remove its row or clear its bound address.
  defineAssumption({
    "id": "A17",
    "title": "\"Dont whipe sesison ids\" means the whole record stays",
    "sources": [
      {
        "href": "requirements.html#A17",
        "excerpt": "A17"
      }
    ],
    "statement": "A session's whole record stays for good, with its address, after it ends. A reservation that never became a session is not covered by the owner's words.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "In V1, look up an ended session and confirm its address still resolves and the enumerated repository statements and migrated schema cannot remove its row or clear its bound address."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the owner’s clarification of “description” to determine whether the exclusion covers the title, summary and working folder together or only the summary.
  defineAssumption({
    "id": "A18",
    "title": "\"Description\" covers title, summary and folder",
    "sources": [
      {
        "href": "requirements.html#A18",
        "excerpt": "A18"
      }
    ],
    "statement": "None of the three is stored in central in this design. If only the summary was meant, title and folder return as plain columns in a one-to-one record beside the session.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the owner’s clarification of “description” to determine whether the exclusion covers the title, summary and working folder together or only the summary."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the Mac side’s delegates design to see whether it permits a delegate as a parent, which would overturn the current one-layer reading.
  defineAssumption({
    "id": "A20",
    "title": "A delegate cannot be a delegate's parent",
    "sources": [
      {
        "href": "specification.html#A20",
        "excerpt": "A20"
      }
    ],
    "statement": "One layer, carried from the sessions page of 19 November. The owner has not said it, and the Mac side's delegates design may say otherwise.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the Mac side’s delegates design to see whether it permits a delegate as a parent, which would overturn the current one-layer reading."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the pinned Codex contract and run one launch on the debug Router whose answer is dropped, to see whether listing Codex’s conversations returns the launched one; and read how the Claude and Cursor adapters generate a session id, to say whether an id can repeat on one Mac.
  defineAssumption({
    "id": "A21",
    "title": "What each agent program can say about an interrupted launch",
    "sources": [
      {
        "href": "program-design.html#A21",
        "excerpt": "A21"
      }
    ],
    "statement": "Claude and Cursor are driven through a protocol whose create has no key the Router could use to ask later whether a launch happened, so a lost answer can leave a conversation the Router can neither close nor offer; it is noted and never offered. Codex may be askable. How often an agent program could repeat a session id on one Mac is not known. The Mac's half is first proven with Claude or Cursor.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the pinned Codex contract and run one launch on the debug Router whose answer is dropped, to see whether listing Codex’s conversations returns the launched one; and read how the Claude and Cursor adapters generate a session id, to say whether an id can repeat on one Mac."
  }),
  // weight: design
  // by: mac-lead lead
  // settles: Read the Router start and replacement lock paths and check that a second start on the same local folder is refused and replacement hands over the still-held lock, then use the recorded model rerun to check the existing per-run identity.
  defineAssumption({
    "id": "A22",
    "title": "The Router's existing per-run identity is enough, if one Router is alive per folder",
    "sources": [
      {
        "href": "program-design.html#A22",
        "excerpt": "A22"
      }
    ],
    "statement": "The model, run again with the identity the Router already makes new at each start and compared only for equality, held every property; nothing new is stored. An answer counts only if obtained by the current run on the current connection. It rests on one live Router per folder, which is the Mac Lead's belief and not yet read in source.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the Router start and replacement lock paths and check that a second start on the same local folder is refused and replacement hands over the still-held lock, then use the recorded model rerun to check the existing per-run identity."
  }),
  // weight: design
  // by: mac-lead lead
  // settles: The owner confirms or corrects this wording of U8.
  defineAssumption({
    "id": "A23",
    "title": "Make-then-register narrows U8 to: no launch while the link to central is down",
    "sources": [
      {
        "href": "../../history/session-life.html",
        "excerpt": "the Router does not launch at all while its link to central is down",
        "verbatim": true
      }
    ],
    "statement": "With a session made first and registered after (D21), U8 means that the Router does not launch a session at all while its link to central is down.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "The owner confirms or corrects this wording of U8."
  })
] as const;
