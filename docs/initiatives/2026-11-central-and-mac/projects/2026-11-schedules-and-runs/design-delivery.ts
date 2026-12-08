import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import centralScheduleBase from './deliverables/del-01-central-schedule-storage-engine.ts';
import macScheduleTools from './deliverables/del-02-mac-schedule-and-run-log-tools.ts';

export default defineDelivery(
  design,
  [
    { deliverable: centralScheduleBase },
    { deliverable: macScheduleTools, blockedBy: ['DEL-01', 'wakes/DEL-02'] },
  ],
  { lead: 'initiative-lead' },
);
