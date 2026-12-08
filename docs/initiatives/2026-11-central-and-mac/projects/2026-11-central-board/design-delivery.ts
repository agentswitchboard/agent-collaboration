import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import workspaceAndMailOps from './deliverables/del-01-workspace-and-mail-operations.ts';
import fleetRuntimeRemaining from './deliverables/del-02-fleetruntime-s5-s6.ts';

export default defineDelivery(
  design,
  [
    { deliverable: workspaceAndMailOps },
    { deliverable: fleetRuntimeRemaining },
  ],
  { lead: 'central-lead' },
);
