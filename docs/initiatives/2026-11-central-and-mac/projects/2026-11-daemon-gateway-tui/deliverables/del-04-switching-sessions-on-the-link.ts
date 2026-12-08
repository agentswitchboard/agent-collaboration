import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-04',
  title: 'Switching sessions on the link: the session on the screen comes first',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g04',
  },
  scope: {
    needs: ['N3'],
    rules: ['R10', 'R39', 'R41'],
    designItems: ['M11', 'M13'],
    issues: [
      { id: 'shim-serves-more-than-one-session', title: 'Let the shim serve the sessions of one machine, not one session per launch, and tell the gateway which is on the screen' },
      { id: 'gateway-carries-the-switch', title: 'Carry the switch from the shim through the gateway to the link (the daemon\'s re-ranking is built in DEL-03)' },
      { id: 'stale-tabs-marked-and-reloaded', title: 'Mark a tab stale through our plugin when its session changes, so it reloads when you return' },
      { id: 'switching-journey-on-two-macs', title: 'Run the switching journey on two Macs and time each switch to the screen\'s store against the same switch on this Mac' },
    ],
    verificationChecks: ['V9'],
  },
  kind: 'core',
});
