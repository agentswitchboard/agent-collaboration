import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import macHalf from './deliverables/del-02-mac-half-of-the-contract.ts';
import journeyOnCloudflarePair from './deliverables/del-05-journey-on-cloudflare-pair.ts';
import journeyOnSecondMacPair from './deliverables/del-06-journey-on-second-mac-pair.ts';
import d02 from './deliverables/del-03-the-outbox.ts';
import d03 from './deliverables/del-04-the-inbox.ts';
import codexSMessageThroughThe from './deliverables/del-07-codex-s-message-through-the-trait.ts';
import joinedCheckAMessageReaches from './deliverables/del-08-joined-check-a-message-reaches-a.ts';
import callerDmAddress from './deliverables/del-09-caller-dm-address-and-cli-address-ergonomics.ts';
import compositePushDelivery from './deliverables/del-10-composite-push-delivery.ts';

export default defineDelivery(
  design,
  [ { deliverable: macHalf, blockedBy: ['central-foundation/DEL-18'] },
  { deliverable: journeyOnCloudflarePair, blockedBy: ['staging/DEL-06', 'central-foundation/DEL-18', 'DEL-02', 'DEL-03', 'DEL-04', 'central-foundation/DEL-03'] },
  { deliverable: journeyOnSecondMacPair, blockedBy: ['DEL-05'] },
  { deliverable: d02, blockedBy: ['link-calls/DEL-04'] },
  { deliverable: d03, blockedBy: ['link-calls/DEL-04'] },
  // Ledger L092: Codex message deliverables depend on harness-contract/DEL-02 + DEL-02 (DEL-07)
  // and DEL-07 + DEL-05 + harness-contract/DEL-07 (DEL-08). Kept kind: 'later' with no typed
  // blockedBy under current Demistify HEAD 7c1f2488, which forbids blockedBy on 'later'
  // deliverables and emits project-order warnings when number 1 (messages) depends on number 2
  // (harness-contract). Wire these edges once P0/P1 outcome milestones or a split project lands.
  { deliverable: codexSMessageThroughThe },
  { deliverable: joinedCheckAMessageReaches },
  // initiative/D125: Track A, M2. Its build holds on PR #525 for shared-file serialization
  // (milestones.html#shared-surface-writers), which is not a deliverable dependency.
  { deliverable: callerDmAddress },
  { deliverable: compositePushDelivery }
  ],
  { lead: 'mac-lead' },
);
