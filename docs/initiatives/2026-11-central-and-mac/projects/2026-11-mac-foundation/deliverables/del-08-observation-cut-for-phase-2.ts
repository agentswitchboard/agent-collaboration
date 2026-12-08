import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-08",
  "title": "The interface tells a watcher where the kept history ends, and says what its records are",
  "destination": {
    "page": "../2026-11-mac-side/del-08-observation-cut.html",
    "fragment": "DEL-08"
  },
  "scope": {
    "rules": [
      "R40"
    ],
    "issues": [
      { "id": "watch-call-order-as-a-declared-state-machine-in-the-service-crate", "title": "Declare watch call order as a service state machine" },
      { "id": "snapshot-end-control-record-after-the-last-kept-record", "title": "Snapshot end control record after the last kept record" },
      { "id": "control-records-outside-the-record-and-byte-limits", "title": "Control records outside the record and byte limits" },
      { "id": "positions-from-another-stream-or-ahead-of-it-answered-with-a-gap", "title": "Return a gap for foreign or future stream positions" },
      { "id": "continuation-with-service-epoch-refused-with-one-gap-record-before-any-record", "title": "Refuse stale epochs with a gap before records" },
      { "id": "service-and-door-deadlines-on-the-injected-clock", "title": "Service and the Router's interface deadlines use the injected clock" },
      { "id": "record-event-and-notification-shapes-published-for-the-hub-path", "title": "Record event and notification shapes published for the hub path" },
      { "id": "in-repository-callers-handle-the-marker", "title": "In repository callers handle the marker" },
      { "id": "real-run-shapes-and-daemon-rules-handed-to-the-terminal-client", "title": "Hand real run shapes and daemon rules to terminal clients" }
    ],
    "verificationChecks": [
      "V7"
    ]
  },
  "implementation": {
    "closedIssues": [
      "watch-call-order-as-a-declared-state-machine-in-the-service-crate",
      "snapshot-end-control-record-after-the-last-kept-record",
      "control-records-outside-the-record-and-byte-limits",
      "positions-from-another-stream-or-ahead-of-it-answered-with-a-gap",
      "continuation-with-service-epoch-refused-with-one-gap-record-before-any-record",
      "service-and-door-deadlines-on-the-injected-clock",
      "record-event-and-notification-shapes-published-for-the-hub-path",
      "in-repository-callers-handle-the-marker",
      "real-run-shapes-and-daemon-rules-handed-to-the-terminal-client"
    ],
    "candidate": "a03a5ed3903482ef548e3e30e72f09953c8b994e"
  },
  "kind": "core",
  "verification": {
    "build": "a03a5ed3903482ef548e3e30e72f09953c8b994e",
    "outcomes": {
      "V7": {
        "kind": "passed",
        "observation": "An independent Verifier ran a real Claude session on a signed debug Router. At 52b91ff5e: 29 kept records, one marker at 29, then 30 to 41 live; a guarded continuation; both limit cases through the command-line tool; a made-up Host run and a position ahead of anything issued each refused with one bare record; a debug Host restart; a session not loaded since the restart returning only the marker. At 3e9364008: one assistant item started, updated twenty times and completed, after the marker. All records validated against the published shape. The commits after 3e9364008 change one test fixture and merge main. The checks on 0e80971a0, whose content the merge commit a03a5ed39 carries, were green. Cursor was not run live. The check run on a03a5ed39 on main failed one test in another crate that fails now and then.",
        "evidence": "../2026-11-mac-side/index.html#DEL-08"
      }
    }
  }
});
