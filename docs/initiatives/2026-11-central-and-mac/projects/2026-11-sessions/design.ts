import { defineDesign, defineNeed, defineRule, defineCheck, defineRealization } from './design-sdk.generated.ts';
import portableSessionMove from './records/portable-session-move.ts';

export default defineDesign({
  "pages": [
    { "id": "overview", "title": "Sessions in central", "href": "overview.html", "icon": "key" },
    { "id": "del21-requirements", "title": "DEL-21 Portable Move · Requirements", "href": "portable-session-move-requirements.html", "icon": "users" },
    { "id": "del21-spec", "title": "DEL-21 Portable Move · Specification", "href": "portable-session-move-spec.html", "icon": "book-open" },
    { "id": "del21-program", "title": "DEL-21 Portable Move · Program design", "href": "portable-session-move-program.html", "icon": "stack" },
    { "id": "del21-verification", "title": "DEL-21 Portable Move · Verification", "href": "portable-session-move-verification.html", "icon": "test-tube" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "home", "title": "Sessions: decisions and records", "href": "index.html", "icon": "file" },
    { "id": "requirements", "title": "Requirements", "href": "requirements.html", "icon": "users" },
    { "id": "specification", "title": "Specification", "href": "specification.html", "icon": "book-open" },
    { "id": "program-design", "title": "Program design", "href": "program-design.html", "icon": "stack" },
    { "id": "verification", "title": "Verification design", "href": "verification.html", "icon": "test-tube" },
    { "id": "session-persistence-requirements", "title": "Sessions on the Router: requirements", "href": "session-persistence-requirements.html", "icon": "users" },
    { "id": "session-history-explained", "title": "Session history in the Router", "href": "session-history-explained.html", "icon": "book-open" },
    { "id": "session-persistence-design", "title": "Session persistence, step 1", "href": "session-persistence-design.html", "icon": "database" },
    { "id": "session-persistence-step-2", "title": "The session's row, and how a session starts", "href": "session-persistence-step-2.html", "icon": "database" },
    { "id": "decisions-m2-sessions", "title": "M2 Sessions decisions (D53, D80, D81, Q2)", "href": "decisions-m2-sessions.html", "icon": "key" },
    { "id": "session-logs-design", "title": "Session logs: who keeps them and how", "href": "session-logs-design.html", "icon": "file" },
    { "id": "session-storage-layouts", "title": "Session storage: why three stores", "href": "session-storage-layouts.html", "icon": "database" },
    { "id": "session-log-record", "title": "The log record (draft)", "href": "session-log-record.html", "icon": "file" },
    { "id": "session-data-forms", "title": "One turn through the three stores", "href": "session-data-forms.html", "icon": "stack" },
    { "id": "mac-side-home", "title": "The Mac side: the records", "href": "../2026-11-mac-side/index.html", "icon": "stack" }
  ],
  "mapGroups": [],
  "acceptances": [
    {
      "deliverableId": "DEL-01",
      "build": "cd0659f220316dc1373e07f8cbeb9d8cf53343c5",
      "evidence": "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-sessions-del-01"
    },
    {
      "deliverableId": "DEL-16",
      "build": "293bba907f87b67fe494959c1455acd8fb04ddb3",
      "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ce3-47a2-7492-a520-19e52b6e7d1a"
    },
    {
      "deliverableId": "DEL-03",
      "build": "293bba907f87b67fe494959c1455acd8fb04ddb3",
      "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23f2d-61a4-7b60-9d1d-083a18e95a45"
    }
  ],
  records: [
  defineNeed({
    "id": "U1",
    "title": "An agent can send a message to a particular session on a particular Mac",
    "statement": "An agent can send a message to a particular session on a particular Mac."
  }),
  defineNeed({
    "id": "U2",
    "title": "An agent can find the Router sessions on another Mac",
    "statement": "An agent can find the Router sessions on another Mac."
  }),
  defineNeed({
    "id": "U3",
    "title": "A session can hold a role on a project, as it can on main today",
    "statement": "A session can hold a role on a project, as it can on main today."
  }),
  defineNeed({
    "id": "U4",
    "title": "Every Router session has a secret minted by central",
    "statement": "Every Router session has a secret minted by central."
  }),
  defineNeed({
    "id": "U5",
    "title": "A session can be started on another Mac",
    "statement": "A session can be started on another Mac."
  }),
  defineNeed({
    "id": "U6",
    "title": "Nothing assumes a session lives in only one place",
    "statement": "Nothing assumes a session lives in only one place."
  }),
  defineNeed({
    "id": "U7",
    "title": "Central knows Router sessions only",
    "statement": "Central knows Router sessions only."
  }),
  defineNeed({
    "id": "U8",
    "title": "A session does nothing until central has registered it",
    "statement": "A session can do nothing through its Router until central has registered it, and the Router starts no session while its link to central is down.",
    "governedBy": [
      "D21"
    ],
    "reliesOn": [
      "A23"
    ]
  }),
  defineNeed({
    "id": "U9",
    "title": "Full access needs the owner's own sign-in",
    "statement": "Full access needs the owner's own sign-in."
  }),
  defineNeed({
    "id": "U10",
    "title": "A list of sessions shows the last month by default",
    "statement": "A list of sessions shows the last month by default."
  }),
  defineNeed({
    "id": "U11",
    "title": "Queries over sessions have good indexes",
    "statement": "Queries over sessions have good indexes."
  }),
  defineNeed({
    "id": "U12",
    "title": "Session ids are not wiped",
    "statement": "Session ids are not wiped."
  }),
  defineNeed({
    "id": "U13",
    "title": "A delegate is recorded in central with who it is and whose it is",
    "statement": "A delegate is recorded in central with who it is and whose it is."
  }),
  defineNeed({
    "id": "U14",
    "title": "A call without a session's secret is tied to an approval",
    "statement": "A call without a session's secret is tied to an approval."
  }),
  defineNeed({
    "id": "U15",
    "title": "Central records a session's tree",
    "statement": "Central records a session's tree."
  }),
  defineRule({
    "id": "R1",
    "title": "No Router session without central",
    "statement": "A conversation becomes a Router session only when central has registered it. The Router launches an agent only while its link to central is ready and the Mac is enrolled; with central unreachable nothing is launched and the asker is told central is unavailable. A conversation central has not registered is never offered, and one central refuses is thrown away.",
    "governedBy": [
      "D9",
      "D21",
      "D57"
    ],
    "serves": [
      "U7",
      "U8"
    ]
  }),
  defineRule({
    "id": "R2",
    "title": "Register after launch into credentials.sqlite, with crash-recovery rotation and portable re-attachment",
    "statement": "After the agent has given its session id, the Router registers the session with Central (storing the encrypted per-session secret in dedicated chmod 0600 credentials.sqlite alongside machine_identity per initiative/D110, never in provider-operations.sqlite or machine_local.sqlite) and Central records central_session_id (UUIDv7) with one-way secret_hash separately from its mutable host attachment (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation) per initiative/D111. Initial registration, D77/D95 unconfirmed crash-recovery rotation, D103 Option B unknown-end no-op, and authorized ReattachSession (rotating secret_hash, bumping attachment_generation, and fencing the previous host on VM swap or Mac re-enrollment) preserve central_session_id, wakes, schedules, and board roles across Claude, Cursor, Antigravity ACP, and future Codex harnesses (initiative/D113).",
    "governedBy": [
      "D21",
      "D23",
      "D25",
      "D57",
      "D76",
      "D77",
      "D1",
      "D2",
      "initiative/D95",
      "initiative/D98",
      "initiative/D103",
      "initiative/D110",
      "initiative/D111",
      "initiative/D113"
    ],
    "serves": [
      "U1",
      "U4",
      "U5"
    ]
  }),
  defineRule({
    "id": "R3",
    "title": "One register per launch with no reservations, plus explicit ReattachSession host transfer",
    "statement": "Each launched session registers once under D57 with no Reserved rows or create/bind retries, becoming usable after Central commits registration and the Mac stores the encrypted secret in credentials.sqlite (initiative/D110); moving to a new VM or re-enrolled Mac uses explicit ReattachSession (initiative/D111) rather than re-registering.",
    "governedBy": [
      "D9",
      "D21",
      "D23",
      "D57",
      "initiative/D110",
      "initiative/D111"
    ],
    "reliesOn": [
      "A21"
    ],
    "serves": [
      "U5",
      "U8"
    ]
  }),
  defineRule({
    "id": "R4",
    "title": "An address names one session for ever",
    "statement": "Two sessions never have the same address, including ended ones; a bound record and its address remain after the end.",
    "governedBy": [
      "D2",
      "D4"
    ],
    "reliesOn": [
      "A17"
    ],
    "serves": [
      "U1",
      "U6",
      "U12"
    ]
  }),
  defineRule({
    "id": "R5",
    "title": "Hop 1 per-session MCP proof plus Hop 2 Central secret check on the current host attachment",
    "statement": "On the Mac, each controlled harness session proves Hop 1 via its own per-session MCP Bearer header or dedicated stdio bridge (never exposing secrets in bash env), and Central enforces Hop 2 by verifying the session's current secret_hash against its Active session row and current host attachment (attachment_generation, current_machine_id, current_enrollment_id; initiative/D111, D113), refusing missing/wrong secrets, ended sessions, or fenced prior-host attachments before any effect.",
    "governedBy": [
      "D1",
      "D10",
      "initiative/D110",
      "initiative/D111",
      "initiative/D113"
    ],
    "serves": [
      "U4"
    ]
  }),
  defineRule({
    "id": "R6",
    "title": "A message is accepted only for an Active session resolved via its current host attachment",
    "statement": "Central accepts a message, wake, or schedule for a portable central_session_id whenever the session reads Active and resolves its destination dynamically through its current host attachment (current_machine_id, current_enrollment_id, attachment_generation; initiative/D111); ended sessions are refused before anything is stored.",
    "governedBy": [
      "D15",
      "initiative/D111"
    ],
    "serves": [
      "U1"
    ]
  }),
  defineRule({
    "id": "R7",
    "title": "Explicit ending is final; enrollment loss fences the old host without killing portable identity",
    "statement": "Explicit permanent end or owner revocation settles a session to Ended for good (refusing its secret and new messages from Central's event time); per initiative/D111, enrollment end or VM swap fences the previous host attachment immediately without settling portable central_session_id, preserving wakes, schedules, and roles for authorized ReattachSession.",
    "governedBy": [
      "D12",
      "D15",
      "D16",
      "initiative/D111"
    ],
    "serves": [
      "U4",
      "U12"
    ]
  }),
  defineRule({
    "id": "R8",
    "title": "A list shows the last month, and costs what it returns",
    "statement": "Any caller admitted for the organization may list its sessions. The default is sessions bound in the last 30 days, newest first; all is explicit. Unbound records are never listed. A walk returns every session bound before its first page exactly once; one bound during the walk may appear or not and never twice. Each query stays within its own ceiling of rows read.",
    "governedBy": [
      "D3",
      "D13"
    ],
    "reliesOn": [
      "A1",
      "A16"
    ],
    "serves": [
      "U2",
      "U10",
      "U11"
    ]
  }),
  defineRule({
    "id": "R9",
    "title": "A call with no secret and no sign-in does nothing until it is approved",
    "statement": "A call with no session's secret and no proof of the owner's sign-in is not the owner's and not a session's, and has no effect before an approval central records is answered. Until the Approvals design settles the approved path, every such call is refused.",
    "governedBy": [
      "D8",
      "Q4"
    ],
    "reliesOn": [
      "A3",
      "A7"
    ],
    "serves": [
      "U14"
    ]
  }),
  defineRule({
    "id": "R10",
    "title": "A delegate is recorded with its parent",
    "statement": "A delegate has exactly one parent, recorded at creation and never changed: a live session of the same organization that is not itself a delegate. Every session records who created it, a separate fact.",
    "governedBy": [
      "D5",
      "D19"
    ],
    "reliesOn": [
      "A5",
      "A6",
      "A20"
    ],
    "serves": [
      "U13",
      "U15"
    ]
  }),
  defineRule({
    "id": "R11",
    "title": "A session's secret never unlocks full access",
    "statement": "No request made with a session's secret, and no approval alone, turns on an agent program's full-access mode; that needs proof of the owner's sign-in.",
    "governedBy": [
      "Q4"
    ],
    "serves": [
      "U9"
    ]
  }),
  defineRule({
    "id": "R12",
    "title": "Roles work as today, and ending a session loses nothing that points at it",
    "statement": "A role can be given to a bound session or a person. Naming a session central never bound is refused and creates no actor. Posts, roles, work-log entries and read marks still resolve after the session ends, and a role shows whether its holder is live.",
    "governedBy": [
      "D17"
    ],
    "reliesOn": [
      "A15"
    ],
    "serves": [
      "U3",
      "U12"
    ]
  }),
  defineRule({
    "id": "R13",
    "title": "No reservations under D57 (superseded by single-call register and end-by-address)",
    "statement": "Superseded by D57 make-then-register: central creates no Reserved rows or expiring reservations, and an ended address stays ended.",
    "governedBy": [
      "D15",
      "D57"
    ],
    "reliesOn": [
      "A9"
    ],
    "serves": [
      "U8",
      "U11"
    ]
  }),
  defineRule({
    "id": "R14",
    "title": "Nothing crosses organizations",
    "statement": "A session is created, bound, found, listed, addressed and ended only inside the organization its Mac's link was admitted to.",
    "serves": [
      "U1"
    ]
  }),
  defineRule({
    "id": "R15",
    "title": "A Router catches up with central, and central does not wait for it",
    "statement": "Central is the authority and refuses at every admission whatever a Router believes. The Router's picture is a copy that catches up by asking central about every session it has not seen settled, by id, on connect, on a hint and on demand; once central has stopped changing a session and such a question is answered the two agree, and the Router closes a settled session with the cause ended by central. A learned permanent settlement is never unlearned. Per initiative/D111, a link refused as revoked fences the previous host attachment locally so the old enrollment stops serving those sessions without settling portable central_session_id at Central (which remains re-attachable via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc). Equality at the moment an answer arrives is not promised.",
    "governedBy": [
      "D15",
      "initiative/D111"
    ],
    "serves": [
      "U4"
    ]
  }),
  defineRule({
    "id": "R16",
    "title": "A reservation is nobody",
    "statement": "Until bound, and for good if Abandoned, a session cannot be listed, addressed, given a role, named as a creator or parent, or shown as an actor.",
    "governedBy": [
      "D11",
      "Q7"
    ],
    "serves": [
      "U7",
      "U12"
    ]
  }),
  defineCheck({
    "id": "V1",
    "title": "Central D57 session lifecycle on both hosts, against an independently written description",
    "statement": "Central D57 register, end, and ended-since lifecycle on both hosts.",
    "journey": "Central D57 session lifecycle on both hosts, against an independently written description",
    "unverified": "Not run under D57; main's legacy Create/Bind link test (crates/collaboration-central-tokio/tests/integration/workspace_link/session_calls.rs) is retired by DEL-16.",
    "cases": [
      {
        "given": "a second machine in the same organization sending a register, an end, or an ended-since query that names the first machine's sessions",
        "expect": "each answers as for a session that does not exist and nothing changes"
      },
      {
        "given": "two registered sessions each presenting the other's secret on a request",
        "expect": "refused as a wrong secret each time, and each admitted with its own"
      },
      {
        "given": "a Register(CrashRecovery) with matching launch facts while secret_binding_state is Unconfirmed, a Register(CrashRecovery) after first authenticated call transitioned the row to Confirmed, a Register(Initial) for an already-committed address, and an End for an address Central never registered",
        "expect": "matching CrashRecovery while Unconfirmed rotates secret_hash and returns the same central_session_id with the new secret; CrashRecovery after Confirmed or Initial on an existing address is refused as AlreadyRegistered with nothing changed; End for an unseen address is a clean no-op writing nothing (D103 B); first valid authenticated call commits Unconfirmed->Confirmed atomically in the authenticating transaction (F9)"
      },
      {
        "given": "a delegate asked for by a session that is not its parent, and any session start asked for by a delegate",
        "expect": "both refused"
      },
      {
        "given": "at the service: a request with no secret, an unknown address, an ended session, another enrollment, a wrong secret, and the same request made rightly",
        "expect": "each refusal in that order with its own reason; the right request admitted"
      },
      {
        "given": "an end by address for an address central has never registered, and separately an end for a registered session followed by a later register for that same address (D103 B)",
        "expect": "the end for the unseen address is a clean no-op writing zero rows and zero tombstones; the end for the registered session settles it to Ended in one transaction and any later register for that ended address answers ended without creating a session"
      },
      {
        "given": "a register under an enrollment that was replaced, sent over the old or new enrollment's link",
        "expect": "refused under the ended enrollment with nothing created; active sessions of the replaced enrollment have their old host attachment fenced immediately without killing portable central_session_id, which remains re-attachable via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc rotating secret_hash and bumping attachment_generation (initiative/D111)"
      },
      {
        "given": "a final answer given by end or ended-since for a row stored otherwise, then central restarted with its clock set earlier, on each host",
        "expect": "the row already holds that state, cause and time, and every later answer repeats them"
      },
      {
        "given": "the storing transaction of a register or end held open, then rolled back, then committed with the answer lost, on each host",
        "expect": "no answer while open; nothing stored after rollback; after commit the repeat end returns the same settlement, a matching Register(CrashRecovery) while Unconfirmed rotates secret_hash and returns the same central_session_id with a fresh secret (D95), and Initial or any conflicting/post-Confirmed register is refused as AlreadyRegistered with nothing changed"
      },
      {
        "given": "the owner revokes a machine enrollment, then a request is put over the revoked enrollment before any batch has run, and later the owner authorizes reattachment to a new enrollment/VM",
        "expect": "the revoked-enrollment request is refused immediately (old host attachment fenced), while portable central_session_id and its wakes/schedules/roles survive Active and re-attach cleanly via AuthorizeSessionReattachmentRpc + ReattachSessionRpc with rotated secret_hash and incremented attachment_generation (initiative/D111)"
      },
      {
        "given": "a disconnect and a Router restart",
        "expect": "the registered session still reads Active"
      },
      {
        "given": "a delegate registered with no parent, an ended parent, a parent in another organization, and a delegate as parent",
        "expect": "four refusals"
      },
      {
        "given": "two organizations: a look-up, a list, a register, and an end that reach for the other's session",
        "expect": "no such session each time and nothing changes there"
      },
      {
        "given": "each rule and each register/end guard removed once",
        "expect": "a named permanent test fails on real storage on each host"
      }
    ],
    "checks": [
      "R2",
      "R3",
      "R4",
      "R7",
      "R10",
      "R13",
      "R14",
      "R5",
      "R16"
    ]
  }),
  defineCheck({
    "id": "V2",
    "title": "What each query reads, on both hosts",
    "statement": "What each query reads",
    "journey": "What each query reads, on both hosts",
    "unverified": "Not run under D57; query ceilings remain to be measured on both hosts.",
    "cases": [
      {
        "given": "each query of the ceilings table on a store of 10,000 actors",
        "expect": "rows read stay within that query's own ceiling"
      },
      {
        "given": "a walk of every page with many sessions registered at one instant",
        "expect": "each session registered before the first page is returned exactly once"
      },
      {
        "given": "a session registered during the walk at the same clock value",
        "expect": "it appears at most once"
      },
      {
        "given": "a session registered 31 days ago",
        "expect": "absent from the default list and present in all"
      },
      {
        "given": "an end by address for an unseen address (D103 B)",
        "expect": "writes no tombstone row and creates nothing in actor_machine_sessions; default and all session lists are unchanged"
      },
      {
        "given": "an index dropped",
        "expect": "the ceiling test for its query fails"
      }
    ],
    "checks": [
      "R8"
    ]
  }),
  defineCheck({
    "id": "V15",
    "title": "Central actor tables, sole-writer reducer, read function, and checked repository",
    "statement": "Central session storage tables, sole-writer state reducer, read function, and checked statements hold on both hosts.",
    "journey": "Central actor tables, sole-writer reducer, read function, and checked repository",
    "unverified": "Not run; foundation store and reducer check for DEL-01 before DEL-16 adds the D57 link register/end calls.",
    "cases": [
      {
        "given": "actor tables and indexes migrated beside the old table on both Tokio and Cloudflare storage",
        "expect": "migrations apply cleanly and checked SQLx statements compile and execute against both hosts"
      },
      {
        "given": "every valid and invalid state transition applied through the sole-writer session state machine and read back via the state read function",
        "expect": "only legal transitions commit, invalid transitions are refused with no write, and the read function reflects the stored state, cause, and enrollment revocation without needing a batch sweep"
      },
      {
        "given": "delegate parent validation and cross-organization isolation checked at the repository boundary",
        "expect": "invalid delegate parents and cross-organization lookups or writes are refused with no side effects"
      }
    ],
    "checks": [
      "R4",
      "R7",
      "R10",
      "R13",
      "R14"
    ]
  }),
  defineCheck({
    "id": "V3",
    "title": "Register, end, and ended-since on a real link (D57)",
    "statement": "Single-call register, end, and ended-since over the real link with no create/bind retries.",
    "journey": "Register, end, and ended-since on a real link (D57)",
    "unverified": "Not run under D57; main's legacy Create/Bind test (crates/collaboration-central-tokio/tests/integration/workspace_link/session_calls.rs) is retired by DEL-16.",
    "cases": [
      {
        "given": "a single register call over the link for a fresh session address",
        "expect": "central registers the session in one transaction and returns its id and secret once"
      },
      {
        "given": "a register call whose reply is dropped while the Router stays running, followed by the Mac sending end-by-address rather than retrying register (D103 B)",
        "expect": "if central registered the session, central ends it in one transaction; if central never registered it, end-by-address is a clean no-op writing no tombstone; no second register is sent"
      },
      {
        "given": "a register arriving for an address whose registered session central already settled to Ended",
        "expect": "answered ended and creates no session"
      },
      {
        "given": "a session revoked while its Mac is connected, with the hint dropped",
        "expect": "the next ended-since query returns its settlement with cause and time"
      },
      {
        "given": "the machine enrollment is revoked or replaced",
        "expect": "the old link closes as revoked and the previous host attachment is fenced immediately while portable central_session_id survives for Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc (initiative/D111)"
      },
      {
        "given": "an end whose reply is dropped, then sent again",
        "expect": "already settled, with the same state, cause and time"
      }
    ],
    "checks": [
      "R2",
      "R3",
      "R15"
    ]
  }),
  defineCheck({
    "id": "V4",
    "title": "The Mac's half: the start's five steps and the interfaces",
    "statement": "The Mac's half",
    "journey": "The Mac's half: the start's five steps and the interfaces",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a start with central unreachable",
        "expect": "the asker is told central is unavailable and no conversation is offered"
      },
      {
        "given": "a Router restart at each stage of the Router's table",
        "expect": "at most one Active session and one conversation offered; no offer before the bind is confirmed again; the asker's answer matches"
      },
      {
        "given": "an agent program whose answer is lost and that cannot be asked",
        "expect": "the reservation is ended, the start reported failed, and a note kept that a conversation may exist, never offered; it is closed if it later becomes nameable"
      },
      {
        "given": "every interface called with no secret and no sign-in, reading and writing",
        "expect": "no effect at the Router or central; nothing recorded under any session or the owner"
      },
      {
        "given": "a full-access start with the owner's sign-in, with only a session's secret, and with neither, per agent program",
        "expect": "allowed, refused, refused"
      },
      {
        "given": "a session central settled while the Mac was away, and one settled while connected with the hint lost",
        "expect": "no longer served, with the cause ended by central, after the next answered reconcile or within one interval; its conversation closed, or noted when the agent program refuses"
      },
      {
        "given": "the same conversation opened on a second Mac, and a second conversation with a taken id on one Mac",
        "expect": "the first gets its own session and address; the second is refused at bind and its conversation closed"
      },
      {
        "given": "a start refused by central as a conflict",
        "expect": "the Router sends no end and the existing session is untouched"
      }
    ],
    "checks": [
      "R1",
      "R9",
      "R11"
    ]
  }),
  defineCheck({
    "id": "V5",
    "title": "The switch, and the journey between two Macs",
    "statement": "The switch, and the journey",
    "journey": "The switch, and the journey between two Macs",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a request with no secret, a wrong one, a forged one sent past a faulty interface, an ended session's, a fenced prior enrollment or prior attachment_generation after ReattachSessionRpc, and another machine's link",
        "expect": "central refuses each with its own reason; nothing is recorded under the session; no kept answer is returned"
      },
      {
        "given": "the same requests with the right secret",
        "expect": "admitted"
      },
      {
        "given": "a repeat of an earlier request and a status question, each without the secret",
        "expect": "refused the same way"
      },
      {
        "given": "a send to an unregistered address, to an Ended session, and separately to a portable central_session_id re-attached via AuthorizeSessionReattachmentRpc + ReattachSessionRpc to a new host/enrollment (initiative/D111)",
        "expect": "the unregistered and Ended targets are refused with their reasons and no message stored; the re-attached Active session accepts the message and routes dynamically to its current_machine_id / current_enrollment_id"
      },
      {
        "given": "a first message to a freshly bound session that has made no request",
        "expect": "accepted"
      },
      {
        "given": "a send racing an end, in both orders",
        "expect": "one of the two ordered outcomes each time"
      },
      {
        "given": "a role given to a bound session and to an address central never bound",
        "expect": "the first succeeds; the second is refused and no actor appears"
      },
      {
        "given": "a session that authored a post, holds a role, wrote a work-log entry and has a read mark is ended",
        "expect": "all four still resolve and the holder shows as ended"
      },
      {
        "given": "a Reserved and an Abandoned record looked up by central's id on every path an agent has",
        "expect": "no such actor each time"
      },
      {
        "given": "one message between two Macs on final code, once per host, observed by a Verifier",
        "expect": "sent, delivered, seen"
      }
    ],
    "checks": [
      "R5",
      "R6",
      "R12",
      "R16"
    ]
  }),
  defineRule({
    "id": "R46",
    "title": "A session is launched, registered into credentials.sqlite, and usable only after Central commits",
    "statement": "For Claude, Cursor, Antigravity ACP, and future Codex harnesses (initiative/D113), the Router launches the agent, registers it with Central via authenticated Owner/Parent start intake (unproven callers parked for Central approval, zero local-socket bypass), saves the encrypted per-session secret strictly in dedicated chmod 0600 credentials.sqlite (never in provider-operations.sqlite or machine_local.sqlite; initiative/D110), attaches Hop 1 per-session MCP proof, and supports portable ReattachSession across VM swaps or Mac re-enrollments (initiative/D111).",
    "governedBy": [
      "D21",
      "D57",
      "D25",
      "D56",
      "D76",
      "D4",
      "D28",
      "D46",
      "initiative/D6",
      "initiative/D16",
      "initiative/D110",
      "initiative/D111",
      "initiative/D113"
    ],
    "serves": [
      "harness-contract/N3"
    ]
  }),
  defineRealization({
    "id": "M1",
    "title": "The owner of a session's start and its saved record",
    "statement": "One owner starts a session and is the only writer of its saved start record.",
    "realizes": "R46",
    "governedBy": [
      "D53"
    ]
  }),
  defineCheck({
    "id": "V14",
    "title": "Nothing starts without central, and nothing is reachable before it is opened",
    "statement": "Nothing starts without central, and nothing is reachable before it is opened",
    "journey": "Nothing starts without central, and nothing is reachable before it is opened",
    "unverified": "Not run. Rewritten on 27 November 2026 for the row's saved states under D57; nothing of it is built. The earlier cases tested the start machine at 4d6f8fd32 (asked, launching, launch unknown, register attempts), which this design removes. The entry-authority case and the two real-central cases are kept from before.",
    "cases": [
      {
        "given": "a start asked with the link to central down, and again with the Mac's enrollment ended",
        "expect": "each refused with its own reason before anything is launched; no frame reaches the agent program and no row is written"
      },
      {
        "given": "an agent that gives its session id before any message (Claude, Cursor, and Antigravity over ACP per initiative/D113), and one that gives it only once its first message is sent",
        "expect": "for each, the metadata row is saved as launched when the id arrives and the register call is sent after that save; for the second, the first message was sent before the register call and the agent was not held"
      },
      {
        "given": "a launched conversation whose one register is answered Registered for this address; Refused; already registered; ended; a reply for another address or of another kind; and a Registered answer whose save fails while the connection stays up",
        "expect": "Registered saves central_session_id on the metadata row (zero secrets in provider-operations.sqlite or machine_local.sqlite) and the encrypted per-session secret strictly in dedicated chmod 0600 credentials.sqlite (initiative/D110) and the row becomes registered; Refused and ended each throw the conversation away with no end sent, since central holds no live session for it; a save that did not report success is followed by reading the row and credentials.sqlite again: registered with sealed credential means registered, launched means the address is ended at central, the row kept until central has committed that end and then marked ended; in each the conversation is closed at the agent that made it and the caller told the reason; already registered changes nothing at central, the start is refused and reported as a fault, and nothing central holds is ended on that answer alone; the reply that does not match is not taken as an answer; no second register is sent in any of these; nothing is usable before a matching Registered answer is committed"
      },
      {
        "given": "a launched session with the Router still running: the link drops before central answers and comes back; and the same with the enrollment ending instead",
        "expect": "where the register had not been sent, the first waits and sends it, for the first time, when the link is ready; where it had been sent, the conversation is thrown away as in the next case; the second fences the old enrollment locally and throws the unregistered launch away"
      },
      {
        "given": "a register that may have been written and has no saved answer, the Router still running, in each of three ways: its connection lost; its call's time run out with the connection still up; its answer arriving after that and ignored. The Mac then ends that address on both of central's hosts (with the register committed before the end, and with the register never arriving), plus an end refused because the enrollment is no longer current (D103 B, D111)",
        "expect": "the Mac sends no second register. Register committed before end: the end finds the session and settles it to Ended in one transaction. Register never arriving: end-by-address is a clean no-op writing zero tombstones. In both cases central holds no live session for the address, the Mac's row is marked ended only after central answered the end, and no secret was ever used or saved. Under an ended enrollment the old host attachment is fenced immediately; an unregistered local launch is discarded locally, while any registered portable central_session_id remains re-attachable via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc (initiative/D111)"
      },
      {
        "given": "the Router stopped while a row is launched (both before the register call reached central and after central committed it as Unconfirmed), then restarted under D77 + D95 (register-again with CrashRecovery)",
        "expect": "on restart the Router reads the launched row's temporary launch-only inputs and re-sends Register(CrashRecovery) for (Mac id, agent session id); when central had not yet committed it registers normally, and when central had already committed as Unconfirmed with matching launch tuple it rotates secret_hash and returns the same central_session_id with a fresh secret (D95; never storing plaintext secrets and refusing as AlreadyRegistered if already Confirmed or mismatched); the Router commits the encrypted secret in credentials.sqlite (D110), transitions the metadata row to registered, and clears the temporary launch-only fields so D76 holds for registered rows"
      },
      {
        "given": "the Router stopped with registered rows, then restarted with the link ready, with the link down, and under a new enrollment or VM swap",
        "expect": "no register is sent for any of them; with the link ready each is offered again as not loaded under its active attachment; with the link down the Router serves what Q3 allows and no more; a row whose enrollment is no longer current is fenced locally and not offered under the stale enrollment, while portable central_session_id can be re-attached to the new host/enrollment via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc (rotating secret_hash into credentials.sqlite and bumping attachment_generation per initiative/D110, D111)"
      },
      {
        "given": "a launched conversation, with every reader on the Mac tried before the answer is saved: attach by a known address, the lists including the agent program's own, inspect, prompt, restore, delivery, the start's result and both interfaces; a tool call from the conversation that needs central; and a permission request the agent raises, scheduled before its id is known, after the id and before the register is answered, and with the link down",
        "expect": "no reader on the Mac reaches it and every reader does once it is registered; the tool call and the permission request are each answered not registered yet at once in all three schedules, as a typed refusal matched to that exact request, and nothing of the request is kept; after it the agent either gives its id or the start ends as failed"
      },
      {
        "given": "a registered session let go and loaded again, and the Router restarted between",
        "expect": "the metadata row does not change, nothing is sent to central, and the load reloads the encrypted secret from credentials.sqlite (initiative/D110)"
      },
      {
        "given": "the Router stopped between the secret arriving and the row saved, and after the row is saved; then the database, its journal, every file, reply, log line and error searched for the secret",
        "expect": "in the first the row is still launched and the restart treats it as D77 says; in the second the session is registered; the secret is found nowhere readable"
      },
      {
        "given": "the database after any of the cases above",
        "expect": "it holds one row per conversation whose save won, and none for a conversation that lost a collision; the start wrote nothing to any table of requests in flight, attempts or fingerprints; no row was deleted"
      },
      {
        "given": "two conversations on this Mac that give the same agent session id: the second while the first is registered; both while launched, their saves racing; and the same id reported twice on one agent connection",
        "expect": "one save wins; for the other, central is not called; it is closed at its own agent where the Router can close exactly that conversation, and the winner is untouched; where the two cannot be told apart the start is refused and nothing is closed"
      },
      {
        "given": "the session's saved states as one declared machine, driven by generated sequences of launch, id, register answers, link loss, enrollment end and restart (initiative D61)",
        "expect": "no sequence reaches a registered row without a saved secret, a usable session without a registered row, a second register for one conversation, a second launch for one accepted start, or a row marked ended before central answered its end"
      },
      {
        "given": "each of the seven ways in driven, with enrollment, the link and who is asking varied separately; on each enabled way in the creator field of the register sent to central is read and the frames sent to the agent program are counted; on each held way in the outgoing calls are counted",
        "expect": "operator appears in a sent register only with an operator proof; a session is sent as a session; a held way in refuses and sends no register; no frame reaches the agent program for a start asked offline; nothing is kept to send later"
      },
      {
        "given": "the Mac's register and end against central's server in one named test crate, with a real enrollment and central answering from its store",
        "expect": "each call is answered by the real central and the session is at central what the Mac's row says it is"
      },
      {
        "given": "a debug Router enrolled against fresh staging (a02 Tokio + a03 Cloudflare), with a real operator proof: the operator starts real Claude (Haiku), Cursor, and Antigravity ACP sessions (initiative/D113); then the same with the link cut first",
        "expect": "central shows each session registered with its portable central_session_id and current host attachment before any reader on the Mac reaches it, with the encrypted secret strictly in credentials.sqlite (initiative/D110) and zero secrets in provider-operations.sqlite or machine_local.sqlite; with the link cut the start is refused and no conversation was started. Codex over its app-server (M5c) and Claude through its native SDK (M5b) run in their post-M4 milestones (initiative/D109)"
      }
    ],
    "checks": [
      "R1",
      "R2",
      "R46"
    ]
  }),
  defineRule({
    "id": "R47",
    "title": "Unified actor_identities and portable actor_machine_sessions (migrations 0017, 0025, 0027; D95-D98, D103, D111)",
    "statement": "Forward migrations 0017, 0025, and 0027 key actor_machine_sessions by stable central_session_id UUIDv7 while separating mutable current host attachment (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation) so ReattachSession rotates secret_hash and fences prior hosts per initiative/D111, with workspace_id NOT NULL, secret_hash NOT NULL, and zero SQL enum CHECK constraints.",
    "governedBy": [
      "D83",
      "initiative/D95",
      "initiative/D96",
      "initiative/D97",
      "initiative/D98",
      "initiative/D103",
      "initiative/D111"
    ],
    "serves": [
      "U1",
      "U7"
    ]
  }),
  defineRule({
    "id": "R48",
    "title": "Explicit workspace_id on register, no Central default_workspace_id (D79/D98), and allowance-withdrawal refusal",
    "statement": "Central always requires an explicit allowed workspace_id on register with typed refusals (WorkspaceRequired, WorkspaceNotAllowed), stores no default_workspace_id in Central or Welcome (honoring D79 and D98 A), and immediately refuses workspace W access and communication on AllowanceEvent::WorkspaceWithdrawn while the session keeps running locally.",
    "governedBy": [
      "D85",
      "initiative/D79",
      "initiative/D98"
    ],
    "serves": [
      "U7",
      "U8"
    ]
  }),
  defineRule({
    "id": "R49",
    "title": "Delegate workspace inheritance and bilateral cross-workspace override guard",
    "statement": "Harness subagents always inherit parent workspace_id while actor_delegates inherit parent.workspace_id by default and override to W2 only with an active machine allowance for W2 and bilateral collaboration.",
    "governedBy": [
      "D86"
    ],
    "serves": [
      "U13",
      "U15"
    ]
  }),
  defineRule({
    "id": "R50",
    "title": "Router credentials.sqlite envelope encryption via DataKeyCustody and SessionSecretSealer (D110, D111)",
    "statement": "Per initiative/D110 and D111, the Router stores encrypted machine_identity (enrollment_sealed) and universal session_credentials exclusively in dedicated chmod 0600 credentials.sqlite (zero secrets in provider-operations.sqlite or machine_local.sqlite), AEAD-encrypted via injected async DataKeyCustody (macOS Keychain or VM mounted/KMS key, MustExist) with AAD bound to the active attachment; unreadable or lost local secrets fail closed locally while portable central_session_id remains recoverable via authorized ReattachSession.",
    "governedBy": [
      "initiative/D95",
      "initiative/D110",
      "initiative/D111"
    ],
    "serves": [
      "U4",
      "U8"
    ]
  }),
  defineCheck({
    "id": "V16",
    "title": "Portable actor_machine_sessions migrations (0017/0027), credentials.sqlite (D110), ReattachSession (D111), and SessionSecretSealer fail-closed checks",
    "statement": "Both Central hosts and Mac link/store tests verify forward migrations 0017/0025/0027 (keeping access_actor_identities until DEL-03 and separating portable central_session_id from mutable current host attachment + attachment_generation), Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc fencing prior hosts, dedicated chmod 0600 credentials.sqlite with zero secrets in provider-operations.sqlite or machine_local.sqlite, explicit workspace_id registration with no Central default_workspace_id, allowance withdrawal, delegate workspace overrides, atomic Unconfirmed->Confirmed transition under concurrent CrashRecovery, and SessionSecretSealer AAD/MustExist/fail-closed invariants.",
    "journey": "index.html#DEL-16",
    "unverified": "Partially built (0017 shipped in PR #491); migration 0027 portable attachment + ReattachSessionRpc (Lane 3) and credentials.sqlite (Lane 1) in active M2 delivery under D110-D113.",
    "cases": [
      {
        "given": "forward migrations 0017, 0025, and 0027 applied on Tokio and Cloudflare storage with migration 0011 untouched",
        "expect": "access_actor_identities remains intact until DEL-03 (D96), workspace_collaborations exists (D97), no tombstone table exists (D98/D103 B), and actor_machine_sessions keys rows by stable central_session_id UUIDv7 with mutable current host attachment (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation; initiative/D111), NOT NULL launch columns, and secret_binding_state without SQL CHECK constraints"
      },
      {
        "given": "an Active session on enrollment E1 whose Mac re-enrolls or swaps VM to E2, with Owner calling AuthorizeSessionReattachmentRpc and target Router calling ReattachSessionRpc (initiative/D111)",
        "expect": "Central rotates secret_hash, increments attachment_generation, updates current_machine_id/current_enrollment_id/current_agent_session_id, immediately fences E1 / old secret / old attachment_generation, preserves central_session_id, wakes, schedules, and roles, and the target Router stores the new encrypted secret strictly in chmod 0600 credentials.sqlite (zero secrets in provider-operations.sqlite or machine_local.sqlite; initiative/D110)"
      },
      {
        "given": "session registration with missing workspace_id, disallowed workspace_id, and active allowed workspace_id",
        "expect": "Central returns typed WorkspaceRequired or WorkspaceNotAllowed on invalid calls, admits valid explicit workspace_id, and exposes no default_workspace_id in Central or Welcome (D79/D98 A)"
      },
      {
        "given": "a machine's allowance for Workspace W withdrawn while a session bound to W is active",
        "expect": "the session keeps functioning locally while Central immediately refuses all workspace access and communication in W and blocks spawning new delegates into W"
      },
      {
        "given": "a Router-managed delegate registered without override, with override to W2 missing machine allowance, with override to W2 missing bilateral collaboration, and with both active",
        "expect": "default inherits parent.workspace_id, missing allowance returns WorkspaceNotAllowed, missing bilateral collaboration returns WorkspaceCollaborationRequired, and active allowance plus active bilateral collaboration succeeds"
      },
      {
        "given": "a first authenticated call racing a Register(CrashRecovery) on an Unconfirmed session, and a Router opening a Confirmed session in credentials.sqlite after ciphertext transplant or Keychain key removal",
        "expect": "Unconfirmed->Confirmed commits atomically with the authenticated call so CrashRecovery cannot rotate a just-admitted secret (F9); ciphertext transplanted from row A to row B is refused; missing data key never mints a fresh key (MustExist) and fails closed locally while portable central_session_id stays recoverable via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc (initiative/D111); enrollment-row v1 fixed-nonce vector continues to open byte-identically"
      }
    ],
    "checks": [
      "R47",
      "R48",
      "R49",
      "R50"
    ]
  }),
  defineRule({
    "id": "R57",
    "title": "A signed-in person lists only sessions in active readable workspaces on allowed Macs",
    "statement": "Central answers ListPersonSessions from active workspace_members (D123 ReadSessions) intersected with active login_machine_allowances on each session's current_machine_id, carrying full read_address and ordered restart/move-safe titles under full-frame byte-bounded keyset pagination.",
    "governedBy": [
      "initiative/D123",
      "initiative/D92",
      "session-stream/D43"
    ],
    "serves": [
      "U2",
      "U10",
      "U11"
    ]
  }),
  defineRule({
    "id": "R58",
    "title": "Central signs short-lived multi-fence workspace-capability tickets and pushes durable-cut revocations",
    "statement": "Central signs short-lived Ed25519 workspace-capability tickets carrying organization_revision, person_revision, workspace_auth_epoch, and allowance_generation for active workspace_members intersected with active login_machine_allowances (<= 160 workspaces per ticket), verified offline by both Router and daemon behind a fail-closed durable-cut RevocationSyncReady gate.",
    "governedBy": [
      "initiative/D123",
      "initiative/D92",
      "session-stream/D43"
    ],
    "serves": [
      "U4",
      "U9"
    ]
  }),
  defineCheck({
    "id": "V21",
    "title": "Tokio and Cloudflare workerd prove ListPersonSessions scoping, title ordering, and byte-bounded keyset paging",
    "statement": "Both Tokio and Cloudflare workerd signed Person WS tests prove workspace/allowance intersection, restart/move-safe title convergence, and zero unauthorized leak across mid-pagination revocations.",
    "journey": "index.html#DEL-22",
    "unverified": "Not yet built; implementation plan ready (Sol Round 5) and held on M2 D119/D99 merge.",
    "cases": [
      {
        "given": "a person holding active ReadSessions membership in Workspace A on an allowed Mac and a withdrawn Mac, plus a non-member Org Owner",
        "expect": "only sessions on the allowed Mac are returned and the non-member Org Owner sees zero rows"
      },
      {
        "given": "a session registered with an initial title followed by out-of-order, delayed superseded, post-restart, and post-move UpdateSessionTitle calls",
        "expect": "Central converges to the newest authoritative title, discards superseded retries, and resets title_seq atomically when attachment_generation increments"
      },
      {
        "given": "multi-page ListPersonSessions with max-length session IDs and titles while membership or machine allowance is revoked between pages",
        "expect": "every correlated LinkFrame stays within link_size limits and page 2 leaks zero unauthorized rows or cursors on both Tokio and Cloudflare workerd"
      }
    ],
    "checks": [
      "R57"
    ]
  }),
  defineCheck({
    "id": "V22",
    "title": "Tokio and Cloudflare workerd prove offline Ed25519 ticket verification, multi-fence revocation, and durable-cut reconnect sync",
    "statement": "Both Tokio and Cloudflare workerd tests prove offline Router and daemon verification, independent workspace versus ticket-wide revocation fences, and durable-cut RevocationSyncReady enforcement across delayed notifications.",
    "journey": "index.html#DEL-23",
    "unverified": "Not yet built; implementation plan ready (Sol Round 6) and held on M2 D119/D99 merge.",
    "cases": [
      {
        "given": "a Central-signed 160-workspace compact ticket verified offline by both Router and daemon during active and grace key rotation",
        "expect": "verification succeeds with zero read-path network fetch, fits both link_size and the 8 KiB HTTP header budget, rejects retired/unknown keys, and refuses > 160 workspaces with WorkspaceScopeTooWide"
      },
      {
        "given": "workspace_A role downgrade (Manager->Operator), membership removal, or allowance withdrawal versus ticket-wide person_revision or organization_revision advance",
        "expect": "workspace_A fences cut only workspace_A while workspace_B stays valid, whereas ticket-wide revision advances invalidate both workspace_A and workspace_B on the same ticket"
      },
      {
        "given": "a revocation committed durably to central_revocation_log during reconnect while its async live notification is paused",
        "expect": "both Router and daemon remain Unavailable until RevocationSyncReady covers durable_cut_seq, the very first admissible read enforces the revocation, and releasing the delayed notification deduplicates cleanly"
      }
    ],
    "checks": [
      "R58"
    ]
  }),
  ...portableSessionMove,
  ],
});
