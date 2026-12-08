import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import macConnection from './deliverables/del-13-mac-connection-to-central.ts';
import d04 from './deliverables/del-04-the-connection.ts';
import signinBackoff from './deliverables/del-14-signin-transient-5xx-backoff.ts';

export default defineDelivery(design, [
  { deliverable: macConnection, blockedBy: ['central-foundation/DEL-03', 'DEL-04'] },
  { deliverable: d04, blockedBy: ['central-foundation/DEL-03'] },
  { deliverable: signinBackoff, blockedBy: ['DEL-04'] },
], { lead: "mac-lead" });
