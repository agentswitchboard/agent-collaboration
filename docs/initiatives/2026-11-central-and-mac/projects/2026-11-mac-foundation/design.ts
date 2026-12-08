import { defineDesign, defineNeed, defineRule, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  acceptances: [{
      "deliverableId": "DEL-08",
      "build": "a03a5ed3903482ef548e3e30e72f09953c8b994e",
      "evidence": "../2026-11-mac-side/index.html#DEL-08"
    }, {
      "deliverableId": "DEL-01",
      "build": "91d82475772bc4c303ec127bc3d665542945d7ab",
      "evidence": "../2026-11-mac-side/index.html#DEL-01"
    }],
  pages: [
    { "id": "overview", "title": "The Mac's session store and events", "href": "overview.html", "icon": "file" },
    { "id": "home", "title": "The Mac's session store, its events and the watch boundary", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "del-01", "title": "DEL-01: store and events crates", "href": "../2026-11-mac-side/del-01-store-and-events.html", "icon": "package" },
    { "id": "del-08", "title": "DEL-08: where history ends, for Phase 2", "href": "../2026-11-mac-side/del-08-observation-cut.html", "icon": "plug" }
  ],
  mapGroups: [],
  records: [
    defineNeed({
    "id": "N2",
    "title": "Every caller on the Mac uses one interface",
    "statement": "An agent, the command-line tool and the AgentStudio daemon reach sessions, coordination and the workspace through the same interface and get the same answer to the same request."
  }),
    defineNeed({
    "id": "N5",
    "title": "Each crate has one job and a boundary that cannot be crossed by accident",
    "statement": "A reader can say what each crate is for from its name, and a change that makes one crate reach into another against the design fails the build."
  }),
    defineRule({
    "id": "R38",
    "title": "The session store and the session events are crates named for their jobs",
    "statement": "The three files that hold the SQL for provider_operations and provider_session_records are the crate switchboard-session-store, and the three files of the session event hub are the crate switchboard-session-events. In shipping code each uses directly only the crates of ours listed for it. A database made before the move opens after it with its history unchanged and its saved values the same, and every answer a caller gets is the same as before.",
    "governedBy": [
      "D16",
      "D23"
    ],
    "serves": [
      "N5"
    ]
  }),
    defineCheck({
    "id": "V5",
    "title": "The store and events move loses no test, no data and no boundary",
    "statement": "The store and events move loses no test, no data and no boundary",
    "journey": "index.html#DEL-01",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the names of the test cases per crate and per feature, taken from the test runner before and after the move",
        "expect": "every name that was there is there under its new crate, none newly ignored, and all pass with assertions and scheduling untouched"
      },
      {
        "given": "a copy of a database made by the build at c172f363b and taken through all five migrations by that build, holding one request record, one saved session with reopen settings and one without, opened with the store crate",
        "expect": "no migration is applied, every field of the migration history is equal before and after, and each record read back equals, field by field, the values written in the test"
      },
      {
        "given": "four made-up dependency graphs fed to the closed comparison: each new crate with an edge to a registered crate and to an unregistered one",
        "expect": "each is refused naming the edge, and the real workspace passes"
      },
      {
        "given": "the module-cycle ratchet run normally after the recorded cycle is moved to the store crate, then with a third module of that crate made to depend on the cycle",
        "expect": "it passes the first time and fails the second"
      },
      {
        "given": "the query-preparation check pointed at the store crate",
        "expect": "no difference from the committed query descriptions"
      },
      {
        "given": "the saved-mode restart driver with Load as its restore, on the debug Router: a Claude session on Haiku created with one marked prompt, the debug Host stopped and started on the same root, then list and inspect before any load",
        "expect": "the database is the same provider-operations.sqlite file before and after under a new Host run, the saved setup read from it equals what was saved, and the session is listed and reported as saved and not loaded"
      },
      {
        "given": "that session then loaded and attached, and one new prompt sent",
        "expect": "the marked exchange made before the restart arrives once as history, followed by the differently marked new exchange arriving live"
      },
      {
        "given": "a Codex session on Luna created through the interface on the same debug Router",
        "expect": "its create is read back from the request records by its operation id"
      }
    ],
    "checks": [
      "R38"
    ]
  }),
    defineRule({
    "id": "R40",
    "title": "A watcher is told where history ends, and what each record is",
    "statement": "For a session whose events pass through the event hub, each events_observe call sends, in order: the records the hub has kept that are after the caller's position, oldest first; then exactly one snapshotEnd record carrying the position to continue from; then live events. The marker is sent only when every kept record taken at attach has been sent, each as itself or as its too-large replacement, and never after a gap in the same call. A caller that continues the same session from a position the Router gave it, and sends back the Host run identity it was given with that position, receives each later kept record once and in order, or is refused: the call returns one gap record and nothing else. That refusal is the answer to a position from another Host run, from an earlier stream of the session, or ahead of anything issued. The order of records in a call is held by a declared state machine. The shape of every record on this path is published. Not promised: every intermediate update of an item, or anything the hub no longer keeps.",
    "governedBy": [
      "D24",
      "D25"
    ],
    "serves": [
      "N2"
    ]
  }),
    defineCheck({
    "id": "V7",
    "title": "The end of history is marked once, in the right place, and the shape is true",
    "statement": "The end of history is marked once, in the right place, and the shape is true",
    "journey": "index.html#DEL-08",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "kept records with a live record already waiting at attach, through the real interface with the call still open",
        "expect": "the notifications are every kept record in order, one marker whose position is the last kept record's, then the live record; the result is the same list"
      },
      {
        "given": "the last kept record exactly filling the record limit, and the byte limit; a limit reached with kept records left; a first record too big for the caller's byte limit; a limit of one record with nothing kept and one live record waiting",
        "expect": "marker sent at each exact fit; no marker with records left; no progress and no marker for the oversize first record; marker and the live record together in the last case"
      },
      {
        "given": "a history longer than one call's limit read by calls that continue from the position given; then the same with one item updated twice between two calls",
        "expect": "each kept record once in order and one marker in the call that finishes; the later update arrives, the earlier does not, and no gap is claimed"
      },
      {
        "given": "a new session with nothing kept; a session with kept records and a caller already at the newest",
        "expect": "the first record is the marker, at the start of the stream in the first case and at the caller's position in the second"
      },
      {
        "given": "two refusals (a position with an old epoch; a position ahead of the newest number issued at attach, with a record published at the same moment); three gaps after an accepted call (the stream restarted; the reader made to fall behind; a restart record among the kept records); and a byte limit of one",
        "expect": "each refusal returns the one bare gap record and nothing else; each later gap follows the records already sent, ends the call, and no marker follows it; the gap record arrives under the byte limit of one"
      },
      {
        "given": "the watch call's declared state machine under the library's generated test, and a separately written table of the records sent in order and the end reason for every row of the machine",
        "expect": "every pair of state and arrival reaches a declared next state or is refused, and the machine's outputs and end reasons equal the separate table, including the marker at an exact fit and nothing after Ended"
      },
      {
        "given": "the real path from machine to notification and result, fed labelled arrivals through a test entry: a live record waiting before the kept records run out; the kept records reported finished twice; a kept record after the marker; anything after an end; and, beside them, an exact fit and a gap after records",
        "expect": "the live record is sent after the marker, one marker, the late kept record and the post-end arrival are not sent, and the two right sequences are sent whole"
      },
      {
        "given": "a position and run identity taken from one hub, then a second hub with a different run identity given the same session, the same epoch number and records numbered below and above the old position; three calls that continue from the old position: with the old run identity, with the current run identity on a fixture where the position is valid, and with none; and the shared follower driven through its real entry after a first call on a new empty session that returns only the marker",
        "expect": "old identity: exactly one bare gap record, end reason resync required, a notification with no position, nothing else; current identity: exactly the kept records after the position and the marker; none: today's behaviour, recorded as the limit; the follower's next request carries the run identity, the epoch and afterSequence 0, and it then receives the first record or the one gap record"
      },
      {
        "given": "a last kept record larger than the hub path's hard ceiling, with a caller limit large enough for its replacement; and a history read over several calls followed by one more call with its own marker",
        "expect": "the numbered too-large record then the marker at that number, and continuation after it; both traces handed to the terminal client with the mapping each must produce"
      },
      {
        "given": "a reader that keeps up, and a reader that stops reading while the injected clock is moved past the interface's sending deadline",
        "expect": "notifications equal to the result in the first case; in the second a shorter list that is the start of the result, and the result is whole"
      },
      {
        "given": "real serialised examples of every record kind and event kind with nested variants, both gap forms and an absent item identifier; a record of an unlisted kind, one missing a required field, one with a wrong nested variant; the list of kinds the shape admits compared both ways with the defined list; the marker's exact JSON in a result and a notification for its three position cases; an actual Codex result and notification; types generated from the shapes",
        "expect": "the real examples pass, the three bad ones fail, the two lists are equal, the marker matches, the Codex ones pass the tool's unchanged shape, and the generated types decode the real examples with large positions exact"
      },
      {
        "given": "with the injected clock held and then moved past the deadline: a call waiting to attach, a call waiting for live events, a call whose notifications are not being read",
        "expect": "each stays open while the clock is held and ends as documented when it is moved"
      },
      {
        "given": "an actual Codex watch through the public tool",
        "expect": "no marker, no position, the same records as before"
      },
      {
        "given": "on the debug Router, Claude on Haiku with one finished exchange loaded: a watcher attaches and waits for the marker, then one new prompt is sent",
        "expect": "distinct history and live items, the assistant's item updated and completed under one identifier, and the marker's position the same in the notification and the result"
      }
    ],
    "checks": [
      "R40"
    ]
  }),
  ],
});
