import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import centralWakeBase from './deliverables/del-01-central-wake-storage-base.ts';
import wakeDeliveryAndS4a from './deliverables/del-02-wake-delivery-s4a-and-keep-warm.ts';
import configDrivenCacheKeepWarm from './deliverables/del-03-config-driven-cache-keep-warm.ts';

export default defineDelivery(
  design,
  [
    { deliverable: centralWakeBase },
    { deliverable: wakeDeliveryAndS4a, blockedBy: ['DEL-01', 'sessions/DEL-01', 'staging/DEL-06'] },
    { deliverable: configDrivenCacheKeepWarm, blockedBy: ['DEL-02'] },
  ],
  { lead: 'initiative-lead' },
);
