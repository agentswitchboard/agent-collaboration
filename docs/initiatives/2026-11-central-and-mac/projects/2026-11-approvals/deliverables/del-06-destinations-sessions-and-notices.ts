import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-06",
  "title": "Destinations, sessions answering, passing on, and notices",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-06"
  },
  "scope": {
    "rules": [
      "R5",
      "R6",
      "R9",
      "R13",
      "R15"
    ],
    "issues": [
      { "id": "destination-chain-from-session-records", "title": "Build the destination chain from session records" },
      { "id": "session-admitted-list-read-answer-and-pass-on", "title": "Admit sessions to list, read, answer, and pass on" },
      { "id": "owed-notice-until-read-or-ending", "title": "Keep notices owed until read or ending" }
    ],
    "verificationChecks": [
      "V6"
    ]
  },
  "implementation": {
    "closedIssues": [
      "destination-chain-from-session-records",
      "session-admitted-list-read-answer-and-pass-on",
      "owed-notice-until-read-or-ending"
    ],
    "candidate": "271281e3c"
  },
  "kind": "core",
  "verification": {
    "build": "271281e3c",
    "outcomes": {
      "V6": {
        "kind": "passed",
        "observation": "One independent Verifier's own runs on 23 November 2026 at pull request 393's head 1cc89b7d8; the head merged to main as 271281e3c added main and one migration-catalog fix, on green checks against an unmoved main. Through admitted sockets and the production dispatchers on the native host and the Worker (66 selected cases each, 63 of them this contract's): a hidden, deliberately corrupt request and an absent one answered with the same bytes to read, decide and pass-on, with zero request-row reads; a three-level chain went to the passer's own parent and then to central's people, an earlier destination still read and decided, and could not move the frontier; a parent that had ended kept its request, which timed out at the original hour; twelve race cases per host (pass-on, stop, deadline, end of the enrollment, end of the asking session, a person's answer) ended the request once in both orders; a session choosing a kept or unverified-lifetime option, or answering a held start or ending, got person required with every table unchanged; another session's secret was refused as session proof not accepted and the link stayed up; a notice staged before a read or an ending was not sent afterwards; a read whose reply was lost stayed committed, repeated with the same view and stayed listed; a chain with a gap, an impossible time or an undecodable parent was a central fault with nothing changed. Migration 0014 adds two plain columns and three named indexes, with no CHECK and no trigger, and its ledger row matched on both hosts. The Verifier's verdict was 'differs' on two notes, both accepted by the Lead: recovery skips a request already ended, including one with an invalid read mark, because no notice is owed for it; and the fault for the cross-owner rollback was injected before commit, not between the two writes, which share one transaction. Not observed: a stale rather than a wrong session proof; the Mac's half.",
        "evidence": "index.html#DEL-06"
      }
    }
  }
});
