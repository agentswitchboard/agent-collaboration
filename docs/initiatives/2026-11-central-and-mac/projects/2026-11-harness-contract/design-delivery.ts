import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import controllerMove from './deliverables/del-06-controller-out-of-the-host.ts';
import interfaces from './deliverables/del-07-provider-and-store-interfaces.ts';
import codexProvider from './deliverables/del-02-codex-behind-the-provider-interface.ts';
import storeInterface from './deliverables/del-10-store-interface-and-hub-reads.ts';
import claudeThroughItsSdk from './deliverables/del-11-claude-through-its-sdk.ts';
import antigravityThroughAcp from './deliverables/del-12-antigravity-through-acp.ts';

export default defineDelivery(design, [
  { deliverable: interfaces },
  { deliverable: controllerMove, blockedBy: ['mac-foundation/DEL-01', 'DEL-07'] },
  { deliverable: codexProvider, blockedBy: ['DEL-07'] },
  { deliverable: storeInterface, blockedBy: ['mac-foundation/DEL-01'] },
  { deliverable: claudeThroughItsSdk, blockedBy: ['DEL-07'] },
  { deliverable: antigravityThroughAcp, blockedBy: ['DEL-07'] },
], { lead: "mac-lead" });
