import { defineDesign, defineRule, defineCheck, defineNeed } from './design-sdk.generated.ts';

export default defineDesign({
  acceptances: [{
      "deliverableId": "DEL-18",
      "build": "c36c774de4a97ea9c09dc866b6b0aaef29210aa0",
      "evidence": "index.html#DEL-18"
    }, {
      "deliverableId": "DEL-03",
      "build": "c6d8efdd9b43ddb6303c2cb0c873412903d07e44",
      "evidence": "index.html#DEL-03"
    }, {
      "deliverableId": "DEL-01",
      "build": "8711b304499a3ece455319816289433ab874aa1c",
      "evidence": "index.html#DEL-01"
    }, {
      "deliverableId": "DEL-02",
      "build": "0d5ca72145eaddecb17d39f23dd0ab38cda4d728",
      "evidence": "index.html#DEL-02"
    }, {
      "deliverableId": "DEL-09",
      "build": "1eeeccbbaf6143b0debd421e29cd8f1e7556fe73",
      "evidence": "index.html#DEL-09"
    }, {
      "deliverableId": "DEL-12",
      "build": "c7d5e0f633ee0bc30b459e771f62cef2a758d596",
      "evidence": "index.html#DEL-12"
    }, {
      "deliverableId": "DEL-11",
      "build": "a0eddf519dffa3a074d1bd6ddff296785bfcb46a",
      "evidence": "index.html#DEL-11"
    }, {
      "deliverableId": "DEL-10",
      "build": "cdbd0564d216a949d44e4f7c360a9c9be70f323f",
      "evidence": "index.html#DEL-10"
    }, {
      "deliverableId": "DEL-07",
      "build": "ea77e7b9fa48c89a2addae097bbadfd71be369fb",
      "evidence": "index.html#DEL-07"
    }, {
      "deliverableId": "DEL-08",
      "build": "d788c13f4fb9be7d33e9b46c0eeed5d3589792a0",
      "evidence": "index.html#DEL-08"
    }, {
      "deliverableId": "DEL-06",
      "build": "0f128fae3c7364aecfb39514a9fb3a47f6259d5a",
      "evidence": "index.html#DEL-06"
    }, {
      "deliverableId": "DEL-13",
      "build": "0371f19526eb8c5ff7c480bd0e659aff11b3b0e2",
      "evidence": "index.html#DEL-13"
    }, {
      "deliverableId": "DEL-14",
      "build": "aa3bfb717afbe8b44889cad1c297c4602a756f26",
      "evidence": "index.html#DEL-14"
    }, {
      "deliverableId": "DEL-15",
      "build": "bec53e4da3b6fd4012e4bf450a2e6c487af61f8e",
      "evidence": "index.html#DEL-15"
    }, {
      "deliverableId": "DEL-17",
      "build": "33e445dbb5351ca94fb94bb2da24bb8f4116aaa3",
      "evidence": "index.html#DEL-17"
    }, {
      "deliverableId": "DEL-16",
      "build": "5965c24b97eaa6d8b3e7a92a61ffcc919b6156f3",
      "evidence": "index.html#DEL-16"
    }],
  pages: [
    { "id": "overview", "title": "Central's engine and machine login", "href": "overview.html", "icon": "file" },
    { "id": "home", "title": "Central's engine and machine login", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
  ],
  mapGroups: [],
  records: [
    defineRule({
    "id": "R17",
    "title": "Central tracks receipt phase separately from deadline settlement",
    "statement": "One state machine stores Queued, Delivered, Seen, or Refused plus deadline_settled_at, settles DeliveryNotConfirmed or DeliveredSeenNotConfirmed at deadline, and lets late receipts update evidence without queueing a second outcome.",
    "governedBy": [
      "D17",
      "D18",
      "initiative/D8"
    ],
    "serves": [
      "messages/N1"
    ]
  }),
    defineCheck({
    "id": "V16",
    "title": "Generated message lifecycles against a separately written oracle",
    "statement": "Generated sequences of offers, receipts, repeats, and deadline steps run through central's state machine and storage on both hosts against an independent oracle.",
    "journey": "index.html#DEL-01",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "an offer handed off with 13 minutes 58 seconds left",
        "expect": "the frame carries that duration and never a time of day"
      },
      {
        "given": "a Queued send (including one whose cutoff equals acceptance time) and a Delivered message reaching their deadline",
        "expect": "an already-expired send is never offered; at deadline stored receipt phase stays Queued or Delivered with deadline_settled_at recorded, and central queues one DeliveryNotConfirmed or DeliveredSeenNotConfirmed outcome (NotSeen per initiative/D8, no waiting reason)"
      },
      {
        "given": "a late Seen receipt arriving after deadline_settled_at was recorded on a Delivered message",
        "expect": "central answers Recorded, updates the stored receipt phase to Seen while keeping deadline_settled_at, and preserves the first settled outcome without queueing a second outcome (D17)"
      },
      {
        "given": "a send to an enrolled machine for a session that Mac does not have",
        "expect": "central accepts and offers it; the Router answers with an UnknownSession receipt and the message settles Refused"
      },
      {
        "given": "the same receipt frame sent twice",
        "expect": "the second answer equals the first and the state does not change"
      }
    ],
    "checks": [
      "messages/R1",
      "R17",
      "messages/R4"
    ]
  }),
    defineNeed({
    "id": "N1",
    "title": "Central is built so its behaviour can be proven and kept",
    "statement": "Everything on the path of one message between two Macs runs through central code whose queries are checked by the compiler, whose lifecycles are explicit, and which behaves the same on Cloudflare and on Tokio."
  }),
    defineRule({
    "id": "R1",
    "title": "Every query on the path is checked at compile time",
    "statement": "Each SQL statement a path service runs lives in a file its repository owns and has a compile-time check against the migrated schema. No statement text is built or passed between objects.",
    "governedBy": [
      "D1",
      "D3",
      "D12"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R2",
    "title": "Each lifecycle is a state machine that is the only writer",
    "statement": "The organization stamp, the cached standing, issuer-key retention, machine login and a message each change state only through their own machine. No code writes those states around it.",
    "governedBy": [
      "D3",
      "D4"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R3",
    "title": "Finding the next alarm reads rows in proportion to unfinished work",
    "statement": "Recalculating the next alarm reads at most 330 rows with 50 unfinished rows among 10,000 per table, on both hosts, and returns the same value as the unindexed query.",
    "governedBy": [
      "D2"
    ],
    "reliesOn": [
      "A1"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R4",
    "title": "A close the Mac must act on carries a shared code",
    "statement": "When central closes a link because the machine is revoked, expired or inactive, the close carries a value of one type both sides compile against, and the refusal reaches the Mac before the socket closes.",
    "governedBy": [
      "D5",
      "D6",
      "D7"
    ],
    "reliesOn": [
      "A2"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V1",
    "title": "The compiler and the prepared-query check",
    "statement": "The build and the preparation check against the committed query descriptions.",
    "journey": "The compiler and the prepared-query check",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the committed query descriptions and the migrated schema",
        "expect": "the preparation check exits 0"
      },
      {
        "given": "a column renamed in a migration without its query",
        "expect": "the build fails at that query"
      },
      {
        "given": "a search of the path crates for statement text built at run time",
        "expect": "none outside a checked file"
      }
    ],
    "checks": [
      "R1"
    ]
  }),
    defineCheck({
    "id": "V2",
    "title": "Generated lifecycles on real storage, both hosts, with a rule removed",
    "statement": "Generated sequences against an oracle written apart from the code, on Tokio and Workerd storage, with recorded seeds; removing one rule must fail exactly its test.",
    "journey": "Generated lifecycles on real storage, both hosts, with a rule removed",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "generated stamp, standing and issuer-key sequences on Tokio storage",
        "expect": "every step matches an oracle written apart from the code"
      },
      {
        "given": "the same sequences on Workerd storage",
        "expect": "the same results, with the seed recorded"
      },
      {
        "given": "one rule removed from a machine",
        "expect": "exactly the generated test for that rule fails"
      }
    ],
    "checks": [
      "R2"
    ]
  }),
    defineCheck({
    "id": "V3",
    "title": "Rows read by the alarm statement, measured on both hosts",
    "statement": "A permanent test of rows read, and of equal alarm values with and without the indexes.",
    "journey": "index.html#DEL-02",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "50 unfinished rows among 10,000 per table on Workerd",
        "expect": "at most 330 rows read"
      },
      {
        "given": "the same data with the partial indexes dropped",
        "expect": "the same alarm value and more rows read"
      },
      {
        "given": "no unfinished rows",
        "expect": "no alarm is set"
      }
    ],
    "checks": [
      "R3"
    ]
  }),
    defineCheck({
    "id": "V4",
    "title": "A revoked machine is closed with the code and does not redial",
    "statement": "Observed on each host.",
    "journey": "index.html#DEL-03",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a connected machine revoked by its owner, on Cloudflare",
        "expect": "the close carries the revoked code"
      },
      {
        "given": "the same on Tokio",
        "expect": "the same code"
      },
      {
        "given": "a machine whose token expired",
        "expect": "the expired code, distinct from revoked"
      }
    ],
    "checks": [
      "R4"
    ]
  }),
    defineRule({
    "id": "R6",
    "title": "Names in central's crates say what the thing does",
    "statement": "In a crate this milestone touches, a file, module, type, function, field or variant is named for what it does. A name fixed by a stored column, a serde tag, a wire field, a SQL identifier or another crate's trait keeps its spelling. A rename changes no behaviour.",
    "governedBy": [
      "initiative/D4"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V6",
    "title": "A rename is shown to change names only",
    "statement": "Shown mechanically, not by reading: SQL, prepared-query records, schemas and fixtures byte-identical; the literals of each changed file the same before and after; the same tests present and the same totals passing on both hosts; and a scan for single-word and ruled-out names.",
    "journey": "index.html#DEL-06",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "every SQL file, prepared-query record, schema and fixture before and after",
        "expect": "byte-identical"
      },
      {
        "given": "the string and character literals of each changed Rust file before and after",
        "expect": "the same, with every difference explained"
      },
      {
        "given": "the test inventory and the whole unfiltered suites on both hosts before and after",
        "expect": "the same tests exist and the same totals pass"
      },
      {
        "given": "a scan of the renamed crate for single-word and ruled-out names",
        "expect": "none outside the documented protected names"
      }
    ],
    "checks": [
      "R6"
    ]
  }),
    defineRule({
    "id": "R7",
    "title": "Central's wire types for TypeScript are generated and cannot drift",
    "statement": "The TypeScript types for the internal calls from the authentication service to central (auth-to-central only; no central-to-auth calls and no client routing through the authentication service, per owner ruling people-without-relay/D1 of 28 November 2026) are generated from central's Rust types by Specta at exactly pinned versions, behind a feature production builds do not turn on; the committed file fails a test when it differs from a fresh generation; central's example values are assignable to the generated types under sign-in's strict settings; the JSON Schema still accepts and refuses exactly what it did.",
    "governedBy": [
      "D12",
      "people-without-relay/D1"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V7",
    "title": "The generated types follow the Rust types",
    "statement": "A Rust wire type changed without regenerating fails the drift test. Every example value compiles against its generated type under sign-in's settings, and a value with a wrong field type does not. The JSON Schema accepts every example and refuses every negative after the three reshapes, as before them. No production build contains the export.",
    "journey": "The generated types follow the Rust types",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a Rust wire type changed without regenerating the file",
        "expect": "the drift test fails"
      },
      {
        "given": "every example value assigned to its generated type under sign-in's strict TypeScript settings",
        "expect": "it compiles"
      },
      {
        "given": "a value with a wrong field type assigned to a generated type",
        "expect": "it does not compile"
      },
      {
        "given": "every example and every negative against the JSON Schema after the three reshapes",
        "expect": "every example accepted and every negative refused, as before them"
      },
      {
        "given": "the production builds on both hosts",
        "expect": "neither contains the export or its dependencies"
      }
    ],
    "checks": [
      "R7"
    ]
  }),
    defineRule({
    "id": "R8",
    "title": "Sign-in can list an organization's workspaces",
    "statement": "An owner request signed by sign-in, carried and checked like the existing workspace look-up and needing the same permission, returns every workspace of the organization as the look-up's own row in a stable order, a page of at most 100 at a time with where to continue, or a refusal with an existing reason. It filters nothing by state and adds no new reason.",
    "governedBy": [
      "D9"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineRule({
    "id": "R9",
    "title": "The list of retired attempts never strands a row",
    "statement": "An owner paging through the engine's retired attempts is given every visible one exactly once, whatever hidden kinds are stored among them; a stored kind the code does not know is still reported.",
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V9",
    "title": "The retired-attempt list reaches every visible row",
    "statement": "With a hidden kind stored before a full page, and with one between two visible rows, a walk of the retired attempts returns each visible one exactly once; a stored kind the code does not know is still reported and not skipped; the same on both hosts.",
    "journey": "index.html#DEL-09",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a hidden kind stored before a full page of visible retired attempts",
        "expect": "the walk continues past it and returns every visible one exactly once"
      },
      {
        "given": "a hidden kind stored between two visible retired attempts with a page size of one",
        "expect": "both visible ones are returned, in order"
      },
      {
        "given": "a stored kind the code does not know among them",
        "expect": "reported as today, not skipped"
      },
      {
        "given": "the same walks on Tokio storage and on Workerd storage",
        "expect": "the same rows and the same continuations"
      }
    ],
    "checks": [
      "R9"
    ]
  }),
    defineRule({
    "id": "R10",
    "title": "The no-test-code check covers every central crate and the program that runs",
    "statement": "The check that central's native build holds no test code derives the crates it requires from the dependency graph of the shipping program and scans the program central serve runs from.",
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V10",
    "title": "The no-test-code check, turned red four ways",
    "statement": "A crate reachable from central is required without anyone adding it to a list; and the check fails when a covered crate is built with test support, when a fixture marker is in a covered archive, when a covered crate is missing from the build's records, and when the program scanned is not the one built from the checked archives. It passes on a clean build of the shipping program.",
    "journey": "index.html#DEL-11",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a new workspace crate reachable from central, with no list edited",
        "expect": "the check requires it"
      },
      {
        "given": "a covered crate built with test support, and a fixture marker in a covered archive",
        "expect": "the check fails each time"
      },
      {
        "given": "a covered crate missing from the build's records, and a scanned program not built from the checked archives",
        "expect": "the check fails each time"
      },
      {
        "given": "a clean build of the shipping program",
        "expect": "the check passes and the scanned file is the one central serve runs from"
      }
    ],
    "checks": [
      "R10"
    ]
  }),
    defineRule({
    "id": "R11",
    "title": "A verification test waits for the event it needs, never for a clock",
    "statement": "Tests and the driver in the verification package wait for the event they need; a real-time bound remains only as a guard against a true hang, long enough that load never reaches it, and never decides a passing run.",
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V11",
    "title": "The verification tests give the same result on a loaded machine",
    "statement": "Eight copies of the affected tests run together: main fails some of them and the change fails none; each changed test still fails when the behaviour it checks is broken; a process-table command that really hangs is reported as that command hanging.",
    "journey": "index.html#DEL-12",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "eight copies of the affected tests run together on main and on the change",
        "expect": "main fails some; the change fails none"
      },
      {
        "given": "each changed test with the behaviour it checks broken",
        "expect": "the test fails at its own assertion"
      },
      {
        "given": "a process-table command that really hangs",
        "expect": "reported as that command hanging, not as a missing file"
      }
    ],
    "checks": [
      "R11"
    ]
  }),
    defineRule({
    "id": "R12",
    "title": "Re-checking one direct message's due mark reads that one message",
    "statement": "When central re-checks whether one direct message's mark is still due, it looks that one message up by its id; what it reads does not grow with the number of marks pending, and its answer equals the due view's answer for every stored value.",
    "governedBy": [
      "D2"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V12",
    "title": "The mark re-check reads one message and answers as the due view does",
    "statement": "With 20 marks pending and with 10,000, on each host, the rows read do not grow. For each stored value that can change the answer, the re-check answers as the due view does. With the old statement put back the growth test fails, and with the new statement's arithmetic changed a parity test fails.",
    "journey": "index.html#DEL-14",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the re-check run with 20 marks pending and with 10,000, on each host",
        "expect": "the rows read do not grow"
      },
      {
        "given": "each stored value that can change the answer: an eligible queued or delivered message, a state that is not eligible, a notice, no mark, a malformed mark, an attempt that overrides the time, a retired attempt, a malformed attempt time, the source hold",
        "expect": "the same answer as the due view gives"
      },
      {
        "given": "the old statement put back",
        "expect": "the growth test fails"
      },
      {
        "given": "the new statement's arithmetic changed",
        "expect": "a parity test fails"
      }
    ],
    "checks": [
      "R12"
    ]
  }),
    defineRule({
    "id": "R13",
    "title": "Finding what is due reads only what it returns",
    "statement": "Finding which items are due, and the inputs of the next alarm, read a number of rows that does not grow with what is pending. One table owned by the engine holds a row for every item of the four timed kinds (wakes, schedules, expiring system messages, direct-message marks) and a row for every kind's source control, with the raw time and the effective due time after a failed attempt. It is written only through the engine, in the same transaction as the write that moves it, and equals the computed view row for row. The two older whole-unit producers (notice windows and workspace drains) each contribute one time to the alarm, a stored column of their one owner: with no source control present it is read by one indexed seek on that owner's table, so they are not copied into the table. All of this holds for every time central's writers can store; a stored time the code could not have written is found by the comparison, not by the read, as you accepted when you chose this option.",
    "governedBy": [
      "D10"
    ],
    "serves": [
      "N1"
    ]
  }),
    defineCheck({
    "id": "V13",
    "title": "The due table reads little and never disagrees with the computed view",
    "statement": "With 20 and with 10,000 pending, on each host, each capped list and the alarm inputs return the same non-empty results as the computed view and the rows read do not grow. After every producer write and every attempt or source change, the table holds the same items in the same order as the computed view, with the same alarm decision. With a writer's call removed, a write rolled back or stale work left, the comparison names the row that is extra, missing, at the wrong time or out of order.",
    "journey": "index.html#DEL-15",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "each capped due list and the alarm inputs with 20 and with 10,000 pending, with empty, due and future fixtures, on each host",
        "expect": "the same non-empty results as the computed view and rows read that do not grow with what is pending"
      },
      {
        "given": "generated histories of every producer write and every attempt or source change: retry, retirement, discard, source hold and release, damaged times, the legacy alarm producers",
        "expect": "after each write the table equals the computed view: the same items in the same order, the same alarm decision, provisioning and cutoff intact"
      },
      {
        "given": "each writer with its call to the engine removed in turn; a write rolled back; stale work left behind",
        "expect": "the comparison names the extra, missing, wrong-time or misordered row"
      },
      {
        "given": "the comparison run against a store whose table was changed by hand",
        "expect": "it reports the item that differs"
      }
    ],
    "checks": [
      "R13"
    ]
  }),
    defineCheck({
    "id": "V8",
    "title": "The workspace list, on both hosts",
    "statement": "An organization with no workspaces, one, and several including an archived one each get exactly their rows; an organization with more workspaces than one page gets every one exactly once across its pages, in the same order each time; a request without the permission is refused; a request for another organization sees none of these; a stored row with a state the code does not know is rejected, not passed on.",
    "journey": "index.html#DEL-08",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "an organization with no workspaces, with one, and with several including an archived one",
        "expect": "exactly those rows, each with id, name, description and state, in the same order every time"
      },
      {
        "given": "an organization with more workspaces than one page, walked with the continuation, and a workspace created during the walk",
        "expect": "every workspace that existed at the first page exactly once, in the same order; the new one at most once"
      },
      {
        "given": "a request without the permission",
        "expect": "refused with the existing reason"
      },
      {
        "given": "a request scoped to another organization",
        "expect": "none of this organization's workspaces"
      },
      {
        "given": "a stored workspace row with a state the code does not know",
        "expect": "rejected, not passed on"
      }
    ],
    "checks": [
      "R8"
    ]
  }),
    defineNeed({
    "id": "N2",
    "title": "A person approves a Mac's login through a real sign-in, on each host",
    "statement": "A person signs in to Switchboard with Google or GitHub and a second factor, then approves a Mac's device login for chosen workspaces. The Mac receives machine tokens it can refresh. This works on the Cloudflare pair and on the Tokio pair, with no fixture sign-in."
  }),
    defineRule({
    "id": "R14",
    "title": "Sign-in reads every change record central writes",
    "statement": "Sign-in's reader for central's change records accepts every kind and origin central writes: organizationProvisioned, stampRenewed, workspaceCreated, machineEnrolled, machineRevoked, machineExpired and allowanceChanged; origins signInProvisioning, automatic, person. Under central-path/D7, allowanceChanged is then replaced by its own variant machineAllowanceChanged {machineId, workspaceId, state}: the reader drops the old kind in the same commit that adds the new one, before central emits it. A page with any accepted kind parses, and an unknown kind is malformed.",
    "governedBy": [
      "D13",
      "D7"
    ],
    "serves": [
      "N2"
    ]
  }),
    defineRule({
    "id": "R15",
    "title": "The device-approval page answers each of central's decisions",
    "statement": "Sign-in's device-approval page sends DecideDeviceLogin to central and shows one outcome per DeviceLoginDecision variant, including RequestConflict. An unknown variant is refused, never shown as approval.",
    "governedBy": [
      "D16",
      "D15"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N2"
    ]
  }),
    defineRule({
    "id": "R16",
    "title": "The Node sign-in host reaches central only through its private socket",
    "statement": "On the Tokio pair, sign-in's Node host calls central's private routes only through the absolute Unix socket path in its settings (central-unix-transport.ts). No network address of central is configured or exposed.",
    "governedBy": [
      "D14"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N2"
    ]
  }),
    defineCheck({
    "id": "V14",
    "title": "The reader against central's own records, with a narrow-reader broken build",
    "statement": "What proves it: a records page holding every central kind and origin parses, and the old three-kind reader fails on the same page.",
    "journey": "index.html#DEL-01",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "a ReadChangeRecords page holding every kind and origin central writes",
        "expect": "sign-in parses every record and shows each kind"
      },
      {
        "given": "the old reader that accepts only three kinds, as a broken build",
        "expect": "the same page fails to parse, so the check catches the narrow reader"
      },
      {
        "given": "a records page with a kind central does not write",
        "expect": "sign-in reports the page as malformed and shows no partial list"
      }
    ],
    "checks": [
      "R14"
    ]
  }),
    defineCheck({
    "id": "V15",
    "title": "Device approval against real central, on both hosts",
    "statement": "What proves it: an approval that grants a refreshing machine token, a changed-label repeat that shows the conflict and writes nothing, and the Node host without its central socket.",
    "journey": "index.html#DEL-02",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "an owner approving a device code for one workspace",
        "expect": "central answers Approved and the Mac receives a machine token that refreshes"
      },
      {
        "given": "the same request repeated with a different label",
        "expect": "the page shows the conflict and nothing is written"
      },
      {
        "given": "the Node host with no central socket",
        "expect": "the page says central is unavailable and never shows an approval"
      }
    ],
    "checks": [
      "R15",
      "R16"
    ]
  }),
  ],
});
