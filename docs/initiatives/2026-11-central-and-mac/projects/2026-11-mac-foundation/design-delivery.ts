import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import crateSplit from './deliverables/del-01-store-and-events-crates.ts';
import observationCut from './deliverables/del-08-observation-cut-for-phase-2.ts';

export default defineDelivery(design, [
  { deliverable: crateSplit, blockedBy: ['DEL-08'] },
  { deliverable: observationCut },
], { lead: "mac-lead" });
