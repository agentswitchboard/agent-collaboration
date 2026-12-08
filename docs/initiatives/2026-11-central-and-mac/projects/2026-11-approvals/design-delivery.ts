import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import d01 from './deliverables/del-01-shared-request-types.ts';
import d02 from './deliverables/del-02-lifecycle-machine.ts';
import d03 from './deliverables/del-03-central-store-and-deadline.ts';
import d04 from './deliverables/del-04-link-family.ts';
import d05 from './deliverables/del-05-person-entry.ts';
import d06 from './deliverables/del-06-destinations-sessions-and-notices.ts';
import d08 from './deliverables/del-08-whole-journey.ts';
import macApprovals from "./deliverables/del-12-mac-half-of-approvals.ts";
import joinedCheckOneApprovalAsked from "./deliverables/del-13-joined-check-one-approval-asked-and.ts";
import provenanceAndOwnerDecision from "./deliverables/del-14-provenance-governance-separation-and-owner-decision.ts";
import parentApprovalsNoticesAndAuth503 from "./deliverables/del-15-parent-approvals-notices-and-auth-503.ts";
import d119SessionAdmissionAndFullAccess from "./deliverables/del-16-d119-session-admission-and-full-access.ts";
import perSessionPersonApprovalListing from "./deliverables/del-17-per-session-person-approval-listing.ts";

export default defineDelivery(
  design,
  [
    { deliverable: d01 },
    { deliverable: d02, blockedBy: ["DEL-01"] },
    { deliverable: d03, blockedBy: ["DEL-02", "central-foundation/DEL-15"] },
    { deliverable: d04, blockedBy: ["DEL-03", "central-foundation/DEL-03"] },
    // DEL-05 (signed relay person entry) is superseded by people-without-relay/DEL-09;
    // marked kind: 'later' and paused until Demistify P0 `kind: 'withdrawn'`.
    { deliverable: d05 },
    { deliverable: d06, blockedBy: ["DEL-04", "people-without-relay/DEL-09", "sessions/DEL-01"] },
    { deliverable: provenanceAndOwnerDecision, blockedBy: ["DEL-06", "sessions/DEL-16"] },
    { deliverable: d08, blockedBy: ["DEL-06", "DEL-14", "DEL-15", "staging/DEL-03", "people-without-relay/DEL-09", "DEL-12", "sessions/DEL-16"] },
    { deliverable: macApprovals, blockedBy: ["DEL-01", "link-calls/DEL-13", "sessions/DEL-16"] },
    { deliverable: joinedCheckOneApprovalAsked },
    { deliverable: parentApprovalsNoticesAndAuth503, blockedBy: ["DEL-06", "DEL-12", "sessions/DEL-03"] },
    { deliverable: d119SessionAdmissionAndFullAccess, blockedBy: ["DEL-14", "workspace-collaboration/DEL-04"] },
    { deliverable: perSessionPersonApprovalListing, blockedBy: ["DEL-08"] },
  ],
  { lead: 'central-lead' },
);
