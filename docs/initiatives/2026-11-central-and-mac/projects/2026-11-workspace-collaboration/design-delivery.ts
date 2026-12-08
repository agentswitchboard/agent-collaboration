import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import bilateralCollaboration from './deliverables/del-01-bilateral-workspace-collaboration.ts';
import workspaceBots from './deliverables/del-02-switchboard-bots-subtype.ts';
import externalBots from './deliverables/del-03-external-bots-and-workspace-grants.ts';
import humanWorkspaceMembership from './deliverables/del-04-human-workspace-membership.ts';

export default defineDelivery(
  design,
  [
    { deliverable: bilateralCollaboration, blockedBy: ['sessions/DEL-01', 'sessions/DEL-16'] },
    { deliverable: workspaceBots, blockedBy: ['DEL-01', 'sessions/DEL-16'] },
    { deliverable: externalBots },
    { deliverable: humanWorkspaceMembership, blockedBy: ['sessions/DEL-16', 'people-without-relay/DEL-21'] },
  ],
  { lead: 'central-lead' },
);
