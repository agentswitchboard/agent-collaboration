import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-09",
  "title": "The engine's administration statements are checked, and its pager fixed",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-09"
  },
  "scope": {
    "rules": [
      "R1",
      "R9"
    ],
    "issues": [
      { "id": "eight-engine-statements-checked-with-typed-rows", "title": "Eight engine statements checked with typed rows" },
      { "id": "retired-attempt-pager-reaches-every-visible-row", "title": "Retired attempt pager reaches every visible row" }
    ],
    "verificationChecks": [
      "V1",
      "V9"
    ]
  },
  "implementation": {
    "closedIssues": [
      "eight-engine-statements-checked-with-typed-rows",
      "retired-attempt-pager-reaches-every-visible-row"
    ],
    "candidate": "1eeeccbbaf6143b0debd421e29cd8f1e7556fe73"
  },
  "kind": "core",
  "verification": {
    "build": "1eeeccbbaf6143b0debd421e29cd8f1e7556fe73",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "The Verifier's own runs at df345a19d, whose engine, core and host crates are unchanged in the accepted commit. The preparation check exits 0 with no change to the committed metadata; each of the nine statement files fails its own column mismatch; removing a declared bind fails compilation; changing the shared row shape fails both the compile-time check and the shipped decoder; a corrupt stored value is rejected. The eight converted statements return and affect the same rows as main on both hosts, the compare-and-set cases included.",
        "evidence": "index.html#DEL-09"
      },
      "V9": {
        "kind": "passed",
        "observation": "The Verifier's own runs on Tokio and Workerd storage. The three cases fail on main for the reason the rule gives and pass here. The continuation searches the index where the old statement scanned. With 10,000 hidden attempts before the first visible one, a page of 100 read 400 rows; the walk took 25 empty pages, one short page and a last one, and each visible id appeared exactly once, with the continuation being the last id examined. An unknown kind, an uppercase or URN-spelled id and a corrupt count are each rejected. Whole packages, no filter: native 512 to 519, Workerd 371 to 377.",
        "evidence": "index.html#DEL-09"
      }
    }
  }
});
