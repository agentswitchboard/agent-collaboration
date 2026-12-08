import { defineDesign, defineNeed, defineRule, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  pages: [
    { "id": "overview", "title": "The Mac cutover", "href": "overview.html", "icon": "file" },
    { "id": "home", "title": "The Mac cutover: one interface, the old Mac retired", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "del-09", "title": "DEL-09: the interface's types", "href": "../2026-11-mac-side/del-09-door-types.html", "icon": "code" }
  ],
  mapGroups: [],
  records: [
    defineNeed({
    "id": "N1",
    "title": "After one install the programs run, and come back by themselves",
    "statement": "After one install command on a machine, the Router side runs at start-up and returns after a crash without anyone acting, and a program the owner stopped stays stopped."
  }),
    defineRule({
    "id": "R1",
    "title": "After install both programs run, and again after the next login",
    "statement": "When the install command has finished, both programs are running, and they are running again after the next login of the installing user with no command given, unless one was stopped on purpose.",
    "governedBy": [
      "D1",
      "D5"
    ],
    "reliesOn": [
      "A1"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R2",
    "title": "A crash comes back; a deliberate stop stays stopped",
    "statement": "A program whose process ends without a stop command is running again without any action by us. A program stopped by the stop command is not started again by a crash, a login or any command other than start.",
    "governedBy": [
      "D4"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R3",
    "title": "Each program runs alone, whatever started it",
    "statement": "Each program runs correctly when started by anything, given only its settings files, with no other program of ours running.",
    "governedBy": [
      "D1",
      "D3"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R4",
    "title": "Two long-running programs, and commands that exit",
    "statement": "After install the only long-running processes of ours are the two programs and the agent programs the session program started. Every Host command does its work and exits.",
    "governedBy": [
      "D2"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R5",
    "title": "Putting a version in place never changes which version runs",
    "statement": "A program started again after its process ended runs the version that was active before.",
    "governedBy": [
      "D4"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R6",
    "title": "Only an explicit command changes the version or stops a program",
    "statement": "The active version changes only by the upgrade command, and on the production install such a command is refused unless given with the agreed words.",
    "governedBy": [
      "D4"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R7",
    "title": "Status reports the four states and changes nothing",
    "statement": "The status command reports for each program which of its four states it is in, its version and whether it answers healthy, then exits.",
    "governedBy": [
      "D2",
      "D4"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R8",
    "title": "A program behaves the same under any service manager",
    "statement": "A program behaves the same whichever system registered and started it.",
    "governedBy": [
      "D3"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R9",
    "title": "Three isolated stateless MCP endpoints and one unified CLI, on the owner-only socket and loopback",
    "statement": "One Router serves /mcp/session, /mcp/coordination, and /mcp/workspace (ServiceManifest v4, legacy /mcp 404) with one unified agent-collaboration CLI, serving no new requests while central is unreachable.",
    "governedBy": [
      "D35",
      "harness-contract/D7",
      "sessions/Q3",
      "initiative/D46"
    ],
    "reliesOn": [
      "A7"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R10",
    "title": "The two bridge commands do not exist",
    "statement": "agent-collaboration native and agent-collaboration acp do not exist, and no command of ours starts a Codex terminal client connected to the Router.",
    "governedBy": [
      "harness-contract/D7"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R11",
    "title": "Every call fails closed without admission, keeping shape and target checks",
    "statement": "Every call fails closed without caller admission per R43 and D34, keeping shape, target, operation-id, and generation checks without the legacy creator or approver copy removed by sessions/D76.",
    "governedBy": [
      "D35",
      "D34",
      "sessions/D76"
    ],
    "reliesOn": [
      "A7"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R12",
    "title": "Nothing accepts a connection from another machine",
    "statement": "Nothing of ours accepts a connection from another machine, and no command of ours exposes anything over Tailscale.",
    "governedBy": [
      "D8"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R13",
    "title": "Ordered events for every harness kind, with gaps shown",
    "statement": "A caller watching a session through the interface receives its events in order for every harness kind, Codex included. A gap or a controller replacement is shown, never hidden.",
    "governedBy": [
      "harness-contract/D7"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R27",
    "title": "The Host code unit uses no session code",
    "statement": "The code unit for the Host commands uses no code unit that holds session, interface, event, store or provider code, and the command-line tool uses no code unit of a service.",
    "governedBy": [
      "D2"
    ],
    "serves": [
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R29",
    "title": "collaboration-runtime does not exist",
    "statement": "Each job it held that survives is in a code unit named for that job.",
    "governedBy": [
      "mac-foundation/D16"
    ],
    "serves": [
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R30",
    "title": "The names",
    "statement": "switchboard-router, switchboard-router-host, switchboard-router-cli and the harness provider proxy. Installed command names, the Homebrew formula and the signing names are unchanged by this work.",
    "governedBy": [
      "D10"
    ],
    "serves": [
      "mac-foundation/N5"
    ]
  }),
    defineRule({
    "id": "R33",
    "title": "A request for a session that does not exist is refused at once",
    "statement": "A request or a message for a session this Router does not have is refused with a no-such-session answer. Nothing is saved or held for it.",
    "governedBy": [
      "initiative/D1"
    ],
    "serves": [
      "harness-contract/N3"
    ]
  }),
    defineRule({
    "id": "R34",
    "title": "Claude's skills, commands, folder trust and effort at the interface",
    "statement": "Through the interface a caller can list a Claude session's skills and commands, invoke a skill as a skill, answer folder trust and set an effort the current model offers. Until all four work the app-server-shaped interface is not removed.",
    "governedBy": [
      "D18",
      "harness-contract/D7"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R37",
    "title": "What Phase 2 needs from the Router is named and owned",
    "statement": "The interface's answers for sessions, views, questions and the model list, the settings offers, and a versioned contract with the terminal client are named with an owner and are not built here.",
    "governedBy": [
      "harness-contract/D7"
    ],
    "serves": [
      "mac-foundation/N2"
    ]
  }),
    defineRule({
    "id": "R41",
    "title": "One session address on the Mac, in a crate that holds types only (superseded by R43)",
    "statement": "Superseded by R43 (which refuses the three-part address everywhere under sessions/D28 and initiative/D6); historical rule: On the Mac, the Router's id, an endpoint name, a session id, the Router-and-endpoint pair and a session's address are each one Rust type, in the crate switchboard-ids, which holds types and their checks, uses none of our other crates, reads no clock and cannot make a new value. Every value accepted or refused today is accepted or refused the same way, and the JSON written is the same. What changes for a reader of the published shapes or of a refusal is exactly what the design page lists.",
    "governedBy": [
      "mac-foundation/D25",
      "sessions/D28",
      "initiative/D6"
    ],
    "reliesOn": [
      "A8"
    ],
    "serves": [
      "mac-foundation/N5",
      "mac-foundation/N2"
    ]
  }),
    defineCheck({
    "id": "V8",
    "title": "One address type accepts, refuses and writes exactly what the two did",
    "statement": "One address type accepts, refuses and writes exactly what the two did",
    "journey": "One address type accepts, refuses and writes exactly what the two did",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a list of inputs run through both old sets before the change, with each outcome written down (every UUID version and variant, all-zero and all-f, upper case, wrong length, misplaced hyphens; endpoint names at 1, 64 and 65 characters and with each forbidden character; session ids at 1, 4096 and 4097 bytes, multi-byte text, a zero byte; whole addresses with a field missing, a field added, a number for an id), then run through the one type",
        "expect": "the one type gives the written-down outcome for every input"
      },
      {
        "given": "real results of the interface's tools and real board records that contain addresses, saved before the change, read and written back after it",
        "expect": "byte-identical"
      },
      {
        "given": "the shapes captured after DEL-08 and before this change (each interface tool's request, result, refusal and notifications; the manifest; the command-line outputs; the board's tools; the fleet and central shape files), each with an expected shape prepared separately by applying the design page's list to the capture; then the shapes generated after the change",
        "expect": "each generated shape equals its expected one, including the Host's run still on the general UUID definition and a tool that named both old sets now having one address definition"
      },
      {
        "given": "a malformed Router id, endpoint name and session id sent to an interface tool",
        "expect": "the text copy of each refusal, read as an object, equals its structured copy; both equal the reply captured before except for the message, which is the new wording in both; the command-line paths that print their own wording print the same"
      },
      {
        "given": "a test on the real signatures that takes the session address out of an interface request and hands the same value to the hub's attach and the store's lookup; and three programs that import one of the five types from the protocol crate, the board's crate and the event crate's re-export",
        "expect": "the first compiles and the three do not"
      },
      {
        "given": "switchboard-ids under the closed dependency comparison with an empty list, the library-reach check with the UUID clock feature, an async runtime and a database library added, a build by itself outside the workspace, and a build for wasm32-unknown-unknown",
        "expect": "the made-up graphs are refused and both builds succeed"
      },
      {
        "given": "the names of the test cases per crate and per feature before and after; and one journey on the debug Router with Claude on Haiku: create, prompt, watch, then the Host stopped and started on the same root",
        "expect": "every case is present and passes, and after the restart the session is listed as saved"
      }
    ],
    "checks": [
      "R41"
    ]
  }),
    defineRule({
    "id": "R43",
    "title": "A client reads a session through types-only crates, under three reading rules",
    "statement": "A session is named by machine id and session id, in one identifier crate shared with central. The requests, replies, events and stream records a client needs to inspect, load and watch a session are types in crates that hold types and their checks only, so a client can depend on them without logic, a runtime, SQL, the MCP server or a harness. Inspect reports ready to watch, saved but not loaded, or unavailable with a reason. Watching never creates or loads a session; load is a separate admitted request. A watch fixes one point for kept history, live events and what is pending; until the approval authority supplies the pending list, the watch says pending approvals are unavailable. A caller that is refused learns nothing about the session. The three-part address is refused wherever it could appear. Nothing reads or accepts an old form.",
    "governedBy": [
      "mac-foundation/D25",
      "sessions/D28",
      "D29",
      "D34",
      "initiative/D6"
    ],
    "serves": [
      "mac-foundation/N5",
      "mac-foundation/N2"
    ]
  }),
    defineCheck({
    "id": "V10",
    "title": "An admitted direct /mcp/session caller opens and watches a freshly registered session through the new types",
    "statement": "An admitted direct /mcp/session caller proves Router endpoint serving, M2 admission, and three-part refusal before downstream live daemon/TUI integration (real Phase 2 TUI + daemon journey is owned by daemon-gateway-tui/DEL-02 V2)",
    "journey": "Direct admitted /mcp/session client on the debug Router; mandatory real Phase 2 TUI + agentstudio-daemon live journey runs in daemon-gateway-tui/DEL-02 (V2) after DEL-15 acceptance",
    "unverified": "Not yet built; gated on mac-cutover/DEL-11, sessions/DEL-03, and approvals/DEL-08 (D34, D104).",
    "cases": [
      {
        "given": "an admitted direct /mcp/session caller, on a debug Router, attaching to a freshly registered Claude session (Haiku) that has one earlier exchange, then one new prompt sent from the command line",
        "expect": "the earlier exchange before exactly one end-of-history marker, the new exchange after it, each record once and in order, every record valid against the published schema"
      },
      {
        "given": "the same admitted direct caller detaching and attaching again with its last position, then with a position from before a Host restart, then with a position for another session",
        "expect": "the first resumes with no record repeated or lost; the second and third are each answered with one start-again record and no session record; no session is created by any of the three"
      },
      {
        "given": "inspect and watch on a session that is saved but not loaded, and then a load request followed by a watch",
        "expect": "inspect and the first watch report saved but not loaded and the agent program is not started; after the load the watch delivers history and the marker"
      },
      {
        "given": "a caller that is not admitted for the session, and a request that names a session by the three-part form, including the form nested inside a position",
        "expect": "the first gets a refusal that carries no session view, setting or event; each of the others is refused as an unknown shape before any lookup"
      },
      {
        "given": "a small crate outside the workspace graph that depends on exactly the three types crates, built for the host and for wasm32-unknown-unknown; and the dependency comparison with a runtime, a database library, the MCP server and a harness crate added to each of the three in turn",
        "expect": "the small crate builds both ways, and each made-up graph is refused with the edge named"
      },
      {
        "given": "every example in the published schema decoded by the Rust types and written back, and every Rust-serialized example validated by the published schema, including a position larger than 2 to the power 53",
        "expect": "each round trip is byte-identical and the large position is read as the same number on both sides"
      }
    ],
    "checks": [
      "R43"
    ]
  }),
    defineCheck({
    "id": "V12",
    "title": "The private identifier, load request and position types read and write exactly, and depend on nothing with logic",
    "statement": "The private identifier, load request and position types read and write exactly, and depend on nothing with logic",
    "journey": "The private identifier, load request and position types read and write exactly, and depend on nothing with logic",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "fixed literal JSON texts for the pair, an operation id, a load request, a load query, a position and a fresh and a resumed watch start, written by hand and not produced by the types",
        "expect": "each reads to the expected value and writes back to the same text, byte for byte"
      },
      {
        "given": "the same texts with: a three-part address, an extra field at the top and nested, an operation id in upper case, of UUID version 4 and of the wrong variant, a position or epoch as a JSON number, with a leading zero, empty, and one above the largest value, a frame ordinal of zero and one above its bound, a session id of 4096 and of 4097 bytes",
        "expect": "the boundary values that are allowed read. A bad value (id, position, epoch, ordinal, session id) is refused by its checked constructor with the exact typed error variant named in the test, and the same text on the wire is refused carrying that error. A bad shape (extra, missing or three-part) is refused by the strict reader, naming the field. A reader weakened to accept any one of them fails its test at an assertion"
      },
      {
        "given": "each crate added, and central's identifier crate, with their declared and resolved dependencies listed by kind for the native, wasm and schema-generating builds, and one made-up edge to a crate with logic",
        "expect": "only the allowed edges; the made-up edge is refused naming it; central's own native, wasm and export builds and its identifier tests pass unchanged"
      }
    ],
    "checks": [
      "R43"
    ]
  }),
    defineNeed({
    "id": "U1",
    "title": "One id names a Router install, kept in the Router's database",
    "statement": "One id names a Router install, everywhere, and it is a UUIDv7 kept in the Router's database."
  }),
    defineNeed({
    "id": "U2",
    "title": "A session has a portable Central identity plus a current machine attachment address",
    "statement": "A session carries a portable central_session_id identity separated from its mutable current host attachment (current_machine_id, current_agent_session_id) per initiative/D111; a caller on the same Mac may leave the machine out for a local session."
  }),
    defineNeed({
    "id": "U11",
    "title": "Separated Mac databases: credentials.sqlite for auth, core DB for queues, provider DB for ops/metadata",
    "statement": "Per initiative/D110, encrypted Central auth material (machine_identity + universal session_credentials) lives exclusively in dedicated chmod 0600 credentials.sqlite, separate from queues in machine_local.sqlite, ACP launch/ops metadata in provider-operations.sqlite, model proxy, UI preferences, and M3 session content."
  }),
    defineNeed({
    "id": "U12",
    "title": "A cutover, not an upgrade",
    "statement": "This is a cutover, not an upgrade: a fresh identity, old Router state backed up and not read."
  }),
    defineNeed({
    "id": "U15",
    "title": "The old Mac storage is deleted before the new is built",
    "statement": "The old Mac storage this replaces is deleted before the new is built."
  }),
    defineRule({
    "id": "R44",
    "title": "One machine id per Router install",
    "statement": "A Router install has exactly one machine id, a UUIDv7. It survives restarts. No other id names the install anywhere a caller or central can see.",
    "serves": [
      "U1"
    ]
  }),
    defineRule({
    "id": "R45",
    "title": "A new Router mints its id and reads no old identity",
    "statement": "A Router that has no machine id creates one on first start and reads no earlier identity file or old Router state.",
    "serves": [
      "U12"
    ]
  }),
    defineRule({
    "id": "R46",
    "title": "A session address names its current host attachment alongside portable central_session_id",
    "statement": "Per initiative/D111, portable central_session_id identity is separated from a session's mutable current host attachment (current_machine_id, current_agent_session_id). On the Mac, a caller may give only a session id to mean \"on my own Mac\" for a session currently attached there.",
    "governedBy": [
      "initiative/D111"
    ],
    "serves": [
      "U2"
    ]
  }),
    defineRule({
    "id": "R47",
    "title": "An unknown or doubly-known session is refused for good",
    "statement": "A recipient Router that cannot find the session id among its sessions, or finds it under more than one provider, refuses the message for good with that reason, and the sender is told.",
    "serves": [
      "U2",
      "messages/U8"
    ]
  }),
    defineRule({
    "id": "R24",
    "title": "Five M2 database files on a Mac after the cutover (dedicated credentials.sqlite per D110; M3 content DB separate)",
    "statement": "Per initiative/D110, an M2 Mac holds five database files with strict separation: dedicated chmod 0600 credentials.sqlite (machine_identity + universal session_credentials), machine_local.sqlite (delivery queues only, zero secrets), provider-operations.sqlite (ACP metadata/ops only, zero secrets), provider-proxy.sqlite, and agent-proxy-ui.sqlite (with M3 session content stored separately).",
    "governedBy": [
      "initiative/D110"
    ],
    "serves": [
      "U11",
      "U15"
    ]
  }),
    defineRule({
    "id": "R25",
    "title": "Every core table is prefixed with its concern",
    "statement": "Every table in the core database has a name beginning with its concern.",
    "serves": [
      "U11"
    ]
  }),
    defineCheck({
    "id": "V1",
    "title": "Identity and addressing",
    "statement": "What decides pass or fail for each rule, as the specification of 19 November states it.",
    "journey": "Identity and addressing",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "rule R44: One machine id per Router install",
        "expect": "Every surface that shows an install's id shows the same value across a restart; no surface shows a second id or a v4"
      },
      {
        "given": "rule R45: A new Router mints its id and reads no old identity",
        "expect": "Start a Router beside old identity files: its id is new and the old files are unread and unchanged"
      },
      {
        "given": "rule R46: An address is a machine id plus a session id",
        "expect": "A send to (machine, session) and a send to (local, session) on the same Mac reach the same session"
      },
      {
        "given": "rule R47: An unknown or doubly-known session is refused for good",
        "expect": "A send to an unknown session and a send to a doubly-known session each end as refused with the matching reason"
      }
    ],
    "checks": [
      "R44",
      "R45",
      "R46",
      "R47"
    ]
  }),
    defineCheck({
    "id": "V13",
    "title": "What the Mac stores",
    "statement": "Storage on a fresh install. Moved here on 28 November 2026 from the link project's check V4, where these two cases sat beside the connection's cases and kept the link driver from being recorded as accepted.",
    "journey": "What the Mac stores",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "rule R24: Five M2 database files on a Mac after the cutover (including dedicated chmod 0600 credentials.sqlite per initiative/D110; M3 event-log DB separate)",
        "expect": "List the Router's data directory on a fresh install after every tool has run; credentials.sqlite has mode 0600 and owns machine_identity + universal session_credentials while machine_local.sqlite (queues only) and provider-operations.sqlite (metadata/ops only) contain zero auth secrets"
      },
      {
        "given": "rule R24, the same listing read for anything outside the five M2 database files (credentials.sqlite, machine_local.sqlite, provider-operations.sqlite, provider-proxy.sqlite, agent-proxy-ui.sqlite)",
        "expect": "Nothing else: no file of the old boards, journal, mail or identity is present"
      },
      {
        "given": "rule R25: Every core table is prefixed with its concern",
        "expect": "Read the table list"
      }
    ],
    "checks": [
      "R24",
      "R25"
    ]
  }),
    defineRule({
    "id": "R48",
    "title": "Thin domain port crates isolate MCP endpoints and detach subsystems from collaboration-protocol",
    "statement": "Thin domain port crates central-tool-port, switchboard-coordination-ports, and switchboard-workspace-ports isolate the three MCP endpoints acyclically, detach switchboard-message-system and REAL_TEST_DEV from collaboration-protocol, and require workspaceId on workspace request_status.",
    "governedBy": [
      "D35"
    ],
    "serves": [
      "mac-foundation/N2",
      "mac-foundation/N5"
    ]
  }),
    defineCheck({
    "id": "V14",
    "title": "Three isolated MCP endpoints, acyclic thin port crates, and all 8 seams verified",
    "statement": "Served MCP, compiled CLI, architecture checks, and seam tests prove the three endpoints, legacy /mcp 404, acyclic domain ports, and all 8 updated seams.",
    "journey": "index.html#DEL-14",
    "unverified": "Not yet built; pulled into M1 per Review 84ee4b49 Option 3B.",
    "cases": [
      {
        "given": "requests sent to /mcp/session, /mcp/coordination, /mcp/workspace, and legacy /mcp on the served Router",
        "expect": "each endpoint exposes only its own tool family under ServiceManifest v4 and legacy /mcp returns 404"
      },
      {
        "given": "agent-collaboration CLI commands spanning session, coordination, and workspace groups",
        "expect": "one unified CLI routes each command group to its owning MCP endpoint and request_status on /mcp/workspace refuses calls missing workspaceId"
      },
      {
        "given": "cargo workspace dependency graph and module-cycle checks for central-tool-port, switchboard-coordination-ports, switchboard-workspace-ports, switchboard-message-system, and REAL_TEST_DEV",
        "expect": "shared refusal and status leaf enums keep the crate graph acyclic and neither switchboard-message-system nor REAL_TEST_DEV depends on collaboration-protocol"
      },
      {
        "given": "all 8 host, client, provider, and inventory seams exercised against the split endpoints",
        "expect": "every seam connects to its owning endpoint with zero legacy /mcp fallback"
      }
    ],
    "checks": [
      "R9",
      "R48"
    ]
  }),
  ],
});
