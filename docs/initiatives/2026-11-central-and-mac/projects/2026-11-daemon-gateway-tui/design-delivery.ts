import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import tuiCutover from './deliverables/del-01-tui-cutover-and-local-gateway.ts';
import daemonLiveWatch from './deliverables/del-02-agentstudio-daemon-and-live-watch.ts';
import theLinkItself from './deliverables/del-03-the-link-itself.ts';
import switchingSessions from './deliverables/del-04-switching-sessions-on-the-link.ts';
import drivingASession from './deliverables/del-05-driving-a-session-over-the-link.ts';
import hardeningTheLink from './deliverables/del-06-hardening-the-link.ts';
import shimPaging from './deliverables/del-07-the-shim-pages-through-the-gateway.ts';
import introduction from './deliverables/del-08-introduction-through-central.ts';
import manyToMany from './deliverables/del-09-many-to-many.ts';
import thinLinks from './deliverables/del-10-thin-links.ts';
import approvalsInTheTui from './deliverables/del-11-approvals-and-questions-in-the-tui.ts';

export default defineDelivery(
  design,
  [
    { deliverable: tuiCutover, blockedBy: ['session-stream/DEL-11', 'session-stream/DEL-12', 'mac-cutover/DEL-11'] },
    { deliverable: theLinkItself },
    { deliverable: shimPaging, blockedBy: ['DEL-01', 'mac-cutover/DEL-11'] },
    { deliverable: introduction, blockedBy: ['DEL-03'] },
    { deliverable: daemonLiveWatch, blockedBy: ['DEL-01', 'DEL-03', 'DEL-07', 'DEL-08', 'session-stream/DEL-14', 'mac-cutover/DEL-15', 'sessions/DEL-03', 'approvals/DEL-08', 'approvals/DEL-17'] },
    { deliverable: switchingSessions, blockedBy: ['DEL-02', 'DEL-07'] },
    { deliverable: drivingASession, blockedBy: ['session-stream/DEL-15', 'DEL-02', 'DEL-04', 'DEL-01'] },
    { deliverable: approvalsInTheTui, blockedBy: ['DEL-02'] },
    { deliverable: hardeningTheLink },
    { deliverable: manyToMany },
    { deliverable: thinLinks },
  ],
  { lead: 'mac-lead' },
);
