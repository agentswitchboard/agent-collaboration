import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import centralHalf from './deliverables/del-01-central-half-of-sessions.ts';
import macHalf from './deliverables/del-02-mac-half-of-sessions.ts';
import theSwitch from './deliverables/del-03-the-switch.ts';
import macCallsCentral from './deliverables/del-16-mac-calls-central.ts';
import codexSessionStart from './deliverables/del-19-codex-session-start.ts';
import macSessions from './deliverables/del-14-sessions-through-central.ts';
import joinedCheckAClaudeSession from './deliverables/del-20-joined-check-a-claude-session-is.ts';
import portableSessionMove from './deliverables/del-21-portable-session-move-option-b.ts';
import personListsSessions from './deliverables/del-22-person-lists-sessions.ts';
import workspaceCapabilityTickets from './deliverables/del-23-workspace-capability-tickets.ts';

export default defineDelivery(
  design,
  [
    { deliverable: centralHalf, blockedBy: ['central-foundation/DEL-18', 'central-foundation/DEL-03'] },
    // DEL-02 is superseded by DEL-14/DEL-16 under D57; marked kind: 'later' and paused until Demistify P0 `kind: 'withdrawn'`.
    { deliverable: macHalf },
    { deliverable: theSwitch, blockedBy: ['DEL-01', 'DEL-16'] },
    // Single-call register and end (owner ruling D57) depend on central's half
    // (DEL-01) and the existing Mac-to-central link (link-calls/DEL-04).
    { deliverable: macCallsCentral, blockedBy: ['DEL-01', 'link-calls/DEL-04'] },
    { deliverable: codexSessionStart, blockedBy: ['harness-contract/DEL-02'] },
    // Remote-start CallMac belongs with link-calls/DEL-13; local Mac session
    // registration depends on DEL-01, harness-contract DEL-06/DEL-07, and DEL-16.
    { deliverable: macSessions, blockedBy: ['DEL-01', 'harness-contract/DEL-06', 'harness-contract/DEL-07', 'DEL-16'] },
    { deliverable: joinedCheckAClaudeSession },
    // Deferred to kind: 'later' per owner instruction 2026-12-05 (sessions/D87).
    { deliverable: portableSessionMove },
    // M3 Wave 3 foundation deliverables (D123, D92, session-stream/D43).
    { deliverable: personListsSessions, blockedBy: ['DEL-01', 'DEL-16', 'workspace-collaboration/DEL-04'] },
    { deliverable: workspaceCapabilityTickets, blockedBy: ['DEL-01', 'DEL-16', 'workspace-collaboration/DEL-04'] },
  ],
  { lead: 'mac-lead' },
);
