import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import doorTypes from './deliverables/del-09-door-types-in-types-only-crates.ts';
import frontDoor from './deliverables/del-03-one-interface.ts';
import oldDoors from './deliverables/del-04-old-doors-retired.ts';
import programs from './deliverables/del-05-programs-started-by-the-service-manager.ts';
import readSlice from './deliverables/del-11-read-slice-types.ts';
import readSliceServing from './deliverables/del-15-read-slice-serving.ts';
import d01 from './deliverables/del-01-machine-identity-and-addressing.ts';
import d05 from './deliverables/del-12-what-the-mac-stores.ts';
import theIdentifierCrateBuildsOn from './deliverables/del-13-the-identifier-crate-builds-on-its.ts';
import threeMcpAndPorts from './deliverables/del-14-three-mcp-endpoints-and-domain-port-crates.ts';

export default defineDelivery(design, [
  // DEL-09 (doorTypes) is superseded by DEL-11/R43; marked kind: 'later' and paused until Demistify P0 `kind: 'withdrawn'`.
  { deliverable: doorTypes },
  { deliverable: frontDoor, blockedBy: ['DEL-14', 'harness-contract/DEL-06', 'board-tools/DEL-04', 'wakes/DEL-02', 'schedules-and-runs/DEL-02', 'notices/DEL-01', 'approvals/DEL-08'] },
  { deliverable: oldDoors, blockedBy: ['harness-contract/DEL-02', 'harness-contract/DEL-11', 'harness-contract/DEL-12', 'sessions/DEL-14', 'sessions/DEL-19', 'DEL-03'] },
  { deliverable: programs, blockedBy: ['harness-contract/DEL-06'] },
  { deliverable: readSlice, blockedBy: ['mac-foundation/DEL-08'] },
  { deliverable: readSliceServing, blockedBy: ['DEL-11', 'session-stream/DEL-14', 'sessions/DEL-03', 'approvals/DEL-08'] },
  { deliverable: d01 },
  { deliverable: d05, blockedBy: ['DEL-01', 'messages/DEL-03', 'messages/DEL-04'] },
  { deliverable: theIdentifierCrateBuildsOn },
  { deliverable: threeMcpAndPorts, blockedBy: ['link-calls/DEL-04'] },
], { lead: "mac-lead" });
