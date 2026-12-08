import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import threadShow from './deliverables/del-01-thread-show.ts';
import nineTools from './deliverables/del-02-nine-board-and-workspace-tools.ts';
import postAndOverlay from './deliverables/del-03-thread-post-request-status-and-overlay.ts';
import createJoinInbox from './deliverables/del-04-create-join-area-inbox-and-worklog.ts';
import remainingBoardWrites from './deliverables/del-05-remaining-central-board-write-tools.ts';

export default defineDelivery(
  design,
  [
    { deliverable: threadShow, blockedBy: ['link-calls/DEL-04'] },
    { deliverable: nineTools, blockedBy: ['DEL-01', 'central-board/DEL-01'] },
    { deliverable: postAndOverlay, blockedBy: ['DEL-02'] },
    { deliverable: createJoinInbox, blockedBy: ['DEL-03'] },
    { deliverable: remainingBoardWrites, blockedBy: ['DEL-04'] },
  ],
  { lead: 'initiative-lead' },
);
