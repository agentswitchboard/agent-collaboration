import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-09',
  title: 'Caller DM address self-discovery and CLI address ergonomics',
  destination: { page: 'index.html', fragment: 'DEL-09' },
  scope: {
    needs: ['N5'],
    rules: ['R29', 'R30', 'R31'],
    designItems: ['M1', 'M2', 'M3'],
    issues: [
      { id: 'message-address-tool', title: 'Serve the caller-scoped message_address tool from the message application' },
      { id: 'whoami-cutover', title: 'Cut whoami over to enrolled machineId, serviceId and dmAddress' },
      { id: 'send-address-refusals', title: 'Refuse a malformed or own-serviceId --to before the outbox, naming the fix' },
      { id: 'admit-reports-address', title: 'Report machineId and dmAddress from session admit' },
    ],
    verificationChecks: ['V8'],
  },
});
