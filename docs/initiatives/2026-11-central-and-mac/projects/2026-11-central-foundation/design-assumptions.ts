import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: central-lead lead
  // settledBy: central-lead
  defineAssumption({
    "id": "A1",
    "title": "Durable Object storage is billed by rows read and written",
    "sources": [
      {
        "href": "index.html#A1",
        "excerpt": "rows read"
      }
    ],
    "statement": "Cloudflare bills a Durable Object's SQLite storage by rows read and rows written, at the same rates as D1, and an index adds one written row per changed row. The alarm design is optimised against that.",
    "status": "confirmed",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "central-lead",
    "resolution": {
      "href": "index.html#A1",
      "excerpt": "Read on Cloudflare's pricing pages by the central Lead on 21 November 2026"
    }
  }),
  // weight: design
  // by: central-lead lead
  // settledBy: central-lead
  defineAssumption({
    "id": "A2",
    "title": "Sign-in's reader accepts every change record central writes",
    "sources": [
      {
        "href": "index.html#A2",
        "excerpt": "rejects kinds central already writes"
      }
    ],
    "statement": "Machine login needs sign-in to read central's change records. Today sign-in's reader rejects kinds central already writes. The fix is the sign-in milestone's first deliverable.",
    "status": "confirmed",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "central-lead",
    "resolution": {
      "href": "index.html#A2",
      "excerpt": "The Lead opened that commit and found the three tests on sign-in's main"
    }
  }),
  // weight: design
  // by: sign-in-lead lead
  // settledBy: sign-in-lead
  defineAssumption({
    "id": "A3",
    "title": "The B3 joint proofs still hold against central's final machine-login code",
    "sources": [
      {
        "href": "index.html#A3",
        "excerpt": "Node sign-in beside Tokio central"
      }
    ],
    "statement": "Node sign-in against real Tokio central over the 0600 socket passed in B2e (central ea030e51) and in the B3 joint journey (central 81d6ec761, 19 Nov). Central's machine-login conversion (C3) keeps every byte of sign-in's wire contract except RequestConflict and MachineAllowanceChanged, so those proofs still apply after it. This must be re-observed on final code.",
    "status": "confirmed",
    "by": {
      "alias": "sign-in-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "sign-in-lead",
    "resolution": {
      "href": "index.html#A3",
      "excerpt": "Re-observed on central main 773ad8fb by Switchboard PR #13 on both pairings"
    }
  }),
];
