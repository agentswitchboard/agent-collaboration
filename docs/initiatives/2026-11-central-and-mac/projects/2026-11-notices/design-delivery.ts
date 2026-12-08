import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import isolatedNotices from './deliverables/del-01-isolated-notices-and-cadence.ts';

export default defineDelivery(
  design,
  [
    { deliverable: isolatedNotices, blockedBy: ['wakes/DEL-02'] },
  ],
  { lead: 'initiative-lead' },
);
