import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  pages: [
    { "id": "overview", "title": "One contract for every harness", "href": "overview.html", "icon": "file" },
    { "id": "project", "title": "The project: one contract for every harness", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "requirements", "title": "Requirements", "href": "requirements.html", "icon": "users" },
    { "id": "specification", "title": "Specification", "href": "specification.html", "icon": "book-open" },
    { "id": "program-design", "title": "Program design", "href": "program-design.html", "icon": "stack" },
    { "id": "verification", "title": "Verification design", "href": "verification.html", "icon": "test-tube" },
    { "id": "common-system", "title": "One common system for every harness feature", "href": "common-system.html", "icon": "plug" },
    { "id": "decision-what-a-success-answer-guarantees", "title": "For you: when the Router says done, is it done?", "href": "decision-what-a-success-answer-guarantees.html", "icon": "key" },
    { "id": "decision-shared-crate-and-state-machine-library", "title": "For you: may the shared harness crate use our state machine library?", "href": "decision-shared-crate-and-state-machine-library.html", "icon": "key" },
    { "id": "home", "title": "Records carried over", "href": "moved-records.html", "icon": "file" },
    { "id": "del-06", "title": "DEL-06: the controller crate", "href": "../2026-11-mac-side/del-06-controller-crate.html", "icon": "package" },
    { "id": "del-07", "title": "DEL-07: the provider interface", "href": "../2026-11-mac-side/del-07-provider-interface.html", "icon": "plug" },
    { "id": "worklog-2026-11-27", "title": "Work log, 27 November: eight merges, then a stop to put the structure right", "href": "../../work-logs/worklog-2026-11-27.html", "icon": "file" }
  ],
  workLogs: { "worklog-2026-11-27": "2026-11-27" },
  mapGroups: [],
  records: [
    defineNeed({
    "id": "N3",
    "title": "A session has one owner and is always in a known state",
    "statement": "At any moment one part of the Router decides for a session, the session is in exactly one named state, and a request the session cannot take is refused with the reason."
  }),
    defineNeed({
    "id": "N4",
    "title": "Every harness sits behind one interface",
    "statement": "Claude, Cursor, and Antigravity ACP (all in M2 Goal #1 per initiative/D113), plus Codex and Claude Native SDK in M5b/M5c (initiative/D109), are reached through one interface so adding or replacing a harness changes no code that decides what a session does."
  }),
    defineRule({
    "id": "R14",
    "title": "One controller, one outcome per request, one saving path",
    "statement": "A session that is loading, live or closing has exactly one registered controller. Every request about it gets exactly one outcome, and its records are saved in one order through one path.",
    "governedBy": [
      "D9",
      "D17"
    ],
    "reliesOn": [
      "A5"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R15",
    "title": "A failing agent program leaves the session in a named state",
    "statement": "If the agent program exits, stops answering or sends something malformed, the session is left in a named state, every held request has an outcome and the session program keeps running.",
    "governedBy": [
      "D17"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R16",
    "title": "For Codex, close is the Router's act",
    "statement": "Closing a Codex session is answered closed and saved, not closed because the save failed, or unknown. A saved close is never undone by what Codex then reports. For Claude and Cursor close is as today.",
    "governedBy": [
      "D15"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R17",
    "title": "A queue request on a Codex with no queue is refused",
    "statement": "The request is refused with what the caller can do instead; nothing is sent to Codex and nothing is queued by the Router.",
    "governedBy": [
      "D15"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R18",
    "title": "The way of sending input is never changed",
    "statement": "The way a caller asked for is the way it is carried out, or the request is refused. An accepted input is not reported as having started a turn without evidence.",
    "governedBy": [
      "D15"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R19",
    "title": "Unknown stays unknown and is never resent on a guess",
    "statement": "If it cannot be known whether the agent program took a request, the outcome is saved and answered as unknown and the request is not sent again unless a caller asks. Asking what became of it sends nothing.",
    "governedBy": [
      "D17"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R20",
    "title": "A managed Codex permission request is refused in its exact form",
    "statement": "Each of the five kinds of Codex request is refused once, on that exact request, in the form that grants nothing, and then the turn that asked is interrupted.",
    "governedBy": [
      "D22"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R21",
    "title": "Every lifecycle stays a declared state machine",
    "statement": "The ten machines declared at main stay declared after the move, in the code unit that drives each, with generated tests. A program's activation and a version are declared the same way.",
    "governedBy": [
      "D9"
    ],
    "serves": [
      "N3",
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R22",
    "title": "The same request has the same kinds of outcome on every harness kind",
    "statement": "Where a harness kind lacks an ability the request is refused with the missing ability named. Nothing a caller can do exists for one harness kind by name.",
    "governedBy": [
      "D11"
    ],
    "serves": [
      "N4"
    ]
  }),
    defineRule({
    "id": "R23",
    "title": "No Codex code above the provider; formats are generated",
    "statement": "No code unit above the one that talks to agent programs uses Codex-specific code and none imports a Codex crate. A change in a part of the Codex schema we use fails the build.",
    "governedBy": [
      "D12"
    ],
    "serves": [
      "N4",
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R24",
    "title": "The deciding code cannot use the provider code",
    "statement": "The code unit that decides cannot use the code unit that talks to agent programs. The build refuses it.",
    "governedBy": [
      "D11"
    ],
    "serves": [
      "N4",
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R25",
    "title": "What a paired Codex client does is recorded, in either order",
    "statement": "A turn a paired client starts is shown as running and settles no Router request. A permission request resolved by it is recorded as resolved elsewhere, or as unattributable if the Router's refusal may already have been sent.",
    "governedBy": [
      "D14",
      "D19"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R26",
    "title": "Adding a harness kind changes nothing above the provider",
    "statement": "In this work the kinds are Codex, Claude as driven today, and Cursor. Adding one later changes nothing in the deciding code, the interface, the events or the store.",
    "governedBy": [
      "D54"
    ],
    "reliesOn": [
      "A6"
    ],
    "serves": [
      "N4"
    ]
  }),
    defineRule({
    "id": "R28",
    "title": "Every seam is written once and enforced by the build",
    "statement": "Every seam has one written contract, what may and may not cross, and an owner of each side, and each may-not is refused by the build.",
    "governedBy": [
      "D9"
    ],
    "serves": [
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R31",
    "title": "One program; only the Router's own types cross between interface and decider",
    "statement": "The interface, the deciding code, the provider code, the events and the store run in one program, and no vendor format or database row crosses between the interface and the deciding code.",
    "governedBy": [
      "D9"
    ],
    "serves": [
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R32",
    "title": "Each earlier obligation still holds as its row says",
    "statement": "The obligations of the session-control design and of the 18 November design that are listed on the specification page still hold, in the way each row says.",
    "governedBy": [
      "D7"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R35",
    "title": "A failed controller is replaced once, and its late results change nothing",
    "statement": "A failed controller is replaced only if it is still the registered one. An input it held is answered not sent if it never left, and possibly applied if it did.",
    "governedBy": [
      "D17"
    ],
    "reliesOn": [
      "A4"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R36",
    "title": "An unconfirmed restored mode leaves the session usable; an uncertain live change holds prompts",
    "statement": "A reopened session whose saved mode could not be confirmed is usable and permits nothing on the unconfirmed value. A requested change of setting that may have been sent holds later prompts until settled or accepted.",
    "governedBy": [
      "D21"
    ],
    "serves": [
      "N3"
    ]
  }),
    defineRule({
    "id": "R39",
    "title": "The session controller and the request code are a crate named for that job",
    "statement": "The session controller, the request admission and records, the four state machines the Host drives, and the files that exist only to serve them are the crate switchboard-harness-controller. In shipping code it uses directly only the crates of ours listed for it; it does not use the Host, an interface, collaboration-service or collaboration-runtime. Every answer a caller gets is the same as before.",
    "governedBy": [
      "mac-foundation/D23"
    ],
    "serves": [
      "mac-foundation/N5",
      "N3"
    ]
  }),
    defineCheck({
    "id": "V6",
    "title": "The controller move loses no test, no behaviour and no boundary",
    "statement": "The controller move loses no test, no behaviour and no boundary",
    "journey": "The controller move loses no test, no behaviour and no boundary",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the names of the test cases per crate and per feature, taken from the test runner before and after the move, compared through the old-name-to-new-name list",
        "expect": "every case is present, none newly ignored, all pass with assertions untouched, and the runner reports the first-in-first-out queue case selected by its scheduling rule in the same group, alone, at the same priority"
      },
      {
        "given": "two made-up dependency graphs fed to the closed comparison: the controller crate with an edge to collaboration-runtime, and to collaboration-mcp",
        "expect": "each is refused naming the edge, and the real workspace passes"
      },
      {
        "given": "the request snapshot function, before and after it moves, given a record with every field set, one with the optional fields empty, and one whose time cannot be shown",
        "expect": "the same two snapshots and the same error"
      },
      {
        "given": "the model list for a session that advertises models with reasoning choices, one that advertises none, a session that does not exist and one whose provider is unavailable, read through the old interface before and after the model types move",
        "expect": "the same rendered list each time, the provider default when none is advertised, and missing told apart from unavailable"
      },
      {
        "given": "the injected clock set to one moment for a settlement's first write and to a later moment for its second, on the path that makes both writes; a create that prepares a scratch folder; and a supervisor built with no provider connected",
        "expect": "each write's stamp, read after that write, equals the moment set for it and is later than the admission; the folder stamp and the supervisor start time equal the injected clock"
      },
      {
        "given": "the module-cycle ratchet run normally after the move, then with two of the new crate's top-level modules made to depend on each other",
        "expect": "it passes the first time and fails the second"
      },
      {
        "given": "the three script locations and the embedded hook resolved from the moved tests, before and after",
        "expect": "the same file digests, from paths inside the new crate or the repository, none in the Host's folder"
      },
      {
        "given": "the saved-session restart check of DEL-01 with its additions, run on the final build",
        "expect": "the same database file across the restart, the session listed before load, history then live after load"
      },
      {
        "given": "the unconfirmedCancel journey on the debug Router, Claude on Haiku",
        "expect": "a conclusive run in which the outcome reads Unknown before and after being asked about, and the journey's record of the wire, counted from the first send to the completed successor, shows exactly one send of the original prompt and one of a differently marked successor"
      },
      {
        "given": "the existing old-door tests, the refusedSteer journey for Cursor on Grok through the ACP socket, the delivery-route integration tests and the Claude cancelQueued journey",
        "expect": "all pass unchanged"
      },
      {
        "given": "the Host started through its real start-up with the injected clock, and two request records that are both finished, resolved and old enough to prune, one still held in the running supervisor's custody; then, with the clock not moved, the held result published through that supervisor with no store write; then, once the worker has finished that pass and is asleep with no timer set, one more old-enough record committed through the running Host's own store, with no publication",
        "expect": "after the first pass the free record is gone and the held one kept; after the publication the held record is gone; after the commit the worker makes a new pass and that record is gone"
      }
    ],
    "checks": [
      "R39"
    ]
  }),
    defineCheck({
    "id": "V1",
    "title": "The build refuses a crate that crosses a boundary",
    "statement": "Build check",
    "journey": "The build refuses a crate that crosses a boundary",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a fixture in which the deciding code unit names a type from the provider code unit",
        "expect": "the build fails"
      },
      {
        "given": "the dependency graph of the workspace",
        "expect": "only the provider code unit reaches a vendor protocol, nothing reaches a Codex crate, and the Host code unit reaches no session code unit"
      },
      {
        "given": "the list of workspace code units",
        "expect": "collaboration-runtime is not in it, and the three switchboard names are"
      },
      {
        "given": "a field we use removed from the pinned Codex schema",
        "expect": "the build fails"
      },
      {
        "given": "the list of declared state machines before and after the move",
        "expect": "every machine declared before is declared after, each in the code unit that drives it"
      }
    ],
    "checks": [
      "R21",
      "R23",
      "R24",
      "R26",
      "mac-cutover/R27",
      "R28",
      "mac-cutover/R29",
      "mac-cutover/R30",
      "R31"
    ]
  }),
    defineCheck({
    "id": "V2",
    "title": "Generated sequences against a separately written oracle",
    "statement": "Generated test (Hegel)",
    "journey": "Generated sequences against a separately written oracle",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "two callers sending requests for one session in any generated order",
        "expect": "each request has exactly one outcome and the saved records equal the oracle"
      },
      {
        "given": "a controller failed at each point of a send, then its late results delivered",
        "expect": "one replacement exists, the late results change nothing, and each held input is answered not sent or possibly applied as the oracle says"
      },
      {
        "given": "a queue request for a Codex session whose Codex has no queue",
        "expect": "a refusal naming the alternatives, and no send of any kind reaches the provider"
      },
      {
        "given": "a request for a session id the Router does not have",
        "expect": "a no-such-session refusal and unchanged saved records"
      },
      {
        "given": "generated crashes, stop commands, start commands and logins for one program",
        "expect": "it is running after a crash, not running after a stop until a start, and always on the version active before"
      },
      {
        "given": "a reopen whose mode reply is withheld, then one prompt; a setting change whose reply is lost, then one prompt",
        "expect": "the first prompt reaches the provider; the second is held until the settings are accepted"
      }
    ],
    "checks": [
      "mac-cutover/R2",
      "mac-cutover/R5",
      "R14",
      "R17",
      "R18",
      "R19",
      "mac-cutover/R33",
      "R35",
      "R36"
    ]
  }),
    defineCheck({
    "id": "V3",
    "title": "Simulated loss, delay and reordering between the controller and a provider",
    "statement": "Simulation (Turmoil)",
    "journey": "Simulated loss, delay and reordering between the controller and a provider",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "an agent program that exits, goes silent, or sends a malformed frame at each point of a turn",
        "expect": "the session is in a named state, every held request has an outcome and later requests are served"
      },
      {
        "given": "a Codex close whose save fails, then one whose save is unknown, then one saved while Codex refuses to release and reports activity",
        "expect": "the answers are not closed, unknown and closed; the saved close is never undone"
      },
      {
        "given": "each of the five kinds of Codex request, from the current turn and from an old one",
        "expect": "exactly one reply in the form that grants nothing; only the turn that asked is interrupted"
      },
      {
        "given": "a paired client resolving a permission request before and after the Router could have replied",
        "expect": "resolved elsewhere in the first order, unattributable in the second, never recorded as approved"
      },
      {
        "given": "a controller replaced while a caller watches the session",
        "expect": "the watcher sees a restart of the stream, not continuous history"
      }
    ],
    "checks": [
      "mac-cutover/R13",
      "R15",
      "R16",
      "R20",
      "R25",
      "R35"
    ]
  }),
    defineCheck({
    "id": "V4",
    "title": "A debug install observed from outside, by script",
    "statement": "Verification script",
    "journey": "A debug install observed from outside, by script",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the install command run once on a clean debug root",
        "expect": "both programs are running and the parent of each is the service manager"
      },
      {
        "given": "each program started by hand, alone, in either order",
        "expect": "it answers healthy and does its work"
      },
      {
        "given": "every Host command run without the agreed words on an install marked production",
        "expect": "no process of ours changes"
      },
      {
        "given": "the debug root after install",
        "expect": "the interface answers on its socket and on loopback; no ACP socket, no app-server-shaped socket and no listener on another address exist; the two bridge commands are not commands"
      },
      {
        "given": "the same calls from the command-line tool on the socket and from an agent on loopback",
        "expect": "the same answers, and each per-call refusal sends nothing to an agent program"
      },
      {
        "given": "a Claude session on the debug Router",
        "expect": "its skills and commands are listed, a skill runs as a skill, folder trust is answered and an effort the model does not offer is refused"
      },
      {
        "given": "the existing journeys for start, resume, prompt, steer, interrupt and restore on each harness kind",
        "expect": "each returns what it returned before this work"
      },
      {
        "given": "the same Host commands run against a recording implementation of service registration",
        "expect": "the same calls in the same order"
      }
    ],
    "checks": [
      "mac-cutover/R1",
      "mac-cutover/R3",
      "mac-cutover/R4",
      "mac-cutover/R6",
      "mac-cutover/R7",
      "mac-cutover/R8",
      "mac-cutover/R9",
      "mac-cutover/R10",
      "mac-cutover/R11",
      "mac-cutover/R12",
      "R22",
      "R32",
      "mac-cutover/R34",
      "mac-cutover/R37"
    ]
  }),
    defineRule({
    "id": "R42",
    "title": "The controller reaches a harness only through traits every harness can implement truthfully",
    "statement": "Everything the deciding code asks of a harness is one call on traits that live in a crate neither the controller nor any harness owns. Each call has a meaning every harness has and a closed set of answers; where a call asks for something a harness may not be able to do (close, exact steer, exact cancel, a native queue, a setting), \"not offered\" is one of them. A call either is decided on the spot under the provider's lock, or starts work whose answer has room set aside before the call and arrives stamped with the exact owner, run and attempt. Activation is decided on the spot and cannot fail; a stream lost afterwards is reported as a fact, which retires the exact run if it is live and is ignored if it is already closing, as today. A prompt, steer, cancel or explicit setting is published to a harness's writer only by being taken from the shared send ledger, inside that provider's own lock, in the order: offer still open, route live, target matches, writer room reserved, still wanted (an explicit setting only), recorded as taken, turn eligible for callbacks (a new turn only), published. After a controller task fails, one operation withdraws that owner's open offers and returns the proof of what was taken, saying whether the ledger was kept or is unavailable; only a kept ledger with no take supports \"not sent\". A request from a harness is answered once, by the provider that holds it, under the exact scope it was admitted with, and each kind of ACP request keeps the answer it gets today. The answer to a setting already sent stays deliverable after its run is retired, while that request can still be answered, and frees a hold only if that exact attempt still owns it. No fact names more than the harness knows: taken by the writer, received by the harness, running, ended, applied and closed are separate facts. For Claude and Cursor the deciding code's decisions and every answer at the interface are unchanged. Not promised: that Codex or the Claude SDK offer exact cancel, exact steer or a native queue; those are \"not offered\" or \"unknown\" until proven against the real program.",
    "governedBy": [
      "D26"
    ],
    "serves": [
      "N4"
    ]
  }),
    defineCheck({
    "id": "V9",
    "title": "The send rule, recovery, go-live and two scripted harnesses, each at its real boundary",
    "statement": "The send rule, recovery, go-live and two scripted harnesses, each at its real boundary",
    "journey": "The send rule, recovery, go-live and two scripted harnesses, each at its real boundary",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "generated orders of offer, take, withdraw and give-up over the ledger alone",
        "expect": "a withdrawn or stale offer never returns its frame, a second take returns none, an ended authorization cannot be offered again, and one owner's give-up touches no other owner's entries"
      },
      {
        "given": "the real ACP transport with a counting writer, with a close, an admit-again and a take-back each made to try for the lock just before and just after the writer's room is reserved, the setting no longer wanted between reserve and record, the writer full and then stopped for each kind of work, a callback for the new turn arriving straight after a successful take and while the work is only offered, the approval failing to set up, and the offer failing after the approval was set up",
        "expect": "the competing operation waits until the take is finished; the writer receives exactly the frames that were taken; the callback is accepted and finds its approval only after a successful take; a prompt, steer or setting stays offered when the writer has no room and a cancel is withdrawn at once; no approval is left behind by a prompt that was never sent; nothing unwanted is written"
      },
      {
        "given": "a controller task that fails after a take and before it records the answer, with a second replacement competing, through the real replacement path; and the same with the connection's state gone",
        "expect": "the taken input settles as unknown and an input never taken as not sent; after the give-up no offer of the old owner can be taken and the old writer is handed no new frame, while a frame already taken stays the writer's; the store's clean-up is queued ahead of the replacement's store work; exactly one replacement wins; with the state gone nothing settles as not sent"
      },
      {
        "given": "a scripted harness reporting something running that credits no request while a request waits, repeated with an event from a stale run and with a request scoped to the session",
        "expect": "the interface shows it running, the waiting request has not begun and stays uncredited throughout, and a later exact completion settles the right request"
      },
      {
        "given": "through the ACP provider with a policy double: a request for the eligible turn, for a retired turn, with two possible owners, naming an unseen tool with exactly one eligible turn, an exact duplicate, and the same request id under a different method; then a cancel whose wait runs out with one request unanswered",
        "expect": "only the placeable requests reach the policy; each answer is written once and is the one that kind gets today; the controller receives the exact unanswered list with the cancel"
      },
      {
        "given": "an agent that uses ACP's older mode call and acknowledges a change to Auto without a readback",
        "expect": "the automatic grant that follows is the one today's build gives"
      },
      {
        "given": "a second create that returns a taken id; a create whose id was adopted and whose configuring then fails; and the existing restore cases: close and connection loss before the load answer and while each setting waits, the mode time limit tied with its answer, both readiness failures",
        "expect": "the collision is refused before any configure; the failed configure settles as created at the harness with configuring failed; every restore case settles as it does today with its exact attempt stamp"
      },
      {
        "given": "the dependency comparison on the real shipping graph and the test graph, with a provider added to the controller's dependencies and with a provider made to depend on the controller through a third crate",
        "expect": "the build refuses both"
      },
      {
        "given": "a scripted harness that only ever says \"received\", answers a setting with nothing, does not offer close and answers an interrupt after the turn ended normally, driven through the controller's real entry and settlement",
        "expect": "the interface and the store never show started, applied, closed or interrupted on that evidence, and nothing waits forever for a fact that harness never sends"
      },
      {
        "given": "a scripted harness that answers several inputs with one response, reports running with no turn id, and loses its bridge after the writer took a message",
        "expect": "each input is credited exactly, no turn is invented, and nothing is reported not sent after the bridge was lost"
      },
      {
        "given": "through the ACP provider, a load that replays history and then live events arriving before the open answers, between ready and activate, and just after, with the room for streamed events exhausted, a request arriving in each window, and an event from an earlier run",
        "expect": "the replayed history in the first commit, each live event once and in order after it, the earlier run's event not forwarded, each request answered as its kind is answered today, nothing granted before the accepted settings are in force, and the controller's task never blocked"
      },
      {
        "given": "the stream reported lost after go-live with a caller's success already told and a prompt waiting to be taken; the stream reported lost while a close waits for its answer on a connection still up, and the answer then confirming the close; and the connection itself lost during a close",
        "expect": "for the live run: that exact run is retired, the success is not taken back, the waiting prompt settles by the usual rules and is never given to the writer; for the closing run: the interface and the event hub show the session closed, as today; for the lost connection: the close settles by its time limit, as today"
      },
      {
        "given": "through the ACP provider, a form arriving with a running turn's approval in place and without one, then the turn replaced while the form waits",
        "expect": "the agent receives what it receives today each time, the form joins only that turn's wait, and the cancel that follows a refusal reaches only the turn it was for"
      },
      {
        "given": "a mode answer for a run that has since been retired and replaced, arriving through the moved path",
        "expect": "it frees the old attempt's hold and leaves the new run's settings untouched"
      },
      {
        "given": "the named journeys on the debug Router with Claude on Haiku and Cursor on Grok: create and prompt, cancel, change a setting, saved mode across a restart, reopen with no answer, close",
        "expect": "each returns what it returned before this work, with a refusal where the agent does not offer steer or close"
      }
    ],
    "checks": [
      "R42"
    ]
  }),
    defineRule({
    "id": "R43",
    "title": "The ACP harness names no agent; agents are parameterized",
    "statement": "The ACP harness names no agent and takes built-in or configured agents as parameters.",
    "governedBy": [
      "D82"
    ],
    "serves": [
      "N4"
    ]
  }),
    defineRealization({
    "id": "M1",
    "title": "Parameterized ACP harness adapter",
    "statement": "The ACP harness accepts a built-in or configured agent parameter and names no agent in its own code.",
    "realizes": "R43",
    "governedBy": [
      "D82"
    ]
  }),
    defineCheck({
    "id": "V10",
    "title": "Parameterized ACP harness, Antigravity on Neon, and config-only agent",
    "statement": "ACP harness names no agent, runs built-in Antigravity on Neon with steer checked, and runs a config-only scripted agent.",
    "journey": "Parameterized ACP harness, Antigravity on Neon, and config-only agent",
    "unverified": "Not run; earlier 1.5.18 real-session probes ran on Hydrogen Low, observed -32601 method-not-found on the Router-specific steer RPC, saw HTTP MCP transport capability unadvertised in that hello (triggering the Router HTTP injection gate), and observed stdio MCP injection.",
    "cases": [
      {
        "given": "a build and source check of the ACP harness crate",
        "expect": "the ACP harness crate names no built-in agent (Claude, Cursor, or Antigravity) and takes agent specifics only by parameter"
      },
      {
        "given": "built-in Antigravity launched over ACP on its Neon model (distinct from earlier Hydrogen Low 1.5.18 probes), opening a session and answering one real prompt",
        "expect": "Antigravity opens the session on Neon, re-applies Neon across session load, receives Router MCP via stdio injection, and answers the prompt"
      },
      {
        "given": "a steer sent to an eligible running Antigravity turn on Neon",
        "expect": "the steer succeeds on the original running turn without interrupting or cutting the answer short"
      },
      {
        "given": "a steer sent when no turn is running, or to a configured agent that does not support steering",
        "expect": "nothing is queued or substituted; the caller receives an explicit refusal with the reason and valid state transitions"
      },
      {
        "given": "a configuration-only scripted ACP agent run with zero changes inside the ACP harness crate",
        "expect": "the configured agent opens a session, answers one prompt, and answers not-offered for undeclared extensions"
      }
    ],
    "checks": [
      "R43"
    ]
  }),
  ],
});
