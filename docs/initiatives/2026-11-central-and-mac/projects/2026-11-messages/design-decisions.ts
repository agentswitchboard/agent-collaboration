import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "The inbox row carries its expiry",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "your chose can be way simpler man.  when router sends to inbox it adds expriy column and ppulates it.",
        "verbatim": true
      }
    ],
    "statement": "When the receiving Mac's Router saves a message to its inbox it writes an expiry on that row. The Router needs no clock agreement with central and no second timer.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D1",
        "excerpt": "your chose can be way simpler man.  when router sends to inbox it adds expriy column and ppulates it.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "Expiry is arrival plus the time central says is left",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "Arrival plus the time central says is left (proposed)"
      }
    ],
    "statement": "Central sends each offer with the time it has left, as a duration. The Router sets the expiry to its own arrival time plus that duration.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D2",
        "excerpt": "Arrival plus the time central says is left (proposed)"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D5",
    "title": "A row caught mid-write at expiry stays readable",
    "sources": [
      {
        "href": "index.html#D5",
        "excerpt": "The Mac's half"
      }
    ],
    "statement": "After expiry, an inbox row in the writing or unknown state is still readable; only rows still waiting are closed as not seen.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "A row already being written to a session, or whose write outcome is unknown, may have reached the session. Hiding it at expiry could lose a message the session saw. The owner can overturn this.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D6",
    "title": "The first proof runs before central creates sessions, as a transient deliverable",
    "sources": [
      {
        "href": "index.html#D6",
        "excerpt": "ok proof betwen is delvirable thst transient /  then yes",
        "verbatim": true
      }
    ],
    "statement": "The first proof of one message between two Macs runs on a stopgap: central checks only that the receiving machine is enrolled, and that Mac's Router refuses a session it does not have. The stopgap is a transient deliverable. Central creating every session remains the end state and replaces the machine-only check.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D6",
        "excerpt": "ok proof betwen is delvirable thst transient /  then yes",
        "verbatim": true
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D7",
    "title": "A receiving session needs no registration for this proof",
    "sources": [
      {
        "href": "index.html#D7",
        "excerpt": "the receiving"
      }
    ],
    "statement": "No registration step in the journey; the transient rule ends at the sessions switch.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "After the message unit central accepts a send when the receiving machine is enrolled, and that Mac's Router answers for the session.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D8",
    "title": "The run claims only what the product can show; no reader is added for the proof",
    "sources": [
      {
        "href": "index.html#D8",
        "excerpt": "no reader is added"
      }
    ],
    "statement": "The run reads what a sender, a recipient and sign-in can read; uncounted facts stay with the permanent tests that read the store on both hosts.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Central has no product read of enrollment rows, row counts or outcome counts; adding them for a proof is machinery for the proof.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D9",
    "title": "The sessions are Claude and Cursor",
    "sources": [
      {
        "href": "index.html#D9",
        "excerpt": "Claude and Cursor"
      }
    ],
    "statement": "The first proof uses Claude and Cursor sessions and no Codex session.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The Mac Lead's statement: both pass through the controller and its event stream; a managed Codex session has no session row on main.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D10",
    "title": "A restart is claimed only at a checkpoint that can be seen",
    "sources": [
      {
        "href": "index.html#D10",
        "excerpt": "checkpoint that can be seen"
      }
    ],
    "statement": "Both restarts are conditional: the Router's only if a saved seen with its receipt still owed can be reached and read with the stream covered across the restart; central's on Tokio only if a due row is seen pending before and settled after. Otherwise recorded as not claimed.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Stopping idle processes proves nothing.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: owner
  defineChoice({
    "id": "D11",
    "title": "What counts as Seen on the Mac inbox, and hiding expired NotSeen rows",
    "sources": [
      {
        "href": "decision-mailbox-seen-and-expiry.html#D11",
        "excerpt": "going to inbox is delivered; inbox to session sent is seen"
      }
    ],
    "question": "You clarified that going to inbox is Delivered and sending from inbox into the session is Seen. On main, a plain message_inbox pull returns messages and a read token without changing Waiting handoff state, while a second call passing opt-in acknowledge moves Waiting or NotKnown rows to Seen at handover.rs:215 with no expiry check. Should opt-in acknowledge keep Waiting rows Delivered or count as Seen when non-expired (while hiding expired NotSeen rows under MG-2 either way)?",
    "options": [
      {
        "id": "seen-only-on-session-send-hide-expired",
        "title": "Only sending from inbox into the session counts as Seen; neither a plain message_inbox pull nor opt-in acknowledge marks a Waiting row Seen; hide expired NotSeen rows from message_inbox"
      },
      {
        "id": "seen-on-session-send-or-unexpired-inbox-ack-hide-expired",
        "title": "Sending into the session OR a second opt-in message_inbox acknowledge call before expiry counts as Seen (plain pulls still leave Waiting unchanged; add completed_at < expires_at at handover.rs:215), and hide expired NotSeen rows from message_inbox"
      }
    ],
    "recommended": {
      "option": "seen-only-on-session-send-hide-expired",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "chosen": "seen-only-on-session-send-hide-expired",
      "decision": "Only sending from inbox into the session counts as Seen; neither a plain message_inbox pull nor opt-in acknowledge marks a Waiting row Seen; hide expired NotSeen rows from message_inbox",
      "source": {
        "href": "decision-mailbox-seen-and-expiry.html#messages%2FD11-answer",
        "excerpt": "if not sent by expriy it is expried?",
        "verbatim": true
      }
    }
  }),
  // weight: owner
  defineChoice({
    "id": "D12",
    "title": "How a Codex session is told it has a message (Review 20 D8)",
    "sources": [
      {
        "href": "decision-mailbox-seen-and-expiry.html#D12",
        "excerpt": "How a Codex session is told it has a message"
      }
    ],
    "question": "Review 20 D8 flagged a mental-model break on how a Codex session learns it has a waiting message. Once Codex runs behind the harness contract, should it use the same notice-write steer contract as Claude and Cursor, or only notify when idle / via inbox pull?",
    "options": [
      {
        "id": "same-notice-steer-contract",
        "title": "Use the same harness notice-write contract as Claude and Cursor (steer when running, prompt when idle, or refuse CannotSteer when unsupported)"
      },
      {
        "id": "inbox-pull-or-idle-prompt-only",
        "title": "Never interrupt a running Codex turn with a steered notice; notify only when idle or let the session pull from message_inbox"
      }
    ],
    "recommended": {
      "option": "same-notice-steer-contract",
      "by": {
        "alias": "initiative-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "chosen": "same-notice-steer-contract",
      "decision": "Use the same harness notice-write contract as Claude and Cursor (steer when running, prompt when idle, or refuse CannotSteer when unsupported)",
      "source": {
        "href": "decision-mailbox-seen-and-expiry.html#messages%2FD12-answer",
        "excerpt": "why is codex speciaon? w hats wrong with steer?",
        "verbatim": true
      }
    }
  })
] as const;
