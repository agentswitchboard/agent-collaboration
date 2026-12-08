import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import types from './deliverables/del-01-the-record-and-read-types.ts';
import streamAndLog from './deliverables/del-02-the-stream-and-the-log.ts';
import reading from './deliverables/del-03-reading-a-session.ts';
import joinPieces from './deliverables/del-04-join-text-pieces-once-per-tick.ts';
import partsAndCompression from './deliverables/del-05-split-a-log-into-parts-and-compress-the.ts';
import projectionFile from './deliverables/del-06-the-projection-as-a-database-file-with-a.ts';
import toolDetail from './deliverables/del-07-tool-detail-in-the-events-a-screen-recei.ts';
import outsideSessions from './deliverables/del-08-read-sessions-that-were-run-in-an-agent.ts';
import codexSessions from './deliverables/del-09-codex-sessions-in-the-stream.ts';
import agentMessage from './deliverables/del-10-the-agents-message-beside-what-was-shown.ts';
import stepA from './deliverables/del-11-step-a-the-typed-item.ts';
import stepB from './deliverables/del-12-step-b-agents-fill-the-item.ts';
import stepC from './deliverables/del-13-step-c-the-kept-view.ts';
import stepD from './deliverables/del-14-step-d-a-client-watches.ts';
import stepE from './deliverables/del-15-step-e-commands.ts';
import stepF from './deliverables/del-16-step-f-the-real-journey.ts';
import lettingGo from './deliverables/del-17-letting-go-of-kept-views-with-log-shipping.ts';

export default defineDelivery(design, [
  { deliverable: stepA },
  { deliverable: stepB, blockedBy: ['DEL-11'] },
  { deliverable: stepC, blockedBy: ['DEL-11'] },
  { deliverable: stepD, blockedBy: ['DEL-12', 'DEL-13', 'mac-cutover/DEL-11', 'sessions/DEL-03', 'approvals/DEL-08'] },
  { deliverable: stepE, blockedBy: ['DEL-13', 'DEL-14'] },
  { deliverable: stepF, blockedBy: ['DEL-15', 'daemon-gateway-tui/DEL-05', 'daemon-gateway-tui/DEL-11'] },
  { deliverable: lettingGo },
  { deliverable: types },
  { deliverable: streamAndLog },
  { deliverable: reading },
  { deliverable: joinPieces },
  { deliverable: partsAndCompression },
  { deliverable: projectionFile },
  { deliverable: toolDetail },
  { deliverable: outsideSessions },
  { deliverable: codexSessions },
  { deliverable: agentMessage },
], { lead: 'mac-lead' });
