import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: mac-lead lead
  // settledBy: mac-lead
  defineAssumption({
    "id": "A3",
    "title": "The loopback TCP listener of the interface is not needed",
    "sources": [
      {
        "href": "index.html#A3",
        "excerpt": "The agent programs use it"
      }
    ],
    "statement": "The structure drew the interface on the owner-only socket alone, assuming nothing needs the loopback TCP listener it also has today.",
    "status": "refuted",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "mac-lead",
    "resolution": {
      "href": "index.html#A3",
      "excerpt": "The agent programs use it"
    }
  }),
  // weight: design
  // by: mac-lead lead
  // settledBy: owner
  defineAssumption({
    "id": "A9",
    "title": "The owner's words of 24 November select D39 option A",
    "sources": [
      {
        "href": "../../history/session-life.html",
        "excerpt": "The Mac keeps one saved record per session start.",
        "verbatim": true
      }
    ],
    "statement": "The owner's words on the evening of 24 November (D46) select D39 option A: one new table with one row per start, which becomes the session's row.",
    "status": "confirmed",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "owner",
    "resolution": {
      "href": "../../history/one-way-doors.html#D1",
      "excerpt": "Selected A in the owner's review of 24 November"
    }
  })
] as const;
