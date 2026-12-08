import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-08',
  title: 'Introduction: your Mac\'s gateway learns the session Mac\'s address and key from Central and proves it reached the right Mac',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g08',
  },
  scope: {
    needs: ['N2'],
    rules: ['R40'],
    issues: [
      { id: 'gateway-dials-only-what-central-introduces', title: 'Dial only the address and key Central gives for that machine, from the directory sessions DEL-22 adds' },
      { id: 'far-end-proves-its-key-before-any-read', title: 'Have the daemon prove it holds that key before any read, and verify Central\'s signed workspace ticket (signature, machine, expiry, local revocation, the session\'s workspace) before forwarding' },
      { id: 'introduction-on-two-macs', title: 'Run the introduction on two Macs with a wrong key and a stale address' },
    ],
    verificationChecks: ['V15'],
  },
  kind: 'core',
});
