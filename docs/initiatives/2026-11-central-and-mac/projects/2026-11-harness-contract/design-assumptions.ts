import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: mac-lead lead
  // settles: Fail the controller before the send leaves, after it leaves and after its reply, then exercise double failure and late results to check for one replacement, the correct unsent or possibly-applied reply, and no effect from old results.
  defineAssumption({
    "id": "A4",
    "title": "What happens to a session when its controller stops is not designed",
    "sources": [
      {
        "href": "moved-records.html#A4",
        "excerpt": "moves with the controller unchanged"
      }
    ],
    "statement": "What happens when a controller fails is already built on main, inside the Host: a failed controller is replaced only while it is still the registered one, a late result from the old one cannot change the new one, and an input is answered as unsent or as possibly applied. The design assumes this moves with the controller unchanged. Two gaps were found in it: nothing recovers a controller whose task panics, and waiting requests other than inputs are dropped without a typed answer.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Fail the controller before the send leaves, after it leaves and after its reply, then exercise double failure and late results to check for one replacement, the correct unsent or possibly-applied reply, and no effect from old results."
  }),
  // weight: design
  // by: mac-lead lead
  // settles: Use the DEL-01 database comparison to open the pre-move database through the new store and check that no migration runs and both the migration history and saved rows remain equal.
  defineAssumption({
    "id": "A5",
    "title": "No new table, column or database",
    "sources": [
      {
        "href": "moved-records.html#A5",
        "excerpt": "moves code between crates and stores nothing new"
      }
    ],
    "statement": "The structure moves code between crates and stores nothing new. The Mac's half of the message path is the exception and is recorded in the messages milestone, where the owner decided the inbox expiry column.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Use the DEL-01 database comparison to open the pre-move database through the new store and check that no migration runs and both the migration history and saved rows remain equal."
  }),
  // weight: design
  // by: mac-lead lead
  // settles: Check the proposed interface line by line against Codex, Claude over ACP and Cursor over ACP to see whether each connection fits without an escape hatch and can supply the per-message completed-write signal.
  defineAssumption({
    "id": "A6",
    "title": "The provider interface can carry what each harness does today",
    "sources": [
      {
        "href": "moved-records.html#A6",
        "excerpt": "not yet checked line by line"
      }
    ],
    "statement": "One provider interface can express Codex, Claude over ACP and Cursor over ACP without a per-harness escape hatch, including the per-message completed-write signal the messages milestone relies on. It follows the Schema Lead's proposal, which is not yet checked line by line against each connection.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Check the proposed interface line by line against Codex, Claude over ACP and Cursor over ACP to see whether each connection fits without an escape hatch and can supply the per-message completed-write signal."
  }),
];
