import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D13",
    "title": "Claude by its SDK and Antigravity come after the structure",
    "sources": [
      {
        "href": "index.html#D13",
        "excerpt": "After the structure is in place, with today's harness connections (recommended)"
      }
    ],
    "statement": "The structure is built first with Codex, Claude over ACP and Cursor over ACP. Claude through its SDK and Antigravity are added afterwards as new providers.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D13",
        "excerpt": "After the structure is in place, with today's harness connections (recommended)"
      }
    }
  }),
  defineRuling({
    "id": "D20",
    "title": "The first two-Mac proof does not wait for switchboard-router",
    "sources": [
      {
        "href": "index.html#D20",
        "excerpt": "yes, to 1, sequeunce only matters if it causes isues or fiction to me."
      }
    ],
    "statement": "The Mac's half of the message path is built now as crates in their final homes, wired for the time being by today's Host, and the proof is run again after the move. The order of the work is the two Leads' to set unless it causes the owner friction.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D20",
        "excerpt": "yes, to 1, sequeunce only matters if it causes isues or fiction to me."
      }
    }
  }),
  defineRuling({
    "id": "D27",
    "title": "The Mac line builds again, starting with the Phase 2 interface change and the proxy test repair",
    "sources": [
      {
        "href": "index.html#D27",
        "excerpt": "yes you can start build in 1, you must"
      }
    ],
    "statement": "The Mac line may build again for DEL-08 and for the repair of the intermittent proxy test. The production Router is not touched.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D27",
        "excerpt": "yes you can start build in 1, you must"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D30",
    "title": "The store interface is a deliverable of its own, DEL-10",
    "sources": [
      {
        "href": "index.html#D30",
        "excerpt": "would make a dependency cycle"
      }
    ],
    "statement": "The store interface and the hub's reads of the store are DEL-10, separate from the provider interface. Its home is the existing contracts crate, as the confirmed plan page says.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Review of DEL-07 showed the event hub reads the store on four paths, and an interface declared by the controller and implemented by the store makes a dependency cycle.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: process
  defineRuling({
    "id": "D31",
    "title": "A repair pull request was closed and only its reviewed part shipped",
    "sources": [
      {
        "href": "index.html#D31",
        "excerpt": "Review found two unsafe"
      }
    ],
    "statement": "Pull request 343 is closed. Its cleared part shipped as pull request 347. The two defects stay open on main and are recorded; the lifecycle question is a design with the Schema Lead.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "process",
      "rationale": "Two of the three repairs in pull request 343 changed behaviour around connection close and turn completion and were found unsafe in review.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D32",
    "title": "Session is busy straight after the turn completed is not patched on the old Codex path",
    "sources": [
      {
        "href": "index.html#D32",
        "excerpt": "an interrupt must name its turn"
      }
    ],
    "statement": "Not patched on the old path. The new session endpoint checks admission before applying any setting, and an interrupt names its turn.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The defect is on the Codex-wire path that DEL-04 removes. Patching it there spends effort on a path that is going away and risks the custody rules of the operation store.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D33",
    "title": "Which crate holds the harness trait and its types",
    "sources": [
      {
        "href": "decision-harness-interface-home.html#D33",
        "excerpt": "You selected B on this page on 22 November 2026"
      }
    ],
    "statement": "B: the harness trait and the types of its calls and facts are declared in a small crate underneath the controller and every harness. The controller and each harness depend on it and none depends on another. The controller is the only caller, and only the controller’s work changes the trait. This replaces the words of D11 and D26 that put the declaration in the controller’s crate; the controller still never depends on a harness crate.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "decision-harness-interface-home.html#D33",
        "excerpt": "You selected B on this page on 22 November 2026"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D36",
    "title": "A managed Codex app-server is reached over one private pipe, with no socket (superseded by approvals/D35 and initiative/D41)",
    "sources": [
      {
        "href": "index.html#D36",
        "excerpt": "one private pipe"
      }
    ],
    "statement": "Superseded by settled owner rulings approvals/D35 (2026-11-22: leave Codex Remote Control alone) and initiative/D41 (2026-11-24: reach Codex over the global app-server socket, no private pipe). Historical text: In the new system the Codex provider starts its app-server in stdio mode and holds the only connection; every Router use of Codex (readiness, sign-in reload, send, inventory) goes through that one connection; no native socket is bound or advertised for a managed session.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Superseded by approvals/D35 (Remote Control left alone) and initiative/D41 (Codex reached over the global app-server socket; private pipe not built). Retained for archive record integrity only.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D37",
    "title": "A watch pages the latest kept view, and every ending says continue, start again or stop",
    "sources": [
      {
        "href": "index.html#D37",
        "excerpt": "the latest kept view"
      }
    ],
    "statement": "A resume continues the latest kept view after the last processed position in the same session, Router run and history; gaps and replaced versions are valid; a kept record must rebuild its item alone with a stable place in the transcript; a real loss ends the watch as start again and is never a successful end of history. Every watch ending carries a reason and exactly one of: continue from an exact position, start again with no position, or stop with no position.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The Phase 2 client renders and pages its own local view and needs the newest state of each item, not every intermediate version (its local gateway design, P1 and storage). A frozen history per watch would cost the Router a kept snapshot nobody needs.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  defineChoice({
    "id": "D39",
    "title": "What the Mac writes down about a session central created, and where (superseded by sessions/D56 and sessions/D79)",
    "sources": [
      {
        "href": "decision-session-start-record.html#D39",
        "excerpt": "that is new stored data on the Mac"
      }
    ],
    "question": "Superseded by sessions/D56 (no session_start_records table) and sessions/D79 (design Mac session tables from first principles). Historical question: Where does the Mac keep what ties each of its sessions to central (central's id, the enrollment, which issue of the secret is current, whether it was opened, and how far a start has got)?",
    "options": [
      {
        "id": "one-table",
        "title": "One new table: one row per start, which becomes the session's row"
      },
      {
        "id": "new-columns",
        "title": "New columns on the two tables the Router already has"
      },
      {
        "id": "two-tables",
        "title": "Two new tables: a start journal and a record per session"
      }
    ],
    "recommended": {
      "option": "one-table",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/one-way-doors.html#D1",
        "excerpt": "A · One table, session_start_records, in the Mac's core database"
      },
      "chosen": "one-table",
      "decision": "Superseded by sessions/D56 (no new start-record table) and sessions/D79 (design Mac session tables from first principles). Historical choice: One new table, session_start_records, in the Mac's core database."
    }
  }),
  defineChoice({
    "id": "D40",
    "title": "How the Mac inbox holds what the hand-over to a session needs",
    "sources": [
      {
        "href": "del-15c-inbox-hand-over.html#D40",
        "excerpt": "what the ported table holds"
      }
    ],
    "question": "The inbox table ported from pull request 307 stores no expiry, no session, no state beyond kept or refused, no mark, no time seen and one receipt, and clears the text at hand-over. Which holds what your decisions need: (A) write the inbox table again with a column for each fact, one row per message, recommended by the Mac Lead because nothing has shipped; (B) keep 307's table and put the new facts inside its one state text column; or (C) keep 307's table and add a second table for the hand-over?",
    "options": [
      {
        "id": "rewrite-inbox",
        "title": "Write the inbox table again, with a column for each fact"
      },
      {
        "id": "state-column",
        "title": "Keep 307's table; put the new facts inside its state column"
      },
      {
        "id": "second-table",
        "title": "Keep 307's table; add a second table for the hand-over"
      }
    ],
    "recommended": {
      "option": "rewrite-inbox",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-open"
    }
  }),
  defineRuling({
    "id": "D41",
    "title": "A notice the Router may or may not have written (page decision D4)",
    "sources": [
      {
        "href": "index.html#D41",
        "excerpt": "This cannot be a catch-all. This needs to be a very specific state transition for not having proper feedback. How does the Router know it's done?"
      }
    ],
    "statement": "The Router never writes a notice a second time (he selected A on the project page, decision D4). He added that 'cannot tell' must not be a catch-all: it has to be a very specific state transition for not having proper feedback, and the design must say how the Router knows a notice is done. The Mac Lead owes the exact transitions per agent program before that branch is built.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D41",
        "excerpt": "This cannot be a catch-all. This needs to be a very specific state transition for not having proper feedback. How does the Router know it's done?"
      }
    }
  }),
  defineRuling({
    "id": "D42",
    "title": "Superseded by initiative/D110: machine_identity and enrollment live in dedicated credentials.sqlite (queues-only core DB)",
    "sources": [
      {
        "href": "index.html#D42",
        "excerpt": "one Machine, one row in the core database"
      }
    ],
    "statement": "Superseded by owner ruling initiative/D110 (2026-12-04): machine_identity (including enrollment_sealed) and universal session_credentials live exclusively in dedicated chmod 0600 credentials.sqlite wrapped by the Keychain/VM AES-256-GCM envelope key; machine_local.sqlite (the core database) holds delivery queues only with ZERO auth secrets. Historical text: The Mac keeps whether it is enrolled on the Machine's own row in the core database.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D42",
        "excerpt": "one Machine, one row in the core database"
      }
    }
  }),
  defineRuling({
    "id": "D43",
    "title": "All waiting writes leave on the minute mark, with no limit (page decision D1)",
    "sources": [
      {
        "href": "index.html#D43",
        "excerpt": "I did not ask for any limits. The server already has batching, so what is the real problem doing this?"
      }
    ],
    "statement": "On a minute mark every waiting write leaves, in as many frames as it takes. The Mac Lead's limit of 64 writes per mark and his rule against sending in a write's last 35 seconds are removed. Sixty-four remains only the size of one frame on the wire.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D43",
        "excerpt": "I did not ask for any limits. The server already has batching, so what is the real problem doing this?"
      }
    }
  }),
  defineRuling({
    "id": "D44",
    "title": "Simulated-network tests for the message code are added now, in parallel (page decision D3)",
    "sources": [
      {
        "href": "index.html#D44",
        "excerpt": "Can be done in parallel without blocking work, separate worktree."
      }
    ],
    "statement": "The simulated-network tests his design asks for are built now, in their own worktree with their own builder, and block no other work.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D44",
        "excerpt": "Can be done in parallel without blocking work, separate worktree."
      }
    }
  }),
  defineRuling({
    "id": "D45",
    "title": "Superseded by initiative/D110: Encrypted enrollment and session credentials live exclusively in chmod 0600 credentials.sqlite",
    "sources": [
      {
        "href": "index.html#D45",
        "excerpt": "Its database is what I prefer. And the token agent receives should be keyed for that id, not replicated everywhere for authority with device login, right?"
      }
    ],
    "statement": "Superseded on storage DB by owner ruling initiative/D110 (2026-12-04): encrypted machine_identity (including enrollment_sealed) and universal session_credentials live exclusively in dedicated chmod 0600 credentials.sqlite wrapped by the local Keychain (or VM mounted/KMS) AES-256-GCM envelope key, so enrolling, renewing, ending, and session credential saves commit atomically in credentials.sqlite while machine_local.sqlite holds queues only with ZERO auth secrets. Historical text: The enrollment's credential is kept encrypted in the Machine's own row in the core database.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D45",
        "excerpt": "Its database is what I prefer. And the token agent receives should be keyed for that id, not replicated everywhere for authority with device login, right?"
      }
    }
  }),
  defineRuling({
    "id": "D49",
    "title": "A managed Codex create carries its first prompt, whose text is not stored",
    "sources": [
      {
        "href": "../../history/one-way-doors.html#mine",
        "excerpt": "One-way doors"
      }
    ],
    "statement": "A managed Codex create requires its first prompt; the Router stores only the prompt's fingerprint, never its text, and a start that dies before Codex has taken the prompt fails and is asked again.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Codex has a lasting thread id only after its first message, so the start carries it; keeping only the fingerprint keeps message text off disk.",
      "decidedOn": "2026-11-24",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D52",
    "title": "On staging, a start from the owner's account counts as the Router's operator",
    "sources": [
      {
        "href": "../../history/one-way-doors.html#D4",
        "excerpt": "Who may start a session"
      }
    ],
    "statement": "On staging, a session start from the owner's own account on the Mac is sent to central as the Router's operator; the approval step comes with the owner's approval design.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/one-way-doors.html#D4",
        "excerpt": "On staging, a start from your account counts as 'the Router's operator'; approval comes with your approval design"
      }
    }
  }),
  defineRuling({
    "id": "D55",
    "title": "A steer does not interrupt the running turn",
    "sources": [
      {
        "href": "index.html#D55-source",
        "excerpt": "Steer means don't interrupt but add after next tool call",
        "verbatim": true
      }
    ],
    "statement": "A steer does not interrupt the agent's running turn; what it carries is added after the next tool call.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "index.html#D55-source",
        "excerpt": "Steer means don't interrupt but add after next tool call",
        "verbatim": true
      }
    }
  })
] as const;
