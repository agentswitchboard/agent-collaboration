import { defineChoice, defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "The approval list lives in central",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "the reason approval list is purely central is becaues approval can be in any client",
        "verbatim": true
      }
    ],
    "statement": "Central holds the one record of every request, because a request can be answered from any client.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D1",
        "excerpt": "the reason approval list is purely central is becaues approval can be in any client",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "Questions live in central with approvals",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "You selected A"
      }
    ],
    "statement": "An agent's question is the same record as an approval, with central committing its answer.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D2",
        "excerpt": "You selected A"
      }
    }
  }),
  defineRuling({
    "id": "D3",
    "title": "An unanswered request waits one hour",
    "sources": [
      {
        "href": "index.html#D3",
        "excerpt": "B. One hour"
      }
    ],
    "statement": "An unanswered approval or question ends as timed out after one hour.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D3",
        "excerpt": "B. One hour"
      }
    }
  }),
  defineRuling({
    "id": "D4",
    "title": "One request table with a kind column, plus a destinations table",
    "sources": [
      {
        "href": "index.html#D4",
        "excerpt": "We should have a kind column then. Remember my rule only enumerated in code not SQLite checks. Only Boolean is checks",
        "verbatim": true
      }
    ],
    "statement": "One request table for approvals and questions with a kind column, and a destinations table. Kinds are enumerated in code with no database check; only booleans are checked in the database.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D4",
        "excerpt": "We should have a kind column then. Remember my rule only enumerated in code not SQLite checks. Only Boolean is checks",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D5",
    "title": "Where a request is shown",
    "sources": [
      {
        "href": "index.html#D5",
        "excerpt": "central, my ui, and cli",
        "verbatim": true
      }
    ],
    "statement": "A delegate's request goes to its parent and to clients watching it, and the parent can pass it on to central. Any other session's request goes to central, the owner's CLI and later UI, and a client attached to it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D5",
        "excerpt": "central, my ui, and cli",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D6",
    "title": "It shows everywhere at once and the first answer wins, decided by central",
    "sources": [
      {
        "href": "index.html#D6",
        "excerpt": "Exactly one decision counts, decided by central"
      }
    ],
    "statement": "Shown at every destination at once; exactly one decision counts and central decides which was first. The Mac keeps only the waiting turn in memory. If central cannot be reached the request stays waiting and the agent is told.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-15",
      "source": {
        "href": "index.html#D6",
        "excerpt": "Exactly one decision counts, decided by central"
      }
    }
  }),
  defineRuling({
    "id": "D7",
    "title": "Approvals are sent to central at once",
    "sources": [
      {
        "href": "index.html#D7",
        "excerpt": "ok all messages 1 minute for now. approvals immediate.",
        "verbatim": true
      }
    ],
    "statement": "A request is sent over the link the moment the agent asks, not held for the minute.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D7",
        "excerpt": "ok all messages 1 minute for now. approvals immediate.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D8",
    "title": "Questions from Codex sessions are built with the approvals work",
    "sources": [
      {
        "href": "index.html#D8",
        "excerpt": "B. Build it as part of the approvals work"
      }
    ],
    "statement": "Codex's request for user input is answered through the same system.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-19",
      "source": {
        "href": "index.html#D8",
        "excerpt": "B. Build it as part of the approvals work"
      }
    }
  }),
  defineRuling({
    "id": "D9",
    "title": "An unproven call goes through the approval system",
    "sources": [
      {
        "href": "index.html#D9",
        "excerpt": "either i approve things in the client.  it goes thorugh approval system aprpoval system is what i wanted i menteiond many times",
        "verbatim": true
      }
    ],
    "statement": "On the owner's own Mac a call with no proof does nothing on its own and goes through the approval system, approved in a client. Selected as option B of sessions Q4, relayed by the Mac Lead.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D9",
        "excerpt": "either i approve things in the client.  it goes thorugh approval system aprpoval system is what i wanted i menteiond many times",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D10",
    "title": "The approval system is built whole",
    "sources": [
      {
        "href": "index.html#D10",
        "excerpt": "No pre questions like the approval system making it half baked?  Build the whole thing",
        "verbatim": true
      }
    ],
    "statement": "No reduced approval system and no questions to the owner about doing less. Components set the order of building.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D10",
        "excerpt": "No pre questions like the approval system making it half baked?  Build the whole thing",
        "verbatim": true
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D11",
    "title": "An unproven call is a third kind in the same tables, with the same hour",
    "sources": [
      {
        "href": "index.html#D11",
        "excerpt": "An unproven call is stored as a third kind beside"
      }
    ],
    "statement": "An unproven call is stored as a third kind beside approval and question, in the same two tables, with the same one-hour limit. Central keeps its operation name, a bounded summary and a digest of what was asked; the arguments stay on the Mac.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "You routed unproven calls through the approval system on 22 November; your table decision of 19 November named two kinds. A second store for calls would be a second system.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D12",
    "title": "The request is defined once, in a types-only crate both sides use",
    "sources": [
      {
        "href": "index.html#D12",
        "excerpt": "A new crate, approval-request-protocol, owns the"
      }
    ],
    "statement": "A new crate, approval-request-protocol, owns the raise cases, offers, answers, endings, delivery reports, read views and the request and reply shapes of every operation. It holds types and their checks only, depends on nothing of ours except workspace-ids, has no async runtime, SQL or state-machine engine, and builds for wasm32. What the provider's callback looked like stays on the Mac and is not in it.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Central must not depend on the Mac's session crates, and two definitions of a choice would drift.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D13",
    "title": "The lifecycle machine lives in central's approvals crate",
    "sources": [
      {
        "href": "index.html#D13",
        "excerpt": "The lifecycle machine is in a new central crate,"
      }
    ],
    "statement": "The lifecycle machine is in a new central crate, fleet-approvals, beside its store and its only writer.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Your rule: the state-machine library is shared and each machine lives in the crate that drives it.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D14",
    "title": "A Router registers its run on the link before anything else",
    "sources": [
      {
        "href": "index.html#D14",
        "excerpt": "A Router mints a run id at start, the same value"
      }
    ],
    "statement": "A Router mints a run id at start, the same value its watch positions carry, declared once in workspace-ids. It registers the run after each Welcome and central acknowledges before any approval frame is accepted.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Main's link has no notion of a Router process restarting, and a different id alone cannot tell a new run from a late frame of an old one.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D15",
    "title": "Delivery to the waiting thing is its own fact",
    "sources": [
      {
        "href": "index.html#D15",
        "excerpt": "Beside the ending central keeps the delivery:"
      }
    ],
    "statement": "Beside the ending central keeps the delivery: owed; received by the holder; or closed without a receipt. The ending and the debt to deliver it are stored together.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Read from Codex and ACP source by the Schema Lead and the Mac Lead: no harness path proves an answer was applied. A record that said applied when it is not known would be false, so that value does not exist.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D16",
    "title": "What a person must show to answer",
    "sources": [
      {
        "href": "index.html#D16",
        "excerpt": "Approvals get their own admission, apart from"
      }
    ],
    "statement": "Approvals get their own admission, apart from organization administration. What a person must show is the owner's decision of 23 November (project decisions D16 and D17): a valid sign-in with the permission approval:decide and no second factor, for every answer; only the organization's owner holds the permission until workspace membership exists.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Today every state-changing administration route needs a fresh factor. Asking for one on every approval would make the system unusable. I had kept a fresh factor for lasting answers; the owner removed it on 23 November.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D17",
    "title": "Central stores no standing permission",
    "sources": [
      {
        "href": "index.html#D17",
        "excerpt": "A kept choice is recorded and passed back to the"
      }
    ],
    "statement": "A kept choice is recorded and passed back to the provider, which keeps it. Central keeps no list of standing grants and never treats an earlier answer as permission for a later request.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "What a kept choice covers is the provider's doing.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D18",
    "title": "An ended request is kept 60 days",
    "sources": [
      {
        "href": "index.html#D18",
        "excerpt": "An ended request is readable by its destinations"
      }
    ],
    "statement": "An ended request is readable by its destinations for 60 days from its ending, then erased.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Your 60 days was for the message inbox; I applied the same here.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D19",
    "title": "The record is bounded and holds no output",
    "sources": [
      {
        "href": "index.html#D19",
        "excerpt": "Title up to 200 characters, description up to"
      }
    ],
    "statement": "Title up to 200 characters, description up to 2,000, subject up to 500, at most 16 options and 32 fields, each label up to 200; no command output, file contents, raw provider request or call arguments.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The record crosses the link and is stored in central.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D20",
    "title": "The one-hour limit is written through the engine's due table",
    "sources": [
      {
        "href": "index.html#D20",
        "excerpt": "The expiry is an engine timed kind written"
      }
    ],
    "statement": "The expiry is an engine timed kind written through the engine-owned due table you chose in central's path D10, so that unit is built before central's approvals store.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Adding approvals to the old computed view first would be built twice.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D21",
    "title": "Attached client answering (overturned in part by initiative/D13)",
    "sources": [
      {
        "href": "index.html#D21",
        "excerpt": "An attached client is a view, not a principal. An"
      }
    ],
    "statement": "Overturned by settled owner ruling initiative/D13 (2026-11-23): a client attached to a session (including a directly attached CLI client) is not view-only and can answer that session's approvals through central's approval system as the signed-in person. A session still answers only with its own secret, admitted by central; a Router cannot vouch for it.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Superseded on attached-client answering by owner ruling initiative/D13 (2026-11-23), which allows a directly attached client or CLI to answer a session's approvals through central as the signed-in person while keeping Router-vouched session stand-ins disallowed.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D22",
    "title": "Only a person can grant something that lasts",
    "sources": [
      {
        "href": "index.html#D22",
        "excerpt": "An option that is kept, or whose duration is not"
      }
    ],
    "statement": "An option that is kept, or whose duration is not verified, allowing or denying, can be chosen only by a signed-in person. A parent session can choose for this request, this turn or this session.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "A parent agent granting itself or its delegate a standing permission is the escalation the system exists to stop.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D23",
    "title": "Answer values are stored and shown only to the giver and the holder",
    "sources": [
      {
        "href": "index.html#D23",
        "excerpt": "What a person or session submitted as an answer"
      }
    ],
    "statement": "What a person or session submitted as an answer to a question is stored so it can be delivered, and shown afterwards only to the one who gave it and to the holder. Other destinations see who answered.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "A question's answer can be a secret or a path; the other destinations do not need it.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D24",
    "title": "The parent of a delegate is fixed when it is created",
    "sources": [
      {
        "href": "index.html#D24",
        "excerpt": "Central reads a delegate's parent from the"
      }
    ],
    "statement": "Central reads a delegate's parent from the session's own record, where it never changes.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Passing on is the parent's right alone, so the parent cannot be something a message can claim.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D25",
    "title": "A third table for Router runs, and a small marker for an erased request",
    "sources": [
      {
        "href": "index.html#D25",
        "excerpt": "Central keeps a table of Router runs (run id,"
      }
    ],
    "statement": "Central keeps a table of Router runs (run id, organization, machine, enrollment, when registered, when retired) for as long as their enrollment lives, and erases an enrollment's runs when it ends. For a request erased at 60 days it keeps a marker (id, run, which ending) until that run is retired.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Two Router runs can register and replace each other before either raises anything, so the fence cannot live in the request table; and without the marker a replay after erasure would create the request again. You approved two tables on 19 November; this is a third.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D26",
    "title": "Notices are stored once per request, destination and phase",
    "sources": [
      {
        "href": "index.html#D26",
        "excerpt": "An approval notice has its own source: the"
      }
    ],
    "statement": "An approval notice has its own source: the request, the destination and whether it is the raise or the ending. Central's notice path is extended to carry it; it is not dressed up as a workspace change.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The existing notice source is a workspace change, and reusing it would need an invented change.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D30",
    "title": "Only the Router may answer what it manages (amended for Codex Remote Control by D35)",
    "sources": [
      {
        "href": "index.html#D30",
        "excerpt": "The guarantee that a request is answered once by"
      }
    ],
    "statement": "ACP has one peer by construction. For Codex, this ruling is amended by settled owner ruling D35: Remote Control is left alone, the Router starts the app server as its only local client, and if Remote Control answers a request, Codex resolves it and the Mac sends central a stop as withdrawn.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Reconciled with settled owner ruling D35 (2026-11-22) on Codex Remote Control and initiative/D41 (2026-11-24) on Codex's global app-server socket.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D31",
    "title": "The core first: what a central approval system needs",
    "sources": [
      {
        "href": "index.html#D31",
        "excerpt": "ok lets regroup and not waste time then.  focus on what we need to have a central based approval system",
        "verbatim": true
      }
    ],
    "statement": "The approval system is built from its core outwards: a request with one record, central deciding the one ending, a delegate's request answered by its parent or passed on to the owner, the owner answering through sign-in, the ending delivered to the Router and written to the provider once, a stopped wait reconciled, a restart cancelling, and nothing decided on the Mac while central is unreachable. The delivery report, the outage status, the queue at the bound, paced replay, the receipts memory, notices and the watch list, unproven calls, and erasure at 60 days are later components, each added in its turn; erasure lands before anything is deployed.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D31",
        "excerpt": "ok lets regroup and not waste time then.  focus on what we need to have a central based approval system",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D32",
    "title": "A delegate's request is answered by its parent, and raised up the parent chain when the parent cannot",
    "sources": [
      {
        "href": "index.html#D32",
        "excerpt": "a delegate's approval is answerd by parent.  the leaqd if lead cannto answer or has to raise, ot goes to owner/user",
        "verbatim": true
      }
    ],
    "statement": "A delegate's request goes to its parent session. Per settled owner ruling initiative/D15 (2026-11-23), when a session passes a request on, it goes to that session's own parent, and to the owner only when the passing session has no parent (approvals do not encode a one-level delegate depth limit). This is part of the core, so central knowing sessions and their parents is built alongside.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D32",
        "excerpt": "a delegate's approval is answerd by parent.  the leaqd if lead cannto answer or has to raise, ot goes to owner/user",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D33",
    "title": "One Mac runs one Router",
    "sources": [
      {
        "href": "index.html#D33",
        "excerpt": "two routers ricign on enrollment sounds realy off the field",
        "verbatim": true
      }
    ],
    "statement": "Two Router processes on one enrollment is not a case the system handles. A restart is the only case: the new run registers and the old one is retired.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D33",
        "excerpt": "two routers ricign on enrollment sounds realy off the field",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D35",
    "title": "Codex Remote Control and the approval system",
    "sources": [
      {
        "href": "../2026-11-mac-side/decision-remote-control-and-approvals.html#approvals/D35",
        "excerpt": "a Remote Control client can answer a Codex permission request itself"
      }
    ],
    "statement": "Remote Control is left alone: it stays as Codex ships it. The Router starts the Codex app server, is its only local client, and does nothing about Remote Control. The owner's words, to the Central Lead: 'i said leave remote control alone and just start app server and communicate with it so what's the issue?' Accepted consequence: a Codex permission request answered in Remote Control is resolved by Codex itself; the Mac writes nothing, sends central a stop for that request as withdrawn by the agent program, and central's fresh-factor rule does not bind an answer given there.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "../2026-11-mac-side/decision-remote-control-and-approvals.html#approvals/D35",
        "excerpt": "a Remote Control client can answer a Codex permission request itself"
      }
    }
  }),
  defineRuling({
    "id": "D36",
    "title": "Runtime approval_requests carry workspace_id, origin_kind, and machine_id provenance (refined by initiative/D112)",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#approvals-D36",
        "excerpt": "origin_kind"
      }
    ],
    "statement": "Refined by owner ruling initiative/D112 (2026-12-04): Runtime action approvals (approval_requests) carry workspace_id TEXT NOT NULL, origin_kind (machine_session | workspace_bot; renamed from switchboard_bot in mig 0027, reserving switchboard_bot for future org-level unscoped mode), and machine_id (required for machine_session and nullable for workspace_bot) for full workspace and machine provenance.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#approvals-D36",
        "excerpt": "origin_kind"
      }
    }
  }),
  defineRuling({
    "id": "D37",
    "title": "Runtime approval_requests stay separate from state-machine-core governance approvals",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#approvals-D37",
        "excerpt": "state-machine-core"
      }
    ],
    "statement": "Runtime action approvals (approval_requests) stay cleanly separate from governance approvals (workspace_collaborations and external_bot_workspace_grants), which use their own state-machine-core governance tables approved by Caller::Person.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#approvals-D37",
        "excerpt": "state-machine-core"
      }
    }
  }),
  defineRuling({
    "id": "D38",
    "title": "RecordOwnerDecision one-tap approval commits decisionOwner work-log entries atomically",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#approvals-D38",
        "excerpt": "RecordOwnerDecision"
      }
    ],
    "statement": "Approvals support a RecordOwnerDecision one-tap action so an agent session can propose a decisionOwner work-log entry that Central commits atomically upon Caller::Person approval.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#approvals-D38",
        "excerpt": "RecordOwnerDecision"
      }
    }
  }),
  defineChoice({
    "id": "D39",
    "title": "Mount parent-session approval tools on /mcp/coordination reusing LocalSessionProofProvider",
    "question": "Where should parent-session approval MCP/CLI tools live and how should they authenticate to Central?",
    "options": [
      {
        "id": "coordination-mcp-and-cli",
        "title": "Mount on /mcp/coordination + un-retire CLI approval group using LocalSessionProofProvider"
      },
      {
        "id": "separate-approval-mcp",
        "title": "Create a fourth /mcp/approvals endpoint with its own session-proof lookup"
      }
    ],
    "recommended": {
      "option": "coordination-mcp-and-cli",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "agent-decided",
      "by": { "alias": "mac-lead", "role": "lead" },
      "weight": "design",
      "chosen": "coordination-mcp-and-cli",
      "decision": "Mount approval_list, approval_read, approval_decide, and approval_pass_on on /mcp/coordination behind switchboard-coordination-ports::approval_tools; preserve HTTP 401 middleware rejection for invalid/revoked bearers and fail closed with authenticationRequired on missing bearers on both listeners; use existing session-scoped McpSessionAuth (rotated on ACP session/new and session/load) for managed ACP sessions; scope agent-collaboration approval CLI explicitly to externally provisioned per-session shells supplying SWITCHBOARD_MCP_BEARER_TOKEN; and resolve the sealed Central secret only inside ApprovalCoordinator.",
      "rationale": "Preserves the three-endpoint MCP architecture, aligns honestly with shared-process ACP where per-session bearer rotation flows through McpSessionAuth rather than provider-process env, enables fail-closed CLI auth for per-session shells, and keeps the Central secret strictly inside the Router.",
      "decidedOn": "2026-12-05",
      "sourceKind": "author"
    }
  }),
  defineChoice({
    "id": "D40",
    "title": "Cap ApprovalNotice at physical MacCallTable admission with exact-run batched busy drain",
    "question": "How should the Mac demultiplex, bound, and deliver incoming MacCall::ApprovalNotice frames?",
    "options": [
      {
        "id": "isolated-lane-bounded-memory",
        "title": "Physical MacCallTable cap-8 admission + full shutdown drainage + authoritative CentralSessionId lookup + cap-64 batched busy queue with overflowed Page.next pull-all hint"
      },
      {
        "id": "new-mac-sqlite-notice-table",
        "title": "Persist ApprovalNotice rows in a new Mac SQLite table alongside Central's notice debt"
      }
    ],
    "recommended": {
      "option": "isolated-lane-bounded-memory",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "agent-decided",
      "by": { "alias": "mac-lead", "role": "lead" },
      "weight": "design",
      "chosen": "isolated-lane-bounded-memory",
      "decision": "Cap open MacCallKind::ApprovalNotice calls at 8 directly inside MacCallTable::admit_call (protecting 56 shared physical slots); explicitly refuse queued, in-flight, and new calls on shutdown; verify live connection and enrollment (WrongTarget on mismatch); resolve CentralSessionId authoritatively to exact (SessionRef, owner, generation); reply NotHere when unowned or cold; deliver idle id-only notices immediately or coalesce busy notices into cap 64 plus overflowed (follow Page.next until null) drained as one batched prompt on Idle (retaining on busy race, clearing best-effort on terminal/uncertain drain or owner change).",
      "rationale": "Placing the cap at physical MacCallTable admission truly protects the 64-open-call budget, full shutdown drainage prevents link drops, and batched Idle drain with explicit overflow pagination plus Central's durable recovery avoids a dual SQLite notice store.",
      "decidedOn": "2026-12-05",
      "sourceKind": "author"
    }
  }),
  defineChoice({
    "id": "D42",
    "title": "Build DEL-15 on current approval primitives vs. redesign shared approval primitives first",
    "question": "Should we build DEL-15 now on the current Central approval primitives (preserving D17 and the R14 gate) and decide any future leases (forDuration), append-only history, or Tool Portal presentation separately, or pause DEL-15 to redesign those shared approval primitives first?",
    "options": [
      {
        "id": "build-del15-on-current-primitives",
        "title": "Build DEL-15 now on current Central approval primitives (once design review and typed dependencies close); evaluate time-bounded leases, history, and Portal presentation as separate owner decisions"
      },
      {
        "id": "redesign-primitives-before-del15",
        "title": "Pause DEL-15 and redesign shared approval primitives first (superseding D17 to define time-bounded leases, append-only history, and Portal alignment before building)"
      }
    ],
    "recommended": {
      "option": "build-del15-on-current-primitives",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-12-05",
      "chosen": "build-del15-on-current-primitives",
      "decision": "Build DEL-15 now on current Central approval primitives (once design review and typed dependencies close); evaluate time-bounded leases, history, and Portal presentation as separate owner decisions",
      "source": {
        "href": "../../decisions-2026-12-05-owner-review.html#approvals%2FD42",
        "excerpt": "Build DEL-15 now on current Central approval primitives (once design review and typed dependencies close); evaluate time-bounded leases, history, and Portal presentation as separate owner decisions"
      }
    }
  }),
  defineRuling({
    "id": "D43",
    "title": "Two-track Approvals architecture: Track 1 (Human, Parent DEL-15, Parked Starts DEL-08) vs. Track 2 (Parent-first 1-layer Timed Leases) and move N5 auth-blip retry to link-calls/DEL-14",
    "sources": [
      {
        "href": "releases-and-milestones-review.html#D43-answer",
        "excerpt": "Child goes to Parent first: Child Delegates always route to their Parent session first — never bypassed directly by a Human lease. Timed lease attaches on Parent / Top Session (or Root): Covers asks hitting the Human gate from that Parent (or Workspace Root), with countdown held in the Router, auto-approve logic in Central, explicit Auto-approved by Lease logging, and zero child-tree inheritance. ready",
        "verbatim": true
      }
    ],
    "statement": "Split Approvals into Track 1 (simple routing rail: Release 1 Human browser/CLI unblocked independently of UnprovenCall/DEL-15 once smoke & checkoffs pass; Release 2 pure Parent Approvals DEL-15; Release 3 Parked Unproven Starts DEL-08) and Track 2 (dedicated post-M2 spec for Central-sourced Timed Approval Grant Leases with Mac Router expiry countdown, Central auto-approve logic, explicit Auto-approved by Lease audit source, and connected systems). Because Central enforces strictly 1-layer delegates (and subagents run inside harnesses), child delegate asks ALWAYS route to Parent first and Track 2 timed leases attach at Parent / Top Session or Root at the Human gate with zero child inheritance. Peel transient sign-in 429/5xx retry (formerly N5/R54/V16/D41) cleanly out of Approvals into link-calls/DEL-14.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-05",
      "source": {
        "href": "releases-and-milestones-review.html#D43-answer",
        "excerpt": "Child goes to Parent first: Child Delegates always route to their Parent session first — never bypassed directly by a Human lease. Timed lease attaches on Parent / Top Session (or Root): Covers asks hitting the Human gate from that Parent (or Workspace Root), with countdown held in the Router, auto-approve logic in Central, explicit Auto-approved by Lease logging, and zero child-tree inheritance. ready",
        "verbatim": true
      }
    }
  }),
  defineChoice({
    "id": "D44",
    "title": "What tool-call details cross the Mac -> Central wire on an approval card (reconciling R13/D19 vs PR #519)",
    "question": "Agent-authored D19 (22 Nov) and R13 forbid both call arguments and raw provider IDs on Central, whereas merged PR #519 (approval_presentation.rs & translate_permission.rs) sends both secret-redacted allowlisted fields (command, path, file, pattern, query, description, url) and raw provider tool_call_id. What should Central approval cards carry?",
    "options": [
      {
        "id": "redacted-preview-no-provider-id",
        "title": "Show bounded, secret-redacted command/path previews on approval cards, and keep raw provider IDs (tool_call_id) Mac-only (Recommended)"
      },
      {
        "id": "strict-d19-no-args-no-provider-id",
        "title": "Strict D19 literal — send no call arguments and no provider IDs to Central (tool title, kind, and non-argument note only)"
      },
      {
        "id": "keep-pr519-redacted-preview-and-tool-call-id",
        "title": "Keep PR #519 as-is — allow both secret-redacted previews AND raw provider tool_call_id on Central"
      }
    ],
    "recommended": {
      "option": "redacted-preview-no-provider-id",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "owner-open"
    }
  })
] as const;
