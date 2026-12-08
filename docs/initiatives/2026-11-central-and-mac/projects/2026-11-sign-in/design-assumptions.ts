import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: mac-lead lead
  // settles: One line from staging sign-in's records for Sunclaw's enrollment between 14:37 and 15:37 UTC on 24 November 2026, saying which branch refused the renewal.
  defineAssumption({
    "id": "A4",
    "title": "A Mac's enrollment can end for good after one lost renewal answer",
    "sources": [
      {
        "href": "../../history/big-rocks.html#rock-5",
        "excerpt": "One lost answer is enough.",
        "verbatim": true
      }
    ],
    "statement": "Sign-in replaces a Mac's renewal credential on every renewal and accepts each one exactly once, so if its answer is lost on the way back the Mac's next renewal is refused and its enrollment ends for good.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "One line from staging sign-in's records for Sunclaw's enrollment between 14:37 and 15:37 UTC on 24 November 2026, saying which branch refused the renewal."
  })
] as const;
