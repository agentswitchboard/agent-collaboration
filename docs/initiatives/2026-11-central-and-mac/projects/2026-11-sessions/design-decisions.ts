import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "Central mints a random secret for every Router session",
    "sources": [
      {
        "href": "requirements.html#U4",
        "excerpt": "i asked for tokens",
        "verbatim": true
      }
    ],
    "statement": "Every Router session has a random secret minted by central and held by its Router; every call a session makes goes through its Router. It is not a signed token that expires.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-16",
      "source": {
        "href": "requirements.html#U4",
        "excerpt": "i asked for tokens",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "A session's address is kept in real columns",
    "sources": [
      {
        "href": "requirements.html#L1",
        "excerpt": "real comlumns",
        "verbatim": true
      }
    ],
    "statement": "The address, machine id and session id, is held in real columns in central's store.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#L1",
        "excerpt": "real comlumns",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D3",
    "title": "A list shows the last month by default, and queries have good indexes",
    "sources": [
      {
        "href": "requirements.html#U10",
        "excerpt": "also default shodu be session in the last month.  not alls ession.",
        "verbatim": true
      }
    ],
    "statement": "A list of sessions shows the last month by default and all sessions only when asked. Queries over sessions have good indexes. What the month is counted from, and what number 'good' is held to, are the Lead's (D13, A16).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#U10",
        "excerpt": "also default shodu be session in the last month.  not alls ession.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D4",
    "title": "Session ids are not wiped",
    "sources": [
      {
        "href": "requirements.html#U12",
        "excerpt": "dont whipe sesison ids i thin kthey will be very light inthata table.",
        "verbatim": true
      }
    ],
    "statement": "Session ids are not wiped. That the whole record stays for good is the Lead's reading (A17).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#U12",
        "excerpt": "dont whipe sesison ids i thin kthey will be very light inthata table.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D5",
    "title": "A delegate is recorded with who it is and whose it is",
    "sources": [
      {
        "href": "requirements.html#U13",
        "excerpt": "i thin kwe hsoud also track in teh delegates talbe with fk who theya are",
        "verbatim": true
      }
    ],
    "statement": "A delegate is recorded in central with its own session and its parent.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#U13",
        "excerpt": "i thin kwe hsoud also track in teh delegates talbe with fk who theya are",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D6",
    "title": "Description and search come later",
    "sources": [
      {
        "href": "requirements.html#N1",
        "excerpt": "lets skip description and fts for alter migration and change?",
        "verbatim": true
      }
    ],
    "statement": "A session's description and full-text search are left for a later migration. That 'description' covers title, summary and folder is the Lead's reading (A18).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#N1",
        "excerpt": "lets skip description and fts for alter migration and change?",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D7",
    "title": "No foreign key is needed",
    "sources": [
      {
        "href": "requirements.html#L4",
        "excerpt": "no need for fk",
        "verbatim": true
      }
    ],
    "statement": "No foreign key is needed. Said in reply to a note that a foreign key cannot cross from a workspace's store to central's; that it is about that link only is the Lead's reading (A4).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#L4",
        "excerpt": "no need for fk",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D8",
    "title": "A call without a session's secret would be tied to an approval",
    "sources": [
      {
        "href": "requirements.html#U14",
        "excerpt": "i thin kthis woudl be treid to a central rotuer aprpoval we can do that",
        "verbatim": true
      }
    ],
    "statement": "A call that reaches a Router without a session's secret would be tied to a central Router approval. Said as a direction; what it means for each kind of caller is the Lead's reading (A3) and one question is open (Q4).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "requirements.html#U14",
        "excerpt": "i thin kthis woudl be treid to a central rotuer aprpoval we can do that",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D9",
    "title": "No new session while central cannot be reached",
    "sources": [
      {
        "href": "requirements.html#U8",
        "excerpt": "no central, no new session"
      }
    ],
    "statement": "No new Router session starts while central cannot be reached.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-16",
      "source": {
        "href": "requirements.html#U8",
        "excerpt": "no central, no new session"
      }
    }
  }),
  defineRuling({
    "id": "D19",
    "title": "Central records the session tree",
    "sources": [
      {
        "href": "requirements.html#U15",
        "excerpt": "Central still records the tree (creator, approver, kind, start envelope, machine, cascade)"
      }
    ],
    "statement": "Central records a session's creator, approver, kind, how it was started, its machine and what ends with it. This is the decision record's account of the owner's correction of 16 November, not his typed words.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-16",
      "source": {
        "href": "requirements.html#U15",
        "excerpt": "Central still records the tree (creator, approver, kind, start envelope, machine, cascade)"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D10",
    "title": "Central checks the secret on every request made in a session's name (refined by initiative/D111 & D113)",
    "sources": [
      {
        "href": "specification.html#D10",
        "excerpt": "D10"
      }
    ],
    "statement": "Refined by initiative/D111 and D113: Every session request carries Hop 1 per-session MCP proof on the Mac and Hop 2 Central secret verification; Central admits it only when the session reads Active, the link matches the session's mutable current host attachment (current_machine_id, current_enrollment_id, attachment_generation), and secret_hash matches. Prior host attachments are fenced immediately on AuthorizeSessionReattachmentRpc + ReattachSessionRpc without killing portable central_session_id.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "A Router fault that loses or mixes up the calling session is refused instead of recorded under the wrong session, and a stolen machine token alone cannot act as a session. It costs one hash on a record central already reads. Refined by initiative/D111 to bind against mutable current host attachment + attachment_generation rather than launch-only enrollment.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D11",
    "title": "The actor_ table prefix",
    "sources": [
      {
        "href": "program-design.html#D11",
        "excerpt": "D11"
      }
    ],
    "statement": "The tables share the prefix actor_.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner asked on 20 November whether the prefix should be renamed. The key of a session's row is not part of this decision; it is the owner's, as Q7.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D12",
    "title": "A dead secret is refused at once; a restart is not an end",
    "sources": [
      {
        "href": "specification.html#D12",
        "excerpt": "D12"
      }
    ],
    "statement": "Central refuses a session's secret from the moment the session is settled, whether or not its Mac has heard. Closing, unloading, disconnecting or restarting does not end a session.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "A secret should not outlive what it stands for, and a session should survive its Router restarting.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D13",
    "title": "The last month is 30 days from when a session was bound",
    "sources": [
      {
        "href": "specification.html#D13",
        "excerpt": "D13"
      }
    ],
    "statement": "The default list holds sessions bound in the last 30 days, newest first. Any caller admitted for the organization may list.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Bound time never changes, so the list's order cannot move between pages and nothing is written on a request. Counting from last use was tried first and withdrawn after the second review. Its cost: a session worked in for more than a month is under all.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D14",
    "title": "Asking again for a create that is still reserved returns the same session with a fresh secret",
    "sources": [
      {
        "href": "program-design.html#D14",
        "excerpt": "D14"
      }
    ],
    "statement": "While Reserved, the same create with a higher attempt number replaces the secret's check value in the same row and returns the new secret; an attempt already seen changes nothing; the time does not move.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Central keeps only a check value and cannot send a secret twice. Replacing it in place keeps one record and one id. The attempt number came from the model: without it a delayed older create replaced the secret again.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D15",
    "title": "A session's state is worked out on every read, and stored before a final answer is given (refined by D57 & initiative/D111)",
    "sources": [
      {
        "href": "program-design.html#D15",
        "excerpt": "D15"
      }
    ],
    "statement": "Refined by sessions/D57 (no reservations) and initiative/D111 (portable sessions): explicit permanent end or owner revocation settles a session to Ended and is stored before any final answer is given. Ending or replacing an enrollment fences the previous host attachment immediately without settling portable central_session_id, preserving wakes, schedules, and roles for Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Storing a final settlement before replying removes reliance on monotonic clocks across restarts. Refined by D57 (reservations removed) and initiative/D111 (enrollment end fences the old host attachment instead of killing portable central_session_id).",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D16",
    "title": "A reservation that is revoked reads Abandoned, not Ended",
    "sources": [
      {
        "href": "specification.html#D16",
        "excerpt": "D16"
      }
    ],
    "statement": "Revoking or giving up a Reserved session makes it Abandoned with its cause; only a session that had an address becomes Ended.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Ended then always means there was a session someone could have written to.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D17",
    "title": "A role is not removed because its holder's session ended",
    "sources": [
      {
        "href": "specification.html#D17",
        "excerpt": "D17"
      }
    ],
    "statement": "An ended session keeps the roles it held; whoever tries to reach that holder is told the session has ended.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Main has no ended sessions, so there is no behaviour to keep; clearing or handing on a role would be new product behaviour.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D18",
    "title": "The switch is its own deliverable and waits for the Mac's half",
    "sources": [
      {
        "href": "program-design.html#D18",
        "excerpt": "D18"
      }
    ],
    "statement": "Central's half adds storage, lifecycle and link requests beside main's actor table and switches nothing. The switch of admission is a third deliverable gated on the Mac's half and on the first proof.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Otherwise admission is switched before a Mac can register a session, or the switch is stranded.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  defineChoice({
    "id": "Q2",
    "title": "May a person be a delegate's parent",
    "sources": [
      {
        "href": "decisions-m2-sessions.html#Q2-context",
        "excerpt": "Q2"
      }
    ],
    "question": "May a person, not only a session, be a delegate's parent? Nothing waits on it; until answered only a session can be.",
    "options": [
      {
        "id": "person-parent",
        "title": "A person may be a delegate's parent"
      },
      {
        "id": "session-only",
        "title": "Only a session, as today"
      }
    ],
    "recommended": "none",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "chosen": "session-only",
      "decision": "Only a session, as today",
      "source": {
        "href": "decisions-m2-sessions.html#Q2",
        "excerpt": "Only a session, as today"
      }
    }
  }),
  defineRuling({
    "id": "Q3",
    "title": "Nothing works without central",
    "sources": [
      {
        "href": "index.html#Q3",
        "excerpt": "Q3"
      }
    ],
    "statement": "Nothing works without central, in both parts: a Router that has never enrolled starts no session, and while central cannot be reached a Router serves no session request. The Mac's interface has one mode. The owner's words of 21 November, then his Yes to this reading put back to him.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#Q3",
        "excerpt": "Q3"
      }
    }
  }),
  defineRuling({
    "id": "Q4",
    "title": "On the owner's own Mac, what may a call do that shows no proof of who it is",
    "sources": [
      {
        "href": "index.html#Q4",
        "excerpt": "Q4"
      }
    ],
    "statement": "B: on the owner's own Mac a call that shows no proof does nothing on its own; it goes through the approval system, where the owner approves it in the client. Turning on full access needs the owner's sign-in. Selected by the owner in his review of 22 November, relayed by the Mac Lead.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#Q4",
        "excerpt": "Q4"
      }
    }
  }),
  defineRuling({
    "id": "Q5",
    "title": "Which crate owns the record of who acted",
    "sources": [
      {
        "href": "index.html#Q5",
        "excerpt": "Q5"
      }
    ],
    "statement": "B: the record of who acted gets a crate of its own, fleet-actor-identity, with no circular dependency. Selected by the owner in his review of 22 November, relayed by the Mac Lead.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#Q5",
        "excerpt": "Q5"
      }
    }
  }),
  defineRuling({
    "id": "Q6",
    "title": "Nothing is carried across the change-over",
    "sources": [
      {
        "href": "index.html#Q6",
        "excerpt": "Q6"
      }
    ],
    "statement": "Nothing is carried across the change-over. The new system starts on empty state, both Macs are backed up first, and no new code reads the old Router's state; a conversation opened afterwards is a new session. The owner's words of 22 November on the cutover; the last clause is the Lead's reading.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#Q6",
        "excerpt": "Q6"
      }
    }
  }),
  defineRuling({
    "id": "Q7",
    "title": "Whether a session's row is keyed by its actor's id",
    "sources": [
      {
        "href": "index.html#Q7",
        "excerpt": "Q7"
      }
    ],
    "statement": "A: a session's row is keyed by its actor's id; a session has one id in central. Selected by the owner in his review of 22 November, relayed by the Mac Lead.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#Q7",
        "excerpt": "Q7"
      }
    }
  }),
  defineChoice({
    "id": "D20",
    "title": "The Router supplies a session's identity on a tool call",
    "sources": [
      {
        "href": "../../history/big-rocks.html#R1",
        "excerpt": "A · The Router supplies it, from the connection it set up"
      },
      {
        "href": "../../history/big-rocks.html#rock-1",
        "excerpt": "a state machine that needs persistence and a lifecycle, with central",
        "verbatim": true
      }
    ],
    "question": "Who supplies the session's identity on a tool call?",
    "options": [
      {
        "id": "router-supplies",
        "title": "The Router supplies it, from the connection it set up"
      },
      {
        "id": "agent-reports",
        "title": "The agent is told its id and reports it"
      }
    ],
    "recommended": {
      "option": "router-supplies",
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
        "href": "../../history/big-rocks.html#rock-1",
        "excerpt": "You chose A on 24 November",
        "verbatim": true
      },
      "chosen": "router-supplies",
      "decision": "The Router supplies a session's identity on a tool call, from the connection it set up; the agent types no caller. The rule's wording follows the design of a session's life with central."
    }
  }),
  defineRuling({
    "id": "D21",
    "title": "A session is made first, then registered with central",
    "sources": [
      {
        "href": "../../history/session-life.html",
        "excerpt": "I think it's less complex if we do session and have to register it after with central. Else it's unauthenticated.",
        "verbatim": true
      },
      {
        "href": "../../work-logs/2026-11-24/readings/codex-session-step-zero.md",
        "excerpt": "thats why i said start session and send first messag. Then bind?"
      }
    ],
    "statement": "A session is made first and registered with central after; until it is registered it is unauthenticated and can do nothing through the Router.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/session-life.html",
        "excerpt": "I think it's less complex if we do session and have to register it after with central. Else it's unauthenticated.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D22",
    "title": "Every harness is in scope: Claude Code, Codex and ACP",
    "sources": [
      {
        "href": "index.html#D22-source",
        "excerpt": "Why would we not want Claude code and codex and acp ready and done",
        "verbatim": true
      }
    ],
    "statement": "The session lifecycle is built for every harness the Router runs: Claude Code, Codex and the ACP harnesses.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "index.html#D22-source",
        "excerpt": "Why would we not want Claude code and codex and acp ready and done",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D23",
    "title": "Central registers a session in one call; create and bind are deleted",
    "sources": [
      {
        "href": "../../history/one-way-doors.html",
        "excerpt": "Two calls are a leftover",
        "verbatim": true
      }
    ],
    "statement": "Central registers a session in one call, keyed by the session's address and sent once by the Mac; central's create and bind calls and the reservation are deleted (the whole rule is R2).",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "With the session made first, the harness's session id is known at the first call, so the second call is a leftover of the reserve-first order; the owner called sending create and bind back to back slop.",
      "decidedOn": "2026-11-24",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D24",
    "title": "Superseded by initiative/D110: Encrypted session secrets live exclusively in credentials.sqlite (zero secrets on provider_session_records)",
    "sources": [
      {
        "href": "index.html#D24-source",
        "excerpt": "Yes, and encrypted is good.",
        "verbatim": true
      }
    ],
    "statement": "Superseded on storage home by owner ruling initiative/D110 (2026-12-04): encrypted per-session secrets live exclusively in dedicated chmod 0600 credentials.sqlite (session_credentials keyed by central_session_id for all harnesses, alongside machine_identity), with ZERO secrets on provider-operations.sqlite or machine_local.sqlite. Historical text: Central's session id and secret for a session are kept in two new columns on that session's existing row in provider_session_records, the secret encrypted with the key the Router already keeps.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "index.html#D24-source",
        "excerpt": "Yes, and encrypted is good.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D25",
    "title": "A session registers with central once",
    "sources": [
      {
        "href": "index.html#D25-source",
        "excerpt": "Yes, only once, and then reload the central token.",
        "verbatim": true
      }
    ],
    "statement": "A session registers with central once; loading it again reloads the central token it already has and does not register again.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "index.html#D25-source",
        "excerpt": "Yes, only once, and then reload the central token.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D28",
    "title": "What names a session, on the Mac and in central (refined by initiative/D111)",
    "sources": [
      {
        "href": "../2026-11-mac-side/decision-session-name.html#sessions/D28",
        "excerpt": "I'm fine with not migrating history"
      }
    ],
    "statement": "Refined by initiative/D111 (2026-12-04): portable Central session identity is central_session_id (UUIDv7), separated from mutable current host attachment (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation) so sessions survive VM swaps and Mac re-enrollments via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc. The clean cut-over remains: an installed Mac starts fresh with no migration of legacy records. Historical text: A session is named everywhere by machine id and session id. The interface takes the pair and refuses the three-part form, changed once.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "../2026-11-mac-side/decision-session-name.html#sessions/D28",
        "excerpt": "I'm fine with not migrating history"
      }
    }
  }),
  defineChoice({
    "id": "D46",
    "title": "A session start on the Mac is a durable state machine with one saved record",
    "sources": [
      {
        "href": "../../history/session-life.html",
        "excerpt": "simple durability for our state machine",
        "verbatim": true
      },
      {
        "href": "../../history/session-life.html#considered",
        "excerpt": "A durable-execution library"
      }
    ],
    "question": "How does the Mac keep a session start durable across a crash or restart?",
    "options": [
      {
        "id": "durable-record",
        "title": "Our own durable state machine: one saved record per start, keyed by the start's own id"
      },
      {
        "id": "duroxide",
        "title": "A durable-execution library (Microsoft's duroxide)"
      }
    ],
    "recommended": {
      "option": "durable-record",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/session-life.html",
        "excerpt": "let's use this paradigm, same durable state machine system we discussed",
        "verbatim": true
      },
      "chosen": "durable-record",
      "decision": "A session start on the Mac is a durable state machine: the Mac keeps one saved record per session start, keyed by the start's own id; no workflow engine."
    }
  }),
  defineChoice({
    "id": "D53",
    "title": "Who owns a session's start and its saved record",
    "sources": [
      {
        "href": "index.html#DEL-17",
        "excerpt": "DEL-17"
      }
    ],
    "question": "Who owns a session's start and its saved record? The owner opened this on 24 November at 21:11 Eastern (\"We have serious breaks in our mental models\"); until answered, pieces B, C and Codex of the session start are held.",
    "options": [
      {
        "id": "harness-controller",
        "title": "The session's harness controller: one per session, the only writer of its records, each harness's mechanics behind the provider interface (D11, D17, D26, D33)"
      },
      {
        "id": "start-machine-beside-controller",
        "title": "A separate start machine, record and effect code beside the controller, as built on 24 November"
      }
    ],
    "recommended": "none",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "chosen": "harness-controller",
      "decision": "The session's harness controller: one per session, the only writer of its records, each harness's mechanics behind the provider interface (D11, D17, D26, D33)",
      "source": {
        "href": "decisions-m2-sessions.html#D53-answer",
        "excerpt": "did i nto decide this?",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D56",
    "title": "Superseded by initiative/D110: No start-record table, and encrypted secrets live exclusively in credentials.sqlite",
    "sources": [
      {
        "href": "../../history/recut-2026-11-25.html#C3",
        "excerpt": "two columns on the session's row"
      }
    ],
    "supersedes": "mac-side/D39",
    "statement": "Superseded on secret storage by owner ruling initiative/D110 (2026-12-04): while there is still no session_start_records table, encrypted Central secrets live exclusively in dedicated chmod 0600 credentials.sqlite (session_credentials keyed by central_session_id, alongside machine_identity) with ZERO secrets in provider-operations.sqlite or machine_local.sqlite. Historical text: The Mac keeps no new start-record table; central's session id and secret live in two new columns on the session's existing row in provider_session_records (sessions D24), the secret encrypted.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "../../history/recut-2026-11-25.html#C3",
        "excerpt": "two columns on the session's row"
      }
    }
  }),
  defineRuling({
    "id": "D57",
    "title": "A session starts by launching the agent; one call then registers and binds it with Central (refined by initiative/D110 & D111)",
    "sources": [
      {
        "href": "index.html#D57-source",
        "excerpt": "yes this is the order, its simpler",
        "verbatim": true,
        "shown": "Yes, this is the order; it’s simpler."
      },
      {
        "href": "index.html#D57-source",
        "excerpt": "i said create sionss, register and bind with central know istn that how we ahv ession id?",
        "verbatim": true,
        "shown": "I said create sessions, register and bind with Central; isn’t that how we have the session id?"
      },
      {
        "href": "index.html#D57-source",
        "excerpt": "a lot of harnes ar eweird you avhe to send the firs tmssage.  this is why i aske dyout o do it this way",
        "verbatim": true,
        "shown": "A lot of harnesses are weird: you have to send the first message. This is why I asked you to do it this way."
      }
    ],
    "statement": "The Router launches the agent and learns its session id, then makes one call to Central that registers the session and binds its initial host attachment; Central answers with portable central_session_id and the session's secret (which the Router stores strictly in chmod 0600 credentials.sqlite per initiative/D110), or refuses. Some agents give their session id only after their first message, so that message may be sent, and the agent may be working, before the register call: the Router never holds an agent back to wait for Central. There is no reservation before the launch. When Central refuses, the agent's conversation is thrown away. A conversation Central has not registered is not a session and has no authority. Refined by initiative/D111 (2026-12-04): central_session_id is separated from mutable current host attachment (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation), so moving a session across VM swaps or Mac re-enrollments uses Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc rather than re-registering. This restates D21 of 24 November and adds: no operation id or attempt number, and the throw-away on refusal.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D57-source",
        "excerpt": "yes this is the order, its simpler",
        "verbatim": true,
        "shown": "Yes, this is the order; it’s simpler."
      }
    }
  }),
  defineRuling({
    "id": "D76",
    "title": "The Mac keeps no copy of who created a session or who approves for it; Central has delegates and parents",
    "sources": [
      {
        "href": "index.html#D76-source",
        "excerpt": "Need everything for delegates and parents in central.",
        "verbatim": true
      },
      {
        "href": "index.html#D76-source",
        "excerpt": "So I don't think we need that; that was cruft.",
        "verbatim": true
      }
    ],
    "statement": "The Mac's session row does not store who created the session or who approves for it. Central records a session's creator and, for a delegate, its parent, and Central is the one place that fact is kept.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "index.html#D76-source",
        "excerpt": "So I don't think we need that; that was cruft.",
        "verbatim": true
      }
    }
  }),
  defineChoice({
    "id": "D77",
    "title": "After a crash, what happens to a session that was launched and not yet registered?",
    "sources": [
      {
        "href": "session-persistence-step-2.html#launched-at-restart",
        "excerpt": "launched and not yet registered"
      }
    ],
    "question": "The Router stops in the short time between an agent giving its session id and central answering the register call. When the Router starts again, is that conversation thrown away, or registered again?",
    "options": [
      {
        "id": "throw-away",
        "title": "Thrown away: the row stays until central has answered an end for that address, then the conversation is closed at the agent and the row is marked ended. You start the session again"
      },
      {
        "id": "register-again",
        "title": "Registered again: central must be able to give the same secret a second time, and the row keeps who asked, the parent and the kind until central answers"
      }
    ],
    "recommended": {
      "option": "throw-away",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "chosen": "register-again",
      "decision": "Registered again: central must be able to give the same secret a second time, and the row keeps who asked, the parent and the kind until central answers",
      "source": {
        "href": "session-persistence-step-2.html#D77-answer",
        "excerpt": "ok is the statemahcine clear soemthing is lkost in traslation.\n\nwe createion sesion id (whatever harness) -> register sesion id with central (rotuer authorsiaiotn allwos this) we get bidnign?",
        "verbatim": true
      }
    }
  }),
  defineChoice({
    "id": "D78",
    "title": "What does closing a session save?",
    "sources": [
      {
        "href": "session-persistence-step-2.html#closed",
        "excerpt": "What closing saves"
      }
    ],
    "question": "The code and the records do not agree on what a closed session is. When a session is closed through the Router, is it at rest and can be loaded again, or is it over?",
    "options": [
      {
        "id": "at-rest",
        "title": "At rest: closed stops the agent's session and it can be loaded again; it stays registered at central. Ending a session for good is a separate act, added when it is needed"
      },
      {
        "id": "over",
        "title": "Over: the close is saved on the row, central is told the session has ended, its history can still be read, and nothing else is served for it"
      }
    ],
    "recommended": {
      "option": "at-rest",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "chosen": "at-rest",
      "decision": "At rest: closed stops the agent's session and it can be loaded again; it stays registered at central. Ending a session for good is a separate act, added when it is needed",
      "source": {
        "href": "session-persistence-step-2.html#D78-answer",
        "excerpt": "only form the rotuer yes?  later ides go form teh router.  \n\nfrom teh harness we cant do anything today if people decide to acces via harness direcltyf",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D79",
    "title": "Drop fake idempotency and provider_operations; design Mac session tables from first principles",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D79",
        "excerpt": "Drop fake idempotency and the provider_operations logbook"
      }
    ],
    "statement": "The Mac drops fake idempotency and the provider_operations logbook, and its session tables are designed from first principles.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-27",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D79",
        "excerpt": "Drop fake idempotency and the provider_operations logbook"
      }
    }
  }),
  defineChoice({
    "id": "D80",
    "title": "Delegate schema: common delegate_relations selected; open follow-up on dedicated delegate table plus 1-to-many mapping",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D80",
        "excerpt": "Review 8 (choose-d8)"
      }
    ],
    "question": "In Review 8 (choose-d8, 2026-11-19), the owner selected a common delegate_relations table for every harness and asked whether extra delegate metadata warrants a dedicated delegates table plus a 1-to-many mapping table (noting later Central-only session/delegate rulings D5 and D76 supersede Mac-side placement). Which Central delegate schema should we build?",
    "options": [
      {
        "id": "dedicated-plus-mapping",
        "title": "Use a dedicated delegates table plus a 1-to-many mapping table if extra delegate metadata is needed"
      },
      {
        "id": "delegate-relations-only",
        "title": "Keep the selected single common delegate_relations table in Central"
      }
    ],
    "recommended": "none",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-28",
      "chosen": "delegate-relations-only",
      "decision": "Keep the selected single common delegate_relations table in Central",
      "source": {
        "href": "decisions-m2-sessions.html#D80-answer",
        "excerpt": "dlegates will never have mlkit parents.  i dont know about metadta what metdat acan we want /f",
        "verbatim": true
      }
    }
  }),
  defineChoice({
    "id": "D81",
    "title": "Working folders and scratch folders cardinality per session",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D81",
        "excerpt": "one or more working folders and scratch folders"
      }
    ],
    "question": "Should each session support one or more working folders and scratch folders, and how should that cardinality be stored?",
    "options": [
      {
        "id": "one-or-more",
        "title": "Allow one or more working folders and scratch folders per session"
      },
      {
        "id": "single-each",
        "title": "Keep a single working folder and a single scratch folder per session"
      }
    ],
    "recommended": "none",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "chosen": "one-or-more",
      "decision": "Allow one or more working folders and scratch folders per session",
      "source": {
        "href": "decisions-m2-sessions.html#D81",
        "excerpt": "Allow one or more working folders and scratch folders per session"
      }
    }
  }),
  defineRuling({
    "id": "D82",
    "title": "Non-strict global Claude loading (removing production Router) and stated per-session credential limit with mandatory hole research",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D82",
        "excerpt": "Review 20 D2 and D3"
      }
    ],
    "statement": "Review 20 D2 selects non-strict loading while removing the production Router from global Claude settings (keeping Router-started session admission distinct); Review 20 D3 accepts the stated per-session credential limit for now while mandating research into its security holes (t3-code and Orca patterns).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D82",
        "excerpt": "Review 20 D2 and D3"
      }
    }
  }),
  defineRuling({
    "id": "D83",
    "title": "One unified actor_identities table; forward migration 0016 retires access_actor_identities and renames actor_sessions to actor_machine_sessions",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D83",
        "excerpt": "forward migration 0016"
      }
    ],
    "statement": "Central keeps one unified actor_identities table: forward migration 0016 retires duplicate legacy access_actor_identities (0001) without editing migration 0011 in place, and renames actor_sessions to actor_machine_sessions with workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D83",
        "excerpt": "forward migration 0016"
      }
    }
  }),
  defineRuling({
    "id": "D84",
    "title": "Superseded by initiative/D98 A (30 Nov): Central requires explicit workspace_id on register and stores no default_workspace_id",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D84",
        "excerpt": "login_machine_allowances"
      }
    ],
    "statement": "Superseded in part by initiative/D98 Option A (2026-11-30): machines keep 1+ workspace allowances (login_machine_allowances) and Central always requires an explicit workspace_id on session registration with typed refusals (WorkspaceRequired, WorkspaceNotAllowed, WorkspaceCollaborationRequired), while Central stores NO default_workspace_id and surfaces no default on Welcome (honoring initiative/D79). Any client-side convenience preference stays purely local to clients/UI.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-30",
      "source": {
        "href": "../../decisions-2026-11-30-m2-unblock.html#initiative%2FD98-answer",
        "excerpt": "Option A (drop actor_ended_session_addresses, honor D79 with no default_workspace_id in Central or Welcome)"
      }
    }
  }),
  defineRuling({
    "id": "D85",
    "title": "Withdrawing a machine's allowance for Workspace W stops Central access and communication in W while the session works locally",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D85",
        "excerpt": "keeps functioning locally"
      }
    ],
    "statement": "If a machine's allowance for Workspace W is withdrawn while a session bound to W is active, the session keeps functioning locally, but Central immediately refuses all workspace access and all communication with anything in W and blocks spawning new delegates into W.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D85",
        "excerpt": "keeps functioning locally"
      }
    }
  }),
  defineRuling({
    "id": "D86",
    "title": "Delegates inherit parent workspace_id by default; cross-workspace override to W2 requires machine allowance and bilateral collaboration",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D86",
        "excerpt": "actor_delegates"
      }
    ],
    "statement": "Harness subagents always inherit their parent's workspace_id. Router-managed delegates (actor_delegates) inherit parent.workspace_id by default, and allow a parent override to W2 only if the target machine holds an active allowance for W2 and parent.workspace_id <-> W2 has an active bilateral workspace_collaborations approval.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#sessions-D86",
        "excerpt": "actor_delegates"
      }
    }
  }),
  defineChoice({
    "id": "D87",
    "title": "Who owns a Mac when moving sessions between Macs (deferred until much later with DEL-21)",
    "question": "When moving a running session from one Mac to another (without an admin hand-off), Switchboard checks that the same person owns both Macs. Right now, when someone connects a Mac, Switchboard records who clicked 'Approve' — it does not yet have a separate 'who owns this Mac' field. Should Switchboard treat whoever approved a Mac as its owner right now, or add a dedicated 'Who owns this Mac?' field during device enrollment first?",
    "options": [
      {
        "id": "approved-by-as-owner-with-dedicated-column",
        "title": "Treat whoever approved a personal Mac as its owner for now (Recommended — works for existing Macs right away and still saves each session's owner cleanly so an admin-assigned Mac owner field can be added later without changing old sessions)"
      },
      {
        "id": "explicit-device-owner-assignment-first",
        "title": "Add an explicit 'Who owns this Mac?' step during Mac sign-in and approval first before allowing same-user live session moves"
      },
      {
        "id": "defer-del21-until-much-later",
        "title": "Defer moving sessions (DEL-21) until much later — do not build session moves or decide Mac ownership rules now"
      }
    ],
    "recommended": {
      "option": "approved-by-as-owner-with-dedicated-column",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-05",
      "chosen": "defer-del21-until-much-later",
      "decision": "Defer moving sessions (sessions/DEL-21) until much later per owner instruction on 2026-12-05; re-open Mac-owner mapping only when portable session moves return to active scope.",
      "source": {
        "href": "../../decisions-2026-12-05-owner-review.html#D87-answer",
        "excerpt": "hmm i dotn thin kwe shokdukl be wokring on moving session at all till mcuhn later",
        "verbatim": true
      }
    }
  }),
  defineChoice({
    "id": "D88",
    "title": "Separate actor_session_live_move_authorizations table with F9 confirmation, floor revisions, and unified ReattachSessionRpc claim",
    "question": "How should Central store Option B live-move authorizations, preserve F9 secret confirmation and continuous standing, and let Mac B claim them without weakening Option A?",
    "options": [
      {
        "id": "dedicated-live-move-table-unified-reattach-rpc",
        "title": "Create dedicated actor_session_live_move_authorizations (storing org/owner floor revisions and normalized TTL, confirming F9 in the issue transaction) and reuse ReattachSessionRpc returning authoritative workspace_id and agent_program"
      },
      {
        "id": "nullable-columns-on-0027-or-separate-claim-rpc",
        "title": "Make Option A person-floor columns nullable in actor_session_reattachment_authorizations or add a second Mac B claim RPC"
      }
    ],
    "recommended": {
      "option": "dedicated-live-move-table-unified-reattach-rpc",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "agent-decided",
      "by": { "alias": "mac-lead", "role": "lead" },
      "weight": "design",
      "chosen": "dedicated-live-move-table-unified-reattach-rpc",
      "decision": "Create a dedicated actor_session_live_move_authorizations table (UUIDv7 PK, UNIQUE operation_id, org/owner floor revisions AND source/target allowance change_request_id witnesses from login_machine_allowances, bounded 1..=600s normalized TTL, zero stored secrets, Rust-validated state) and actor_session_attachment_history (exact former-attachment witness), bind expected_central_session_id transactionally in ReattachSessionRpc before consuming any authorization, verify live secret proof first and stage F9 Unconfirmed->Confirmed so it commits ONLY on admitted issue, and separate read-only VerifyAttachmentCurrentRpc (pre-activation check) from post-activation SignalSessionReadyRpc (idempotent same-connection mail/wake/notice redelivery) and history-scoped VerifyAttachmentRetiredRpc.",
      "rationale": "Preserves mig 0027’s strict NOT NULL person-floor invariants for Option A, prevents CrashRecovery races on unconfirmed generation-1 secrets, guarantees continuous standing across issue->claim, and gives Mac B authoritative metadata on one claim RPC.",
      "decidedOn": "2026-12-05",
      "sourceKind": "author"
    }
  }),
  defineChoice({
    "id": "D89",
    "title": "Mac B generation-scoped adoption (preserving v1 sealer AAD) and Mac A generation-pinned compare-and-delete retirement",
    "question": "How should Mac B adopt a moved session cleanly across crashes and how should Mac A retire its old local attachment without harming a later A -> B -> A return?",
    "options": [
      {
        "id": "generation-scoped-adopt-and-pinned-retire",
        "title": "Pre-flight reservation in both stores on Mac B, v1 SessionSecretContext + generation-scoped provider_session_records upsert + active Hop 1 custody + restart reconciliation, and generation-pinned compare-and-delete/revoke_lease retirement on Mac A (strictly forbidding EndFleetSessionRpc)"
      },
      {
        "id": "unconditional-delete-or-end-fleet-session",
        "title": "Delete by central_session_id / revoke_session broadly or call EndFleetSessionRpc on Mac A retirement"
      }
    ],
    "recommended": {
      "option": "generation-scoped-adopt-and-pinned-retire",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "agent-decided",
      "by": { "alias": "mac-lead", "role": "lead" },
      "weight": "design",
      "chosen": "generation-scoped-adopt-and-pinned-retire",
      "decision": "Serialize Mac B pre-flight (under Host registration mutex) with expected_central_session_id so same-session return succeeds over MovedAway, old-enrollment EnrollmentEnded (supporting D111 same-Mac Option A re-enrollment recovery without querying VerifyAttachmentRetiredRpc under the new enrollment), or Central-Superseded same-enrollment lower-gen rows while foreign occupants fail AddressOccupiedByForeignSession; preserve SessionSecretContext v1 AAD; upgrade provider_session_records with attachment_generation (pre-upgrade Registered -> 1) and Adopting/Adopted/MovedAway phases; verify read-only VerifyAttachmentCurrentRpc BEFORE flipping Adopting -> Adopted and activating Hop 1 custody, then emit post-activation SignalSessionReadyRpc (if SignalSessionReadyRpc returns WrongAttachment/SessionEnded, withhold AdoptedSession and immediately execute generation-pinned local rollback of credential, provider row, and exact Hop 1 lease, returning SupersededBeforeReady) while preserving settled s4b_run_machine RetryDue/Missed policy; and on Mac A require affirmative Superseded/Ended from exact-history-scoped VerifyAttachmentRetiredRpc before delete_session_credential_if_generation, generation-guarded MovedAway, and SessionMcpTokenRegistry::revoke_lease (strictly forbidding EndFleetSessionRpc).",
      "rationale": "Unconditional deletion by central_session_id or broad revoke_session would wipe a generation-3 return after A -> B -> A; preserving v1 AAD keeps existing credentials readable; EndFleetSessionRpc carries no secret and is fenced by current attachment/generation on Central.",
      "decidedOn": "2026-12-05",
      "sourceKind": "author"
    }
  })
] as const;
