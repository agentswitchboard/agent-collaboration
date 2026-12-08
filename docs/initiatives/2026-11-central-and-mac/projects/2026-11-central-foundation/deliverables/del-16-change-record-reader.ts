import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-16",
  "title": "Sign-in reads every change record central writes",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-16"
  },
  "scope": {
    "rules": [
      "R14"
    ],
    "issues": [
      { "id": "widen-change-record-kinds-and-origins", "title": "Widen change record kinds and origins" },
      { "id": "add-machine-allowance-changed", "title": "Add the machine allowance changed record" }
    ],
    "verificationChecks": [
      "V14"
    ]
  },
  "implementation": {
    "closedIssues": [
      "widen-change-record-kinds-and-origins",
      "add-machine-allowance-changed"
    ],
    "candidate": "5965c24b97eaa6d8b3e7a92a61ffcc919b6156f3"
  },
  "kind": "core",
  "verification": {
    "build": "5965c24b97eaa6d8b3e7a92a61ffcc919b6156f3",
    "outcomes": {
      "V14": {
        "kind": "passed",
        "observation": "Two Switchboard pull requests, both on main. PR #12 (9cced331) widened the reader to the seven kinds and three origins central writes at 254caabce. A reverted narrow reader failed seven negatives. PR #14 (5965c24b) vendors central's generated central-sign-in.ts from c58d1b22 byte for byte (SHA-256 1e475254…). The reader now decodes exactly the generated record union: machineAllowanceChanged in both states, plus the targeted kinds including allowanceChanged. Fixtures run one per kind, and compile-time exact-equality checks reject an added optional field, a weakened requiredness or a narrowed literal. Wrong builds were proved red in two rounds (an edited generated file, a widened or narrowed schema, the wrong phase, a hand-added kind or state). The independent review closed three blocking and three should-fix findings. Main CI at 5965c24b passed. Not observed: a joined read of a machineAllowanceChanged record that real central has written, which waits on central's machine login under D7.",
        "evidence": "index.html#DEL-16"
      }
    }
  }
});
